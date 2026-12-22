// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_record::record::{
    InventoryEntry, InventoryError, InventoryKind, NativePath, PathEdit, Record, RecordError,
    decode, detect_format, encode,
};

const UNIX: &[u8] = include_bytes!("../../../tests/cases/records/unix.json");
const UNIX_SHA256: &[u8] = include_bytes!("../../../tests/cases/records/unix.sha256");
const WINDOWS: &[u8] = include_bytes!("../../../tests/cases/records/windows.json");
const WINDOWS_SHA256: &[u8] = include_bytes!("../../../tests/cases/records/windows.sha256");

fn unix_record() -> Record {
    let Ok(record) = decode(UNIX, UNIX_SHA256) else {
        panic!("the golden Unix record must read")
    };
    record
}

#[test]
fn golden_records_preserve_native_paths_and_canonical_bytes() {
    let unix = unix_record();
    assert_eq!(
        unix.install_dir,
        NativePath::UnixBytes(b"/tmp/\xe9".to_vec())
    );
    let [PathEdit::StartupLine { line, .. }] = unix.path_edits.as_slice() else {
        panic!("expected one Unix startup line")
    };
    assert_eq!(line, b"ab\xe9");
    let Ok(encoded) = encode(&unix) else {
        panic!("could not encode the golden Unix record")
    };
    assert_eq!(encoded.json, UNIX);
    assert_eq!(encoded.sha256, UNIX_SHA256);

    let Ok(windows) = decode(WINDOWS, WINDOWS_SHA256) else {
        panic!("the golden Windows record must read")
    };
    let units = [67, 58, 92, 0xd800, 92, 223];
    assert_eq!(
        windows.install_dir,
        NativePath::WindowsUtf16(units.to_vec())
    );
    let [
        PathEdit::WindowsUserPath {
            entry, was_absent, ..
        },
    ] = windows.path_edits.as_slice()
    else {
        panic!("expected one Windows PATH entry")
    };
    assert_eq!(entry, &units);
    assert!(was_absent);
    let Ok(encoded) = encode(&windows) else {
        panic!("could not encode the golden Windows record")
    };
    assert_eq!(encoded.json, WINDOWS);
    assert_eq!(encoded.sha256, WINDOWS_SHA256);
}

