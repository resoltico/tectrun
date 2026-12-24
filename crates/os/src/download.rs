// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! HTTPS and local release acquisition.

use std::{
    ffi::OsStr,
    fmt::Write as _,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::Duration,
};

use sha2::{Digest, Sha256 as Hasher};
use tectrun_core::{
    grammar::{LATEST_REPLY_LIMIT, Sha256, Version, validate_basename},
    outcome::Signal,
    profile::Repository,
};

use crate::{
    cancellation::Cancellation,
    fs::{create_exclusive, open_regular, remove_file, sync_file, sync_parent},
};

mod pipe;

const CANCELLATION_INTERVAL: Duration = Duration::from_millis(20);

// GitHub sends unrelated headers (including its content security policy) that can
// exceed the Latest reply budget. Bound the raw transfer separately from the
// status and Location lines that form the actual release selection.
const MAX_LATEST_HEADERS_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum DownloadError {
    InvalidBase,
    InvalidAsset,
    Io(io::Error),
    TransferFailed(Option<i32>),
    TooLarge,
    InvalidLatest,
    DigestMismatch,
    Cancelled(Signal),
    Cleanup {
        original: Box<Self>,
        cleanup: io::Error,
    },
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl DownloadError {
    #[must_use]
    pub fn interruption(&self) -> Option<Signal> {
        match self {
            Self::Cancelled(signal) => Some(*signal),
            Self::Cleanup { original, .. } => original.interruption(),
            Self::InvalidBase
            | Self::InvalidAsset
            | Self::Io(_)
            | Self::TransferFailed(_)
            | Self::TooLarge
            | Self::InvalidLatest
            | Self::DigestMismatch => None,
        }
    }
}

fn check_cancel(cancellation: Option<&Cancellation>) -> Result<(), DownloadError> {
    cancellation
        .and_then(Cancellation::signal)
        .map_or(Ok(()), |signal| Err(DownloadError::Cancelled(signal)))
}

/// A validated HTTPS release directory or an absolute filesystem mirror.
#[derive(Clone, Debug)]
pub struct DownloadBase(Source);

#[derive(Clone, Debug)]
enum Source {
    Https(String),
    Local(PathBuf),
}

impl DownloadBase {
    /// # Errors
    /// Returns an error unless the value names an HTTPS base or absolute directory.
    pub fn parse(value: &OsStr) -> Result<Self, DownloadError> {
        if let Some(url) = value.to_str().filter(|url| url.starts_with("https://")) {
            validate_https(url)?;
            return Ok(Self(Source::Https(url.trim_end_matches('/').into())));
        }
        let path = Path::new(value);
        if path.is_absolute() {
            Ok(Self(Source::Local(path.into())))
        } else {
            Err(DownloadError::InvalidBase)
        }
    }

    /// The repository has already been validated by the release-plan boundary.
    #[must_use]
    pub fn for_release(repository: &Repository, version: Version) -> Self {
        Self(Source::Https(format!(
            "https://github.com/{}/{}/releases/download/v{version}",
            repository.owner, repository.name
        )))
    }
}

fn validate_https(url: &str) -> Result<(), DownloadError> {
    let path = url
        .strip_prefix("https://")
        .ok_or(DownloadError::InvalidBase)?;
    let authority = path.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || path.contains(['#', '?', '\\'])
        || path.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(DownloadError::InvalidBase);
    }
    Ok(())
}

/// Downloads one verified asset into an exclusively created staged file.
///
/// # Errors
/// Returns an error for invalid asset names, transfer and I/O failures, or a digest
/// mismatch. On failure it removes the staged file it created, or reports cleanup failure.
pub fn fetch_verified(
    base: &DownloadBase,
    asset: &str,
    destination: &Path,
    expected: &Sha256,
    mode: u32,
    cancellation: Option<&Cancellation>,
) -> Result<(), DownloadError> {
    validate_basename(asset).map_err(|_| DownloadError::InvalidAsset)?;
    check_cancel(cancellation)?;
    let mut output = create_exclusive(destination, mode)?;
    let outcome = match &base.0 {
        Source::Https(base) => curl_read(
            &format!("{base}/{asset}"),
            Request::Asset,
            cancellation,
            |input| Ok(copy_and_hash(input, &mut output)?),
        ),
        Source::Local(base) => open_regular(&base.join(asset))
            .and_then(|mut source| copy_and_hash(&mut source, &mut output))
            .map_err(DownloadError::Io),
    }
    .and_then(|observed| {
        check_cancel(cancellation)?;
        if &observed != expected {
            return Err(DownloadError::DigestMismatch);
        }
        sync_file(&output)?;
        sync_parent(destination)?;
        Ok(())
    });
    drop(output);
    if let Err(original) = outcome {
        return match remove_file(destination) {
            Ok(()) => Err(original),
            Err(cleanup) => Err(DownloadError::Cleanup {
                original: Box::new(original),
                cleanup,
            }),
        };
    }
    Ok(())
}

