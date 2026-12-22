// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

use tectrun_core::lifecycle::{Asset, Operation, Plan};
use tectrun_os::{
    fs::{self, create_dir, create_private_temp, read_regular, write_exclusive},
    locks::acquire_product_lock,
    transaction::{self, Commit, FaultPhase, Hooks, Location, RecoveryStatus, Stage},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        create_private_temp(&std::env::temp_dir(), "tectrun-transaction-test-").map(Self)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn staged(location: &Location, bytes: &[u8]) -> Stage {
    let Ok(stage) = transaction::prepare(location) else {
        panic!("stage must initialize")
    };
    for asset in [Asset::Executable, Asset::Record, Asset::RecordDigest] {
        assert!(write_exclusive(&stage.candidate(asset), bytes, 0o644).is_ok());
    }
    for asset in [Asset::LegalFiles, Asset::Engine] {
        let directory = stage.candidate(asset);
        assert!(create_dir(&directory, 0o755).is_ok());
        assert!(write_exclusive(&directory.join("member"), bytes, 0o644).is_ok());
    }
    stage
}

fn execute(stage: Stage, operation: Operation) -> Commit {
    let hooks = Hooks {
        fault: &mut |_, _| {},
        cancelled: &|| false,
        path_lock: None,
    };
    let Ok(commit) = transaction::execute(stage, operation, Vec::new(), hooks) else {
        panic!("fixture transaction must succeed");
    };
    assert!(commit.cleanup.is_ok());
    commit
}

#[test]
fn every_durable_frame_recovers_to_its_expected_state() -> io::Result<()> {
    for operation in [
        Operation::Install,
        Operation::ReplaceUnmanaged,
        Operation::Update,
        Operation::Uninstall,
    ] {
        let Ok(plan) = Plan::new(operation, 0) else {
            panic!("fixture plan")
        };
        let commit = 2 * plan.steps().len() + 1;
        for seq in 1..=commit {
            for phase in [FaultPhase::Before, FaultPhase::After] {
                let scratch = Scratch::new()?;
                let install = scratch.0.join("install");
                create_dir(&install, 0o755)?;
                let Ok(location) = Location::new(install, "tool") else {
                    panic!("fixture location")
                };
                let Ok(lock) = acquire_product_lock(location.install_dir(), "tool") else {
                    panic!("fixture lock")
                };
                if matches!(operation, Operation::Update | Operation::Uninstall) {
                    execute(staged(&location, b"old"), Operation::Install);
                } else if operation == Operation::ReplaceUnmanaged {
                    write_exclusive(location.executable(), b"old", 0o755)?;
                }
                let stage = if operation == Operation::Uninstall {
                    let Ok(stage) = transaction::prepare(&location) else {
                        panic!("uninstall stage")
                    };
                    stage
                } else {
                    staged(&location, b"new")
                };
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let hooks = Hooks {
                        fault: &mut |step, when| {
                            assert!((step, when) != (seq, phase), "simulated termination");
                        },
                        cancelled: &|| false,
                        path_lock: None,
                    };
                    transaction::execute(stage, operation, Vec::new(), hooks)
                }));
                assert!(
                    result.is_err(),
                    "did not reach {operation:?} {seq} {phase:?}"
                );
                drop(lock);
                let Ok(lock) = acquire_product_lock(location.install_dir(), "tool") else {
                    panic!("recovery lock")
                };
                let outcome = transaction::recover(&location, None);
                let committed = seq == commit && phase == FaultPhase::After;
                if committed {
                    let Ok(RecoveryStatus::Committed(outcome)) = outcome else {
                        panic!("expected to finish committed transaction: {outcome:?}");
                    };
                    assert!(outcome.cleanup.is_ok());
                    if operation == Operation::ReplaceUnmanaged {
                        let Some(backup) = outcome.backup else {
                            panic!("unmanaged backup")
                        };
                        assert_eq!(backup.parent(), location.install_dir().parent());
                        assert_eq!(read_regular(&backup, 3)?, b"old");
                    }
                } else {
                    assert!(
                        matches!(outcome, Ok(RecoveryStatus::RolledBack)),
                        "{operation:?} {seq} {phase:?}: {outcome:?}"
                    );
                }
                let expected = match (operation, committed) {
                    (Operation::Uninstall, true) | (Operation::Install, false) => None,
                    (_, true) => Some(b"new".as_slice()),
                    (_, false) => Some(b"old".as_slice()),
                };
                if let Some(expected) = expected {
                    assert_eq!(read_regular(location.executable(), 3)?, expected);
                } else {
                    assert!(!location.executable().exists());
                }
                assert!(matches!(location.transaction_exists(), Ok(false)));
                assert!(matches!(
                    transaction::recover(&location, None),
                    Ok(RecoveryStatus::Idle)
                ));
                assert!(location.install_dir().join(".tool-install.lock").exists());
                drop(lock);
            }
        }
    }
    Ok(())
}

