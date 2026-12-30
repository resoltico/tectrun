// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#![no_main]

use std::{io::Write, sync::LazyLock};

use libfuzzer_sys::fuzz_target;
use tectrun_core::{
    lifecycle::{Operation, Plan},
    profile::{Arch, Libc, Os, Platform, Target, TargetKey},
};
use tectrun_record::{
    journal::{Journal, OperationId},
    record,
};

const MAX_INPUT_BYTES: usize = 32 * 1024;
static INSTALL: LazyLock<Plan> = LazyLock::new(|| {
    Plan::new(Operation::Install, 0).unwrap_or_else(|error| panic!("Journal fixture: {error:?}"))
});
static TAR: LazyLock<Target> = LazyLock::new(|| target(Os::Linux, "example", Some(Libc::Static)));
static ZIP: LazyLock<Target> = LazyLock::new(|| target(Os::Windows, "example.exe", None));

fuzz_target!(|input: &[u8]| {
    if input.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((kind, bytes)) = input.split_first() else {
        return;
    };
    match kind {
        b'P' => {
            let _ = tectrun_plan::decode_json(bytes);
        }
        b'R' => {
            // Exercise the actual record parser with the checksum of these bytes.
            let digest = format!("{}\n", record::digest(bytes));
            let _ = record::decode(bytes, digest.as_bytes());
        }
        b'J' => {
            if let Ok(journal) = Journal::decode(
                &INSTALL,
                OperationId::from_manifest(b"independent manifest"),
                bytes,
            ) {
                assert!(journal.recovery().is_ok());
            }
        }
        b'T' => archive(bytes, &TAR),
        b'Z' => archive(bytes, &ZIP),
        _ => {}
    }
});

fn target(os: Os, executable: &str, libc: Option<Libc>) -> Target {
    Target {
        key: TargetKey {
            platform: Platform {
                os,
                arch: Arch::X86_64,
            },
            libc,
        },
        asset: format!("example{}", os.archive_extension()),
        archive_root: None,
        executable: executable.into(),
        legal_files: vec!["NOTICE".into()],
    }
}

fn archive(bytes: &[u8], target: &Target) {
    let mut file = tempfile::NamedTempFile::new()
        .unwrap_or_else(|error| panic!("Archive fixture temporary file: {error}"));
    file.write_all(bytes)
        .unwrap_or_else(|error| panic!("Archive fixture write: {error}"));
    let _ = tectrun_os::archive::validate(file.path(), target);
}
