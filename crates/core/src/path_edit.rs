// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! PATH decisions and byte-preserving edits over observations supplied by adapters.

use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathRequest {
    Modify,
    Keep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathAdmission {
    Edit,
    Disabled,
    Unrepresentable,
    SharedDirectory,
    AlreadyPresent,
}

/// The directory inventory and native PATH comparison are observations made by
/// the adapter. The caller must revalidate them while holding the relevant locks.
#[must_use]
pub const fn path_admission(
    request: PathRequest,
    representable: bool,
    shared: bool,
    already_present: bool,
) -> PathAdmission {
    if matches!(request, PathRequest::Keep) {
        PathAdmission::Disabled
    } else if !representable {
        PathAdmission::Unrepresentable
    } else if shared {
        PathAdmission::SharedDirectory
    } else if already_present {
        PathAdmission::AlreadyPresent
    } else {
        PathAdmission::Edit
    }
}

#[must_use]
pub fn can_edit_unix_path(directory: &[u8]) -> bool {
    !directory.contains(&b':')
}

#[must_use]
pub fn unix_path_contains(path: &[u8], directory: &[u8]) -> bool {
    path.split(|byte| *byte == b':')
        .any(|entry| entry == directory)
}

#[must_use]
pub fn can_edit_windows_path(directory: &[u16]) -> bool {
    const PERCENT: u16 = b'%' as u16;
    !directory.is_empty()
        && !directory
            .iter()
            .any(|unit| matches!(*unit, SEMICOLON | PERCENT | 0))
}

#[derive(Clone, Copy, Debug)]
pub struct StartupInputs<'a> {
    pub home: &'a [u8],
    pub shell: &'a [u8],
    pub zdotdir: Option<&'a [u8]>,
    pub config_home: Option<&'a [u8]>,
    pub command: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupEntry {
    Missing,
    Present,
    Directory,
}

#[derive(Debug, Eq, PartialEq)]
pub struct StartupFile {
    pub path: Vec<u8>,
    pub fish: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupRefusal {
    PathContainsLineBreak,
    PathIsRelative,
}

fn join(base: &[u8], name: &[u8]) -> Vec<u8> {
    let separator = if base.is_empty() || base.ends_with(b"/") {
        b"".as_slice()
    } else {
        b"/"
    };
    [base, separator, name].concat()
}

/// Select startup files without inspecting file contents. `observe` looks up
/// the explicit snapshot of relevant filesystem facts, following the adapter's
/// normal path resolution. Its observations have no side effects.
///
/// # Errors
/// Refuses startup paths containing line breaks or resolving from a relative
/// configuration directory.
pub fn startup_files(
    inputs: &StartupInputs<'_>,
    mut observe: impl FnMut(&[u8]) -> StartupEntry,
) -> Result<Vec<StartupFile>, StartupRefusal> {
    let zdotdir = inputs
        .zdotdir
        .filter(|dir| !dir.is_empty())
        .unwrap_or(inputs.home);
    let default_config = join(inputs.home, b".config");
    let config = inputs
        .config_home
        .filter(|dir| !dir.is_empty())
        .unwrap_or(&default_config);
    if [inputs.home, zdotdir, config]
        .into_iter()
        .any(|dir| dir.iter().any(|byte| matches!(*byte, b'\r' | b'\n')))
    {
        return Err(StartupRefusal::PathContainsLineBreak);
    }
    let mut files = Vec::new();
    let is_fish = inputs.shell.ends_with(b"/fish");
    if inputs.shell.ends_with(b"/zsh") {
        files.push(StartupFile {
            path: join(zdotdir, b".zshrc"),
            fish: false,
        });
    } else if inputs.shell.ends_with(b"/bash") {
        files.push(StartupFile {
            path: join(inputs.home, b".bashrc"),
            fish: false,
        });
        let login = [b".bash_profile".as_slice(), b".bash_login"]
            .into_iter()
            .map(|name| join(inputs.home, name))
            .find(|path| observe(path) != StartupEntry::Missing)
            .unwrap_or_else(|| join(inputs.home, b".profile"));
        files.push(StartupFile {
            path: login,
            fish: false,
        });
    } else if !is_fish {
        files.push(StartupFile {
            path: join(inputs.home, b".profile"),
            fish: false,
        });
    }
    let fish_dir = join(config, b"fish");
    if is_fish || observe(&fish_dir) == StartupEntry::Directory {
        let fragment = [b"conf.d/", inputs.command.as_bytes(), b".fish"].concat();
        files.push(StartupFile {
            path: join(&fish_dir, &fragment),
            fish: true,
        });
    }
    if files.iter().any(|file| !file.path.starts_with(b"/")) {
        return Err(StartupRefusal::PathIsRelative);
    }
    Ok(files)
}

fn quoted_path(directory: &[u8], fish: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(directory.len() + 2);
    bytes.push(b'\'');
    for &byte in directory {
        match (fish, byte) {
            (true, b'\\' | b'\'') => bytes.extend_from_slice(&[b'\\', byte]),
            (false, b'\'') => bytes.extend_from_slice(b"'\\''"),
            (_, _) => bytes.push(byte),
        }
    }
    bytes.push(b'\'');
    bytes
}

/// Generate the exact owned line from a validated install directory and identifiers.
#[must_use]
pub fn startup_line(directory: &[u8], product: &str, command: &str, fish: bool) -> Vec<u8> {
    let quoted = quoted_path(directory, fish);
    let mut line = if fish {
        [
            b"if not contains -- ".as_slice(),
            &quoted,
            b" $PATH; set -gx PATH ",
            &quoted,
            b" $PATH; end",
        ]
        .concat()
    } else {
        [
            b"case \":${PATH}:\" in *:".as_slice(),
            &quoted,
            b":*) ;; *) export PATH=",
            &quoted,
            b":\"$PATH\" ;; esac",
        ]
        .concat()
    };
    line.extend_from_slice(b" # Tectrun: ");
    line.extend_from_slice(product.as_bytes());
    line.extend_from_slice(b" (");
    line.extend_from_slice(command.as_bytes());
    line.push(b')');
    line
}

#[derive(Debug, Eq, PartialEq)]
pub enum Append {
    Present,
    Added {
        bytes: Vec<u8>,
        inserted_separator: bool,
    },
}

#[must_use]
pub fn append_startup_line(contents: &[u8], line: &[u8]) -> Append {
    if contents
        .split(|byte| *byte == b'\n')
        .any(|part| part == line)
    {
        return Append::Present;
    }
    let inserted_separator = !contents.is_empty() && !contents.ends_with(b"\n");
    let separator = if inserted_separator {
        b"\n".as_slice()
    } else {
        b""
    };
    Append::Added {
        bytes: [contents, separator, line, b"\n"].concat(),
        inserted_separator,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryPresence {
    Missing,
    Unique,
    Duplicate,
}

enum ExactEntry {
    Missing,
    Unique(core::ops::Range<usize>),
    Duplicate,
}

impl ExactEntry {
    const fn presence(&self) -> EntryPresence {
        match self {
            Self::Missing => EntryPresence::Missing,
            Self::Unique(_) => EntryPresence::Unique,
            Self::Duplicate => EntryPresence::Duplicate,
        }
    }
}

fn startup_entry(contents: &[u8], line: &[u8]) -> ExactEntry {
    let mut start = 0;
    let mut found = None;
    for part in contents.split_inclusive(|byte| *byte == b'\n') {
        let end = start + part.len();
        if part.strip_suffix(b"\n").unwrap_or(part) == line {
            if found.is_some() {
                return ExactEntry::Duplicate;
            }
            found = Some(start..end);
        }
        start = end;
    }
    found.map_or(ExactEntry::Missing, ExactEntry::Unique)
}

#[must_use]
pub fn startup_line_presence(contents: &[u8], line: &[u8]) -> EntryPresence {
    startup_entry(contents, line).presence()
}

#[derive(Debug, Eq, PartialEq)]
pub enum Removal {
    Unmatched,
    Duplicate,
    Changed(Vec<u8>),
}

/// Remove only a unique exact line. The adapter verifies file identity first.
/// To remove a final owned separator, the adapter must also verify the prefix
/// excluding that separator matches the preimage captured on installation.
#[must_use]
pub fn remove_startup_line(contents: &[u8], line: &[u8], owned_separator: bool) -> Removal {
    let found = match startup_entry(contents, line) {
        ExactEntry::Missing => return Removal::Unmatched,
        ExactEntry::Duplicate => return Removal::Duplicate,
        ExactEntry::Unique(range) => range,
    };
    let mut before = &contents[..found.start];
    let after = &contents[found.end..];
    if owned_separator && after.is_empty() {
        before = before.strip_suffix(b"\n").unwrap_or(before);
    }
    Removal::Changed([before, after].concat())
}

const SEMICOLON: u16 = b';' as u16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowsKind {
    String,
    Expandable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsValue {
    pub units: Vec<u16>,
    pub kind: WindowsKind,
}

/// Prepend to the unexpanded value, including any empty components. A missing
/// value is created as expandable. `already_present` is the result of native
/// ordinal comparison of the expanded value when expansion applies.
#[must_use]
pub fn add_windows_entry(
    before: Option<&WindowsValue>,
    entry: &[u16],
    already_present: bool,
) -> Option<WindowsValue> {
    if already_present || !can_edit_windows_path(entry) {
        return None;
    }
    let Some(before) = before else {
        return Some(WindowsValue {
            units: entry.to_vec(),
            kind: WindowsKind::Expandable,
        });
    };
    if before
        .units
        .split(|unit| *unit == SEMICOLON)
        .any(|segment| segment == entry)
    {
        return None;
    }
    Some(WindowsValue {
        units: [entry, &[SEMICOLON], &before.units].concat(),
        kind: before.kind,
    })
}

fn windows_entry(units: &[u16], entry: &[u16]) -> ExactEntry {
    if !can_edit_windows_path(entry) {
        return ExactEntry::Missing;
    }
    let mut start = 0;
    let mut found = None;
    for segment in units.split(|unit| *unit == SEMICOLON) {
        let end = start + segment.len();
        if segment == entry {
            if found.is_some() {
                return ExactEntry::Duplicate;
            }
            found = Some(start..end);
        }
        start = end + 1;
    }
    found.map_or(ExactEntry::Missing, ExactEntry::Unique)
}

#[must_use]
pub fn windows_entry_presence(units: &[u16], entry: &[u16]) -> EntryPresence {
    windows_entry(units, entry).presence()
}

#[derive(Debug, Eq, PartialEq)]
pub enum WindowsRemoval {
    Unmatched,
    Duplicate,
    Changed(Option<WindowsValue>),
}

/// Remove the unique exact raw entry and preserve the current value kind.
#[must_use]
pub fn remove_windows_entry(
    before: Option<&WindowsValue>,
    entry: &[u16],
    was_absent: bool,
) -> WindowsRemoval {
    let Some(before) = before else {
        return WindowsRemoval::Unmatched;
    };
    let found = match windows_entry(&before.units, entry) {
        ExactEntry::Missing => return WindowsRemoval::Unmatched,
        ExactEntry::Duplicate => return WindowsRemoval::Duplicate,
        ExactEntry::Unique(range) => range,
    };
    let length = before.units.len();
    if found.len() == length && was_absent && before.kind == WindowsKind::Expandable {
        return WindowsRemoval::Changed(None);
    }
    let lower_end = if found.end == length {
        found.start.saturating_sub(1)
    } else {
        found.start
    };
    let upper_start = if found.end == length {
        found.end
    } else {
        found.end + 1
    };
    let units = [&before.units[..lower_end], &before.units[upper_start..]].concat();
    WindowsRemoval::Changed(Some(WindowsValue {
        units,
        kind: before.kind,
    }))
}
