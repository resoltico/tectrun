// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    io::{self, Read},
    process::ChildStdout,
    time::Instant,
};

use crate::cancellation::Cancellation;

use super::CANCELLATION_INTERVAL;

pub(super) struct Output<'a> {
    pub(super) stdout: ChildStdout,
    pub(super) cancellation: Option<&'a Cancellation>,
    pub(super) deadline: Instant,
}

impl Read for Output<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if self.cancellation.and_then(Cancellation::signal).is_some() {
                // Read helpers retry Interrupted. The transfer boundary maps this
                // failure to the recorded signal before terminating and reaping curl.
                return Err(io::Error::other("The release transfer was interrupted."));
            }
            if Instant::now() >= self.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match ready(&self.stdout)? {
                Readiness::Pending => {}
                #[cfg(windows)]
                Readiness::Closed => return Ok(0),
                Readiness::Bytes(limit) => {
                    let size = buffer.len().min(limit);
                    return self.stdout.read(&mut buffer[..size]);
                }
            }
        }
    }
}

enum Readiness {
    Pending,
    #[cfg(windows)]
    Closed,
    Bytes(usize),
}

#[cfg(unix)]
fn ready(stdout: &ChildStdout) -> io::Result<Readiness> {
    use std::os::fd::AsRawFd;

    let mut pipe = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let milliseconds =
        i32::try_from(CANCELLATION_INTERVAL.as_millis()).map_err(io::Error::other)?;
    // SAFETY: the live stdout owns the descriptor and poll receives one writable pollfd.
    let events = unsafe { libc::poll(&raw mut pipe, 1, milliseconds) };
    match events {
        0 => Ok(Readiness::Pending),
        1 => Ok(Readiness::Bytes(usize::MAX)),
        _ => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                Ok(Readiness::Pending)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(windows)]
fn ready(stdout: &ChildStdout) -> io::Result<Readiness> {
    use std::{os::windows::io::AsRawHandle, ptr::null_mut, thread};
    use windows_sys::Win32::{
        Foundation::{ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED},
        System::Pipes::PeekNamedPipe,
    };

    let mut bytes = 0;
    // SAFETY: stdout owns the live pipe handle. Only the count is requested.
    if unsafe {
        PeekNamedPipe(
            stdout.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &raw mut bytes,
            null_mut(),
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        return match error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
        {
            Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED) => Ok(Readiness::Closed),
            _ => Err(error),
        };
    }
    if bytes == 0 {
        thread::sleep(CANCELLATION_INTERVAL);
        Ok(Readiness::Pending)
    } else {
        Ok(Readiness::Bytes(bytes as usize))
    }
}
