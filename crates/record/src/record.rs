// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Canonical installation records and their quiescent inventory contract.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tectrun_core::{
    grammar::{
        MAX_LEGAL_FILES, MAX_PATH_EDITS, Sha256 as DigestValue, Version, is_windows_reserved,
        normalize_display, validate_basename, validate_command, validate_environment_prefix,
        validate_product_id,
    },
    language::Language,
    path_edit::can_edit_windows_path,
    profile::{Os, Platform, Repository, TargetKey},
};

pub const RECORD_NAME: &str = "record.json";
pub const DIGEST_NAME: &str = "record.sha256";
pub const ENGINE_DIRECTORY: &str = "engine";
pub const LEGAL_DIRECTORY: &str = "legal";
pub const FORMAT: &str = "tectrun-record-1";
pub const MAX_RECORD_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const DIGEST_BYTES: usize = 65;

// Linux PATH_MAX minus NUL; Windows takes a four-unit extended prefix.
const MAX_UNIX_PATH_BYTES: usize = 4095;
const MAX_WINDOWS_PATH_UNITS: usize = 32_763;
// The longest generated startup line quotes each path byte up to four times,
// repeats the path twice, and includes the product and command markers.
const MAX_STARTUP_LINE_BYTES: usize = 8 * MAX_UNIX_PATH_BYTES + 512;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RecordFormat {
    #[serde(rename = "tectrun-record-1")]
    V1,
}