#[test]
fn replacing_foreign_active_leaf_during_a_pending_intent_preserves_evidence() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "tool") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "tool") else {
        panic!("fixture lock")
    };
    let stage = staged(&location, b"new");
    let outside = scratch.0.join("outside");
    let result = catch_unwind(AssertUnwindSafe(|| {
        let hooks = Hooks {
            fault: &mut |seq, phase| {
                assert!(
                    (seq, phase) != (2, FaultPhase::Before),
                    "pending first effect"
                );
            },
            cancelled: &|| false,
            path_lock: None,
        };
        transaction::execute(stage, Operation::Install, Vec::new(), hooks)
    }));
    assert!(result.is_err());
    assert!(fs::rename_noreplace(location.executable(), &outside).is_ok());
    write_exclusive(location.executable(), b"foreign", 0o755)?;
    assert!(transaction::recover(&location, None).is_err());
    assert_eq!(read_regular(location.executable(), 7)?, b"foreign");
    assert_eq!(read_regular(&outside, 3)?, b"new");
    assert!(location.journal().exists());
    Ok(())
}

#[test]
fn cancelled_precommit_install_converges_before_returning() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "tool") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "tool") else {
        panic!("fixture lock")
    };
    let cancelled = std::cell::Cell::new(false);
    let hooks = Hooks {
        fault: &mut |seq, phase| {
            if (seq, phase) == (2, FaultPhase::After) {
                cancelled.set(true);
            }
        },
        cancelled: &|| cancelled.get(),
        path_lock: None,
    };
    assert!(matches!(
        transaction::execute(
            staged(&location, b"new"),
            Operation::Install,
            Vec::new(),
            hooks
        ),
        Err(transaction::Error::Cancelled)
    ));
    assert!(!location.executable().exists());
    assert!(!location.record_dir().exists());
    assert!(matches!(location.transaction_exists(), Ok(false)));
    Ok(())
}

#[test]
fn previously_inverted_moves_remain_valid_when_rollback_itself_is_interrupted() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "tool") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "tool") else {
        panic!("fixture lock")
    };
    execute(staged(&location, b"old"), Operation::Install);
    let stage = staged(&location, b"new");
    let retired = stage.directory().join("retired/executable").join(
        location
            .executable()
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
    );
    let outside = scratch.0.join("old-temp");
    let result = catch_unwind(AssertUnwindSafe(|| {
        let hooks = Hooks {
            fault: &mut |seq, phase| {
                assert!(
                    (seq, phase) != (21, FaultPhase::Before),
                    "all actions before commit"
                );
            },
            cancelled: &|| false,
            path_lock: None,
        };
        transaction::execute(stage, Operation::Update, Vec::new(), hooks)
    }));
    assert!(result.is_err());
    assert!(fs::rename_noreplace(&retired, &outside).is_ok());
    assert!(matches!(
        transaction::recover(&location, None),
        Err(transaction::Error::Changed(_))
    ));
    assert_eq!(
        read_regular(&location.record_dir().join("record.json"), 3)?,
        b"old"
    );
    assert!(!location.executable().exists());
    assert!(fs::rename_noreplace(&outside, &retired).is_ok());
    assert!(matches!(
        transaction::recover(&location, None),
        Ok(RecoveryStatus::RolledBack)
    ));
    assert_eq!(read_regular(location.executable(), 3)?, b"old");
    assert!(matches!(location.transaction_exists(), Ok(false)));
    Ok(())
}

