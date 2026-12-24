// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Observes owned installations without following record or payload aliases.

use std::{io, path::Path};

use tectrun_core::lifecycle::Installation;
use tectrun_record::record::{
    self, DIGEST_BYTES, DIGEST_NAME, ENGINE_DIRECTORY, InventoryEntry, InventoryError,
    InventoryKind, LEGAL_DIRECTORY, MAX_RECORD_JSON_BYTES, RECORD_NAME, Record, RecordError, Role,
};

use crate::{download::hash_file, fs, transaction::Location};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Invalid(RecordError),
    Inventory(InventoryError),
    Legacy(&'static str),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// # Errors
///
/// Propagates an error while observing the legacy markers.
pub fn legacy_record(location: &Location) -> Result<Option<&'static str>, Error> {
    let directory = location.record_dir();
    if let Some(metadata) = metadata_optional(directory)? {
        if !metadata.is_dir() || fs::is_alias(&metadata) {
            return Err(Error::Inventory(InventoryError::WrongKind));
        }
    } else {
        return Ok(None);
    }
    for (name, format, limit) in [
        ("format", "tectrun-posix-1", 64),
        ("receipt.json", "tectrun-windows-1", MAX_RECORD_JSON_BYTES),
    ] {
        let path = directory.join(name);
        match fs::read_regular(&path, limit) {
            Ok(bytes) if record::detect_format(&bytes) == Err(RecordError::LegacyFormat) => {
                return Ok(Some(format));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Io(error)),
        }
    }
    Ok(None)
}

/// Decode the record and verify every declared member while holding the product lock.
///
/// # Errors
///
/// Refuses legacy, invalid, foreign, or altered installations.
pub fn load(location: &Location) -> Result<Option<Record>, Error> {
    if let Some(format) = legacy_record(location)? {
        return Err(Error::Legacy(format));
    }
    let directory = location.record_dir();
    if metadata_optional(directory)?.is_none() {
        return Ok(None);
    }
    let bytes = fs::read_regular(&directory.join(RECORD_NAME), MAX_RECORD_JSON_BYTES)?;
    let sha256 = fs::read_regular(&directory.join(DIGEST_NAME), DIGEST_BYTES)?;
    let record = record::decode(&bytes, &sha256).map_err(Error::Invalid)?;
    let executable = observe(location.executable(), true)?;
    let mut files = Vec::new();
    list_owned(directory, None, &record, &mut files)?;
    let inventory: Vec<_> = files
        .iter()
        .map(|(name, kind)| InventoryEntry {
            path: name.as_deref(),
            kind: kind.clone(),
        })
        .collect();
    record
        .validate_inventory(executable.as_ref(), &inventory)
        .map_err(Error::Inventory)?;
    Ok(Some(record))
}

fn metadata_optional(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn list_owned(
    directory: &Path,
    child: Option<&str>,
    record: &Record,
    output: &mut Vec<(Option<String>, InventoryKind)>,
) -> Result<(), Error> {
    // The executable is a sibling. The directory includes four structural
    // entries plus the other declared files.
    let bound = record.files.len() + 3;
    for entry in fs::read_dir(directory)? {
        if output.len() == bound {
            return Err(Error::Inventory(InventoryError::Unexpected));
        }
        let name = entry?.file_name();
        let relative = name
            .to_str()
            .map(|name| child.map_or_else(|| name.into(), |parent| format!("{parent}/{name}")));
        let hash = relative.as_ref().is_some_and(|path| {
            record
                .files
                .iter()
                .any(|file| file.role != Role::Executable && file.relpath == *path)
        });
        let path = directory.join(&name);
        let kind = observe(&path, hash)?.ok_or(Error::Inventory(InventoryError::Missing))?;
        let visit = child.is_none()
            && kind == InventoryKind::Directory
            && matches!(name.to_str(), Some(ENGINE_DIRECTORY | LEGAL_DIRECTORY));
        output.push((relative, kind));
        if visit {
            list_owned(&path, name.to_str(), record, output)?;
        }
    }
    Ok(())
}

fn observe(path: &Path, hash: bool) -> io::Result<Option<InventoryKind>> {
    let Some(metadata) = metadata_optional(path)? else {
        return Ok(None);
    };
    let kind = if fs::is_alias(&metadata) {
        InventoryKind::Other
    } else if metadata.is_file() {
        InventoryKind::Regular(if hash {
            hash_file(path)?.as_str().to_owned()
        } else {
            String::new()
        })
    } else if metadata.is_dir() {
        InventoryKind::Directory
    } else {
        InventoryKind::Other
    };
    Ok(Some(kind))
}

/// # Errors
///
/// Propagates failures to inspect the unmanaged executable.
pub fn unmanaged(location: &Location) -> io::Result<Installation> {
    let path = location.executable();
    let Some(metadata) = metadata_optional(path)? else {
        return Ok(Installation::Absent);
    };
    if fs::is_alias(&metadata) || !metadata.is_file() {
        return Ok(Installation::NonRegularTarget);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Ok(Installation::UnreadableExecutable);
        }
    }
    if fs::open_regular(path).is_err() {
        return Ok(Installation::UnreadableExecutable);
    }
    Ok(Installation::Unmanaged)
}

/// # Errors
///
/// Propagates failures to inspect entries in the installation directory.
pub fn shared(location: &Location) -> io::Result<bool> {
    let lock = location.lock_path();
    for entry in fs::read_dir(location.install_dir())? {
        let entry = entry?;
        let name = entry.file_name();
        if [location.record_dir(), location.executable(), lock.as_path()]
            .into_iter()
            .any(|path| path.file_name() == Some(&name))
        {
            continue;
        }
        #[cfg(windows)]
        if crate::transaction::is_owned_retired_directory(
            location,
            &location.install_dir().join(name),
        ) {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}
