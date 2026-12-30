// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    fs,
    io::{self, Cursor, Write},
    path::Path,
};

use flate2::{Compression, write::GzEncoder};
use tectrun_core::{
    archive::ArchiveError,
    profile::{Arch, Libc, Os, Platform, Target, TargetKey},
};
use tectrun_os::archive::{ExtractError, Role, extract, validate};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn target(os: Os, rooted: bool) -> Target {
    Target {
        key: TargetKey {
            platform: Platform {
                os,
                arch: Arch::X86_64,
            },
            libc: if os == Os::Linux {
                Some(Libc::Static)
            } else {
                None
            },
        },
        asset: format!("fixture{}", os.archive_extension()),
        archive_root: rooted.then(|| "root".into()),
        executable: format!("example{}", os.executable_extension()),
        legal_files: vec!["NOTICE".into()],
    }
}

fn tar_gz(path: &Path, entries: &[(&str, tar::EntryType, &[u8])]) -> io::Result<()> {
    let output = fs::File::create(path)?;
    let writer = GzEncoder::new(output, Compression::fast());
    let mut tar = tar::Builder::new(writer);
    for &(name, kind, contents) in entries {
        let mut header = tar::Header::new_ustar();
        // Set the raw name so rejection fixtures can represent illegal member names.
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_size(contents.len() as u64);
        header.set_mode(0o777);
        header.set_cksum();
        tar.append(&header, Cursor::new(contents))?;
    }
    tar.into_inner()?.finish()?;
    Ok(())
}

#[test]
fn rooted_tar_streams_only_configured_regular_files() -> Result<(), ExtractError> {
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("archive");
    let stage = temporary.path().join("stage");
    fs::create_dir(&stage)?;
    tar_gz(
        &archive,
        &[
            ("root/", tar::EntryType::Directory, b""),
            ("root/ignored", tar::EntryType::Regular, b"extra"),
            ("root/NOTICE", tar::EntryType::Regular, b"legal"),
            ("root/example", tar::EntryType::Regular, b"abc"),
        ],
    )?;
    let members = extract(&archive, &target(Os::Linux, true), &stage)?;
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].role, Role::Legal);
    assert_eq!(members[0].path, stage.join("NOTICE"));
    assert_eq!(members[1].role, Role::Executable);
    assert_eq!(members[1].path, stage.join("example"));
    assert_eq!(
        members[1].sha256.as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(fs::read(&members[1].path)?, b"abc");
    assert!(!stage.join("root").exists());
    assert!(!stage.join("ignored").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&members[0].path)?.permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(
            fs::metadata(&members[1].path)?.permissions().mode() & 0o777,
            0o755
        );
    }
    Ok(())
}

#[test]
fn tar_refuses_traversal_duplicates_links_missing_and_empty_files() -> Result<(), ExtractError> {
    let cases: [(&str, tar::EntryType, &[u8], ArchiveError); 7] = [
        (
            "../escape",
            tar::EntryType::Regular,
            b"bad",
            ArchiveError::UnsafePath,
        ),
        (
            "/escape",
            tar::EntryType::Regular,
            b"bad",
            ArchiveError::UnsafePath,
        ),
        (
            "example",
            tar::EntryType::Regular,
            b"extra",
            ArchiveError::Duplicate,
        ),
        (
            "notice",
            tar::EntryType::Regular,
            b"extra",
            ArchiveError::Duplicate,
        ),
        (
            "unused",
            tar::EntryType::Symlink,
            b"",
            ArchiveError::UnsupportedKind,
        ),
        (
            "unused",
            tar::EntryType::Link,
            b"",
            ArchiveError::UnsupportedKind,
        ),
        (
            "unused",
            tar::EntryType::Fifo,
            b"",
            ArchiveError::UnsupportedKind,
        ),
    ];
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("archive");
    for (index, (name, kind, contents, expected)) in cases.into_iter().enumerate() {
        let stage = temporary.path().join(format!("stage-{index}"));
        fs::create_dir(&stage)?;
        tar_gz(
            &archive,
            &[
                ("example", tar::EntryType::Regular, b"abc"),
                ("NOTICE", tar::EntryType::Regular, b"notice"),
                (name, kind, contents),
            ],
        )?;
        assert!(
            matches!(
                extract(&archive, &target(Os::Macos, false), &stage),
                Err(ExtractError::Archive(error)) if error == expected
            ),
            "{name:?} {kind:?}"
        );
    }
    let missing = temporary.path().join("missing");
    fs::create_dir(&missing)?;
    tar_gz(&archive, &[("example", tar::EntryType::Regular, b"abc")])?;
    assert!(matches!(
        extract(&archive, &target(Os::Linux, false), &missing),
        Err(ExtractError::Archive(ArchiveError::MissingRequired))
    ));
    let empty = temporary.path().join("empty");
    fs::create_dir(&empty)?;
    tar_gz(&archive, &[("example", tar::EntryType::Regular, b"")])?;
    assert!(matches!(
        extract(&archive, &target(Os::Linux, false), &empty),
        Err(ExtractError::Archive(ArchiveError::EmptyRequired))
    ));
    Ok(())
}

