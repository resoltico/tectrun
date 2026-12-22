// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native paths, exclusive files and durable filesystem transitions.

use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tectrun_record::record::FileIdentity as StoredIdentity;

#[cfg(unix)]
#[path = "fs/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "fs/windows.rs"]
mod platform;

pub(crate) use platform::open_lock_file;
#[cfg(windows)]
pub(crate) use platform::{current_user_sid, native_path, open_private_directory};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileIdentity {
    /// Device number on Unix, volume serial on Windows.
    pub device: u64,
    /// Inode on Unix, file index on Windows.
    pub inode: u64,
}

#[derive(Debug)]
pub enum ResolveError {
    NotAbsolute,
    Root,
    LineBreak,
    NotDirectory,
    NotLocalVolume,
    ReparsePoint,
    InvalidComponent,
    Io(io::Error),
}

impl From<io::Error> for ResolveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug)]
pub enum RenameError {
    DestinationExists,
    /// The kernel or the underlying filesystem could not perform an atomic rename.
    UnsupportedFilesystem(io::Error),
    Io(io::Error),
    /// The namespace changed successfully, then synchronizing a parent failed.
    MovedButUnsynced(io::Error),
}

/// Resolve existing ancestors and normalize the route without creating a directory.
/// Windows returns a conventional drive path; its filesystem calls use the extended form.
///
/// # Errors
/// Refuses relative paths, the volume root, line breaks, invalid native names,
/// and any existing ancestor that is inaccessible or not a permitted directory.
pub fn resolve_install_dir(path: &Path) -> Result<PathBuf, ResolveError> {
    platform::resolve_install_dir(path)
}

/// Resolve a shell startup pathname to its physical existing file or future
/// leaf, preserving native bytes. Used for the target of an atomic rewrite.
///
/// # Errors
/// Refuses relative paths, directories in the leaf, nonregular files, and line
/// breaks in the original path or an alias.
#[cfg(unix)]
pub fn resolve_startup_file(path: &Path) -> Result<PathBuf, ResolveError> {
    platform::resolve_startup_file(path)
}

/// Observe a path itself, without following a link in its final component.
///
/// # Errors
/// Returns the native metadata error if the path cannot be observed.
pub fn symlink_metadata(path: &Path) -> io::Result<Metadata> {
    fs::symlink_metadata(platform::native_path(path)?)
}

/// # Errors
///
/// Propagates failure to open the directory.
pub fn read_dir(path: &Path) -> io::Result<fs::ReadDir> {
    fs::read_dir(platform::native_path(path)?)
}

/// Copies a regular file into a fresh and durably published staging entry.
///
/// # Errors
///
/// Propagates open, copy, and flush failures. The caller owns any partial new file.
pub fn copy_exclusive(source: &Path, destination: &Path, mode: u32) -> io::Result<()> {
    let mut source = open_regular(source)?;
    let mut output = create_exclusive(destination, mode)?;
    io::copy(&mut source, &mut output)?;
    sync_file(&output)?;
    sync_parent(destination)
}

/// # Errors
/// Returns the native metadata error if the path cannot be observed.
pub fn identity(path: &Path) -> io::Result<FileIdentity> {
    platform::identity(path)
}

/// # Errors
/// Returns the native metadata error if the open file cannot be observed.
pub fn file_identity(file: &File) -> io::Result<FileIdentity> {
    platform::file_identity(file)
}

impl From<FileIdentity> for StoredIdentity {
    fn from(identity: FileIdentity) -> Self {
        Self::Local {
            device: identity.device,
            inode: identity.inode,
        }
    }
}

/// Identify a file for recovery, using the identity form already recorded when
/// checking durable state.
///
/// # Errors
/// Propagates an observation error.
pub(crate) fn durable_identity(
    path: &Path,
    expected: Option<StoredIdentity>,
) -> io::Result<StoredIdentity> {
    #[cfg(target_os = "linux")]
    if !matches!(expected, Some(StoredIdentity::Local { .. })) {
        return platform::durable_identity(path);
    }
    let _ = expected;
    identity(path).map(Into::into)
}

#[cfg(unix)]
pub(crate) fn durable_file_identity(
    file: &File,
    expected: Option<StoredIdentity>,
) -> io::Result<StoredIdentity> {
    #[cfg(target_os = "linux")]
    if !matches!(expected, Some(StoredIdentity::Local { .. })) {
        return platform::durable_file_identity(file);
    }
    let _ = expected;
    file_identity(file).map(Into::into)
}

/// Test metadata from a no-follow observation. Windows treats every reparse
/// point as an alias, including junctions and reparse types besides symlinks.
#[must_use]
pub fn is_alias(metadata: &Metadata) -> bool {
    platform::is_alias(metadata)
}

/// Open only a regular, non-link file.
///
/// # Errors
/// Returns an error if the leaf has another kind or cannot be opened for reading.
pub fn open_regular(path: &Path) -> io::Result<File> {
    platform::open_regular(path, false)
}

/// Open an already created, regular journal for append without following links.
///
/// # Errors
/// Returns an error if the leaf has another kind or cannot be opened for writing.
pub fn open_append(path: &Path) -> io::Result<File> {
    platform::open_regular(path, true)
}

