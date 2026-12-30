// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{os::windows::ffi::OsStrExt as _, path::Path};

use serde::{Deserialize, Serialize};
use tectrun_core::path_edit::{
    self, EntryPresence, PathAdmission, PathRequest, WindowsKind, WindowsRemoval, WindowsValue,
};
use tectrun_record::record::{PathEdit, ValueKind};

use super::{
    Error, MAX_OBSERVED_PATH_BYTES, Notice, PathLocation, PathObservation, PathState, PathWork,
    Prepared, RetainedReason,
};
use crate::user_path;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    before: Option<Value>,
    after: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Value {
    units: Vec<u16>,
    kind: ValueKind,
}

impl From<WindowsValue> for Value {
    fn from(value: WindowsValue) -> Self {
        Self {
            units: value.units,
            kind: match value.kind {
                WindowsKind::String => ValueKind::String,
                WindowsKind::Expandable => ValueKind::Expandable,
            },
        }
    }
}

impl From<&Value> for WindowsValue {
    fn from(value: &Value) -> Self {
        Self {
            units: value.units.clone(),
            kind: match value.kind {
                ValueKind::String => WindowsKind::String,
                ValueKind::Expandable => WindowsKind::Expandable,
            },
        }
    }
}

impl Work {
    fn new(before: Option<WindowsValue>, after: Option<WindowsValue>) -> Self {
        Self {
            before: before.map(Value::from),
            after: after.map(Value::from),
        }
    }

    pub(super) fn apply(&self) -> Result<Option<Notice>, Error> {
        Self::change(self.before.as_ref(), self.after.as_ref())
    }

    pub(super) fn restore(&self) -> Result<Option<Notice>, Error> {
        Self::change(self.after.as_ref(), self.before.as_ref())
    }

    fn change(
        expected: Option<&Value>,
        replacement: Option<&Value>,
    ) -> Result<Option<Notice>, Error> {
        let observed = user_path::read_user_path()?;
        let expected = expected.map(WindowsValue::from);
        let replacement = replacement.map(WindowsValue::from);
        if observed == replacement {
            return Ok(None);
        }
        if observed != expected {
            return Err(Error::Changed);
        }
        let acknowledged = user_path::change_user_path(expected.as_ref(), replacement.as_ref())?;
        Ok((!acknowledged).then_some(Notice::ExplorerWarning))
    }
}

pub(super) fn prepare_install(
    install_dir: &Path,
    _product: &str,
    _command: &str,
    existing: Option<&[PathEdit]>,
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    let entry: Vec<_> = install_dir.as_os_str().encode_wide().collect();
    let admission = path_edit::path_admission(
        request,
        path_edit::can_edit_windows_path(&entry),
        shared,
        false,
    );
    if existing.is_some() || admission != PathAdmission::Edit {
        return Ok(Prepared::unchanged(
            existing.unwrap_or_default(),
            (admission != PathAdmission::Edit).then_some(admission),
        ));
    }
    let before = user_path::read_user_path()?;
    let present = before
        .as_ref()
        .map(|value| user_path::contains_directory(value, &entry))
        .transpose()?
        .unwrap_or(false);
    let Some(after) = path_edit::add_windows_entry(before.as_ref(), &entry, present) else {
        return Ok(Prepared::unchanged(
            &[],
            Some(PathAdmission::AlreadyPresent),
        ));
    };
    let edit = PathEdit::WindowsUserPath {
        entry,
        value_kind: match after.kind {
            WindowsKind::String => ValueKind::String,
            WindowsKind::Expandable => ValueKind::Expandable,
        },
        was_absent: before.is_none(),
    };
    Ok(Prepared {
        work: vec![PathWork::Windows(Work::new(before, Some(after)))],
        edits: vec![edit],
        notices: Vec::new(),
    })
}

