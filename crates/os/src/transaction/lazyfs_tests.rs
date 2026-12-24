// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

use tectrun_core::lifecycle::{JournalProgress, Operation, Plan};
use tectrun_record::journal::{EntryKind, Journal, OperationId};

use super::{Hooks, durable_row};
use crate::fs::{self, RenameError};

fn setting(name: &str) -> PathBuf {
    std::env::var_os(name).map_or_else(
        || panic!("A LazyFS fixture must supply {name}."),
        |path: OsString| PathBuf::from(path),
    )
}

fn clear_cache() -> io::Result<()> {
    let mut completed = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(setting("TECTRUN_LAZYFS_COMPLETED"))?;
    let mut faults = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(setting("TECTRUN_LAZYFS_FAULTS"))?;
    faults.write_all(b"lazyfs::clear-cache\n")?;
    let mut reader = libc::pollfd {
        fd: completed.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: reader is an initialized single-element pollfd array and its fd is live.
    let ready = unsafe { libc::poll(&raw mut reader, 1, 15_000) };
    if ready < 0 {
        return Err(io::Error::last_os_error());
    }
    if ready == 0 {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "LazyFS did not acknowledge cache loss.",
        ));
    }
    let mut reply = [0; b"finished::clear-cache\n".len()];
    completed.read_exact(&mut reply)?;
    assert_eq!(&reply, b"finished::clear-cache\n");
    Ok(())
}

#[test]
fn lazyfs_drops_unsynced_journal_data_and_preserves_a_durable_frame() {
    run().unwrap_or_else(|error| panic!("LazyFS qualification failed: {error:?}"));
}

fn run() -> Result<(), super::Error> {
    let mounted = setting("TECTRUN_LAZYFS_MOUNT");
    let backing = setting("TECTRUN_LAZYFS_BACKING");
    confirm_rename_limit(&mounted)?;
    let plan = Plan::new(Operation::Install, 0)
        .unwrap_or_else(|error| panic!("Invalid journal fixture plan {error:?}."));
    let operation = OperationId::from_manifest(b"lazyfs synced frame fixture");
    let mut positive = Journal::new(&plan, operation.clone());
    let mut negative = Journal::new(&plan, operation.clone());
    {
        let mut synced = fs::create_exclusive(&mounted.join("synced-journal"), 0o600)?;
        let mut unsynced = fs::create_exclusive(&mounted.join("unsynced-journal"), 0o600)?;
        let mut noop = |_, _| ();
        let mut hooks = Hooks {
            fault: &mut noop,
            cancelled: &|| false,
            path_lock: None,
        };
        durable_row(&mut synced, &mut positive, EntryKind::Intent, &mut hooks)?;
        unsynced.write_all(negative.encode_next(EntryKind::Intent)?.as_bytes())?;
    }
    clear_cache()?;
    let durable = fs::read_regular(
        &backing.join("synced-journal"),
        Journal::maximum_file_bytes(&plan),
    )?;
    let missing = fs::read_regular(
        &backing.join("unsynced-journal"),
        Journal::maximum_file_bytes(&plan),
    )?;
    assert!(
        missing.is_empty(),
        "LazyFS must discard the unsynced control row."
    );
    assert_eq!(
        Journal::decode(&plan, operation, &durable)?.progress(),
        JournalProgress {
            completed: 0,
            pending: true,
            committed: false
        },
    );
    Ok(())
}

fn confirm_rename_limit(directory: &Path) -> io::Result<()> {
    let source = directory.join("move-source");
    let target = directory.join("move-target");
    fs::write_exclusive(&source, b"source", 0o600)?;
    fs::write_exclusive(&target, b"target", 0o600)?;
    assert!(
        matches!(
            fs::rename_noreplace(&source, &target),
            Err(RenameError::DestinationExists | RenameError::UnsupportedFilesystem(_))
        ),
        "A rename cannot replace an occupied target."
    );
    assert!(
        matches!(
            fs::rename_noreplace(&source, &directory.join("unused")),
            Err(RenameError::UnsupportedFilesystem(_))
        ),
        "Reassess full crash qualification on LazyFS once a no-replace rename to an unused path succeeds."
    );
    assert_eq!(fs::read_regular(&source, 6)?, b"source");
    assert_eq!(fs::read_regular(&target, 6)?, b"target");
    Ok(())
}