/// Reads a bounded HTTPS release resource such as the next release's bootstrap.
///
/// # Errors
/// Returns an error for an invalid URL, oversize response, or transfer failure.
pub fn read_https(
    url: &str,
    limit: usize,
    cancellation: Option<&Cancellation>,
) -> Result<Vec<u8>, DownloadError> {
    curl_read(url, Request::Asset, cancellation, |stream| {
        read_bounded(stream, limit)
    })
}

/// Resolves the latest stable version from the publisher's GitHub redirect.
///
/// # Errors
/// Returns an error if the request, reply size, or exact redirect destination is invalid.
pub fn latest_version(
    repository: &Repository,
    cancellation: Option<&Cancellation>,
) -> Result<Version, DownloadError> {
    repository
        .validate()
        .map_err(|_| DownloadError::InvalidBase)?;
    let releases = format!(
        "https://github.com/{}/{}/releases",
        repository.owner, repository.name
    );
    let headers = curl_read(
        &format!("{releases}/latest"),
        Request::Latest,
        cancellation,
        |stream| read_bounded(stream, MAX_LATEST_HEADERS_BYTES),
    )?;
    parse_latest(&headers, &releases)
}

fn parse_latest(headers: &[u8], releases: &str) -> Result<Version, DownloadError> {
    let prefix = format!("{releases}/tag/");
    let mut lines = headers.split_inclusive(|byte| *byte == b'\n');
    let mut budget = LATEST_REPLY_LIMIT;
    loop {
        let status_line = next_header_line(&mut lines)?;
        count_reply_line(&mut budget, status_line)?;
        let mut fields = status_line.split(|byte| *byte == b' ');
        let scheme = fields.next().ok_or(DownloadError::InvalidLatest)?;
        if !matches!(scheme, b"HTTP/1.0" | b"HTTP/1.1" | b"HTTP/2" | b"HTTP/3") {
            return Err(DownloadError::InvalidLatest);
        }
        let code = fields.next().ok_or(DownloadError::InvalidLatest)?;
        let mut location = None;
        loop {
            let line = next_header_line(&mut lines)?;
            if line.is_empty() {
                break;
            }
            let colon = line
                .iter()
                .position(|byte| *byte == b':')
                .ok_or(DownloadError::InvalidLatest)?;
            let (name, value) = line.split_at(colon);
            if name.eq_ignore_ascii_case(b"location") {
                count_reply_line(&mut budget, line)?;
                let value = value[1..].trim_ascii();
                if location.replace(value).is_some() {
                    return Err(DownloadError::InvalidLatest);
                }
            }
        }
        if code.len() == 3 && code[0] == b'1' && code[1..].iter().all(u8::is_ascii_digit) {
            continue;
        }
        if !matches!(code, b"301" | b"302" | b"303" | b"307" | b"308") || lines.next().is_some() {
            return Err(DownloadError::InvalidLatest);
        }
        let tag = location
            .and_then(|value| value.strip_prefix(prefix.as_bytes()))
            .and_then(|value| std::str::from_utf8(value).ok())
            .ok_or(DownloadError::InvalidLatest)?;
        return Version::parse_tag(tag).map_err(|_| DownloadError::InvalidLatest);
    }
}

fn count_reply_line(budget: &mut usize, line: &[u8]) -> Result<(), DownloadError> {
    // Count CRLF regardless of how curl frames the response on the host.
    *budget = budget
        .checked_sub(line.len() + 2)
        .ok_or(DownloadError::TooLarge)?;
    Ok(())
}

fn next_header_line<'a>(
    lines: &mut impl Iterator<Item = &'a [u8]>,
) -> Result<&'a [u8], DownloadError> {
    let line = lines
        .next()
        .and_then(|line| line.strip_suffix(b"\n"))
        .ok_or(DownloadError::InvalidLatest)?;
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.contains(&b'\r') {
        return Err(DownloadError::InvalidLatest);
    }
    Ok(line)
}

#[derive(Clone, Copy)]
enum Request {
    Asset,
    Latest,
}

