// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_core::{lifecycle::Installation, outcome::Refusal};
use tectrun_os::{
    installed,
    path_transaction::{self, PathObservation},
    transaction::{self, Location, Observation, PendingPaths},
};
use tectrun_record::record::Record;

use crate::{
    Failure,
    ownership::{check_owner, journal_error, observe_installation, read_installed},
};

#[derive(Debug)]
pub enum Status {
    Vacant {
        installation: Installation,
        locked: bool,
    },
    Installed {
        record: Box<Record>,
        path: Vec<PathObservation>,
    },
    Busy,
    Unverified(Refusal),
    PendingRecovery(PendingPaths),
    CommittedCleanupPending(PendingPaths),
}

/// Snapshot status without creating a lock, repairing state, or executing a
/// product. Any acquired lock is released before returning.
///
/// # Errors
/// Propagates unexpected I/O failures.
pub fn status(location: &Location) -> Result<Status, Failure> {
    let lock = match observe_installation(location) {
        Ok(lock) => lock,
        Err(Failure::Refusal(Refusal::InstallationBusy, _)) => return Ok(Status::Busy),
        Err(Failure::Refusal(kind, _)) => return Ok(Status::Unverified(kind)),
        Err(error) => return Err(error),
    };
    if lock.is_some() {
        match transaction::observe(location).map_err(journal_error) {
            Ok(Observation::Idle) => {}
            Ok(Observation::PendingRecovery(paths)) => return Ok(Status::PendingRecovery(paths)),
            Ok(Observation::CommittedCleanupPending(paths)) => {
                return Ok(Status::CommittedCleanupPending(paths));
            }
            Err(Failure::Refusal(kind, _)) => return Ok(Status::Unverified(kind)),
            Err(error) => return Err(error),
        }
        match read_installed(location).and_then(|record| {
            if let Some(record) = &record {
                check_owner(location, record, None)?;
            }
            Ok(record)
        }) {
            Ok(Some(record)) => {
                let path = path_transaction::observe_recorded(
                    location.install_dir(),
                    &record.product.id,
                    &record.product.command,
                    &record.path_edits,
                );
                return Ok(Status::Installed {
                    record: Box::new(record),
                    path,
                });
            }
            Ok(None) => {}
            Err(Failure::Refusal(kind, _)) => return Ok(Status::Unverified(kind)),
            Err(error) => return Err(error),
        }
    }
    Ok(Status::Vacant {
        installation: installed::unmanaged(location)?,
        locked: lock.is_some(),
    })
}