#[test]
fn detects_legacy_and_unknown_formats_before_reading_their_storage_schema() {
    let posix_marker = include_bytes!("../../../tests/cases/records/posix-format");
    let windows_receipt = include_bytes!("../../../tests/cases/records/windows-receipt.json");
    assert_eq!(detect_format(posix_marker), Err(RecordError::LegacyFormat));
    assert_eq!(
        detect_format(windows_receipt),
        Err(RecordError::LegacyFormat)
    );
    assert_eq!(decode(windows_receipt, b""), Err(RecordError::LegacyFormat));
    assert_eq!(
        detect_format(br#"{"format":"tectrun-record-2"}"#),
        Err(RecordError::UnsupportedFormat)
    );
}

#[test]
fn digest_is_checked_before_interpreting_record_fields() {
    assert_eq!(
        decode(UNIX, WINDOWS_SHA256),
        Err(RecordError::DigestMismatch)
    );
    assert_eq!(
        decode(UNIX, &UNIX_SHA256[..64]),
        Err(RecordError::InvalidDigest)
    );
    let mut tampered = UNIX.to_vec();
    tampered.insert(1, b' ');
    assert_eq!(
        decode(&tampered, UNIX_SHA256),
        Err(RecordError::DigestMismatch)
    );
}

#[test]
fn encoding_checks_structural_paths_and_inventory_declarations() {
    let mut record = unix_record();
    record.install_dir = NativePath::UnixBytes(b"/usr/../bin".to_vec());
    assert_eq!(encode(&record), Err(RecordError::InvalidNativePath));
    record.install_dir = NativePath::UnixBytes(b"/tmp/bin".to_vec());
    record.files[1].relpath = "legal/../LICENSE".into();
    assert_eq!(encode(&record), Err(RecordError::InvalidFile));
    record.files[1].relpath = "legal/LICENSE".into();
    let mut duplicate = record.files[1].clone();
    duplicate.relpath = "legal/license".into();
    record.files.push(duplicate);
    assert_eq!(encode(&record), Err(RecordError::InvalidFile));
    record.files.pop();
    record.files[2].sha256 = "f".repeat(64);
    assert_eq!(encode(&record), Err(RecordError::InvalidFile));
}

#[test]
fn quiescent_inventory_is_exact_and_checks_entry_kinds() {
    let record = unix_record();
    let executable = InventoryKind::Regular("a".repeat(64));
    let mut entries = vec![
        InventoryEntry {
            path: Some("record.json"),
            kind: InventoryKind::Regular("e".repeat(64)),
        },
        InventoryEntry {
            path: Some("record.sha256"),
            kind: InventoryKind::Regular("e".repeat(64)),
        },
        InventoryEntry {
            path: Some("engine"),
            kind: InventoryKind::Directory,
        },
        InventoryEntry {
            path: Some("engine/tectrun-engine"),
            kind: InventoryKind::Regular("c".repeat(64)),
        },
        InventoryEntry {
            path: Some("legal"),
            kind: InventoryKind::Directory,
        },
        InventoryEntry {
            path: Some("legal/LICENSE"),
            kind: InventoryKind::Regular("b".repeat(64)),
        },
    ];
    assert_eq!(
        record.validate_inventory(Some(&executable), &entries),
        Ok(())
    );
    assert_eq!(
        record.validate_inventory(None, &entries),
        Err(InventoryError::Missing)
    );
    assert_eq!(
        record.validate_inventory(Some(&executable), &entries[..5]),
        Err(InventoryError::Missing)
    );
    entries.push(InventoryEntry {
        path: None,
        kind: InventoryKind::Other,
    });
    assert_eq!(
        record.validate_inventory(Some(&executable), &entries),
        Err(InventoryError::Unexpected)
    );
    entries.pop();
    entries[3].kind = InventoryKind::Other;
    assert_eq!(
        record.validate_inventory(Some(&executable), &entries),
        Err(InventoryError::WrongKind)
    );
    entries[3].kind = InventoryKind::Regular("f".repeat(64));
    assert_eq!(
        record.validate_inventory(Some(&executable), &entries),
        Err(InventoryError::DigestMismatch)
    );
}

#[test]
fn a_valid_checksum_does_not_make_an_invalid_representation_readable() {
    for (json, checksum, expected) in [
        (
            include_bytes!("../../../tests/cases/records/noncanonical.json").as_slice(),
            include_bytes!("../../../tests/cases/records/noncanonical.sha256").as_slice(),
            RecordError::Noncanonical,
        ),
        (
            include_bytes!("../../../tests/cases/records/unknown-field.json").as_slice(),
            include_bytes!("../../../tests/cases/records/unknown-field.sha256").as_slice(),
            RecordError::Malformed,
        ),
        (
            include_bytes!("../../../tests/cases/records/duplicate-field.json").as_slice(),
            include_bytes!("../../../tests/cases/records/duplicate-field.sha256").as_slice(),
            RecordError::Malformed,
        ),
    ] {
        assert_eq!(decode(json, checksum), Err(expected));
    }
}

#[test]
fn windows_paths_exclude_non_volume_and_ambiguous_names() {
    let Ok(mut record) = decode(WINDOWS, WINDOWS_SHA256) else {
        panic!("the golden Windows record must read");
    };
    for path in [
        r"C:\",
        r"C:foo",
        r"\\server\share\bin",
        r"\\?\C:\foo",
        r"C:\foo\..\bin",
        r"C:\foo\LPT¹.txt",
        r"C:\foo\directory.",
        r"C:\foo\dir:stream",
        r"C:\foo/bar",
    ] {
        record.install_dir = NativePath::WindowsUtf16(path.encode_utf16().collect());
        assert_eq!(
            encode(&record),
            Err(RecordError::InvalidNativePath),
            "{path}"
        );
    }
    record.install_dir = NativePath::WindowsUtf16(r"C:\valid".encode_utf16().collect());
    assert_eq!(encode(&record), Err(RecordError::InvalidPathEdit));
}

#[test]
fn offline_language_set_requires_canonical_unique_tags_and_english() {
    let mut record = unix_record();
    for tags in [["ja", "lv"], ["en", "EN"], ["en", "en"], ["en", "unknown"]] {
        record.product.languages = tags.into_iter().map(str::to_owned).collect();
        assert_eq!(encode(&record), Err(RecordError::InvalidLanguage));
    }
}

#[test]
fn long_native_paths_are_bounded_at_the_storage_boundary() {
    let mut record = unix_record();
    let mut directory = b"/".to_vec();
    directory.resize(4095, b'x');
    record.install_dir = NativePath::UnixBytes(directory.clone());
    assert!(encode(&record).is_ok());
    directory.push(b'x');
    record.install_dir = NativePath::UnixBytes(directory);
    assert_eq!(encode(&record), Err(RecordError::InvalidNativePath));

    let oversized = vec![b' '; 16 * 1024 * 1024 + 1];
    assert_eq!(detect_format(&oversized), Err(RecordError::TooLarge));
}
