// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    fs::OpenOptions,
    io,
    mem::size_of,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};

use tectrun_core::lifecycle::{Asset, Slot};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_DISPOSITION_INFORMATION, FileDispositionInformation, NtSetInformationFile,
    },
    Win32::{
        Foundation::{RtlNtStatusToDosError, STATUS_CANNOT_DELETE, STATUS_SUCCESS},
        Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES},
        System::IO::IO_STATUS_BLOCK,
    },
};

use super::{Error, Identity, Location, Manifest, state, verify_stage};
use crate::fs::{self, RenameError};

const RECEIPT: &str = "retired-image.json";
const RECEIPT_LIMIT: usize = 1024;

#[derive(Clone, Copy, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum RetiredImage {
    Program,
    Engine,
}

impl RetiredImage {
    fn asset(self) -> Asset {
        match self {
            Self::Program => Asset::Executable,
            Self::Engine => Asset::Engine,
        }
    }

    fn filename(self, location: &Location) -> &str {
        match self {
            Self::Program => &location.executable_name,
            Self::Engine => "tectrun-engine.exe",
        }
    }

    fn prefix(self, location: &Location) -> String {
        let label = match self {
            Self::Program => "program",
            Self::Engine => "engine",
        };
        format!(".{}-retired-{label}-", location.command())
    }

    fn directory(self, location: &Location, nonce: [u8; 16]) -> String {
        format!(
            "{}{:032x}",
            self.prefix(location),
            u128::from_le_bytes(nonce)
        )
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Retirement {
    kind: RetiredImage,
    nonce: [u8; 16],
    install: Identity,
    directory: Identity,
    image: Identity,
}

pub(super) fn retain_mapped_images(
    location: &Location,
    manifest: &Manifest,
    retained: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    verify_stage(location, &manifest.preparation)?;
    let workspace = location.workspace();
    if state::identity(&workspace, true)?.is_some() {
        state::require(&workspace, Some(manifest.workspace), true)?;
    }
    let retired = workspace.join("retired");
    state::identity(&retired, true)?;
    let parent = location
        .install_dir()
        .parent()
        .ok_or(Error::InvalidDescriptor)?;
    for kind in [RetiredImage::Program, RetiredImage::Engine] {
        let asset = kind.asset();
        let Some(expected) = manifest.active[state::index(asset)] else {
            continue;
        };
        let source = match kind {
            RetiredImage::Program => retired.join("executable"),
            RetiredImage::Engine => location.slot(asset, Slot::Retired, &manifest.preparation)?,
        };
        let nonce = manifest.preparation.nonce;
        let name = kind.directory(location, nonce);
        let adjacent = parent.join(&name);
        let local = location.install_dir().join(&name);
        let leaf = kind.filename(location);
        let expected_dir = (asset == Asset::Engine).then_some(expected);
        let expected_file = (asset == Asset::Executable).then_some(expected);
        let source_dir = state::identity(&source, true)?;
        let local_exists = state::identity(&local, true)?.is_some();
        let adjacent_exists = match state::identity(&adjacent, true) {
            Err(Error::Io(error))
                if error.kind() == io::ErrorKind::PermissionDenied
                    && (local_exists || source_dir.is_some()) =>
            {
                false
            }
            result => result?.is_some(),
        };
        if adjacent_exists {
            if source_dir.is_some() || local_exists {
                return Err(Error::Changed(adjacent));
            }
            if image(&adjacent, leaf, expected_dir, expected_file, false)?.is_none() {
                return Err(Error::Changed(adjacent));
            }
            retained.push(adjacent);
        } else if local_exists {
            if source_dir.is_some()
                || !valid_receipt(location, &local, Some((expected_dir, expected_file)))?
            {
                return Err(Error::Changed(local));
            }
            retained.push(local);
        } else if let Some(directory) = source_dir {
            let receipt = source.join(RECEIPT);
            let pending = state::read::<Retirement>(&receipt, RECEIPT_LIMIT)?;
            let local_prepared = pending.is_some();
            let identity = image(&source, leaf, expected_dir, expected_file, local_prepared)?;
            if pending.is_some_and(|(record, _)| {
                record.kind != kind
                    || record.nonce != nonce
                    || record.install != manifest.preparation.install
                    || record.directory != directory
                    || identity
                        .or(expected_file)
                        .is_some_and(|value| record.image != value)
            }) {
                return Err(Error::Changed(receipt));
            }
            let Some(identity) = identity else {
                continue;
            };
            if !remove_image_or_detect_mapping(&source.join(leaf), identity)? {
                continue;
            }
            if !local_prepared {
                let moved = fs::rename_noreplace(&source, &adjacent);
                if !matches!(&moved, Err(RenameError::Io(error))
                    if error.kind() == io::ErrorKind::PermissionDenied)
                {
                    register_move(moved, adjacent, retained)?;
                    continue;
                }
                publish_receipt(
                    &retired,
                    &receipt,
                    &Retirement {
                        kind,
                        nonce,
                        install: manifest.preparation.install,
                        directory,
                        image: identity,
                    },
                )?;
            }
            register_move(fs::rename_noreplace(&source, &local), local, retained)?;
        }
    }
    Ok(())
}

fn register_move(
    result: Result<(), RenameError>,
    destination: PathBuf,
    retained: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    if matches!(result, Ok(()) | Err(RenameError::MovedButUnsynced(_))) {
        retained.push(destination);
    }
    result.map_err(Error::from)
}

fn publish_receipt(retired: &Path, path: &Path, record: &Retirement) -> Result<(), Error> {
    let bytes = state::canonical_json(record, RECEIPT_LIMIT)?;
    let pending = retired.join("retirement.pending");
    super::remove_regular_if_present(&pending)?;
    fs::write_exclusive(&pending, &bytes, 0o600)?;
    fs::rename_noreplace(&pending, path)?;
    Ok(())
}

pub(crate) fn is_owned_retired_directory(location: &Location, directory: &Path) -> bool {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [RetiredImage::Program, RetiredImage::Engine]
                .into_iter()
                .any(|kind| {
                    name.strip_prefix(&kind.prefix(location))
                        .is_some_and(|suffix| {
                            suffix.len() == 32
                                && suffix.bytes().all(|byte| {
                                    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                                })
                        })
                })
        })
        && matches!(valid_receipt(location, directory, None), Ok(true))
}