fn curl_command(executable: &OsStr, url: &str, request: Request) -> Command {
    let mut command = Command::new(executable);
    command.args([
        "-q",
        "--globoff",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--fail",
        "--silent",
        "--connect-timeout",
        "20",
        "--max-time",
        "180",
    ]);
    match request {
        Request::Asset => command.args(["--location", "--max-redirs", "10"]),
        Request::Latest => command.args(["--head", "--suppress-connect-headers"]),
    };
    command
        .args(["--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn curl_read<T>(
    url: &str,
    request: Request,
    cancellation: Option<&Cancellation>,
    consume: impl FnOnce(&mut dyn Read) -> Result<T, DownloadError>,
) -> Result<T, DownloadError> {
    validate_https(url)?;
    check_cancel(cancellation)?;
    #[cfg(windows)]
    let executable = curl_executable()?;
    #[cfg(windows)]
    let executable = executable.as_os_str();
    #[cfg(not(windows))]
    let executable = OsStr::new("curl");
    let mut child = curl_command(executable, url, request).spawn()?;
    let result = match (child.stdout.take(), cancellation) {
        (Some(stdout), Some(cancellation)) => consume(&mut pipe::Output {
            stdout,
            cancellation,
        }),
        (Some(mut stdout), None) => consume(&mut stdout),
        (None, _) => Err(io::Error::other("curl stdout is unavailable").into()),
    };
    let result = check_cancel(cancellation).and(result).and_then(|value| {
        let status = wait_for_transfer(&mut child, cancellation)?;
        check_cancel(cancellation)?;
        if status.success() {
            Ok(value)
        } else {
            Err(DownloadError::TransferFailed(status.code()))
        }
    });
    match result {
        Ok(value) => Ok(value),
        Err(original) => match stop_transfer(&mut child) {
            Ok(()) => Err(original),
            Err(cleanup) => Err(DownloadError::Cleanup {
                original: Box::new(original),
                cleanup,
            }),
        },
    }
}

fn wait_for_transfer(
    child: &mut Child,
    cancellation: Option<&Cancellation>,
) -> Result<ExitStatus, DownloadError> {
    if cancellation.is_none() {
        return Ok(child.wait()?);
    }
    loop {
        check_cancel(cancellation)?;
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        thread::sleep(CANCELLATION_INTERVAL);
    }
}

fn stop_transfer(child: &mut Child) -> io::Result<()> {
    if let Err(error) = child.kill()
        && child.try_wait()?.is_none()
    {
        return Err(error);
    }
    child.wait()?;
    Ok(())
}

fn read_bounded(stream: &mut dyn Read, limit: usize) -> Result<Vec<u8>, DownloadError> {
    let mut bytes = Vec::new();
    stream
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(DownloadError::TooLarge);
    }
    Ok(bytes)
}

#[cfg(windows)]
fn curl_executable() -> io::Result<std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    // GetSystemDirectoryW returns the required length, including NUL, when the
    // provided buffer is too short. The pointer remains valid during the call.
    let mut buffer = vec![0_u16; 32_768];
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), 32_768) } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let directory = buffer
        .get(..length)
        .filter(|_| length < buffer.len())
        .ok_or_else(|| io::Error::other("Windows system directory is too long"))?;
    Ok(PathBuf::from(OsString::from_wide(directory))
        .join("curl.exe")
        .into_os_string())
}

/// Computes SHA-256 without loading a release asset into memory.
///
/// # Errors
/// Returns an error when the asset cannot be opened, read, or hashed.
pub fn hash_file(path: &Path) -> io::Result<Sha256> {
    copy_and_hash(&mut open_regular(path)?, &mut io::sink())
}

