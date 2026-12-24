// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{fs, io, path::PathBuf};

use tectrun_os::{
    fs::{create_private_temp, identity},
    locks::{LockError, acquire_path_lock, acquire_product_lock},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        create_private_temp(&std::env::temp_dir(), "tectrun-lock-test-").map(Self)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn product_lock_serializes_the_same_command_and_persists_after_release() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let path = scratch.0.join(".sample-install.lock");
    let Ok(lock) = acquire_product_lock(&scratch.0, "sample") else {
        panic!("initial product lock")
    };
    assert!(matches!(
        acquire_product_lock(&scratch.0, "sample"),
        Err(LockError::Busy)
    ));
    assert!(acquire_product_lock(&scratch.0, "another").is_ok());
    let first = lock.identity()?;
    drop(lock);
    assert_eq!(identity(&path)?, first);
    assert!(acquire_product_lock(&scratch.0, "sample").is_ok());
    assert_eq!(identity(&path)?, first);
    Ok(())
}

#[test]
fn product_lock_refuses_nonregular_leaf_and_unsafe_command() -> io::Result<()> {
    let scratch = Scratch::new()?;
    fs::create_dir(scratch.0.join(".sample-install.lock"))?;
    assert!(acquire_product_lock(&scratch.0, "sample").is_err());
    assert!(matches!(
        acquire_product_lock(&scratch.0, "../escape"),
        Err(LockError::InvalidCommand)
    ));
    Ok(())
}

#[cfg(unix)]
#[test]
fn archive_names_use_the_held_product_lock_and_distinguish_literal_hard_links() -> io::Result<()> {
    use tectrun_core::archive::Names;
    use tectrun_os::host::archive_names;

    let scratch = Scratch::new()?;
    let Ok(lock) = acquire_product_lock(&scratch.0, "sample") else {
        panic!("initial product lock");
    };
    let path = scratch.0.join(".sample-install.lock");
    let folded = scratch.0.join(".SAMPLE-INSTALL.LOCK");
    let names = if folded.try_exists()? {
        Names::InsensitiveUnix
    } else {
        fs::hard_link(&path, &folded)?;
        Names::SensitiveUnix
    };
    assert_eq!(identity(&folded)?, lock.identity()?);
    assert_eq!(
        archive_names(&scratch.0.join("absent-scratch"), Some((&lock, &path)))?,
        names
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn path_lock_uses_explicit_state_directory_and_never_follows_the_lock_symlink() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new()?;
    let state = scratch.0.join("xdg-state");
    let lock_path = state.join("tectrun/path.lock");
    let Ok(lock) = acquire_path_lock(Some(&scratch.0), Some(&state)) else {
        panic!("initial PATH lock")
    };
    assert!(matches!(
        acquire_path_lock(Some(&scratch.0), Some(&state)),
        Err(LockError::Busy)
    ));
    assert!(!scratch.0.join(".local").exists());
    drop(lock);
    assert!(lock_path.is_file());
    fs::remove_file(&lock_path)?;
    let foreign = scratch.0.join("user-file");
    tectrun_os::fs::write_exclusive(&foreign, b"keep", 0o644)?;
    symlink(&foreign, &lock_path)?;
    assert!(acquire_path_lock(Some(&scratch.0), Some(&state)).is_err());
    assert_eq!(fs::read(foreign)?, b"keep");
    Ok(())
}

#[cfg(windows)]
#[test]
fn path_mutex_is_shared_across_threads() -> io::Result<()> {
    let Ok(lock) = acquire_path_lock(None, None) else {
        panic!("initial PATH mutex")
    };
    let second =
        std::thread::spawn(|| matches!(acquire_path_lock(None, None), Err(LockError::Busy)));
    assert!(matches!(second.join(), Ok(true)));
    drop(lock);
    assert!(acquire_path_lock(None, None).is_ok());
    Ok(())
}
