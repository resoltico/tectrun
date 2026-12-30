// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native curl selection, request grammar and child lifetime.

use std::{
    ffi::OsStr,
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::{DownloadError, check_cancel, validate_https};
use crate::cancellation::Cancellation;

mod pipe;

const TRANSFER_DEADLINE: Duration = Duration::from_secs(180);
const CANCELLATION_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy)]
pub(super) enum Request {
    Asset,
    Latest,
}

pub(super) fn command(executable: &OsStr, url: &str, request: Request) -> Command {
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

pub(super) fn read<T>(
    url: &str,
    request: Request,
    cancellation: Option<&Cancellation>,
    consume: impl FnOnce(&mut dyn Read) -> Result<T, DownloadError>,
) -> Result<T, DownloadError> {
    validate_https(url)?;
    check_cancel(cancellation)?;
    #[cfg(windows)]
    let executable = curl_executable()?;
    #[cfg(unix)]
    let executable = curl_executable();
    let deadline = Instant::now() + TRANSFER_DEADLINE;
    let mut child = command(&executable, url, request).spawn()?;
    let result = match child.stdout.take() {
        Some(stdout) => consume(&mut pipe::Output {
            stdout,
            cancellation,
            deadline,
        }),
        None => Err(io::Error::other("curl stdout is unavailable").into()),
    };
    let result = check_cancel(cancellation).and(result).and_then(|value| {
        let status = wait_for_transfer(&mut child, cancellation, deadline)?;
        check_cancel(cancellation)?;
        if status.success() {
            Ok(value)
        } else {
            Err(DownloadError::TransferFailed(status.code()))
        }
    });
    let result = match result {
        Err(DownloadError::Io(error)) if error.kind() == io::ErrorKind::TimedOut => {
            Err(DownloadError::Timeout)
        }
        result => result,
    };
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
    deadline: Instant,
) -> Result<ExitStatus, DownloadError> {
    loop {
        check_cancel(cancellation)?;
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(DownloadError::Timeout);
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

#[cfg(unix)]
fn curl_executable() -> std::ffi::OsString {
    #[cfg(feature = "fault-injection")]
    if let Some(path) = std::env::var_os("TECTRUN_TEST_CURL") {
        return path;
    }
    if cfg!(target_os = "macos") {
        "/usr/bin/curl".into()
    } else {
        "curl".into()
    }
}

#[cfg(windows)]
fn curl_executable() -> io::Result<std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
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
