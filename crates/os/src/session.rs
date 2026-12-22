// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Process inputs collected at the operating-system boundary.

use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use tectrun_core::outcome::Signal;
use tectrun_record::record::NativePath;

use crate::cancellation::Cancellation;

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
    CancelledBeforeLaunch(Signal),
    Unknown,
}

/// Runs a previously verified engine directly with an argument vector.
/// On Unix, forward cancellation to the child to let it resolve its own transaction.
///
/// # Errors
///
/// Propagates launch, signal delivery or wait errors.
pub fn run_engine(
    executable: &Path,
    arguments: &[OsString],
    cancellation: &Cancellation,
) -> io::Result<ChildExit> {
    if let Some(signal) = cancellation.signal() {
        return Ok(ChildExit::CancelledBeforeLaunch(signal));
    }
    let mut child = std::process::Command::new(executable)
        .args(arguments)
        .spawn()?;
    #[cfg(unix)]
    let result = wait_for_engine(&mut child, cancellation)?;
    #[cfg(windows)]
    let result = child.wait()?;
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

#[cfg(unix)]
fn wait_for_engine(
    child: &mut std::process::Child,
    cancellation: &Cancellation,
) -> io::Result<std::process::ExitStatus> {
    let pid = libc::pid_t::try_from(child.id())
        .map_err(|_| io::Error::other("Engine process ID exceeds pid_t."))?;
    loop {
        if let Some(result) = child.try_wait()? {
            return Ok(result);
        }
        if let Some(signal) = cancellation.signal() {
            let signal = match signal {
                Signal::Interrupt => libc::SIGINT,
                Signal::Terminate => libc::SIGTERM,
            };
            // SAFETY: try_wait did not reap this child. Its PID is still reserved.
            if unsafe { libc::kill(pid, signal) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    if let Some(result) = child.try_wait()? {
                        return Ok(result);
                    }
                    return Err(error);
                }
            }
            // Its exit status still owns the outcome, including a commit that
            // finished before the signal arrived.
            return child.wait();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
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

/// Remove the two files owned by an exec-based launcher after the engine
/// confirms completion. Ignore launcher metadata inherited by a child engine.
///
/// # Errors
///
/// Propagates failure to inspect or remove a confirmed private launch directory.
#[cfg(unix)]
pub fn clean_bootstrap(executable: &Path, plan: &Path) -> io::Result<()> {
    use crate::fs;
    use std::os::unix::fs::MetadataExt;

    let Some(directory) = variable("TECTRUN_BOOTSTRAP_DIR").map(PathBuf::from) else {
        return Ok(());
    };
    if plan != directory.join("plan") {
        return Ok(());
    }
    let recognized = directory
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.strip_prefix("tectrun-"))
        .is_some_and(|suffix| {
            suffix.len() == 10 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    let metadata = fs::symlink_metadata(&directory)?;
    // SAFETY: geteuid has no inputs or memory effects.
    if !recognized
        || !metadata.is_dir()
        || fs::is_alias(&metadata)
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Ok(());
    }
    let binary = directory.join("engine");
    if std::fs::canonicalize(&binary)? != std::fs::canonicalize(executable)?
        || fs::is_alias(&fs::symlink_metadata(&binary)?)
        || fs::is_alias(&fs::symlink_metadata(plan)?)
    {
        return Ok(());
    }
    for entry in fs::read_dir(&directory)? {
        if !matches!(entry?.file_name().to_str(), Some("engine" | "plan")) {
            return Err(io::Error::other(
                "The private bootstrap directory contains an unexpected entry.",
            ));
        }
    }
    fs::remove_file(plan)?;
    fs::remove_file(&binary)?;
    fs::remove_dir(&directory)
}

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
