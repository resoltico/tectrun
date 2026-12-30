// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Streams only configured product files out of a verified archive.

use std::{
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use flate2::bufread::GzDecoder;
use tectrun_core::{
    archive::{ArchiveError, ArchiveMembers, MemberKind},
    grammar::{Sha256, validate_basename},
    profile::{MAX_ARCHIVE_BYTES, Os, Target},
};
use zip::{
    CompressionMethod, ZipArchive,
    read::{ArchiveOffset, Config},
    result::ZipError,
};

use crate::{
    download::copy_and_hash,
    fs::{create_exclusive, open_regular, sync_file, sync_parent},
};

mod metadata;

const MAX_ENTRIES: usize = 4096;
const MAX_TAR_DECODED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SELECTED_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub enum ExtractError {
    Archive(ArchiveError),
    Io(io::Error),
    Zip(ZipError),
    InvalidLayout,
    UnsupportedCompression,
    SizeMismatch,
    ResourceLimit,
}

impl From<ArchiveError> for ExtractError {
    fn from(error: ArchiveError) -> Self {
        Self::Archive(error)
    }
}

impl From<io::Error> for ExtractError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ZipError> for ExtractError {
    fn from(error: ZipError) -> Self {
        Self::Zip(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Executable,
    Legal,
}

#[derive(Debug)]
pub struct ExtractedMember {
    pub path: PathBuf,
    pub role: Role,
    pub sha256: Sha256,
}

/// Extracts regular product files to exclusive destinations inside a private stage.
/// The caller removes the stage if archive inspection or extraction fails.
///
/// # Errors
/// Returns an error for an unsafe, malformed, incomplete or unsupported archive,
/// or when opening, writing or synchronizing staged files fails.
pub fn extract(
    source: &Path,
    target: &Target,
    stage: &Path,
) -> Result<Vec<ExtractedMember>, ExtractError> {
    let mut extracted = Vec::new();
    walk(source, target, |name, role, input| {
        extracted.push(write_member(input, stage.join(name), role)?);
        Ok(())
    })?;
    Ok(extracted)
}

/// Validate a private, snapshotted archive using the same walker as installation.
/// Selected bodies are drained for decompression and integrity checks.
///
/// # Errors
/// Returns an error for an unsafe, malformed, incomplete or unsupported archive.
pub fn validate(source: &Path, target: &Target) -> Result<(), ExtractError> {
    walk(source, target, |_name, _role, input| {
        io::copy(input, &mut io::sink())?;
        Ok(())
    })
}

fn walk(
    source: &Path,
    target: &Target,
    mut selected: impl FnMut(&str, Role, &mut dyn Read) -> Result<(), ExtractError>,
) -> Result<(), ExtractError> {
    let files: Vec<_> = std::iter::once((target.executable.as_str(), Role::Executable))
        .chain(
            target
                .legal_files
                .iter()
                .map(|name| (name.as_str(), Role::Legal)),
        )
        .collect();
    if let Some(root) = &target.archive_root {
        validate_basename(root).map_err(|_| ExtractError::InvalidLayout)?;
    }
    let archive_paths = files
        .iter()
        .map(|(name, _)| {
            validate_basename(name).map_err(|_| ExtractError::InvalidLayout)?;
            Ok(target
                .archive_root
                .as_ref()
                .map_or_else(|| (*name).to_owned(), |root| format!("{root}/{name}")))
        })
        .collect::<Result<Vec<_>, ExtractError>>()?;
    let os = target.key.platform.os;
    let mut members = ArchiveMembers::new(archive_paths.iter().map(String::as_bytes), os);
    let mut budget = MAX_SELECTED_BYTES;
    let mut write = |index: usize, input: &mut dyn Read, size| {
        budget = budget
            .checked_sub(size)
            .ok_or(ExtractError::ResourceLimit)?;
        let (name, role) = files[index];
        let mut limited = input.take(size);
        selected(name, role, &mut limited)?;
        if limited.limit() != 0 || limited.into_inner().read(&mut [0])? != 0 {
            return Err(ExtractError::SizeMismatch);
        }
        Ok(())
    };
    let input = open_regular(source)?;
    if !(1..=MAX_ARCHIVE_BYTES).contains(&input.metadata()?.len()) {
        return Err(ExtractError::ResourceLimit);
    }
    match os {
        Os::Windows => extract_zip(input, &mut members, &mut write)?,
        Os::Linux | Os::Macos => extract_tar(input, &mut members, &mut write)?,
    }
    members.finish()?;
    Ok(())
}

fn extract_tar(
    mut input: impl Read + io::Seek,
    members: &mut ArchiveMembers<'_>,
    write: &mut impl FnMut(usize, &mut dyn Read, u64) -> Result<(), ExtractError>,
) -> Result<(), ExtractError> {
    metadata::gzip(&mut input)?;
    let decoder = GzDecoder::new(BufReader::new(input));
    let mut archive = tar::Archive::new(metadata::Decoded {
        input: decoder,
        remaining: MAX_TAR_DECODED_BYTES,
    });
    // Inspect concatenated tar sections within the stream and consume the gzip
    // checksum. Raw entries leave PAX, long-name and sparse metadata opaque,
    // allowing the member-kind rule to refuse it before allocating its body.
    archive.set_ignore_zeros(true);
    for (index, entry) in archive.entries()?.raw(true).enumerate() {
        let mut entry = entry?;
        if index >= MAX_ENTRIES {
            return Err(ExtractError::ResourceLimit);
        }
        let kind = entry.header().entry_type();
        let kind = if kind.is_file() {
            MemberKind::File
        } else if kind.is_dir() {
            MemberKind::Directory
        } else {
            MemberKind::Other
        };
        let size = entry.size();
        if let Some(index) = members.observe(&entry.path_bytes(), kind, size)? {
            write(index, &mut entry, size)?;
        }
    }
    if !archive
        .into_inner()
        .input
        .into_inner()
        .fill_buf()?
        .is_empty()
    {
        return Err(ExtractError::InvalidLayout);
    }
    Ok(())
}

fn extract_zip(
    mut input: impl Read + io::Seek,
    members: &mut ArchiveMembers<'_>,
    write: &mut impl FnMut(usize, &mut dyn Read, u64) -> Result<(), ExtractError>,
) -> Result<(), ExtractError> {
    let (directory, entries) = metadata::zip(&mut input)?;
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let mut archive = ZipArchive::with_config(config, input)?;
    if archive.central_directory_start() != directory {
        return Err(ExtractError::InvalidLayout);
    }
    if archive.has_duplicate_names() {
        return Err(ArchiveError::Duplicate.into());
    }
    if archive.len() != entries {
        return Err(ExtractError::InvalidLayout);
    }
    archive.validate_header_consistency()?;
    for index in 0..archive.len() {
        let selected = {
            let entry = archive.by_index_raw(index)?;
            if entry.encrypted()
                || !matches!(
                    entry.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                )
            {
                return Err(ExtractError::UnsupportedCompression);
            }
            let kind = zip_kind(entry.unix_mode(), entry.is_dir(), entry.is_symlink());
            members.observe(entry.name_raw(), kind, entry.size())?
        };
        if let Some(member_index) = selected {
            let mut entry = archive.by_index(index)?;
            let size = entry.size();
            write(member_index, &mut entry, size)?;
        }
    }
    Ok(())
}

fn zip_kind(mode: Option<u32>, directory: bool, symlink: bool) -> MemberKind {
    if symlink {
        return MemberKind::Other;
    }
    match (mode.map(|mode| mode & 0o170_000), directory) {
        (None | Some(0 | 0o040_000), true) => MemberKind::Directory,
        (None | Some(0 | 0o100_000), false) => MemberKind::File,
        (Some(_), _) => MemberKind::Other,
    }
}

fn write_member(
    input: &mut dyn Read,
    path: PathBuf,
    role: Role,
) -> Result<ExtractedMember, ExtractError> {
    let mode = match role {
        Role::Executable => 0o755,
        Role::Legal => 0o644,
    };
    let mut output = create_exclusive(&path, mode)?;
    let sha256 = copy_and_hash(input, &mut output)?;
    sync_file(&output)?;
    sync_parent(&path)?;
    Ok(ExtractedMember { path, role, sha256 })
}