fn valid_receipt(
    location: &Location,
    directory: &Path,
    expected: Option<(Option<Identity>, Option<Identity>)>,
) -> Result<bool, Error> {
    // A JSON file in a shared install directory never supplies its own
    // authority. The namespace must already be private to the engine caller.
    // This handle also prevents renaming the directory during validation.
    let Some(private) = fs::open_private_directory(directory)? else {
        return Ok(false);
    };
    let Some((record, _)) = state::read::<Retirement>(&directory.join(RECEIPT), RECEIPT_LIMIT)?
    else {
        return Ok(false);
    };
    if Identity::from(fs::file_identity(&private)?) != record.directory
        || directory.file_name() != Some(record.kind.directory(location, record.nonce).as_ref())
        || state::identity(location.install_dir(), true)? != Some(record.install)
        || expected.is_some_and(|(directory, image)| {
            directory.is_some_and(|value| value != record.directory)
                || image.is_some_and(|value| value != record.image)
        })
    {
        return Ok(false);
    }
    Ok(image(
        directory,
        record.kind.filename(location),
        Some(record.directory),
        Some(record.image),
        true,
    )?
    .is_some())
}

fn image(
    directory: &Path,
    leaf: &str,
    expected_dir: Option<Identity>,
    expected_file: Option<Identity>,
    with_receipt: bool,
) -> Result<Option<Identity>, Error> {
    if let Some(expected_dir) = expected_dir {
        state::require(directory, Some(expected_dir), true)?;
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != leaf && !(with_receipt && name == RECEIPT) {
            return Err(Error::Changed(entry.path()));
        }
    }
    let path = directory.join(leaf);
    let identity = state::identity(&path, false)?;
    if let (Some(expected), Some(actual)) = (expected_file, identity)
        && expected != actual
    {
        return Err(Error::Changed(path));
    }
    Ok(identity)
}

