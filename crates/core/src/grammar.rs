// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Machine grammars and limits shared by the installer and publisher.

use alloc::string::String;
use core::{fmt, str::FromStr};

use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

pub const MAX_PROFILE_BYTES: usize = 64 * 1024;
pub const MAX_LEGAL_FILES: usize = 16;
pub const MAX_PATH_EDITS: usize = 100;
pub const MAX_BASENAME_LENGTH: usize = 120;
pub const MAX_TEMPLATE_LENGTH: usize = 160;
pub const VERSION_PROBE_SECONDS: u64 = 20;
pub const VERSION_DIAGNOSTIC_LIMIT: usize = 4096;
pub const LATEST_REPLY_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrammarError {
    InvalidToken,
    ReservedWindowsName,
    InvalidDisplay,
    InvalidVersion,
    InvalidTag,
    InvalidRevision,
    InvalidDigest,
}

fn validate_token(
    value: &str,
    max: usize,
    first: impl Fn(u8) -> bool,
    rest: impl Fn(u8) -> bool,
) -> Result<(), GrammarError> {
    let mut bytes = value.bytes();
    if value.len() <= max && bytes.next().is_some_and(first) && bytes.all(rest) {
        Ok(())
    } else {
        Err(GrammarError::InvalidToken)
    }
}

/// # Errors
/// Returns an error if the value is outside the product identifier grammar.
pub fn validate_product_id(value: &str) -> Result<(), GrammarError> {
    validate_token(
        value,
        48,
        |b| b.is_ascii_lowercase(),
        |b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-',
    )
}

/// # Errors
/// Returns an error for an invalid command or a reserved Windows name.
pub fn validate_command(value: &str) -> Result<(), GrammarError> {
    validate_windows_name(value)?;
    validate_token(
        value,
        48,
        |b| b.is_ascii_alphabetic(),
        |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'),
    )
}

/// # Errors
/// Returns an error if the value is outside the environment prefix grammar.
pub fn validate_environment_prefix(value: &str) -> Result<(), GrammarError> {
    validate_token(
        value,
        40,
        |b| b.is_ascii_uppercase(),
        |b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_',
    )
}

/// # Errors
/// Returns an error for an invalid basename or a reserved Windows name.
pub fn validate_basename(value: &str) -> Result<(), GrammarError> {
    validate_windows_name(value)?;
    validate_token(
        value,
        MAX_BASENAME_LENGTH,
        |b| b.is_ascii_alphanumeric() || b == b'_',
        |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'),
    )
}

/// Tests a single component using Python's Windows reserved-name rules.
/// Dot components are interpreted separately by path validators.
#[must_use]
pub fn is_windows_reserved(value: &str) -> bool {
    if value.ends_with(['.', ' ']) {
        return !matches!(value, "." | "..");
    }
    if value
        .chars()
        .any(|c| c <= '\u{001f}' || "*?\"<>/\\:|".contains(c))
    {
        return true;
    }
    let stem = value
        .split_once('.')
        .map_or(value, |(stem, _)| stem)
        .trim_end_matches(' ')
        .to_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem.get(..3).is_some_and(|prefix| {
        matches!(prefix, "COM" | "LPT")
            && matches!(
                stem.get(3..),
                Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )
    })
}

fn validate_windows_name(value: &str) -> Result<(), GrammarError> {
    if is_windows_reserved(value) {
        Err(GrammarError::ReservedWindowsName)
    } else {
        Ok(())
    }
}

/// # Errors
/// Returns an error if NFC-normalized text is empty, too long, padded with
/// whitespace, or contains controls, noncharacters, or non-display code points.
pub fn normalize_display(value: &str) -> Result<String, GrammarError> {
    let normalized: String = value.nfc().collect();
    if normalized.is_empty()
        || normalized.chars().count() > MAX_BASENAME_LENGTH
        || normalized.trim() != normalized
        || normalized.chars().any(|c| {
            matches!(
                get_general_category(c),
                GeneralCategory::Control
                    | GeneralCategory::Format
                    | GeneralCategory::LineSeparator
                    | GeneralCategory::ParagraphSeparator
                    | GeneralCategory::PrivateUse
                    | GeneralCategory::Surrogate
                    | GeneralCategory::Unassigned
            )
        })
    {
        return Err(GrammarError::InvalidDisplay);
    }
    Ok(normalized)
}

/// # Errors
/// Returns an error if the normalized text cannot safely name a Windows folder.
pub fn normalize_windows_folder(value: &str) -> Result<String, GrammarError> {
    let value = normalize_display(value)?;
    validate_windows_name(&value)?;
    if matches!(value.as_str(), "." | "..") || value.contains([';', '%']) {
        return Err(GrammarError::InvalidToken);
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version([u32; 3]);

impl Version {
    /// # Errors
    /// Returns an error for a tag other than lowercase `v` followed by a version.
    pub fn parse_tag(value: &str) -> Result<Self, GrammarError> {
        value
            .strip_prefix('v')
            .ok_or(GrammarError::InvalidTag)?
            .parse()
            .map_err(|_| GrammarError::InvalidTag)
    }
}

impl FromStr for Version {
    type Err = GrammarError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut parts = value.split('.');
        let mut components = [0; 3];
        for component in &mut components {
            let digits = parts.next().ok_or(GrammarError::InvalidVersion)?;
            if digits.is_empty()
                || digits.len() > 9
                || (digits.len() > 1 && digits.starts_with('0'))
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(GrammarError::InvalidVersion);
            }
            *component = digits.parse().map_err(|_| GrammarError::InvalidVersion)?;
        }
        if parts.next().is_some() {
            return Err(GrammarError::InvalidVersion);
        }
        Ok(Self(components))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(output, "{major}.{minor}.{patch}")
    }
}

fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Revision(String);

impl Revision {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Revision {
    type Err = GrammarError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if matches!(value.len(), 40 | 64) && is_lower_hex(value) {
            Ok(Self(value.into()))
        } else {
            Err(GrammarError::InvalidRevision)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sha256(String);

impl Sha256 {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Sha256 {
    type Err = GrammarError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() == 64 && is_lower_hex(value) {
            Ok(Self(value.into()))
        } else {
            Err(GrammarError::InvalidDigest)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeOutput {
    Expected,
    Unexpected,
}

#[must_use]
pub fn classify_probe_output(
    command: &str,
    version: Version,
    stdout: &[u8],
    windows: bool,
) -> ProbeOutput {
    let expected = alloc::format!("{command} {version}");
    let line = stdout.strip_suffix(b"\n").map(|line| {
        if windows {
            line.strip_suffix(b"\r").unwrap_or(line)
        } else {
            line
        }
    });
    if line == Some(expected.as_bytes()) {
        ProbeOutput::Expected
    } else {
        ProbeOutput::Unexpected
    }
}
