// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Durable Unix startup-file rewrites by physical target.

use std::{
    fs::OpenOptions,
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use tectrun_core::path_edit::{self, Removal, StartupEntry, StartupFile, StartupInputs};
use tectrun_record::record::{FileIdentity as StoredIdentity, digest};

use crate::fs::{self, FileIdentity, RenameError, ResolveError};

#[derive(Debug)]
pub enum Error {
    Resolve(ResolveError),
    InvalidStartup(path_edit::StartupRefusal),
    Changed,
    Rename(RenameError),
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub physical: PathBuf,
    pub image: Option<Image>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Image {
    pub identity: FileIdentity,
    pub durable: StoredIdentity,
    pub bytes: Vec<u8>,
    pub mode: u32,
}

#[derive(Debug)]
pub struct Staged {
    pub directory: PathBuf,
    pub file: PathBuf,
    pub identity: StoredIdentity,
}

impl Image {
    pub(crate) fn matches_identity(&self, expected: StoredIdentity) -> bool {
        match expected {
            StoredIdentity::Local { .. } => StoredIdentity::from(self.identity) == expected,
            StoredIdentity::LinuxExt4 { .. } => self.durable == expected,
        }
    }
}

/// # Errors
///
/// Refuses invalid shell configuration paths and propagates metadata errors.
pub fn select_files(inputs: &StartupInputs<'_>) -> Result<Vec<StartupFile>, Error> {
    use std::{ffi::OsStr, fs::metadata};

    let mut observation_error = None;
    let files = path_edit::startup_files(inputs, |bytes| {
        match metadata(Path::new(OsStr::from_bytes(bytes))) {
            Ok(metadata) if metadata.is_dir() => StartupEntry::Directory,
            Ok(_) => StartupEntry::Present,
            Err(error) if error.kind() == io::ErrorKind::NotFound => StartupEntry::Missing,
            Err(error) => {
                observation_error = Some(error);
                StartupEntry::Missing
            }
        }
    });
    if let Some(error) = observation_error {
        return Err(Error::Io(error));
    }
    files.map_err(Error::InvalidStartup)
}

/// # Errors
///
/// Refuses an invalid target or one that changes while it is inspected.
pub fn observe(logical: &Path) -> Result<Snapshot, Error> {
    inspect(logical, None)
}

pub(crate) fn observe_bounded(logical: &Path, limit: u64) -> Result<Snapshot, Error> {
    inspect(logical, Some(limit))
}

fn inspect(logical: &Path, limit: Option<u64>) -> Result<Snapshot, Error> {
    let physical = fs::resolve_startup_file(logical).map_err(Error::Resolve)?;
    let mut file = match fs::open_regular(&physical) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Snapshot {
                physical,
                image: None,
            });
        }
        Err(error) => return Err(Error::Io(error)),
    };
    let metadata = file.metadata()?;
    let identity = fs::file_identity(&file)?;
    let durable = fs::durable_file_identity(&file, None)?;
    let mut bytes = Vec::new();
    if let Some(limit) = limit {
        if metadata.len() > limit {
            return Err(io::Error::other("Startup file exceeds the observation limit.").into());
        }
        (&mut file)
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        if bytes.len() as u64 > limit
            || after.len() != metadata.len()
            || after.modified()? != metadata.modified()?
        {
            return Err(Error::Changed);
        }
    } else {
        file.read_to_end(&mut bytes)?;
    }
    if fs::identity(&physical)? != identity {
        return Err(Error::Changed);
    }
    Ok(Snapshot {
        physical,
        image: Some(Image {
            identity,
            durable,
            bytes,
            mode: metadata.mode() & 0o7777,
        }),
    })
}

/// Make a durable replacement in the same filesystem as the startup path.
/// The caller owns the returned directory until the transaction converges.
///
/// # Errors
///
/// Propagates failures to write or flush the staged replacement.
pub fn stage(before: &Snapshot, bytes: &[u8]) -> Result<Staged, Error> {
    let mut parent = before
        .physical
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    loop {
        match fs::symlink_metadata(parent) {
            Ok(metadata) if metadata.is_dir() && !fs::is_alias(&metadata) => break,
            Ok(_) => return Err(Error::Io(io::Error::from(io::ErrorKind::NotADirectory))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                parent = parent.parent().ok_or(error)?;
            }
            Err(error) => return Err(Error::Io(error)),
        }
    }
    let directory = fs::create_private_temp(parent, "tectrun-path-")?;
    let file = directory.join("startup");
    let mode = before.image.as_ref().map_or(0o600, |image| image.mode);
    match fs::write_exclusive(&file, bytes, mode).and_then(|()| fs::durable_identity(&file, None)) {
        Ok(identity) => Ok(Staged {
            directory,
            file,
            identity,
        }),
        Err(error) => {
            let _ = fs::remove_dir_all(&directory);
            Err(Error::Io(error))
        }
    }
}

/// Apply a staged write under the caller's PATH lock. An unexpected edit,
/// identity change or alias move leaves the startup file alone.
///
/// # Errors
///
/// Refuses a concurrent change or a write that cannot be made durably.
pub fn apply(logical: &Path, before: &Snapshot, staged: &Staged) -> Result<(), Error> {
    if observe(logical)? != *before
        || fs::durable_identity(&staged.file, Some(staged.identity))? != staged.identity
    {
        return Err(Error::Changed);
    }
    if let Some(image) = &before.image {
        // Opening without truncation checks actual write access before replacement.
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&before.physical)?;
        if fs::file_identity(&file)? != image.identity {
            return Err(Error::Changed);
        }
        fs::rename_replace(&staged.file, &before.physical).map_err(Error::Rename)
    } else {
        let parent = before
            .physical
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        fs::create_dirs(parent, 0o700)?;
        if observe(logical)? != *before {
            return Err(Error::Changed);
        }
        fs::rename_noreplace(&staged.file, &before.physical).map_err(Error::Rename)
    }
}

/// Try the core removal only for an owned file and verify the preimage
/// before removing a previously inserted separator.
#[must_use]
pub fn remove_line(
    image: &Image,
    identity: StoredIdentity,
    line: &[u8],
    prefix_sha256: Option<&str>,
) -> Removal {
    if !image.matches_identity(identity) {
        return Removal::Unmatched;
    }
    let last = image.bytes.strip_suffix(b"\n").unwrap_or(&image.bytes);
    let before = last
        .strip_suffix(line)
        .and_then(|remainder| remainder.strip_suffix(b"\n"));
    let owned_separator = before
        .zip(prefix_sha256)
        .is_some_and(|(prefix, expected)| digest(prefix) == expected);
    path_edit::remove_startup_line(&image.bytes, line, owned_separator)
}
