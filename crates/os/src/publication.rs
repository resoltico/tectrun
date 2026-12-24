// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Whole-directory publication under a previously unused name.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    io,
    path::Path,
};

use crate::fs::{self, RenameError};

#[derive(Debug)]
pub enum Error<E> {
    InvalidDestination,
    DestinationExists,
    StageChanged,
    Io(io::Error),
    Payload(E),
    Rename(RenameError),
    Cleanup {
        original: Option<Box<Self>>,
        cleanup: io::Error,
    },
}

impl<E> From<io::Error> for Error<E> {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Privately stage a complete release bundle and publish it in one no-replace
/// rename. The bundle directory receives mode 0755 on Unix. The callback must
/// create and flush all output files before it returns.
///
/// # Errors
/// Refuses a destination that already exists or whose parent cannot be
/// resolved. Propagates staging, publication and cleanup failures.
pub fn publish<E>(
    destination: &Path,
    write: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(), Error<E>> {
    let leaf = destination.file_name().ok_or(Error::InvalidDestination)?;
    let parent = destination.parent().ok_or(Error::InvalidDestination)?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let parent = std::fs::canonicalize(parent)?;
    let output = parent.join(leaf);
    match fs::symlink_metadata(&output) {
        Ok(_) => return Err(Error::DestinationExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let stage = fs::create_private_temp(&parent, "tectrun-publish-")?;
    let stage_id = fs::identity(&stage)?;
    let bundle = stage.join("bundle");
    let result = (|| {
        fs::create_dir(&bundle, 0o755)?;
        let bundle_id = fs::identity(&bundle)?;
        write(&bundle).map_err(Error::Payload)?;
        if fs::identity(&stage)? != stage_id || fs::identity(&bundle)? != bundle_id {
            return Err(Error::StageChanged);
        }
        fs::sync_directory(&bundle)?;
        fs::rename_noreplace(&bundle, &output).map_err(|error| match error {
            RenameError::DestinationExists => Error::DestinationExists,
            error @ (RenameError::UnsupportedFilesystem(_)
            | RenameError::Io(_)
            | RenameError::MovedButUnsynced(_)) => Error::Rename(error),
        })
    })();
    let cleanup = fs::identity(&stage).and_then(|current| {
        if current == stage_id {
            fs::remove_dir_all(&stage)
        } else {
            Err(io::Error::from(io::ErrorKind::InvalidData))
        }
    });
    match cleanup {
        Ok(()) => result,
        Err(cleanup) => Err(Error::Cleanup {
            original: result.err().map(Box::new),
            cleanup,
        }),
    }
}

#[derive(Debug)]
pub enum InventoryError {
    NotDirectory,
    Missing(OsString),
    Unexpected(OsString),
    NotRegular(OsString),
    Io(io::Error),
}

impl From<io::Error> for InventoryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Observe exactly the expected case-preserved names as regular, non-link files.
///
/// # Errors
/// Refuses links, extra entries, missing entries, and filesystem errors.
pub fn verify_inventory<'a>(
    directory: &Path,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), InventoryError> {
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || fs::is_alias(&metadata) {
        return Err(InventoryError::NotDirectory);
    }
    let mut remaining: BTreeSet<&OsStr> = names.into_iter().map(OsStr::new).collect();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if !remaining.remove(name.as_os_str()) {
            return Err(InventoryError::Unexpected(name));
        }
        let metadata = fs::symlink_metadata(&entry.path())?;
        if !metadata.is_file() || fs::is_alias(&metadata) {
            return Err(InventoryError::NotRegular(name));
        }
    }
    if let Some(name) = remaining.into_iter().next() {
        return Err(InventoryError::Missing(name.to_os_string()));
    }
    Ok(())
}

/// Convert a caller-supplied local path without requiring the final entry to exist.
///
/// # Errors
/// Propagates an invalid path or an unavailable working directory.
pub fn absolute(path: &Path) -> io::Result<std::path::PathBuf> {
    std::path::absolute(path)
}