pub(super) fn observe_recorded(
    install_dir: &Path,
    _product: &str,
    _command: &str,
    edits: &[PathEdit],
) -> Vec<PathObservation> {
    if edits.is_empty() {
        return Vec::new();
    }
    let directory: Vec<_> = install_dir.as_os_str().encode_wide().collect();
    let state = match edits {
        [PathEdit::WindowsUserPath { entry, .. }] if entry == &directory => {
            match user_path::read_user_path_bounded(MAX_OBSERVED_PATH_BYTES) {
                Ok(Some(value)) => observe_value(&value, entry),
                Ok(None) => PathState::Missing,
                Err(_) => PathState::Unverifiable,
            }
        }
        _ => PathState::Unverifiable,
    };
    vec![PathObservation {
        location: PathLocation::WindowsUserPath,
        state,
    }]
}

fn observe_value(value: &WindowsValue, entry: &[u16]) -> PathState {
    match path_edit::windows_entry_presence(&value.units, entry) {
        EntryPresence::Unique => PathState::Present,
        EntryPresence::Duplicate => PathState::Edited,
        EntryPresence::Missing => match user_path::contains_directory(value, entry) {
            Ok(true) => PathState::Edited,
            Ok(false) => PathState::Missing,
            Err(_) => PathState::Unverifiable,
        },
    }
}

pub(super) fn prepare_uninstall(
    install_dir: &Path,
    _product: &str,
    _command: &str,
    edits: &[PathEdit],
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    let directory: Vec<_> = install_dir.as_os_str().encode_wide().collect();
    let admission = path_edit::path_admission(
        request,
        path_edit::can_edit_windows_path(&directory),
        shared,
        false,
    );
    if admission != PathAdmission::Edit || edits.is_empty() {
        return Ok(Prepared::unchanged(
            edits,
            (admission != PathAdmission::Edit).then_some(admission),
        ));
    }
    let [
        PathEdit::WindowsUserPath {
            entry, was_absent, ..
        },
    ] = edits
    else {
        return Err(Error::InvalidDescriptor);
    };
    if entry != &directory {
        return Err(Error::InvalidDescriptor);
    }
    let before = user_path::read_user_path()?;
    let mut prepared = Prepared::default();
    match path_edit::remove_windows_entry(before.as_ref(), entry, *was_absent) {
        WindowsRemoval::Changed(after) => prepared
            .work
            .push(PathWork::Windows(Work::new(before, after))),
        WindowsRemoval::Unmatched => prepared.notices.push(Notice::Retained {
            file: None,
            reason: RetainedReason::MissingOrChanged,
        }),
        WindowsRemoval::Duplicate => prepared.notices.push(Notice::Retained {
            file: None,
            reason: RetainedReason::Duplicate,
        }),
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_raw_owned_path_separately_from_an_equivalent_edited_entry() {
        let entry: Vec<_> = r"C:\Sample".encode_utf16().collect();
        for (contents, expected) in [
            (r"C:\Sample;C:\Other", PathState::Present),
            (r"C:\Sample;C:\Sample", PathState::Edited),
            (r"c:\sample", PathState::Edited),
            (r"C:\Other", PathState::Missing),
        ] {
            let value = WindowsValue {
                kind: WindowsKind::String,
                units: contents.encode_utf16().collect(),
            };
            assert_eq!(observe_value(&value, &entry), expected, "{contents}");
        }
    }

    #[test]
    fn descriptor_round_trip_distinguishes_empty_missing_and_raw_units() {
        let empty = WindowsValue {
            units: Vec::new(),
            kind: WindowsKind::String,
        };
        let raw = WindowsValue {
            units: r"%SystemRoot%;;C:\Test;C:\Test;"
                .encode_utf16()
                .chain([0xd800])
                .collect(),
            kind: WindowsKind::Expandable,
        };
        let work = PathWork::Windows(Work::new(Some(raw), Some(empty)));
        let bytes = serde_json::to_vec(&work)
            .unwrap_or_else(|error| panic!("Encode PATH descriptor: {error}"));
        let decoded: PathWork = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("Decode PATH descriptor: {error}"));
        assert_eq!(decoded, work);
        let changed = PathWork::Windows(Work::new(
            Some(WindowsValue {
                units: r"%SystemRoot%;;C:\Test;C:\Test;"
                    .encode_utf16()
                    .chain([0xd800])
                    .collect(),
                kind: WindowsKind::Expandable,
            }),
            None,
        ));
        assert_ne!(decoded, changed);
    }
}