/// Read at most `limit` bytes of a regular, non-link file, rejecting overflow.
///
/// # Errors
/// Returns an error if the path cannot be opened or read, or if it exceeds `limit`.
pub fn read_regular(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut reader = open_regular(path)?.take((limit as u64).saturating_add(1));
    reader.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(bytes)
}

/// Create a new regular file, setting its requested mode on Unix.
///
/// # Errors
/// Returns an error if a leaf is already present or creation fails.
pub fn create_exclusive(path: &Path, mode: u32) -> io::Result<File> {
    platform::create_exclusive(path, mode)
}

/// Create a new file, write its exact bytes and flush the file and parent.
/// The transaction owns any partial new file left if writing or flushing fails.
///
/// # Errors
/// Returns the first creation, write, or flush error.
pub fn write_exclusive(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mut file = create_exclusive(path, mode)?;
    file.write_all(bytes)?;
    sync_file(&file)?;
    sync_parent(path)
}

/// # Errors
/// Returns the native backing-file flush error.
pub fn sync_file(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Sync a real directory on Unix. On Windows, file handles and write-through
/// renames supply the available ordinary-user flush operations.
///
/// # Errors
/// Returns a sync error on Unix.
pub fn sync_directory(path: &Path) -> io::Result<()> {
    platform::sync_directory(path)
}

/// # Errors
/// Returns an error for a path without a parent or a Unix parent flush failure.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    sync_directory(
        path.parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
    )
}

/// Create one new directory. Unix applies the exact mode; on Windows mode
/// `0700` restricts the ACL to the current user, and other modes inherit.
///
/// # Errors
/// Returns an error if the directory exists or cannot be created or flushed.
pub fn create_dir(path: &Path, mode: u32) -> io::Result<()> {
    platform::create_dir(path, mode)?;
    sync_directory(path)?;
    sync_parent(path)
}

/// Create missing directories from an already resolved, physical route. Only
/// newly created directories receive the specified mode. Any observed aliases
/// or non-directory entries stop the operation.
///
/// # Errors
/// Returns a metadata, creation or flush error.
pub fn create_dirs(path: &Path, mode: u32) -> io::Result<()> {
    let mut missing = Vec::new();
    for ancestor in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
        match symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() && !is_alias(&metadata) => {}
            Ok(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(ancestor),
            Err(error) => return Err(error),
        }
    }
    for directory in missing.into_iter().rev() {
        match create_dir(directory, mode) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let metadata = symlink_metadata(directory)?;
                if !metadata.is_dir() || is_alias(&metadata) {
                    return Err(io::Error::from(io::ErrorKind::NotADirectory));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Create a private directory under an existing parent. An unpredictable leaf
/// and exclusive creation prevent another user from substituting a stage.
///
/// # Errors
/// Returns an error if the prefix is unsafe, randomness is unavailable, or a
/// directory cannot be created.
pub fn create_private_temp(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    #[cfg(unix)]
    let physical = fs::canonicalize(parent)?;
    #[cfg(unix)]
    let parent = physical.as_path();
    for _ in 0..8 {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        let path = parent.join(format!("{prefix}{:032x}", u128::from_le_bytes(bytes)));
        match create_dir(&path, 0o700) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

fn durable_rename(from: &Path, to: &Path, replace: bool) -> Result<(), RenameError> {
    platform::rename(from, to, replace)?;
    sync_parent(to).map_err(RenameError::MovedButUnsynced)?;
    if from.parent() != to.parent() {
        sync_parent(from).map_err(RenameError::MovedButUnsynced)?;
    }
    Ok(())
}

/// Atomically move a file or directory without replacing an existing entry.
/// Synchronize both parents where the platform supports directory sync.
///
/// # Errors
/// Distinguishes collision, an unsupported atomic rename, native failures,
/// and rename success followed by a flush error.
pub fn rename_noreplace(from: &Path, to: &Path) -> Result<(), RenameError> {
    durable_rename(from, to, false)
}

/// Atomically replace an entry after the caller validates its ownership.
/// Synchronize both parents where the platform supports directory sync.
///
/// # Errors
/// Distinguishes unsupported atomic rename from native errors and rename
/// success followed by a flush error.
pub fn rename_replace(from: &Path, to: &Path) -> Result<(), RenameError> {
    durable_rename(from, to, true)
}

/// # Errors
/// Returns an error if the file or link could not be removed or its parent flushed.
pub fn remove_file(path: &Path) -> io::Result<()> {
    fs::remove_file(platform::native_path(path)?)?;
    sync_parent(path)
}

/// # Errors
/// Returns an error if the directory could not be removed or its parent flushed.
pub fn remove_dir(path: &Path) -> io::Result<()> {
    fs::remove_dir(platform::native_path(path)?)?;
    sync_parent(path)
}

/// Discard an owned directory tree. The standard library does not follow
/// symlinks encountered in the tree.
///
/// # Errors
/// Returns an error if the tree could not be removed or its parent flushed.
pub fn remove_dir_all(path: &Path) -> io::Result<()> {
    fs::remove_dir_all(platform::native_path(path)?)?;
    sync_parent(path)
}
