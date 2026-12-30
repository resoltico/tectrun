// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    io,
    path::{Path, PathBuf},
};

use tectrun_core::{
    outcome::Refusal,
    profile::{Plan, Repository},
};
use tectrun_os::{
    fs, installed,
    locks::{self, LockError, PathLock, ProductLock},
    session,
    transaction::{self, Location},
};
use tectrun_record::record::{self, Record};

use crate::Failure;

pub struct Locked {
    _product: ProductLock,
    pub(crate) path: Option<PathLock>,
}

impl Locked {
    /// Acquire ownership and resolve earlier work before admitting a request.
    ///
    /// # Errors
    /// Refuses unowned, busy, invalid or unrecoverable installation state.
    pub fn acquire(
        location: &Location,
        allow_create: bool,
        recovered_paths: &mut Vec<PathBuf>,
    ) -> Result<Self, Failure> {
        let product = match observe_installation(location)? {
            Some(product) => product,
            None if allow_create => {
                match locks::create_product_lock(location.install_dir(), location.command()) {
                    Ok(product) => {
                        if location.reserved_state_exists().map_err(journal_error)? {
                            return Err(Refusal::InstallationNeedsRecovery.into());
                        }
                        product
                    }
                    Err(LockError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {
                        inspect_lock(location)?
                    }
                    Err(error) => return Err(product_lock_error(error)),
                }
            }
            None => return Err(Refusal::InstallationLockMissing.into()),
        };
        let mut locked = Self {
            _product: product,
            path: None,
        };
        let recovery = match transaction::recover(location, None) {
            Ok(recovery) => recovery,
            Err(transaction::Error::PathLockRequired) => {
                locked.lock_path()?;
                transaction::recover(location, locked.path.as_ref()).map_err(journal_error)?
            }
            Err(error) => return Err(journal_error(error)),
        };
        if let transaction::RecoveryStatus::Committed(commit) = recovery {
            recovered_paths.extend(commit.retained);
            commit.cleanup.map_err(Failure::PriorCleanup)?;
        }
        Ok(locked)
    }

    pub(crate) fn lock_path(&mut self) -> Result<(), Failure> {
        if self.path.is_none() {
            let home = session::variable("HOME").map(PathBuf::from);
            let state = session::variable("XDG_STATE_HOME").map(PathBuf::from);
            self.path = Some(
                locks::acquire_path_lock(home.as_deref(), state.as_deref()).map_err(|error| {
                    match error {
                        LockError::Busy => Failure::from(Refusal::PathBusy),
                        LockError::InvalidCommand
                        | LockError::UserStateUnavailable
                        | LockError::Io(_) => Failure::unexpected(error),
                    }
                })?,
            );
        }
        Ok(())
    }
}

/// Observe the lock without creating a filesystem entry.
///
/// # Errors
/// Refuses a busy lock or reserved state without its lock.
pub fn observe_installation(location: &Location) -> Result<Option<ProductLock>, Failure> {
    let open = || locks::acquire_existing_product_lock(location.install_dir(), location.command());
    match open() {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if missing(&error) => {
            if !location.reserved_state_exists().map_err(journal_error)? {
                return Ok(None);
            }
            // Another first writer can establish the lock between the two observations.
            match open() {
                Ok(lock) => Ok(Some(lock)),
                Err(error) if missing(&error) => Err(Refusal::InstallationLockMissing.into()),
                Err(error) => Err(product_lock_error(error)),
            }
        }
        Err(error) => Err(product_lock_error(error)),
    }
}

/// # Errors
/// Refuses a missing or busy lock and invalid installation state.
pub fn inspect_lock(location: &Location) -> Result<ProductLock, Failure> {
    observe_installation(location)?.ok_or_else(|| Refusal::InstallationLockMissing.into())
}

fn missing(error: &LockError) -> bool {
    matches!(error, LockError::Io(cause) if cause.kind() == io::ErrorKind::NotFound)
}

fn product_lock_error(error: LockError) -> Failure {
    match error {
        LockError::Busy => Failure::from(Refusal::InstallationBusy),
        LockError::InvalidCommand | LockError::UserStateUnavailable | LockError::Io(_) => {
            Failure::unexpected(error)
        }
    }
}

pub(crate) fn journal_error(error: transaction::Error) -> Failure {
    match error {
        transaction::Error::Io(ref cause)
            if !matches!(
                cause.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            ) =>
        {
            Failure::unexpected(error)
        }
        transaction::Error::InvalidCommand
        | transaction::Error::InvalidDescriptor
        | transaction::Error::Busy
        | transaction::Error::Changed(_)
        | transaction::Error::Resolve(_)
        | transaction::Error::Rename(_)
        | transaction::Error::Journal(_)
        | transaction::Error::Plan(_)
        | transaction::Error::Path(_)
        | transaction::Error::PathLockRequired
        | transaction::Error::Cancelled
        | transaction::Error::CommitUnconfirmed(_)
        | transaction::Error::RecoveryFailed { .. }
        | transaction::Error::Io(_) => {
            Failure::refusal(Refusal::JournalIntegrity, format!("{error:?}"))
        }
    }
}

/// # Errors
/// Refuses invalid records and propagates other I/O failures.
pub fn read_installed(location: &Location) -> Result<Option<Record>, Failure> {
    installed::load(location).map_err(|error| match error {
        installed::Error::Invalid(record::RecordError::UnsupportedFormat) => {
            Failure::refusal(Refusal::UnsupportedRecordFormat, "unknown")
        }
        installed::Error::Io(ref cause)
            if !matches!(
                cause.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            ) =>
        {
            Failure::unexpected(error)
        }
        installed::Error::Invalid(_) | installed::Error::Inventory(_) | installed::Error::Io(_) => {
            Failure::refusal(Refusal::RecordIntegrity, format!("{error:?}"))
        }
    })
}

/// # Errors
/// Refuses a destination that cannot be resolved as a local installation.
pub fn resolve_directory(path: &Path) -> Result<PathBuf, Failure> {
    fs::resolve_install_dir(path).map_err(|error| {
        let kind = match error {
            fs::ResolveError::NotLocalVolume => Refusal::NonlocalInstallDirectory,
            fs::ResolveError::ReparsePoint => Refusal::ReparsePointAncestor,
            fs::ResolveError::NotAbsolute
            | fs::ResolveError::Root
            | fs::ResolveError::LineBreak
            | fs::ResolveError::NotDirectory
            | fs::ResolveError::InvalidComponent
            | fs::ResolveError::Io(_) => Refusal::InvalidInstallDirectory,
        };
        Failure::refusal(kind, path.to_string_lossy())
    })
}

/// # Errors
/// Propagates failures to read the directory entry.
pub fn present(directory: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) => Ok(metadata.is_dir() && !fs::is_alias(&metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// # Errors
/// Refuses a record from a different location or release source.
pub fn check_owner(
    location: &Location,
    record: &Record,
    plan: Option<&Plan>,
) -> Result<(), Failure> {
    let physical = session::path_to_record(location.install_dir());
    if physical != record.install_dir || record.product.command != location.command() {
        return Err(Failure::refusal(
            Refusal::RecordIntegrity,
            location.record_dir().to_string_lossy(),
        ));
    }
    if let Some(plan) = plan {
        let origin = record
            .product
            .repository
            .parse::<Repository>()
            .map_err(Failure::unexpected)?;
        if plan.product.id != record.product.id
            || plan.product.environment_prefix != record.product.environment_prefix
            || !plan.repository.same_origin(&origin)
        {
            return Err(Failure::refusal(
                Refusal::SourceRepositoryMismatch,
                record.product.repository.clone(),
            ));
        }
    }
    Ok(())
}
