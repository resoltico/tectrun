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

#[derive(Debug)]
pub enum ChildFailure {
    Launch(io::Error),
    Wait(io::Error),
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
) -> Result<ChildExit, ChildFailure> {
    if let Some(signal) = cancellation.signal() {
        return Ok(ChildExit::CancelledBeforeLaunch(signal));
    }
    let mut child = std::process::Command::new(executable)
        .args(arguments)
        .spawn()
        .map_err(ChildFailure::Launch)?;
    #[cfg(unix)]
    let result = wait_for_engine(&mut child, cancellation).map_err(ChildFailure::Wait)?;
    #[cfg(windows)]
    let result = child.wait().map_err(ChildFailure::Wait)?;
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

/// Identify the private directory of an exec-based launcher. A plan argument
/// limits recognition to that exact plan when preparing a retry.
///
/// # Errors
///
/// Propagates inspection errors for a recognized launch directory.
#[cfg(unix)]
pub fn bootstrap_directory(executable: &Path, plan: Option<&Path>) -> io::Result<Option<PathBuf>> {
    use crate::fs;
    use std::os::unix::fs::MetadataExt;

    let Some(directory) = variable("TECTRUN_BOOTSTRAP_DIR").map(PathBuf::from) else {
        return Ok(None);
    };
    if plan.is_some_and(|plan| plan != directory.join("plan"))
        || executable.file_name() != Some(std::ffi::OsStr::new("engine"))
    {
        return Ok(None);
    }
    let recognized = directory
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.strip_prefix("tectrun-"))
        .is_some_and(|suffix| {
            suffix.len() == 10 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    if !recognized {
        return Ok(None);
    }
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // SAFETY: geteuid has no inputs or memory effects.
    if !metadata.is_dir()
        || fs::is_alias(&metadata)
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Ok(None);
    }
    if std::fs::canonicalize(&directory)?
        != std::fs::canonicalize(executable)?
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
    {
        return Ok(None);
    }
    let binary = directory.join("engine");
    let plan = directory.join("plan");
    if std::fs::canonicalize(&binary)? != std::fs::canonicalize(executable)?
        || fs::is_alias(&fs::symlink_metadata(&binary)?)
        || fs::is_alias(&fs::symlink_metadata(&plan)?)
    {
        return Ok(None);
    }
    Ok(Some(directory))
}

/// Remove a recognized Unix launch directory, preserving unfamiliar entries.
///
/// # Errors
///
/// Reports an unexpected entry or a failure to remove the directory.
#[cfg(unix)]
pub fn clean_bootstrap(directory: &Path) -> io::Result<()> {
    use crate::fs;

    for entry in fs::read_dir(directory)? {
        if !matches!(entry?.file_name().to_str(), Some("engine" | "plan")) {
            return Err(io::Error::other(
                "The private bootstrap directory contains an unexpected entry.",
            ));
        }
    }
    fs::remove_file(&directory.join("plan"))?;
    fs::remove_file(&directory.join("engine"))?;
    fs::remove_dir(directory)
}

/// A state the original Windows launcher needs when disposing of its stage.
#[cfg(windows)]
pub enum BootstrapMarker {
    Retain,
    Committed,
}

/// Record launcher disposition for the Windows launcher that owns this
/// process's staged engine and plan.
///
/// # Errors
///
/// Reports failure to inspect the verified stage or publish its marker.
#[cfg(windows)]
pub fn mark_bootstrap(
    executable: &Path,
    plan: &Path,
    marker: BootstrapMarker,
) -> io::Result<Option<PathBuf>> {
    use crate::fs;
    use std::ffi::OsStr;

    let Some(directory) = plan.parent().filter(|directory| {
        directory
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix("tectrun-"))
            .is_some_and(|nonce| {
                nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }) else {
        return Ok(None);
    };
    if plan.file_name() != Some(OsStr::new("plan"))
        || executable.file_name() != Some(OsStr::new("engine.exe"))
    {
        return Ok(None);
    }
    let Some(local) = variable("LOCALAPPDATA").map(PathBuf::from) else {
        return Ok(None);
    };
    let home_temp = local.join("Temp");
    let Some(parent) = directory.parent() else {
        return Ok(None);
    };
    if std::fs::canonicalize(parent)? != std::fs::canonicalize(home_temp)?
        || std::fs::canonicalize(&directory.join("engine.exe"))?
            != std::fs::canonicalize(executable)?
        || fs::is_alias(&fs::symlink_metadata(directory)?)
        || fs::is_alias(&fs::symlink_metadata(plan)?)
    {
        return Ok(None);
    }
    let marker = directory.join(match marker {
        BootstrapMarker::Retain => "retain",
        BootstrapMarker::Committed => "committed",
    });
    match fs::write_exclusive(&marker, b"", 0o600) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs::read_regular(&marker, 0)?;
        }
        Err(error) => return Err(error),
    }
    Ok(Some(directory.to_path_buf()))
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
