// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{fs, io};

use tectrun_os::{
    fs::write_exclusive,
    publication::{Error, publish},
};

#[test]
fn publication_loses_a_destination_race_without_replacing_the_winner() -> io::Result<()> {
    let parent = tempfile::tempdir()?;
    let output = parent.path().join("bundle");
    let attempt = publish(&output, |stage| -> io::Result<()> {
        write_exclusive(&stage.join("candidate"), b"new", 0o644)?;
        fs::create_dir(&output)?;
        fs::write(output.join("winner"), b"other publisher")
    });
    assert!(matches!(attempt, Err(Error::DestinationExists)));
    assert_eq!(fs::read(output.join("winner"))?, b"other publisher");
    assert!(!output.join("candidate").exists());
    assert_eq!(fs::read_dir(parent.path())?.count(), 1);
    Ok(())
}
