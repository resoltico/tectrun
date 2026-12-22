// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native platform selection and filesystem capabilities.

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

/// Detect case aliases in a private directory on the destination filesystem.
///
/// # Errors
///
/// Returns a filesystem error when the capability cannot be determined.
#[cfg(unix)]
pub fn archive_names(private: &Path) -> io::Result<Names> {
    use crate::fs;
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

/// # Errors
///
/// This Windows name policy is independent of the temporary directory.
#[cfg(windows)]
pub fn archive_names(_private: &Path) -> io::Result<Names> {
    Ok(Names::Windows)
}