fn remove_image_or_detect_mapping(path: &Path, identity: Identity) -> Result<bool, Error> {
    let file = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(fs::native_path(path)?)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || fs::is_alias(&metadata)
        || Identity::from(fs::file_identity(&file)?) != identity
    {
        return Err(Error::Changed(path.to_path_buf()));
    }
    if metadata.permissions().readonly() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
    }
    // The ordinary disposition deletes on handle close. The NT entry point
    // distinguishes a mapped image from an ACL failure reported by Win32.
    let disposition = FILE_DISPOSITION_INFORMATION { DeleteFile: 1 };
    let length =
        u32::try_from(size_of::<FILE_DISPOSITION_INFORMATION>()).map_err(io::Error::other)?;
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the live synchronous file handle has DELETE access, and both
    // information buffers have the documented layout and remain live on return.
    let result = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &raw mut status,
            (&raw const disposition).cast(),
            length,
            FileDispositionInformation,
        )
    };
    match result {
        STATUS_SUCCESS => Ok(false),
        // The API documents read-only files and mapped images for this status.
        // Recheck the read-only attribute on the same handle.
        STATUS_CANNOT_DELETE if !file.metadata()?.permissions().readonly() => Ok(true),
        status => {
            // SAFETY: this API accepts any NTSTATUS and has no pointer arguments.
            let code = unsafe { RtlNtStatusToDosError(status) };
            Err(io::Error::from_raw_os_error(i32::try_from(code).map_err(io::Error::other)?).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_directory_detection_requires_an_owned_retired_image_and_exact_inventory()
    -> Result<(), Error> {
        let scratch = tempfile::tempdir()?;
        let install = scratch.path().join("install");
        fs::create_dir(&install, 0o700)?;
        let location = Location::new(install, "tool")?;
        let retired = scratch.path().join("retired");
        fs::create_dir(&retired, 0o700)?;
        let source = retired.join("executable");
        fs::create_dir(&source, 0o700)?;
        let kind = RetiredImage::Program;
        let leaf = kind.filename(&location);
        fs::write_exclusive(&source.join(leaf), b"previous image", 0o700)?;
        let record = Retirement {
            kind,
            nonce: state::transaction_nonce()?,
            install: fs::identity(location.install_dir())?.into(),
            directory: fs::identity(&source)?.into(),
            image: fs::identity(&source.join(leaf))?.into(),
        };
        fs::write_exclusive(&retired.join("retirement.pending"), b"incomplete", 0o600)?;
        publish_receipt(&retired, &source.join(RECEIPT), &record)?;
        assert!(!retired.join("retirement.pending").exists());
        let destination = location
            .install_dir()
            .join(kind.directory(&location, record.nonce));
        fs::rename_noreplace(&source, &destination)?;
        assert!(!crate::installed::shared(&location)?);

        for (mode, shared) in [(0o700, false), (0o755, true)] {
            let nonce = state::transaction_nonce()?;
            let second = location
                .install_dir()
                .join(kind.directory(&location, nonce));
            fs::create_dir(&second, mode)?;
            fs::write_exclusive(&second.join(leaf), b"previous image", 0o700)?;
            let second_record = Retirement {
                nonce,
                directory: fs::identity(&second)?.into(),
                image: fs::identity(&second.join(leaf))?.into(),
                ..record
            };
            publish_receipt(&retired, &second.join(RECEIPT), &second_record)?;
            assert_eq!(crate::installed::shared(&location)?, shared);
            fs::remove_dir_all(&second)?;
        }

        let extra = destination.join("foreign");
        fs::write_exclusive(&extra, b"foreign", 0o600)?;
        assert!(crate::installed::shared(&location)?);
        fs::remove_file(&extra)?;

        let original = retired.join("original-image");
        fs::rename_noreplace(&destination.join(leaf), &original)?;
        fs::write_exclusive(&destination.join(leaf), b"previous image", 0o700)?;
        assert!(crate::installed::shared(&location)?);
        assert_eq!(
            fs::read_regular(&destination.join(leaf), 64)?,
            b"previous image"
        );
        Ok(())
    }
}
