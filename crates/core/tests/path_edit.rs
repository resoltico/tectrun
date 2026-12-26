// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use proptest::prelude::*;
use serde::Deserialize;
use tectrun_core::path_edit::{
    Append, PathAdmission, PathRequest, Removal, StartupEntry, StartupInputs, StartupRefusal,
    WindowsKind, WindowsRemoval, WindowsValue, add_windows_entry, append_startup_line,
    can_edit_unix_path, can_edit_windows_path, path_admission, remove_startup_line,
    remove_windows_entry, startup_files, startup_line, unix_path_contains,
};

#[derive(Deserialize)]
struct Cases {
    startup: Vec<Startup>,
    unix_line: Vec<UnixLine>,
    windows_path: Vec<WindowsPath>,
    admission: Vec<Admission>,
}

#[derive(Deserialize)]
struct Startup {
    shell: String,
    existing: Vec<String>,
    zdotdir: Option<String>,
    config: Option<String>,
    #[serde(default)]
    fish_directory: bool,
    files: Vec<String>,
}

#[derive(Deserialize)]
struct UnixLine {
    directory: Vec<u8>,
    quoted_posix: Vec<u8>,
    quoted_fish: Vec<u8>,
}

#[derive(Deserialize)]
struct Admission {
    os: String,
    directory: String,
    modify: bool,
    shared: bool,
    present: bool,
    result: String,
}

#[derive(Deserialize)]
struct WindowsPath {
    value: Vec<u16>,
    entry: Vec<u16>,
    with_entry: Vec<u16>,
}

fn cases() -> Result<Cases, toml::de::Error> {
    toml::from_str(include_str!("../../../tests/cases/path_edit.toml"))
}

#[test]
fn startup_selection() -> Result<(), toml::de::Error> {
    for case in cases()?.startup {
        let inputs = StartupInputs {
            home: b"/home/tool",
            shell: case.shell.as_bytes(),
            zdotdir: case.zdotdir.as_deref().map(str::as_bytes),
            config_home: case.config.as_deref().map(str::as_bytes),
            command: "tool",
        };
        let computed = startup_files(&inputs, |path| {
            if case.existing.iter().any(|file| file.as_bytes() == path) {
                StartupEntry::Present
            } else if case.fish_directory && path == b"/config/fish" {
                StartupEntry::Directory
            } else {
                StartupEntry::Missing
            }
        });
        let Ok(files) = computed else {
            panic!("valid startup fixture {}", case.shell)
        };
        let received: Vec<_> = files.iter().map(|file| file.path.as_slice()).collect();
        let expected: Vec<_> = case.files.iter().map(String::as_bytes).collect();
        assert_eq!(received, expected, "{}", case.shell);
    }
    Ok(())
}

#[test]
fn lines_preserve_shell_quotes_and_raw_bytes() -> Result<(), toml::de::Error> {
    for case in cases()?.unix_line {
        let expected_posix = [
            b"case \":${PATH}:\" in *:".as_slice(),
            &case.quoted_posix,
            b":*) ;; *) export PATH=",
            &case.quoted_posix,
            b":\"$PATH\" ;; esac # Tectrun: example (tool)",
        ]
        .concat();
        let expected_fish = [
            b"if not contains -- ".as_slice(),
            &case.quoted_fish,
            b" $PATH; set -gx PATH ",
            &case.quoted_fish,
            b" $PATH; end # Tectrun: example (tool)",
        ]
        .concat();
        assert_eq!(
            startup_line(&case.directory, "example", "tool", false),
            expected_posix
        );
        assert_eq!(
            startup_line(&case.directory, "example", "tool", true),
            expected_fish
        );
    }
    Ok(())
}

#[test]
fn windows_path_mutations_preserve_raw_units_and_value_kind() -> Result<(), toml::de::Error> {
    for case in cases()?.windows_path {
        let before = WindowsValue {
            units: case.value,
            kind: WindowsKind::String,
        };
        let Some(after) = add_windows_entry(Some(&before), &case.entry, false) else {
            panic!("the fixture has no matching PATH entry");
        };
        assert_eq!(after.units, case.with_entry);
        assert_eq!(after.kind, WindowsKind::String);
        assert_eq!(
            remove_windows_entry(Some(&after), &case.entry, false),
            WindowsRemoval::Changed(Some(before))
        );
    }
    Ok(())
}

#[test]
fn path_edits_leave_user_duplicates_and_later_edits() {
    let entry = b"marker";
    assert_eq!(
        remove_startup_line(b"marker\nkeep\nmarker\n", entry, false),
        Removal::Duplicate
    );
    assert_eq!(
        remove_startup_line(b"prefix\nmarker\nlater", entry, true),
        Removal::Changed(b"prefix\nlater".to_vec())
    );
    let value = WindowsValue {
        units: vec![65, 59, 65],
        kind: WindowsKind::Expandable,
    };
    assert_eq!(
        remove_windows_entry(Some(&value), &[65], false),
        WindowsRemoval::Duplicate
    );
    assert_eq!(
        remove_windows_entry(Some(&value), &[66], false),
        WindowsRemoval::Unmatched
    );
    let value = WindowsValue {
        units: vec![65],
        kind: WindowsKind::Expandable,
    };
    assert_eq!(
        remove_windows_entry(Some(&value), &[65], true),
        WindowsRemoval::Changed(None)
    );
    assert_eq!(
        remove_windows_entry(Some(&value), &[65], false),
        WindowsRemoval::Changed(Some(WindowsValue {
            units: vec![],
            kind: WindowsKind::Expandable
        }))
    );
}

