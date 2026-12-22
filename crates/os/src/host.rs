// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native platform selection and filesystem capabilities.

use crate::locks::ProductLock;
use std::{io, path::Path};
use tectrun_core::{
    archive::Names,
    profile::{Arch, Os, Platform},
};

#[cfg(target_os = "linux")]
const OS: Os = Os::Linux;
#[cfg(target_os = "macos")]
const OS: Os = Os::Macos;
#[cfg(windows)]
const OS: Os = Os::Windows;

/// # Errors
///
/// Refuses a host with no supported native architecture.
pub fn platform() -> io::Result<Platform> {
    Ok(Platform {
        os: OS,
        arch: native_arch()?,
    })
}

#[cfg(windows)]
fn native_arch() -> io::Result<Arch> {
    use windows_sys::Win32::System::{
        SystemInformation::{IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64},
        Threading::{GetCurrentProcess, IsWow64Process2},
    };
    let mut process = 0;
    let mut host = 0;
    // SAFETY: GetCurrentProcess supplies a valid pseudo-handle and both outputs are writable.
    if unsafe { IsWow64Process2(GetCurrentProcess(), &raw mut process, &raw mut host) } == 0 {
        return Err(io::Error::last_os_error());
    }
    match host {
        IMAGE_FILE_MACHINE_AMD64 => Ok(Arch::X86_64),
        IMAGE_FILE_MACHINE_ARM64 => Ok(Arch::Aarch64),
        _ => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

#[cfg(unix)]
fn native_arch() -> io::Result<Arch> {
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        let mut supported = 0i32;
        let mut size = size_of::<i32>();
        // SAFETY: Query a fixed, terminated sysctl name with a writable i32 and length.
        let status = unsafe {
            libc::sysctlbyname(
                c"hw.optional.arm64".as_ptr(),
                (&raw mut supported).cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status == 0 && supported == 1 {
            return Ok(Arch::Aarch64);
        }
    }
    std::env::consts::ARCH
        .parse()
        .map_err(|_| io::Error::from(io::ErrorKind::Unsupported))
}

/// Observe case lookup at an existing locked installation. For a new
/// destination, use the private acquisition directory near its parent.
///
/// # Errors
///
/// Returns a filesystem error when the capability cannot be determined.
#[cfg(unix)]
pub fn archive_names(
    private: &Path,
    installed_lock: Option<(&ProductLock, &Path)>,
) -> io::Result<Names> {
    use crate::fs;
    if let Some((lock, path)) = installed_lock {
        return locked_directory_names(lock, path);
    }
    let name = private.join("tectrun-case-observation");
    fs::write_exclusive(&name, b"", 0o600)?;
    let folded = fs::symlink_metadata(&private.join("TECTRUN-CASE-OBSERVATION"));
    fs::remove_file(&name)?;
    match folded {
        Ok(_) => Ok(Names::InsensitiveUnix),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Names::SensitiveUnix),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn locked_directory_names(lock: &ProductLock, path: &Path) -> io::Result<Names> {
    use crate::fs;
    use std::os::unix::fs::MetadataExt;

    let file_name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid product lock name."))?;
    let folded_name = file_name.to_ascii_uppercase();
    let folded = path.with_file_name(&folded_name);
    let metadata = match fs::symlink_metadata(&folded) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Names::SensitiveUnix),
        Err(error) => return Err(error),
    };
    let held = lock.identity()?;
    if !metadata.is_file() || metadata.dev() != held.device || metadata.ino() != held.inode {
        return Ok(Names::SensitiveUnix);
    }
    // Two separately named hard links on a sensitive directory can refer
    // to the same file. Check for both literal spellings in that case.
    if metadata.nlink() > 1 {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut spellings = 0;
        for entry in fs::read_dir(parent)? {
            let name = entry?.file_name();
            if name == file_name || name == folded_name.as_str() {
                spellings += 1;
                if spellings == 2 {
                    return Ok(Names::SensitiveUnix);
                }
            }
        }
    }
    Ok(Names::InsensitiveUnix)
}

/// # Errors
///
/// This Windows name policy is independent of the temporary directory.
#[cfg(windows)]
pub fn archive_names(
    _private: &Path,
    _installed_lock: Option<(&ProductLock, &Path)>,
) -> io::Result<Names> {
    Ok(Names::Windows)
}
