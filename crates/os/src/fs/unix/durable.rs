// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt as _},
    path::Path,
};

use tectrun_record::record::FileIdentity;

const FILEID_INO32_GEN: libc::c_int = 1;

#[repr(C)]
struct FsUuid {
    length: u8,
    bytes: [u8; 16],
}

#[repr(C)]
struct InodeHandle {
    length: libc::c_uint,
    kind: libc::c_int,
    bytes: [u8; 8],
}

pub(in crate::fs) fn durable_identity(path: &Path) -> io::Result<FileIdentity> {
    let pinned = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_PATH)
        .open(path)?;
    let metadata = pinned.metadata()?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let local = super::metadata_identity(&metadata);
    let durable = if is_ext4(&pinned)? {
        // The UUID ioctl needs an ordinary descriptor. Reopen the pinned object,
        // rather than following a possibly substituted entry at the original path.
        match File::open(fd_path(&pinned)) {
            Ok(file) if super::file_identity(&file)? == local => {
                ext4_identity(&file)?.unwrap_or_else(|| local.into())
            }
            Ok(_) => return Err(io::Error::other("The file descriptor reference changed.")),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                ) =>
            {
                local.into()
            }
            Err(error) => return Err(error),
        }
    } else {
        local.into()
    };
    if super::identity(path)? != local {
        return Err(io::Error::other(
            "File changed while observing its identity.",
        ));
    }
    Ok(durable)
}

pub(in crate::fs) fn durable_file_identity(file: &File) -> io::Result<FileIdentity> {
    if is_ext4(file)?
        && let Some(identity) = ext4_identity(file)?
    {
        return Ok(identity);
    }
    super::file_identity(file).map(Into::into)
}

fn fd_path(file: &File) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

fn is_ext4(file: &File) -> io::Result<bool> {
    let mut filesystem = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the live file descriptor is valid and statfs has writable storage.
    if unsafe { libc::fstatfs(file.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful fstatfs initialized the structure.
    Ok(
        i128::from(unsafe { filesystem.assume_init() }.f_type)
            == i128::from(libc::EXT4_SUPER_MAGIC),
    )
}

fn ext4_identity(file: &File) -> io::Result<Option<FileIdentity>> {
    let mut uuid = FsUuid {
        length: 0,
        bytes: [0; 16],
    };
    // SAFETY: the live fd and the writable fsuuid2 buffer match FS_IOC_GETFSUUID.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            libc::_IOR::<FsUuid>(0x15, 0),
            &raw mut uuid,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOTTY | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOSYS | libc::EPERM) => {
                Ok(None)
            }
            _ => Err(error),
        };
    }
    if usize::from(uuid.length) != uuid.bytes.len() || uuid.bytes == [0; 16] {
        return Ok(None);
    }

    // Follow the procfs reference to this open file. Looking up the original
    // pathname again could fetch a handle for a replacement file.
    let reference = CString::new(fd_path(file)).map_err(io::Error::other)?;
    let mut handle = InodeHandle {
        length: 8,
        kind: 0,
        bytes: [0; 8],
    };
    let mut mount_id = 0_i32;
    // SAFETY: the path is terminated and both output areas match the Linux ABI.
    let result = unsafe {
        libc::syscall(
            libc::SYS_name_to_handle_at,
            libc::AT_FDCWD,
            reference.as_ptr(),
            &raw mut handle,
            &raw mut mount_id,
            libc::AT_SYMLINK_FOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(
                libc::EOVERFLOW | libc::EOPNOTSUPP | libc::ENOSYS | libc::EPERM | libc::ENOENT,
            ) => Ok(None),
            _ => Err(error),
        };
    }
    if handle.kind == FILEID_INO32_GEN && handle.length == 8 {
        return Ok(Some(FileIdentity::LinuxExt4 {
            filesystem_uuid: uuid.bytes,
            inode_generation_handle: handle.bytes,
        }));
    }
    Ok(None)
}