#[test]
fn committed_cleanup_outlives_the_journal_and_never_removes_foreign_stage_data() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "tool") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "tool") else {
        panic!("fixture lock")
    };
    let stage = staged(&location, b"new");
    let foreign = stage
        .directory()
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
        .join("foreign");
    write_exclusive(&foreign, b"keep", 0o600)?;
    let hooks = Hooks {
        fault: &mut |_, _| {},
        cancelled: &|| false,
        path_lock: None,
    };
    let Ok(outcome) = transaction::execute(stage, Operation::Install, Vec::new(), hooks) else {
        panic!("the operation must be committed")
    };
    assert!(matches!(
        outcome.cleanup,
        Err(transaction::Error::Changed(_))
    ));
    assert_eq!(read_regular(location.executable(), 3)?, b"new");
    assert_eq!(read_regular(&foreign, 4)?, b"keep");
    assert!(!location.journal().exists());
    fs::remove_file(&foreign)?;
    let Ok(RecoveryStatus::Committed(outcome)) = transaction::recover(&location, None) else {
        panic!("finished marker must still prove commit")
    };
    assert!(outcome.cleanup.is_ok());
    assert!(matches!(location.transaction_exists(), Ok(false)));
    Ok(())
}

#[test]
fn missing_journal_after_the_first_effect_refuses_instead_of_discarding_recovery() -> io::Result<()>
{
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "tool") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "tool") else {
        panic!("fixture lock")
    };
    let stage = staged(&location, b"new");
    let result = catch_unwind(AssertUnwindSafe(|| {
        let hooks = Hooks {
            fault: &mut |seq, phase| {
                assert!(
                    (seq, phase) != (2, FaultPhase::Before),
                    "effect executed before done"
                );
            },
            cancelled: &|| false,
            path_lock: None,
        };
        transaction::execute(stage, Operation::Install, Vec::new(), hooks)
    }));
    assert!(result.is_err());
    fs::remove_file(location.journal())?;
    assert!(matches!(
        transaction::recover(&location, None),
        Err(transaction::Error::InvalidDescriptor)
    ));
    assert_eq!(read_regular(location.executable(), 3)?, b"new");
    assert!(matches!(location.transaction_exists(), Ok(true)));
    Ok(())
}

#[test]
fn a_command_named_engine_uses_a_separate_stage_slot_and_failed_prepublication_leaves_no_record()
-> io::Result<()> {
    let scratch = Scratch::new()?;
    let install = scratch.0.join("install");
    create_dir(&install, 0o755)?;
    let Ok(location) = Location::new(install, "engine") else {
        panic!("fixture location")
    };
    let Ok(_lock) = acquire_product_lock(location.install_dir(), "engine") else {
        panic!("fixture lock")
    };
    let stage = staged(&location, b"new");
    assert_ne!(
        stage.candidate(Asset::Executable),
        stage.candidate(Asset::Engine)
    );
    fs::remove_file(&stage.candidate(Asset::RecordDigest))?;
    let hooks = Hooks {
        fault: &mut |_, _| panic!("unpublished operation cannot run"),
        cancelled: &|| false,
        path_lock: None,
    };
    assert!(matches!(
        transaction::execute(stage, Operation::Install, Vec::new(), hooks),
        Err(transaction::Error::InvalidDescriptor)
    ));
    assert!(!location.record_dir().exists());
    assert!(!location.executable().exists());
    assert!(matches!(location.transaction_exists(), Ok(false)));
    Ok(())
}
