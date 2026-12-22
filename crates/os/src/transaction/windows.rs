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
    let nonce = u128::from_le_bytes(manifest.preparation.nonce);
    for (asset, label) in [(Asset::Executable, "program"), (Asset::Engine, "engine")] {
        let Some(expected) = manifest.active[state::index(asset)] else {
            continue;
        };
        let (source, leaf) = if asset == Asset::Engine {
            (
                location.slot(asset, Slot::Retired, &manifest.preparation)?,
                "tectrun-engine.exe",
            )
        } else {
            (
                retired.join("executable"),
                location.executable_name.as_str(),
            )
        };
        let destination = parent.join(format!(
            ".{}-retired-{label}-{nonce:032x}",
            location.command()
        ));
        let expected_dir = (asset == Asset::Engine).then_some(expected);
        let expected_file = (asset == Asset::Executable).then_some(expected);
        let source_exists = state::identity(&source, true)?.is_some();
        if state::identity(&destination, true)?.is_some() {
            if source_exists {
                return Err(Error::Changed(destination));
            }
            if image(&destination, leaf, expected_dir, expected_file)?.is_none() {
                return Err(Error::Changed(destination));
            }
            retained.push(destination);
        } else if source_exists
            && let Some(identity) = image(&source, leaf, expected_dir, expected_file)?
            && remove_image_or_detect_mapping(&source.join(leaf), identity)?
        {
            let moved = fs::rename_noreplace(&source, &destination);
            if matches!(moved, Ok(()) | Err(RenameError::MovedButUnsynced(_))) {
                retained.push(destination);
            }
            moved?;
        }
    }
    Ok(())
}

fn image(
    directory: &Path,
    leaf: &str,
    expected_dir: Option<Identity>,
    expected_file: Option<Identity>,
) -> Result<Option<Identity>, Error> {
    if let Some(expected_dir) = expected_dir {
        state::require(directory, Some(expected_dir), true)?;
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name() != leaf {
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
