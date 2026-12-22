// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Process inputs collected at the operating-system boundary.

use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use tectrun_record::record::NativePath;

pub fn arguments() -> impl Iterator<Item = OsString> {
    env::args_os().skip(1)
}

#[must_use]
pub fn variable(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

/// # Errors
///
/// Propagates failure to locate this executable.
pub fn executable() -> io::Result<PathBuf> {
    env::current_exe()
}

#[must_use]
pub fn temporary_directory() -> PathBuf {
    env::temp_dir()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChildExit {
    Code(i32),
    Signal(i32),
    Unknown,
}

/// Runs a previously verified engine directly with an argument vector.
///
/// # Errors
///
/// Propagates launch or wait errors.
pub fn run_engine(executable: &Path, arguments: &[OsString]) -> io::Result<ChildExit> {
    let result = std::process::Command::new(executable)
        .args(arguments)
        .status()?;
    if let Some(code) = result.code() {
        return Ok(ChildExit::Code(code));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = result.signal() {
            return Ok(ChildExit::Signal(signal));
        }
    }
    Ok(ChildExit::Unknown)
}

#[cfg(feature = "fault-injection")]
pub fn inject_fault(sequence: usize, after: bool) {
    let Some(value) = variable("TECTRUN_FAULT") else {
        return;
    };
    let Some((step, phase)) = value.to_str().and_then(|text| text.split_once(':')) else {
        return;
    };
    if step.parse::<usize>() == Ok(sequence) && phase == if after { "after" } else { "before" } {
        std::process::abort();
    }
}

#[cfg(not(feature = "fault-injection"))]
pub fn inject_fault(_sequence: usize, _after: bool) {}

/// Represents a native path without a lossy Unicode conversion.
#[must_use]
pub fn path_to_record(path: &Path) -> NativePath {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        NativePath::UnixBytes(path.as_os_str().as_bytes().to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        NativePath::WindowsUtf16(path.as_os_str().encode_wide().collect())
    }
}

/// Converts a validated stored path for the current host.
#[must_use]
pub fn path_from_record(path: &NativePath) -> Option<PathBuf> {
    match path {
        NativePath::UnixBytes(bytes) => {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                Some(Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf())
            }
            #[cfg(windows)]
            {
                let _ = bytes;
                None
            }
        }
        NativePath::WindowsUtf16(units) => {
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStringExt;
                Some(PathBuf::from(OsString::from_wide(units)))
            }
            #[cfg(unix)]
            {
                let _ = units;
                None
            }
        }
    }
}
