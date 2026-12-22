// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Operating system output for result and diagnostic streams.

use std::io::{self, IsTerminal as _, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    Result,
    Diagnostic,
}

/// Color is enabled on interactive terminals unless `NO_COLOR` is nonempty.
#[must_use]
pub fn color_enabled(stream: Stream) -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && match stream {
            Stream::Result => io::stdout().is_terminal(),
            Stream::Diagnostic => io::stderr().is_terminal(),
        }
}

/// Writes complete UTF-8 text to the selected stream. Attached Windows
/// consoles receive UTF-16 through `WriteConsoleW` without a code page change.
///
/// # Errors
/// Reports stream write and flush failures.
pub fn write(stream: Stream, text: &str) -> io::Result<()> {
    match stream {
        Stream::Result => write_locked(stream, io::stdout().lock(), text),
        Stream::Diagnostic => write_locked(stream, io::stderr().lock(), text),
    }
}

fn write_locked(stream: Stream, mut output: impl Write, text: &str) -> io::Result<()> {
    #[cfg(windows)]
    if let Some(console) = native_console(stream) {
        output.flush()?;
        return write_console(console, text);
    }
    #[cfg(not(windows))]
    let _ = stream;
    output.write_all(text.as_bytes())?;
    output.flush()
}

#[cfg(windows)]
fn native_console(stream: Stream) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };

    let id = match stream {
        Stream::Result => STD_OUTPUT_HANDLE,
        Stream::Diagnostic => STD_ERROR_HANDLE,
    };
    // SAFETY: GetStdHandle returns a borrowed process handle, never closed here.
    let handle = unsafe { GetStdHandle(id) };
    let mut mode = 0;
    // SAFETY: mode is writable. GetConsoleMode rejects non-console handles.
    (unsafe { GetConsoleMode(handle, &raw mut mode) } != 0).then_some(handle)
}

#[cfg(windows)]
fn write_console(handle: windows_sys::Win32::Foundation::HANDLE, text: &str) -> io::Result<()> {
    use std::ptr::null;
    use windows_sys::Win32::System::Console::WriteConsoleW;

    let utf16: Vec<_> = text.encode_utf16().collect();
    let mut remaining = utf16.as_slice();
    while !remaining.is_empty() {
        let mut count = remaining.len().min(4096);
        if count < remaining.len() && (0xd800..=0xdbff).contains(&remaining[count - 1]) {
            count -= 1;
        }
        let count = u32::try_from(count).map_err(io::Error::other)?;
        let mut written = 0;
        // SAFETY: handle is a live console handle, remaining contains count
        // valid UTF-16 code units and written is writable.
        if unsafe {
            WriteConsoleW(
                handle,
                remaining.as_ptr().cast(),
                count,
                &raw mut written,
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if written == 0 || written > count {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "Windows console wrote no usable data.",
            ));
        }
        remaining = &remaining[usize::try_from(written).map_err(io::Error::other)?..];
    }
    Ok(())
}
