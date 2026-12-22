// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Portable rules for inspecting archive members without extracting the archive.

use alloc::{collections::BTreeSet, string::String, vec::Vec};
use unicode_normalization::UnicodeNormalization;

use crate::grammar::is_windows_reserved;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchiveError {
    UnsafePath,
    UnsupportedKind,
    EmptyRequired,
    Duplicate,
    MissingRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberKind {
    File,
    Directory,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Names {
    SensitiveUnix,
    InsensitiveUnix,
    Windows,
}

/// One pass over archive names. The caller streams a body only when it receives
/// the index of a configured member. No observed archive path becomes a destination.
pub struct ArchiveMembers<'a> {
    names: Names,
    required: Vec<(&'a [u8], bool)>,
    observed: BTreeSet<Vec<u8>>,
}

impl<'a> ArchiveMembers<'a> {
    /// `required` contains the exact paths declared by the validated release plan.
    pub fn new(required: impl IntoIterator<Item = &'a [u8]>, names: Names) -> Self {
        Self {
            names,
            required: required.into_iter().map(|name| (name, false)).collect(),
            observed: BTreeSet::new(),
        }
    }

    /// Register a member and return its configured index if it should be read.
    ///
    /// # Errors
    ///
    /// Rejects unsafe paths, links and special files, duplicates, and required
    /// entries that are directories or empty files.
    pub fn observe(
        &mut self,
        path: &[u8],
        kind: MemberKind,
        size: u64,
    ) -> Result<Option<usize>, ArchiveError> {
        if kind == MemberKind::Other {
            return Err(ArchiveError::UnsupportedKind);
        }
        let path = if kind == MemberKind::Directory {
            path.strip_suffix(b"/").unwrap_or(path)
        } else {
            path
        };
        if path.split(|byte| *byte == b'/').any(|component| {
            component.is_empty()
                || component == b"."
                || component == b".."
                || component.contains(&0)
                || (self.names == Names::Windows
                    && core::str::from_utf8(component).map_or(true, is_windows_reserved))
        }) {
            return Err(ArchiveError::UnsafePath);
        }

        let key = match self.names {
            Names::SensitiveUnix => path.to_vec(),
            Names::InsensitiveUnix | Names::Windows => case_key(path),
        };
        if !self.observed.insert(key) {
            return Err(ArchiveError::Duplicate);
        }
        let Some((index, (_, found))) = self
            .required
            .iter_mut()
            .enumerate()
            .find(|(_, (required, _))| *required == path)
        else {
            return Ok(None);
        };
        if kind != MemberKind::File {
            return Err(ArchiveError::UnsupportedKind);
        }
        if size == 0 {
            return Err(ArchiveError::EmptyRequired);
        }
        *found = true;
        Ok(Some(index))
    }

    /// # Errors
    ///
    /// Rejects an archive that omits a configured member.
    pub fn finish(self) -> Result<(), ArchiveError> {
        if self.required.iter().all(|(_, found)| *found) {
            Ok(())
        } else {
            Err(ArchiveError::MissingRequired)
        }
    }
}

fn case_key(path: &[u8]) -> Vec<u8> {
    match core::str::from_utf8(path) {
        Ok(text) => text
            .nfc()
            .flat_map(char::to_uppercase)
            .collect::<String>()
            .into_bytes(),
        Err(_) => path.to_ascii_uppercase(),
    }
}
