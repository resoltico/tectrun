// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{ffi::OsStr, fs};

use tectrun_core::grammar::Sha256;
use tectrun_os::download::{DownloadBase, DownloadError, fetch_verified, hash_file, read_https};

#[test]
fn local_asset_is_exclusive_and_digest_mismatch_is_removed() -> Result<(), DownloadError> {
    let source = tempfile::tempdir()?;
    let stage = tempfile::tempdir()?;
    let asset = "asset.tar.gz";
    fs::write(source.path().join(asset), b"abc")?;
    let base = DownloadBase::parse(source.path().as_os_str())?;
    let Ok(digest) =
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".parse::<Sha256>()
    else {
        panic!("SHA-256 known fixture")
    };
    let Ok(wrong) =
        "0000000000000000000000000000000000000000000000000000000000000000".parse::<Sha256>()
    else {
        panic!("SHA-256 negative fixture")
    };
    let destination = stage.path().join("stage");
    assert!(matches!(
        fetch_verified(&base, asset, &destination, &wrong, 3, 0o600, None),
        Err(DownloadError::DigestMismatch)
    ));
    assert!(!destination.exists());
    for wrong_size in [2, 4] {
        assert!(matches!(
            fetch_verified(&base, asset, &destination, &digest, wrong_size, 0o600, None),
            Err(DownloadError::SizeMismatch)
        ));
        assert!(!destination.exists());
    }
    fetch_verified(&base, asset, &destination, &digest, 3, 0o600, None)?;
    assert_eq!(hash_file(&destination)?, digest);
    assert_eq!(fs::read(&destination)?, b"abc");
    assert!(
        matches!(fetch_verified(&base, asset, &destination, &wrong, 3, 0o600, None),
        Err(DownloadError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&destination)?, b"abc");
    Ok(())
}

#[test]
fn invalid_base_and_asset_fail_before_acquisition() -> Result<(), DownloadError> {
    for base in [
        "relative",
        "http://host/releases",
        "https:///empty",
        "https://user@host/releases",
        "https://host/releases?query",
    ] {
        assert!(
            matches!(
                DownloadBase::parse(OsStr::new(base)),
                Err(DownloadError::InvalidBase)
            ),
            "{base}"
        );
    }
    assert!(matches!(
        read_https("http://127.0.0.1/asset", 64, None),
        Err(DownloadError::InvalidBase)
    ));
    let stage = tempfile::tempdir()?;
    let base = DownloadBase::parse(stage.path().as_os_str())?;
    let Ok(digest) =
        "0000000000000000000000000000000000000000000000000000000000000000".parse::<Sha256>()
    else {
        panic!("SHA-256 fixture")
    };
    let destination = stage.path().join("stage");
    assert!(matches!(
        fetch_verified(&base, "../other", &destination, &digest, 3, 0o600, None),
        Err(DownloadError::InvalidAsset)
    ));
    assert!(!destination.exists());
    Ok(())
}