/// Unix byte strings and Windows UTF-16 code units have different validity
/// rules. Neither converts through Unicode to enter or leave the record.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(
    tag = "encoding",
    content = "units",
    rename_all = "kebab-case",
    deny_unknown_fields
)]
pub enum NativePath {
    UnixBytes(Vec<u8>),
    WindowsUtf16(Vec<u16>),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordProduct {
    pub id: String,
    pub command: String,
    pub environment_prefix: String,
    pub name: String,
    pub repository: String,
    pub languages: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordTarget {
    pub os: String,
    pub arch: String,
    pub libc: Option<String>,
}

impl RecordTarget {
    /// # Errors
    /// Returns an error if any target component is unknown or libc conflicts with the OS.
    pub fn key(&self) -> Result<TargetKey, RecordError> {
        let parse = || {
            let key = TargetKey {
                platform: Platform {
                    os: self.os.parse()?,
                    arch: self.arch.parse()?,
                },
                libc: self.libc.as_deref().map(str::parse).transpose()?,
            };
            key.validate().map(|()| key)
        };
        parse().map_err(|_| RecordError::InvalidTarget)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Executable,
    Legal,
    Engine,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFile {
    /// Relative to the install directory for the executable and to the record
    /// directory for legal files and the saved engine. Uses ASCII and `/`.
    pub relpath: String,
    pub sha256: String,
    pub role: Role,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedEngine {
    pub version: String,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum FileIdentity {
    Local {
        device: u64,
        inode: u64,
    },
    LinuxExt4 {
        filesystem_uuid: [u8; 16],
        // Linux FILEID_INO32_GEN is an eight-byte inode and generation.
        inode_generation_handle: [u8; 8],
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ValueKind {
    String,
    Expandable,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PathEdit {
    StartupLine {
        file: NativePath,
        line: Vec<u8>,
        identity: FileIdentity,
        /// The startup file created by this installation is preserved even if
        /// removing the installer-owned line leaves it empty.
        created_file: bool,
        /// Present only when the installer added a newline after an
        /// unterminated preimage. Removing the separator requires that exact
        /// prefix and the marked line to still be last.
        prefix_sha256: Option<String>,
    },
    WindowsUserPath {
        entry: Vec<u16>,
        value_kind: ValueKind,
        was_absent: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub format: RecordFormat,
    pub product: RecordProduct,
    pub install_dir: NativePath,
    pub target: RecordTarget,
    pub version: String,
    pub files: Vec<RecordFile>,
    pub path_edits: Vec<PathEdit>,
    pub created_dir: bool,
    pub engine: RecordedEngine,
    pub plan_sha256: String,
}

#[derive(Debug, Eq, PartialEq)]
pub struct EncodedRecord {
    pub json: Vec<u8>,
    pub sha256: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordError {
    LegacyFormat,
    UnsupportedFormat,
    Malformed,
    TooLarge,
    Noncanonical,
    InvalidDigest,
    DigestMismatch,
    InvalidProduct,
    InvalidLanguage,
    InvalidTarget,
    InvalidVersion,
    InvalidNativePath,
    InvalidFile,
    InvalidPathEdit,
}

#[derive(Deserialize)]
struct FormatHeader {
    format: Option<String>,
    #[serde(rename = "Schema")]
    schema: Option<LegacySchema>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LegacySchema {
    Number(u32),
    Name(String),
}

/// Identify the format before validating checksum or interpreting its fields.
/// Accepts legacy POSIX `format` sidecars and Windows receipt discriminators.
/// Only the format marker is consumed for legacy records.
///
/// # Errors
/// Distinguishes a recognized legacy record, an unsupported later format, and
/// malformed data without any supported record discriminator.
pub fn detect_format(bytes: &[u8]) -> Result<RecordFormat, RecordError> {
    if bytes.len() > MAX_RECORD_JSON_BYTES {
        return Err(RecordError::TooLarge);
    }
    let marker = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if matches!(marker, b"tectrun-posix-1" | b"1") {
        return Err(RecordError::LegacyFormat);
    }
    let header: FormatHeader = serde_json::from_slice(bytes).map_err(|_| RecordError::Malformed)?;
    match (header.format.as_deref(), header.schema) {
        (Some(FORMAT), None) => Ok(RecordFormat::V1),
        (Some("tectrun-posix-1" | "tectrun-windows-1"), None)
        | (None, Some(LegacySchema::Number(1))) => Err(RecordError::LegacyFormat),
        (None, Some(LegacySchema::Name(name))) if name == "tectrun-windows-1" => {
            Err(RecordError::LegacyFormat)
        }
        (Some(_), None) | (None, Some(_)) => Err(RecordError::UnsupportedFormat),
        (None, None) | (Some(_), Some(_)) => Err(RecordError::Malformed),
    }
}

/// Returns the canonical SHA-256 of an exact stored byte sequence.
#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(DIGEST_BYTES - 1);
    for &byte in Sha256::digest(bytes).as_slice() {
        value.push(char::from(HEX[usize::from(byte >> 4)]));
        value.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    value
}

fn validate_digest(value: &str) -> Result<(), RecordError> {
    value
        .parse::<DigestValue>()
        .map(|_| ())
        .map_err(|_| RecordError::InvalidDigest)
}

fn canonical_json(record: &Record) -> Result<Vec<u8>, RecordError> {
    let mut value = serde_json::to_value(record).map_err(|_| RecordError::Malformed)?;
    value.sort_all_objects();
    let mut json = serde_json::to_vec(&value).map_err(|_| RecordError::Malformed)?;
    json.push(b'\n');
    if json.len() > MAX_RECORD_JSON_BYTES {
        return Err(RecordError::TooLarge);
    }
    Ok(json)
}

/// Write the canonical JSON and an LF-terminated, lowercase SHA-256 digest.
///
/// # Errors
/// Returns the first storage invariant violated by the supplied record.
pub fn encode(record: &Record) -> Result<EncodedRecord, RecordError> {
    record.validate()?;
    let json = canonical_json(record)?;
    let sha256 = (digest(&json) + "\n").into_bytes();
    Ok(EncodedRecord { json, sha256 })
}

/// Verify the checksum and read the complete canonical record. Legacy
/// records and later formats are refused before the checksum is interpreted.
///
/// # Errors
/// Returns a format, integrity or validation refusal for unsupported, damaged,
/// structurally unsafe, or noncanonical bytes.
pub fn decode(json: &[u8], sha256: &[u8]) -> Result<Record, RecordError> {
    detect_format(json)?;
    if sha256.len() != DIGEST_BYTES {
        return Err(RecordError::InvalidDigest);
    }
    let stored_digest = sha256
        .strip_suffix(b"\n")
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or(RecordError::InvalidDigest)?;
    validate_digest(stored_digest)?;
    if digest(json) != stored_digest {
        return Err(RecordError::DigestMismatch);
    }
    let record: Record = serde_json::from_slice(json).map_err(|_| RecordError::Malformed)?;
    record.validate()?;
    if canonical_json(&record)? != json {
        return Err(RecordError::Noncanonical);
    }
    Ok(record)
}

impl NativePath {
    fn valid(&self, os: Os) -> bool {
        match (self, os) {
            (Self::UnixBytes(bytes), Os::Macos | Os::Linux) => {
                bytes.strip_prefix(b"/").is_some_and(|components| {
                    bytes.len() <= MAX_UNIX_PATH_BYTES
                        && !components.is_empty()
                        && components.split(|byte| *byte == b'/').all(|part| {
                            !part.is_empty()
                                && part != b"."
                                && part != b".."
                                && !part.iter().any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
                        })
                })
            }
            (Self::WindowsUtf16(units), Os::Windows) => valid_windows_path(units),
            (Self::UnixBytes(_), Os::Windows) | (Self::WindowsUtf16(_), Os::Macos | Os::Linux) => {
                false
            }
        }
    }
}

fn valid_windows_path(units: &[u16]) -> bool {
    const SEPARATOR: u16 = b'\\' as u16;
    const VOLUME: u16 = b':' as u16;
    let [drive, VOLUME, SEPARATOR, components @ ..] = units else {
        return false;
    };
    units.len() <= MAX_WINDOWS_PATH_UNITS
        && u8::try_from(*drive).is_ok_and(|drive| drive.is_ascii_alphabetic())
        && components.split(|unit| *unit == SEPARATOR).all(|part| {
            // A decoded view checks Windows device names and forbidden ASCII.
            // The original units, including any unpaired surrogate, stay intact.
            let view = String::from_utf16_lossy(part);
            !matches!(view.as_str(), "" | "." | "..") && !is_windows_reserved(&view)
        })
}

impl RecordProduct {
    fn validate(&self) -> Result<(), RecordError> {
        let invalid = |_| RecordError::InvalidProduct;
        validate_product_id(&self.id).map_err(invalid)?;
        validate_environment_prefix(&self.environment_prefix).map_err(invalid)?;
        validate_command(&self.command).map_err(invalid)?;
        if normalize_display(&self.name).map_err(invalid)? != self.name
            || self.repository.parse::<Repository>().is_err()
        {
            return Err(RecordError::InvalidProduct);
        }
        let mut languages = BTreeSet::new();
        for tag in &self.languages {
            if Language::from_tag(tag).is_none() || !languages.insert(tag.as_str()) {
                return Err(RecordError::InvalidLanguage);
            }
        }
        if !languages.contains(Language::En.tag()) {
            return Err(RecordError::InvalidLanguage);
        }
        Ok(())
    }
}

impl Record {
    fn validate(&self) -> Result<(), RecordError> {
        self.product.validate()?;
        let os = self.target.key()?.platform.os;
        Version::parse_tag(&self.version).map_err(|_| RecordError::InvalidVersion)?;
        self.engine
            .version
            .parse::<Version>()
            .map_err(|_| RecordError::InvalidVersion)?;
        validate_digest(&self.engine.sha256)?;
        validate_digest(&self.plan_sha256)?;
        if !self.install_dir.valid(os) {
            return Err(RecordError::InvalidNativePath);
        }
        self.validate_files(os)?;
        self.validate_path_edits(os)
    }

    fn validate_files(&self, os: Os) -> Result<(), RecordError> {
        if !(2..=2 + MAX_LEGAL_FILES).contains(&self.files.len()) {
            return Err(RecordError::InvalidFile);
        }
        let extension = os.executable_extension();
        let executable_name = format!("{}{extension}", self.product.command);
        let engine_path = format!("{ENGINE_DIRECTORY}/tectrun-engine{extension}");
        let legal_prefix = format!("{LEGAL_DIRECTORY}/");
        let mut names = BTreeSet::new();
        let mut has_executable = false;
        let mut has_engine = false;
        for file in &self.files {
            validate_digest(&file.sha256)?;
            if !names.insert(file.relpath.to_ascii_lowercase()) {
                return Err(RecordError::InvalidFile);
            }
            match file.role {
                Role::Executable if !has_executable && file.relpath == executable_name => {
                    has_executable = true;
                }
                Role::Engine
                    if !has_engine
                        && file.relpath == engine_path
                        && file.sha256 == self.engine.sha256 =>
                {
                    has_engine = true;
                }
                Role::Legal
                    if file
                        .relpath
                        .strip_prefix(&legal_prefix)
                        .is_some_and(|name| validate_basename(name).is_ok()) => {}
                Role::Executable | Role::Engine | Role::Legal => {
                    return Err(RecordError::InvalidFile);
                }
            }
        }
        if has_executable && has_engine {
            Ok(())
        } else {
            Err(RecordError::InvalidFile)
        }
    }

    fn validate_path_edits(&self, os: Os) -> Result<(), RecordError> {
        if self.path_edits.len() > MAX_PATH_EDITS
            || (os == Os::Windows && self.path_edits.len() > 1)
        {
            return Err(RecordError::InvalidPathEdit);
        }
        let mut files = BTreeSet::new();
        for edit in &self.path_edits {
            match edit {
                PathEdit::StartupLine {
                    file,
                    line,
                    identity: _,
                    created_file,
                    prefix_sha256,
                } => {
                    if os == Os::Windows
                        || !file.valid(os)
                        || !files.insert(file)
                        || line.is_empty()
                        || line.len() > MAX_STARTUP_LINE_BYTES
                        || line.iter().any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
                        || (*created_file && prefix_sha256.is_some())
                    {
                        return Err(RecordError::InvalidPathEdit);
                    }
                    if let Some(prefix) = prefix_sha256 {
                        validate_digest(prefix)?;
                    }
                }
                PathEdit::WindowsUserPath {
                    entry,
                    was_absent,
                    value_kind,
                } => {
                    let NativePath::WindowsUtf16(directory) = &self.install_dir else {
                        return Err(RecordError::InvalidPathEdit);
                    };
                    if entry != directory
                        || !can_edit_windows_path(entry)
                        || (*was_absent && *value_kind != ValueKind::Expandable)
                    {
                        return Err(RecordError::InvalidPathEdit);
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InventoryKind {
    /// A regular file and its observed SHA-256. The record's two metadata
    /// files are already checked by `decode`, so their digests are ignored here.
    Regular(String),
    Directory,
    Other,
}

#[derive(Clone, Debug)]
pub struct InventoryEntry<'a> {
    /// An actual case-preserved relative path. `None` represents an entry whose
    /// native name cannot be represented here and can never be owned by a record.
    pub path: Option<&'a str>,
    pub kind: InventoryKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryError {
    InvalidRecord,
    Missing,
    Unexpected,
    WrongKind,
    DigestMismatch,
}

#[derive(Clone, Copy)]
enum Expected<'a> {
    File(Option<&'a str>),
    Directory,
}

impl Expected<'_> {
    fn check(self, actual: &InventoryKind) -> Result<(), InventoryError> {
        match (self, actual) {
            (Self::Directory, InventoryKind::Directory)
            | (Self::File(None), InventoryKind::Regular(_)) => Ok(()),
            (Self::File(Some(expected)), InventoryKind::Regular(actual)) if expected == actual => {
                Ok(())
            }
            (Self::File(Some(_)), InventoryKind::Regular(_)) => Err(InventoryError::DigestMismatch),
            (Self::Directory, InventoryKind::Regular(_) | InventoryKind::Other)
            | (Self::File(_), InventoryKind::Directory | InventoryKind::Other) => {
                Err(InventoryError::WrongKind)
            }
        }
    }
}

impl Record {
    /// Check the separately observed executable and every descendant of the
    /// record directory. The caller first validates the metadata bytes and
    /// recovers any transaction under the product lock. Other install-directory
    /// entries do not belong to this record.
    ///
    /// # Errors
    /// Returns an error for an invalid manifest, missing/extra entries, wrong
    /// entry kinds, or mismatched owned file digests.
    pub fn validate_inventory(
        &self,
        executable: Option<&InventoryKind>,
        entries: &[InventoryEntry<'_>],
    ) -> Result<(), InventoryError> {
        let os = self
            .target
            .key()
            .map_err(|_| InventoryError::InvalidRecord)?
            .platform
            .os;
        self.validate_files(os)
            .map_err(|_| InventoryError::InvalidRecord)?;
        let mut expected = BTreeMap::from([
            (RECORD_NAME, Expected::File(None)),
            (DIGEST_NAME, Expected::File(None)),
            (ENGINE_DIRECTORY, Expected::Directory),
            (LEGAL_DIRECTORY, Expected::Directory),
        ]);
        for file in &self.files {
            let kind = Expected::File(Some(file.sha256.as_str()));
            match file.role {
                Role::Executable => kind.check(executable.ok_or(InventoryError::Missing)?)?,
                Role::Engine | Role::Legal => {
                    expected.insert(&file.relpath, kind);
                }
            }
        }
        for entry in entries {
            let path = entry.path.ok_or(InventoryError::Unexpected)?;
            expected
                .remove(path)
                .ok_or(InventoryError::Unexpected)?
                .check(&entry.kind)?;
        }
        if expected.is_empty() {
            Ok(())
        } else {
            Err(InventoryError::Missing)
        }
    }
}
