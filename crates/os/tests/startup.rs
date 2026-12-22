// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use tectrun_core::path_edit::{self, Append, Removal};
use tectrun_os::startup;
const ORIGINAL_SHA256: &str = "4dacc1122534e010d2473ad1f6f489151417c6bf6f09b802a47afd46f2737779";

#[test]
fn replaces_the_target_with_native_bytes_and_preserves_a_later_append() {
    let temp = tempfile::tempdir().unwrap_or_else(|error| panic!("Fixture directory: {error}"));
    let physical = temp.path().join("startup");
    let logical = temp.path().join(".profile");
    let original = b"# unchanged \xe9";
    fs::write(&physical, original).unwrap_or_else(|error| panic!("Write original: {error}"));
    fs::set_permissions(&physical, fs::Permissions::from_mode(0o640))
        .unwrap_or_else(|error| panic!("Set fixture mode: {error}"));
    symlink(&physical, &logical).unwrap_or_else(|error| panic!("Create alias: {error}"));
    let first =
        startup::observe(&logical).unwrap_or_else(|error| panic!("Read original: {error:?}"));
    let line = b"# owned Tectrun entry";
    let Append::Added {
        mut bytes,
        inserted_separator: true,
    } = path_edit::append_startup_line(original, line)
    else {
        panic!("Expected an owned separator and line")
    };
    let staged =
        startup::stage(&first, &bytes).unwrap_or_else(|error| panic!("Stage edit: {error:?}"));
    startup::apply(&logical, &first, &staged)
        .unwrap_or_else(|error| panic!("Apply edit: {error:?}"));
    assert!(logical.is_symlink());
    let installed =
        startup::observe(&logical).unwrap_or_else(|error| panic!("Read installed: {error:?}"));
    let Some(installed) = installed.image else {
        panic!("Missing installed image")
    };
    assert_eq!(installed.identity, staged.identity);
    assert_eq!(installed.mode, 0o640);
    assert_eq!(
        startup::remove_line(&installed, staged.identity, line, Some(ORIGINAL_SHA256)),
        Removal::Changed(original.to_vec())
    );

    bytes.extend_from_slice(b"# added after the install\n");
    fs::write(&physical, bytes).unwrap_or_else(|error| panic!("Append work: {error}"));
    let later =
        startup::observe(&logical).unwrap_or_else(|error| panic!("Read later edit: {error:?}"));
    let Some(image) = &later.image else {
        panic!("Missing edited image")
    };
    let Removal::Changed(removed) =
        startup::remove_line(image, staged.identity, line, Some(ORIGINAL_SHA256))
    else {
        panic!("Expected the one owned line to be removed")
    };
    let last =
        startup::stage(&later, &removed).unwrap_or_else(|error| panic!("Stage removal: {error:?}"));
    startup::apply(&logical, &later, &last)
        .unwrap_or_else(|error| panic!("Apply removal: {error:?}"));
    assert_eq!(
        fs::read(&physical).as_deref().ok(),
        Some(b"# unchanged \xe9\n# added after the install\n".as_slice())
    );
}

#[test]
fn refuses_a_changed_target_and_creates_fish_parents_on_apply() {
    let temp = tempfile::tempdir().unwrap_or_else(|error| panic!("Fixture directory: {error}"));
    let logical = temp.path().join("fish/conf.d/sample.fish");
    let before =
        startup::observe(&logical).unwrap_or_else(|error| panic!("Read absent: {error:?}"));
    assert!(before.image.is_none());
    let staged = startup::stage(&before, b"installer\n")
        .unwrap_or_else(|error| panic!("Stage edit: {error:?}"));
    assert!(!temp.path().join("fish").exists());
    startup::apply(&logical, &before, &staged)
        .unwrap_or_else(|error| panic!("Create startup file: {error:?}"));
    let before =
        startup::observe(&logical).unwrap_or_else(|error| panic!("Read installed: {error:?}"));
    let staged = startup::stage(&before, b"other text\n")
        .unwrap_or_else(|error| panic!("Stage edit: {error:?}"));
    fs::write(&logical, b"user changed it\n")
        .unwrap_or_else(|error| panic!("Edit startup file: {error}"));
    assert!(matches!(
        startup::apply(&logical, &before, &staged),
        Err(startup::Error::Changed)
    ));
    assert_eq!(
        fs::read(&logical).as_deref().ok(),
        Some(b"user changed it\n".as_slice())
    );
}