#[test]
fn tar_stream_reads_through_the_gzip_checksum() -> Result<(), ExtractError> {
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("archive");
    let stage = temporary.path().join("stage");
    fs::create_dir(&stage)?;
    tar_gz(
        &archive,
        &[
            ("example", tar::EntryType::Regular, b"abc"),
            ("NOTICE", tar::EntryType::Regular, b"notice"),
        ],
    )?;
    let mut damaged = fs::read(&archive)?;
    let checksum_start = damaged.len() - 8;
    damaged[checksum_start] ^= 1;
    fs::write(&archive, damaged)?;
    assert!(matches!(
        extract(&archive, &target(Os::Linux, false), &stage),
        Err(ExtractError::Io(_))
    ));
    Ok(())
}

fn zip_bytes(extra: &[(&str, bool)]) -> Result<Vec<u8>, ExtractError> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.add_directory("root/", options)?;
    writer.start_file("root/example.exe", options)?;
    writer.write_all(b"abc")?;
    writer.start_file("root/NOTICE", options)?;
    writer.write_all(b"legal")?;
    for &(name, link) in extra {
        if link {
            writer.add_symlink(name, "root/example.exe", options)?;
        } else {
            writer.start_file(name, options)?;
            writer.write_all(b"ignored")?;
        }
    }
    Ok(writer.finish()?.into_inner())
}

#[test]
fn zip_streams_configured_bytes_and_refuses_aliases() -> Result<(), ExtractError> {
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("archive");
    let stage = temporary.path().join("stage");
    fs::create_dir(&stage)?;
    fs::write(&archive, zip_bytes(&[("root/UNUSED", false)])?)?;
    let members = extract(&archive, &target(Os::Windows, true), &stage)?;
    assert_eq!(members.len(), 2);
    assert_eq!(fs::read(stage.join("example.exe"))?, b"abc");
    assert_eq!(fs::read(stage.join("NOTICE"))?, b"legal");
    assert!(!stage.join("UNUSED").exists());
    for (index, (extra, expected)) in [
        (("root/notice", false), ArchiveError::Duplicate),
        (("root/CONIN$.txt", false), ArchiveError::UnsafePath),
        (("root/OTHER", true), ArchiveError::UnsupportedKind),
        (("root/../escape", false), ArchiveError::UnsafePath),
    ]
    .into_iter()
    .enumerate()
    {
        let stage = temporary.path().join(format!("zip-{index}"));
        fs::create_dir(&stage)?;
        fs::write(&archive, zip_bytes(&[extra])?)?;
        assert!(
            matches!(
                extract(&archive, &target(Os::Windows, true), &stage),
                Err(ExtractError::Archive(error)) if error == expected
            ),
            "{extra:?}"
        );
    }
    Ok(())
}

#[test]
fn zip_rejects_duplicate_directory_records_before_payload() -> Result<(), ExtractError> {
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("archive");
    let mut bytes = zip_bytes(&[("root/SHADOW", false)])?;
    let locations: Vec<_> = bytes
        .windows(b"root/SHADOW".len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == b"root/SHADOW").then_some(index))
        .collect();
    assert_eq!(
        locations.len(),
        2,
        "one local header and one central directory entry"
    );
    for index in locations {
        bytes[index..index + b"root/NOTICE".len()].copy_from_slice(b"root/NOTICE");
    }
    fs::write(&archive, bytes)?;
    assert!(matches!(
        extract(&archive, &target(Os::Windows, true), temporary.path()),
        Err(ExtractError::Archive(ArchiveError::Duplicate))
    ));
    assert!(!temporary.path().join("NOTICE").exists());
    Ok(())
}

#[test]
fn zip_publisher_preflight_does_not_skip_the_selected_crc() -> Result<(), ExtractError> {
    let temporary = tempfile::tempdir()?;
    let source = temporary.path().join("archive");
    let mut bytes = zip_bytes(&[])?;
    let crc = 0x3524_41c2_u32.to_le_bytes(); // Independent CRC-32 of b"abc".
    let locations: Vec<_> = bytes
        .windows(crc.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == crc).then_some(index))
        .collect();
    assert_eq!(locations.len(), 2, "one local and one matching central CRC");
    for index in locations {
        bytes[index] ^= 0x80;
    }
    fs::write(&source, bytes)?;
    let target = target(Os::Windows, true);
    for failure in [
        validate(&source, &target).err(),
        extract(&source, &target, temporary.path()).err(),
    ] {
        assert!(
            matches!(failure, Some(ExtractError::Io(error)) if error.to_string().contains("checksum")),
            "The matching bad headers must reach selected-body verification."
        );
    }
    Ok(())
}
