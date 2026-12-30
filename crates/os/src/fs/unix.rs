// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    borrow::Cow,
    ffi::CString,
    fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

use super::{FileIdentity, RenameError, ResolveError};

#[cfg(target_os = "linux")]
#[path = "unix/durable.rs"]
mod durable;
#[cfg(target_os = "linux")]
pub(super) use durable::{durable_file_identity, durable_identity};

pub(super) fn native_path(path: &Path) -> io::Result<Cow<'_, Path>> {
    if path.as_os_str().as_bytes().contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(Cow::Borrowed(path))
}

fn reject_line_break(path: &Path) -> Result<(), ResolveError> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.iter().any(|byte| matches!(*byte, b'\r' | b'\n')) {
        return Err(ResolveError::LineBreak);
    }
    native_path(path)?;
    Ok(())
}

pub(super) fn resolve_install_dir(path: &Path) -> Result<PathBuf, ResolveError> {
    resolve(path, false)
}

pub(super) fn resolve_startup_file(path: &Path) -> Result<PathBuf, ResolveError> {
    resolve(path, true)
}

fn resolve(path: &Path, file_leaf: bool) -> Result<PathBuf, ResolveError> {
    if !path.is_absolute() {
        return Err(ResolveError::NotAbsolute);
    }
    reject_line_break(path)?;
    let mut resolved = PathBuf::from("/");
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        match component {
            Component::RootDir | Component::CurDir => continue,
            Component::ParentDir => {
                resolved.pop();
                continue;
            }
            Component::Normal(name) => resolved.push(name),
            Component::Prefix(_) => return Err(ResolveError::NotAbsolute),
        }
        let metadata = match fs::symlink_metadata(&resolved) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                reject_line_break(&fs::read_link(&resolved)?)?;
                resolved = fs::canonicalize(&resolved)?;
                reject_line_break(&resolved)?;
                fs::symlink_metadata(&resolved)?
            }
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let file = file_leaf && components.peek().is_none();
        if file && !metadata.is_file() {
            return Err(ResolveError::InvalidComponent);
        }
        if !file && !metadata.is_dir() {
            return Err(ResolveError::NotDirectory);
        }
    }
    if resolved == Path::new("/") {
        return Err(ResolveError::Root);
    }
    Ok(resolved)
}

fn metadata_identity(metadata: &Metadata) -> FileIdentity {
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

pub(super) fn identity(path: &Path) -> io::Result<FileIdentity> {
    Ok(metadata_identity(&fs::symlink_metadata(path)?))
}

pub(super) fn file_identity(file: &File) -> io::Result<FileIdentity> {
    Ok(metadata_identity(&file.metadata()?))
}

pub(super) fn is_alias(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn ensure_regular(file: File) -> io::Result<File> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(file)
}

pub(super) fn open_regular(path: &Path, append: bool) -> io::Result<File> {
    ensure_regular(
        OpenOptions::new()
            .read(!append)
            .append(append)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?,
    )
}

pub(crate) fn open_lock_file(path: &Path, mode: crate::locks::OpenMode) -> io::Result<File> {
    ensure_regular(
        OpenOptions::new()
            .read(true)
            .write(mode != crate::locks::OpenMode::Existing)
            .create(mode == crate::locks::OpenMode::Create)
            .create_new(mode == crate::locks::OpenMode::FirstWriter)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?,
    )
}

pub(super) fn create_exclusive(path: &Path, mode: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    file.set_permissions(Permissions::from_mode(mode))?;
    Ok(file)
}

fn open_directory(path: &Path) -> io::Result<File> {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

pub(super) fn create_dir(path: &Path, mode: u32) -> io::Result<()> {
    DirBuilder::new().mode(mode).create(path)?;
    open_directory(path)?.set_permissions(Permissions::from_mode(mode))
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    let directory = open_directory(path)?;
    // SAFETY: the live directory handle was opened with O_DIRECTORY and O_NOFOLLOW.
    if unsafe { libc::fsync(directory.as_raw_fd()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn c_path(path: &Path) -> Result<CString, RenameError> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|error| RenameError::Io(io::Error::new(io::ErrorKind::InvalidInput, error)))
}

pub(super) fn rename(from: &Path, to: &Path, replace: bool) -> Result<(), RenameError> {
    let result = if replace {
        fs::rename(from, to)
    } else {
        rename_noreplace(&c_path(from)?, &c_path(to)?)
    };
    result.map_err(|error| match error.raw_os_error() {
        Some(libc::EEXIST | libc::ENOTEMPTY) => RenameError::DestinationExists,
        Some(libc::ENOSYS | libc::EOPNOTSUPP | libc::EINVAL | libc::EXDEV) => {
            RenameError::UnsupportedFilesystem(error)
        }
        _ => RenameError::Io(error),
    })
}

#[cfg(target_os = "macos")]
fn rename_noreplace(from: &CString, to: &CString) -> io::Result<()> {
    // SAFETY: both paths are live, NUL-terminated C strings.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_noreplace(from: &CString, to: &CString) -> io::Result<()> {
    // SAFETY: the Linux syscall takes directory descriptors, two live
    // NUL-terminated paths and a flags word. musl does not provide a wrapper.
    if unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
