// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{fs::File, io, os::fd::AsRawFd, path::Path};

use crate::fs::{create_dirs, open_lock_file, resolve_install_dir};

use super::{LockError, OpenMode};

pub(super) type PathGuard = File;

pub(super) fn lock_file(path: &Path, mode: OpenMode) -> Result<File, LockError> {
    let file = open_lock_file(path, mode)?;
    // SAFETY: file owns the live descriptor. The exclusive lock is released on close.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return Err(LockError::Busy);
        }
        return Err(error.into());
    }
    Ok(file)
}

pub(super) fn path_lock(
    home: Option<&Path>,
    xdg_state_home: Option<&Path>,
) -> Result<PathGuard, LockError> {
    let non_empty = |path: &&Path| !path.as_os_str().is_empty();
    let state = xdg_state_home
        .filter(non_empty)
        .map(Path::to_path_buf)
        .or_else(|| home.filter(non_empty).map(|home| home.join(".local/state")))
        .ok_or(LockError::UserStateUnavailable)?;
    let parent = resolve_install_dir(&state.join("tectrun"))
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    create_dirs(&parent, 0o700)?;
    lock_file(&parent.join("path.lock"), OpenMode::Create)
}