pub(crate) fn copy_and_hash(input: &mut dyn Read, output: &mut dyn Write) -> io::Result<Sha256> {
    let mut hash = Hasher::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
    }
    let mut digest = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(digest, "{byte:02x}").map_err(io::Error::other)?;
    }
    digest
        .parse()
        .map_err(|_| io::Error::other("SHA-256 produced an invalid digest"))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const RELEASES: &str = "https://github.com/Test/.github/releases";

    #[test]
    fn latest_reads_http_headers_and_stable_tag_for_same_repo() -> Result<(), DownloadError> {
        let headers = format!(
            "HTTP/2 302\r\ncontent-type: text/html\r\nLOCATION: {RELEASES}/tag/v1.2.3\r\n\r\n"
        );
        assert_eq!(
            parse_latest(headers.as_bytes(), RELEASES)?.to_string(),
            "1.2.3"
        );
        let interim = format!("HTTP/2 103\r\nlink: </x>\r\n\r\n{headers}");
        assert_eq!(
            parse_latest(interim.as_bytes(), RELEASES)?.to_string(),
            "1.2.3"
        );
        Ok(())
    }

    #[test]
    fn latest_refuses_ambiguous_malformed_or_foreign_redirects() {
        for location in [
            "/Test/.github/releases/tag/v1.2.3".to_owned(),
            format!("{RELEASES}/tag/v1.02.3"),
            format!("{RELEASES}/tag/v1.2.3-preview"),
            format!("{RELEASES}/tag/v1.2.3?parameter"),
            format!("{RELEASES}/tag/v1.2.3#fragment"),
            format!("{RELEASES}/tag/v1.2.3/extra"),
            "https://github.com/Other/.github/releases/tag/v1.2.3".to_owned(),
            "https://other.invalid/Test/.github/releases/tag/v1.2.3".to_owned(),
            "http://github.com/Test/.github/releases/tag/v1.2.3".to_owned(),
        ] {
            let headers = format!("HTTP/2 302\r\nlocation: {location}\r\n\r\n");
            assert!(
                matches!(
                    parse_latest(headers.as_bytes(), RELEASES),
                    Err(DownloadError::InvalidLatest)
                ),
                "{headers:?}"
            );
        }
        for headers in [
            format!("HTTP/2 200\r\nlocation: {RELEASES}/tag/v1.2.3\r\n\r\n"),
            format!(
                "HTTP/2 302\r\nlocation: {RELEASES}/tag/v1.2.3\r\nLocation: {RELEASES}/tag/v1.2.3\r\n\r\n"
            ),
            format!("HTTP/2 302\r\nlocation: {RELEASES}/tag/v1.2.3\r\n"),
            format!("HTTP/2 302\r\nlocation: {RELEASES}/tag/v1.2.3\r\n\r\ntrailer\r\n"),
        ] {
            assert!(
                matches!(
                    parse_latest(headers.as_bytes(), RELEASES),
                    Err(DownloadError::InvalidLatest)
                ),
                "{headers:?}"
            );
        }
    }

    #[test]
    fn unrelated_headers_have_an_independent_bound() -> Result<(), DownloadError> {
        let extra = "a".repeat(5 * 1024);
        let headers = format!(
            "HTTP/2 302\r\nlocation: {RELEASES}/tag/v1.2.3\r\ncontent-security-policy: {extra}\r\n\r\n"
        );
        let bounded = read_bounded(&mut Cursor::new(headers), MAX_LATEST_HEADERS_BYTES)?;
        assert_eq!(parse_latest(&bounded, RELEASES)?.to_string(), "1.2.3");
        let oversized_location =
            format!("HTTP/2 302\r\nlocation: {RELEASES}/tag/v1.2.3{extra}\r\n\r\n");
        assert!(matches!(
            parse_latest(oversized_location.as_bytes(), RELEASES),
            Err(DownloadError::TooLarge)
        ));
        assert!(matches!(
            read_bounded(
                &mut Cursor::new(vec![b'x'; MAX_LATEST_HEADERS_BYTES + 1]),
                MAX_LATEST_HEADERS_BYTES
            ),
            Err(DownloadError::TooLarge)
        ));
        Ok(())
    }

    #[test]
    fn curl_options_preserve_request_boundary() {
        let url = "https://github.com/Test/.github/releases/latest";
        let latest = curl_command(OsStr::new("curl"), url, Request::Latest);
        let args: Vec<_> = latest.get_args().collect();
        assert_eq!(args.first(), Some(&OsStr::new("-q")));
        assert!(args.contains(&OsStr::new("--head")));
        assert!(!args.contains(&OsStr::new("--location")));
        assert_eq!(&args[args.len() - 2..], ["--", url]);
        let asset = curl_command(OsStr::new("curl"), url, Request::Asset);
        let args: Vec<_> = asset.get_args().collect();
        assert!(args.windows(2).any(|pair| pair == ["--proto", "=https"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--proto-redir", "=https"])
        );
        assert!(args.windows(2).any(|pair| pair == ["--max-redirs", "10"]));
        assert!(args.contains(&OsStr::new("--location")));
        assert!(args.contains(&OsStr::new("--globoff")));
        assert!(args.contains(&OsStr::new("--fail")));
    }

    #[test]
    fn response_budget_is_exclusive_of_overflow_byte() -> Result<(), DownloadError> {
        let exact = vec![b'x'; 4096];
        assert_eq!(read_bounded(&mut Cursor::new(&exact), 4096)?, exact);
        let oversized = vec![b'x'; 4097];
        assert!(matches!(
            read_bounded(&mut Cursor::new(oversized), 4096),
            Err(DownloadError::TooLarge)
        ));
        Ok(())
    }
}
