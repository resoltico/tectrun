// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Kernel-owned locks for product operations and per-user PATH writes.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use tectrun_core::grammar::validate_command;

use crate::fs::{FileIdentity, file_identity};

#[cfg(unix)]
#[path = "locks/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "locks/windows.rs"]
mod platform;

#[derive(Debug)]
pub enum LockError {
    Busy,
    InvalidCommand,
    UserStateUnavailable,
    Io(io::Error),
}

impl From<io::Error> for LockError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Held until dropped. Closing the handle releases the kernel lock; the lock
/// file persists so later calls always acquire a lock on the same entry.
pub struct ProductLock {
    file: File,
}

impl ProductLock {
    /// Observe the held entry without opening a second handle.
    ///
    /// # Errors
    /// Returns the native metadata failure if the held handle cannot be queried.
    pub fn identity(&self) -> io::Result<FileIdentity> {
        file_identity(&self.file)
    }
}

/// An acquired per-user lock, released when dropped. A Windows mutex is owned
/// by the acquiring thread and the guard cannot be sent to another thread.
pub struct PathLock {
    _held: platform::PathGuard,
}

/// Acquire the persistent lock in an existing, physically resolved install
/// directory. This call does not wait on another installer.
///
/// # Errors
/// Refuses invalid commands, a busy lock, and other open/acquisition errors.
pub fn acquire_product_lock(install_dir: &Path, command: &str) -> Result<ProductLock, LockError> {
    lock_product(install_dir, command, OpenMode::Create)
}

/// Acquire a product lock for inspection without creating or writing the entry.
///
/// # Errors
/// Refuses a missing or busy lock and other validation or acquisition errors.
pub fn acquire_existing_product_lock(
    install_dir: &Path,
    command: &str,
) -> Result<ProductLock, LockError> {
    lock_product(install_dir, command, OpenMode::Existing)
}

/// Create a new product lock exclusively and acquire it without waiting.
///
/// # Errors
/// Returns an existing-entry or busy error if another first writer wins.
pub fn create_product_lock(install_dir: &Path, command: &str) -> Result<ProductLock, LockError> {
    lock_product(install_dir, command, OpenMode::FirstWriter)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenMode {
    Existing,
    Create,
    FirstWriter,
}

fn lock_product(
    install_dir: &Path,
    command: &str,
    mode: OpenMode,
) -> Result<ProductLock, LockError> {
    validate_command(command).map_err(|_| LockError::InvalidCommand)?;
    let file = platform::lock_file(&product_lock_path(install_dir, command), mode)?;
    Ok(ProductLock { file })
}

#[must_use]
pub fn product_lock_path(install_dir: &Path, command: &str) -> PathBuf {
    install_dir.join(format!(".{command}-install.lock"))
}

/// Acquire the user's shared PATH lock without waiting. Unix derives the
/// persistent lock location from the explicit directory preferences. Windows
/// uses the current token's SID.
///
/// # Errors
/// Returns a busy lock or a native acquisition failure. Unix also refuses
/// when neither a state directory nor a home directory was supplied.
pub fn acquire_path_lock(
    home: Option<&Path>,
    xdg_state_home: Option<&Path>,
) -> Result<PathLock, LockError> {
    platform::path_lock(home, xdg_state_home).map(|held| PathLock { _held: held })
}
