// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Version probing with process-tree containment and bounded output collection.

use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use tectrun_core::grammar::{
    ProbeOutput, VERSION_DIAGNOSTIC_LIMIT, VERSION_PROBE_SECONDS, Version, classify_probe_output,
};

#[cfg(unix)]
#[path = "probe/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "probe/windows.rs"]
mod platform;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const CLEANUP_LIMIT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeStatus {
    Match,
    Mismatch,
    Failed,
    TimedOut,
    Cancelled,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ProbeReport {
    pub status: ProbeStatus,
    /// A replacement-decoded prefix with terminal controls escaped.
    pub stdout: String,
    pub stderr: String,
}

/// Invokes the staged executable with `--version` and null stdin. `cancelled`
/// is polled while the process runs. The caller supplies an absolute path.
///
/// # Errors
/// Reports process setup, observation, termination or pipe errors.
pub fn run(
    executable: &Path,
    command: &str,
    version: Version,
    cancelled: impl FnMut() -> bool,
) -> io::Result<ProbeReport> {
    run_with_deadline(
        executable,
        command,
        version,
        Duration::from_secs(VERSION_PROBE_SECONDS),
        cancelled,
    )
}

fn run_with_deadline(
    executable: &Path,
    command: &str,
    version: Version,
    timeout: Duration,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<ProbeReport> {
    if !executable.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Version probe needs an absolute executable path.",
        ));
    }
    let deadline = Instant::now() + timeout;
    let (mut child, stdout, stderr) = platform::Process::spawn(executable)?;
    let stdout = drain(stdout)?;
    let stderr = drain(stderr)?;
    let reason = loop {
        if cancelled() {
            break Some(ProbeStatus::Cancelled);
        }
        if Instant::now() >= deadline {
            break Some(ProbeStatus::TimedOut);
        }
        if child.exited()? {
            break None;
        }
        thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    };
    let cleanup_deadline = Instant::now() + CLEANUP_LIMIT;
    // Terminate while the process identifier is still reserved. This includes
    // children surviving a successful exit of the process that was started.
    child.terminate()?;
    let exit = child.reap(cleanup_deadline)?;
    let stdout = receive(&stdout, cleanup_deadline)?;
    let stderr = receive(&stderr, cleanup_deadline)?;
    let status = match (reason, exit, &stdout, &stderr) {
        (Some(reason), _, _, _) => reason,
        (None, Some(true), Some(stdout), Some(_)) => {
            match classify_probe_output(command, version, stdout, cfg!(windows)) {
                ProbeOutput::Expected => ProbeStatus::Match,
                ProbeOutput::Unexpected => ProbeStatus::Mismatch,
            }
        }
        (None, Some(false), Some(_), Some(_)) => ProbeStatus::Failed,
        (None, _, _, _) => ProbeStatus::TimedOut,
    };
    Ok(ProbeReport {
        status,
        stdout: diagnostic_text(stdout.as_deref().unwrap_or_default()),
        stderr: diagnostic_text(stderr.as_deref().unwrap_or_default()),
    })
}

fn drain(input: impl Read + Send + 'static) -> io::Result<Receiver<io::Result<Vec<u8>>>> {
    let (send, receive) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let _ = send.send(sample(input));
    })?;
    Ok(receive)
}

fn sample(mut input: impl Read) -> io::Result<Vec<u8>> {
    let mut buffer = [0; 8192];
    let mut sample = Vec::with_capacity(VERSION_DIAGNOSTIC_LIMIT);
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let retain = (VERSION_DIAGNOSTIC_LIMIT - sample.len()).min(read);
        sample.extend_from_slice(&buffer[..retain]);
    }
    Ok(sample)
}

fn receive(
    receiver: &Receiver<io::Result<Vec<u8>>>,
    deadline: Instant,
) -> io::Result<Option<Vec<u8>>> {
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result.map(Some),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other(
            "Version probe output reader stopped unexpectedly.",
        )),
    }
}

fn diagnostic_text(sample: &[u8]) -> String {
    let decoded = String::from_utf8_lossy(sample);
    let mut display = String::with_capacity(decoded.len());
    for character in decoded.chars() {
        match character {
            '\n' | '\t' => display.push(character),
            '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {
                display.extend(character.escape_unicode());
            }
            control if control.is_control() => display.extend(control.escape_unicode()),
            _ => display.push(character),
        }
    }
    display
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostics_keep_newlines_and_decode_invalid_utf8_and_escape_controls() {
        assert_eq!(
            super::diagnostic_text(b"a\xff\x1b\r\n\t"),
            "a\u{fffd}\\u{1b}\\u{d}\n\t"
        );
    }
}