#[test]
fn unix_path_requires_an_exact_segment() {
    assert!(unix_path_contains(
        b"/bin:/tools/bin:/usr/bin",
        b"/tools/bin"
    ));
    assert!(!unix_path_contains(b"/bin:/tools/bin:/usr/bin", b"/tools"));
}

#[test]
fn startup_append_leaves_present_lines_and_records_only_added_separators() {
    assert_eq!(
        append_startup_line(b"other\nmarker", b"marker"),
        Append::Present
    );
    for (before, bytes, inserted_separator) in [
        (b"".as_slice(), b"marker\n".as_slice(), false),
        (b"other\n", b"other\nmarker\n", false),
        (b"other", b"other\nmarker\n", true),
    ] {
        assert_eq!(
            append_startup_line(before, b"marker"),
            Append::Added {
                bytes: bytes.to_vec(),
                inserted_separator
            },
        );
    }
}

#[test]
fn windows_path_leaves_existing_entries_and_removes_only_the_owned_segment() {
    let value = WindowsValue {
        units: "A;B;C".encode_utf16().collect(),
        kind: WindowsKind::String,
    };
    let entry = [u16::from(b'B')];
    assert_eq!(add_windows_entry(Some(&value), &entry, false), None);
    assert_eq!(add_windows_entry(None, &entry, true), None);
    assert_eq!(add_windows_entry(None, &[u16::from(b';')], false), None);
    assert_eq!(
        remove_windows_entry(Some(&value), &entry, false),
        WindowsRemoval::Changed(Some(WindowsValue {
            units: "A;C".encode_utf16().collect(),
            kind: WindowsKind::String,
        }))
    );
    assert_eq!(
        remove_windows_entry(Some(&value), &[u16::from(b'C')], false),
        WindowsRemoval::Changed(Some(WindowsValue {
            units: "A;B".encode_utf16().collect(),
            kind: WindowsKind::String,
        }))
    );
    let user_recreated = WindowsValue {
        units: entry.to_vec(),
        kind: WindowsKind::String,
    };
    assert_eq!(
        remove_windows_entry(Some(&user_recreated), &entry, true),
        WindowsRemoval::Changed(Some(WindowsValue {
            units: vec![],
            kind: WindowsKind::String
        })),
    );
}

proptest! {
    #[test]
    fn startup_line_round_trip(original in prop::collection::vec(any::<u8>(), 0..256)) {
        // A 257-byte line cannot already occur in the original file.
        let line = vec![b'x'; 257];
        let Append::Added { bytes, inserted_separator } = append_startup_line(&original, &line) else {
            panic!("a line longer than the original cannot already exist");
        };
        prop_assert_eq!(remove_startup_line(&bytes, &line, inserted_separator), Removal::Changed(original));
    }

    #[test]
    fn windows_entry_round_trip(units in prop::collection::vec(any::<u16>(), 0..256)) {
        let before = WindowsValue { units, kind: WindowsKind::String };
        let entry = vec![65; 257];
        let Some(after) = add_windows_entry(Some(&before), &entry, false) else {
            panic!("a segment longer than the original cannot already exist");
        };
        prop_assert_eq!(remove_windows_entry(Some(&after), &entry, false), WindowsRemoval::Changed(Some(before)));
    }
}

#[test]
fn path_admission_rules_apply_on_both_platforms() -> Result<(), toml::de::Error> {
    for case in cases()?.admission {
        let request = if case.modify {
            PathRequest::Modify
        } else {
            PathRequest::Keep
        };
        let representable = match case.os.as_str() {
            "unix" => can_edit_unix_path(case.directory.as_bytes()),
            "windows" => can_edit_windows_path(&case.directory.encode_utf16().collect::<Vec<_>>()),
            os => panic!("unknown fixture platform {os}"),
        };
        let expected = match case.result.as_str() {
            "disabled" => PathAdmission::Disabled,
            "unrepresentable" => PathAdmission::Unrepresentable,
            "shared" => PathAdmission::SharedDirectory,
            "present" => PathAdmission::AlreadyPresent,
            "edit" => PathAdmission::Edit,
            result => panic!("unknown fixture result {result}"),
        };
        assert_eq!(
            path_admission(request, representable, case.shared, case.present),
            expected,
            "{} / {}",
            case.os,
            case.directory
        );
    }
    Ok(())
}

#[test]
fn startup_refuses_unrepresentable_observed_paths() {
    let mut inputs = StartupInputs {
        home: b"",
        shell: b"/bin/bash",
        zdotdir: None,
        config_home: None,
        command: "tool",
    };
    assert_eq!(
        startup_files(&inputs, |_| StartupEntry::Missing),
        Err(StartupRefusal::PathIsRelative)
    );
    inputs.home = b"/bad\npath";
    assert_eq!(
        startup_files(&inputs, |_| StartupEntry::Missing),
        Err(StartupRefusal::PathContainsLineBreak)
    );
}
