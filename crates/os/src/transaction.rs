// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native execution of core lifecycle plans while the product lock is held.

mod state;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::is_owned_retired_directory;

use self::state::{ASSETS, Identity, MANIFEST_BYTES, Manifest, PREPARATION_BYTES, Preparation};
use crate::{
    fs::{self, RenameError, ResolveError},
    locks::PathLock,
    path_transaction::{self, Notice, PathWork},
};
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[cfg(all(test, target_os = "linux", feature = "lazyfs-qualification"))]
mod lazyfs_tests;
use tectrun_core::{
    grammar::validate_command,
    lifecycle::{Asset, Effect, Operation, Plan, Recovery, Refusal, Slot},
    profile::Os,
};
use tectrun_record::{
    journal::{EntryKind, Journal, JournalError, OperationId},
    record::{
        DIGEST_NAME, ENGINE_DIRECTORY, LEGAL_DIRECTORY, RECORD_NAME, directory_name,
        engine_basename,
    },
};

const PREPARATION: &str = "preparation.json";
const PREPARATION_TEMP: &str = "preparation.pending";
const MATERIALIZED: &str = "materialized.json";
const MANIFEST: &str = "manifest.json";
const MANIFEST_TEMP: &str = "manifest.pending";
const COMMITTED: &str = "committed.json";
const ROLLED_BACK: &str = "rolled-back.json";

#[derive(Debug)]
pub enum Error {
    InvalidCommand,
    InvalidDescriptor,
    Busy,
    Changed(PathBuf),
    Resolve(ResolveError),
    Rename(RenameError),
    Journal(JournalError),
    Plan(Refusal),
    Path(path_transaction::Error),
    PathLockRequired,
    Cancelled,
    CommitUnconfirmed(Box<Self>),
    RecoveryFailed {
        cause: Box<Self>,
        recovery: Box<Self>,
    },
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<RenameError> for Error {
    fn from(error: RenameError) -> Self {
        Self::Rename(error)
    }
}
impl From<JournalError> for Error {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}
impl From<path_transaction::Error> for Error {
    fn from(error: path_transaction::Error) -> Self {
        Self::Path(error)
    }
}

#[derive(Clone, Debug)]
pub struct Location {
    install: PathBuf,
    executable: PathBuf,
    record: PathBuf,
    journal: PathBuf,
    stage: PathBuf,
    command: String,
    executable_name: String,
}

impl Location {
    /// Resolve the install directory without creating anything.
    /// # Errors
    /// Returns an error for an invalid command or install directory.
    pub fn new(install_dir: impl AsRef<Path>, command: &str) -> Result<Self, Error> {
        validate_command(command).map_err(|_| Error::InvalidCommand)?;
        let install = fs::resolve_install_dir(install_dir.as_ref()).map_err(Error::Resolve)?;
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        let executable_name = format!("{command}{suffix}");
        let record = install.join(directory_name(command));
        Ok(Self {
            executable: install.join(&executable_name),
            journal: record.join("journal"),
            stage: install.join(format!(".{command}-transaction")),
            install,
            record,
            executable_name,
            command: command.to_owned(),
        })
    }
    #[must_use]
    pub fn install_dir(&self) -> &Path {
        &self.install
    }
    #[must_use]
    pub fn executable(&self) -> &Path {
        &self.executable
    }
    #[must_use]
    pub fn record_dir(&self) -> &Path {
        &self.record
    }
    #[must_use]
    pub fn installed_engine(&self, os: Os) -> PathBuf {
        self.record.join(ENGINE_DIRECTORY).join(engine_basename(os))
    }
    #[must_use]
    pub fn journal(&self) -> &Path {
        &self.journal
    }
    #[must_use]
    pub fn command(&self) -> &str {
        &self.command
    }
    #[must_use]
    pub fn lock_path(&self) -> PathBuf {
        crate::locks::product_lock_path(&self.install, &self.command)
    }

    /// Observe the stage and journal while holding the product lock.
    /// # Errors
    /// Propagates errors probing the stage or journal.
    pub fn transaction_exists(&self) -> Result<bool, Error> {
        Ok(state::exists(&self.stage)? || state::exists(&self.journal)?)
    }
    /// Detect reserved entries before a first writer may create the lock.
    ///
    /// # Errors
    /// Propagates errors probing the reserved entries.
    pub fn reserved_state_exists(&self) -> Result<bool, Error> {
        Ok(state::exists(&self.record)? || self.transaction_exists()?)
    }

    fn workspace(&self) -> PathBuf {
        self.stage.join("work")
    }
    fn backup(&self, preparation: &Preparation) -> Result<PathBuf, Error> {
        let parent = self.install.parent().ok_or(Error::InvalidDescriptor)?;
        let nonce = u128::from_le_bytes(preparation.nonce);
        Ok(parent.join(format!(".{}-unmanaged-{nonce:032x}", self.command)))
    }
    fn slot(&self, asset: Asset, slot: Slot, preparation: &Preparation) -> Result<PathBuf, Error> {
        let name = self.asset_name(asset);
        match slot {
            Slot::Active if asset == Asset::Executable => Ok(self.executable.clone()),
            Slot::Active => Ok(self.record.join(name)),
            Slot::Candidate => Ok(self.staged_asset("candidate", asset)),
            Slot::Retired => Ok(self.staged_asset("retired", asset)),
            Slot::UnmanagedBackup if asset == Asset::Executable => self.backup(preparation),
            Slot::UnmanagedBackup => Err(Error::InvalidDescriptor),
        }
    }
    fn staged_asset(&self, slot: &str, asset: Asset) -> PathBuf {
        let root = self.workspace().join(slot);
        if asset == Asset::Executable {
            return root.join("executable").join(&self.executable_name);
        }
        root.join(self.asset_name(asset))
    }
    fn asset_name(&self, asset: Asset) -> &str {
        match asset {
            Asset::Executable => &self.executable_name,
            Asset::LegalFiles => LEGAL_DIRECTORY,
            Asset::Engine => ENGINE_DIRECTORY,
            Asset::Record => RECORD_NAME,
            Asset::RecordDigest => DIGEST_NAME,
        }
    }
}

pub struct Stage {
    location: Location,
    workspace: PathBuf,
    preparation: Preparation,
}

impl Stage {
    /// Private disposable workspace for acquisition.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.workspace
    }
    /// Parent of each candidate already exists. The caller stages and flushes it.
    #[must_use]
    pub fn candidate(&self, asset: Asset) -> PathBuf {
        self.location.staged_asset("candidate", asset)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultPhase {
    Before,
    After,
}

pub struct Hooks<'a> {
    pub fault: &'a mut dyn FnMut(usize, FaultPhase),
    pub cancelled: &'a dyn Fn() -> bool,
    pub path_lock: Option<&'a PathLock>,
}

#[derive(Debug)]
pub struct Commit {
    pub backup: Option<PathBuf>,
    pub notices: Vec<Notice>,
    /// Retired Windows images that can be removed after their processes exit.
    pub retained: Vec<PathBuf>,
    /// The commit is durable. A failure here leaves work for the next recovery.
    pub cleanup: Result<(), Error>,
}

#[derive(Debug)]
pub enum RecoveryStatus {
    Idle,
    RolledBack,
    Committed(Commit),
}

fn descriptor(stage: &Path, name: &str, temporary: &str, bytes: &[u8]) -> Result<(), Error> {
    let pending = stage.join(temporary);
    fs::write_exclusive(&pending, bytes, 0o600)?;
    fs::rename_noreplace(&pending, &stage.join(name))?;
    Ok(())
}

/// Initialize a private stage while the product lock is held.
/// # Errors
/// Refuses a concurrent or unrecovered stage and propagates filesystem failures.
pub fn prepare(location: &Location) -> Result<Stage, Error> {
    if location.transaction_exists()? {
        return Err(Error::Busy);
    }
    let install = state::identity(&location.install, true)?.ok_or(Error::InvalidDescriptor)?;
    let prior_record = state::identity(&location.record, true)?;
    fs::create_dir(&location.stage, 0o700)?;
    let stage = state::identity(&location.stage, true)?.ok_or(Error::InvalidDescriptor)?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    let preparation = Preparation {
        nonce,
        stage,
        install,
        prior_record,
    };
    let bytes = state::canonical_json(&preparation, PREPARATION_BYTES)?;
    descriptor(&location.stage, PREPARATION, PREPARATION_TEMP, &bytes)?;
    let workspace = location.workspace();
    fs::create_dir(&workspace, 0o700)?;
    fs::create_dir(&workspace.join("candidate"), 0o700)?;
    fs::create_dir(&workspace.join("candidate/executable"), 0o700)?;
    fs::create_dir(&workspace.join("retired"), 0o700)?;
    fs::create_dir(&workspace.join("retired/executable"), 0o700)?;
    Ok(Stage {
        location: location.clone(),
        workspace,
        preparation,
    })
}

/// Clean an owned preparation whose caller has not started an operation.
/// # Errors
/// Leaves changed staging entries alone and reports removal failures.
pub fn discard(stage: Stage) -> Result<(), Error> {
    let location = stage.location;
    verify_stage(&location, &stage.preparation)?;
    if state::exists(&location.journal)? || get_marker(&location)?.is_some() {
        return Err(Error::Busy);
    }
    clean_preparation(&location, Some(&stage.preparation))
}

fn verify_stage(location: &Location, preparation: &Preparation) -> Result<(), Error> {
    state::require(&location.install, Some(preparation.install), true)?;
    state::require(&location.stage, Some(preparation.stage), true)
}

fn asset_directory(asset: Asset) -> bool {
    matches!(asset, Asset::Engine | Asset::LegalFiles)
}

fn observe_assets(
    location: &Location,
    preparation: &Preparation,
    slot: Slot,
) -> Result<[Option<Identity>; ASSETS.len()], Error> {
    let mut result = [None; ASSETS.len()];
    for asset in ASSETS {
        let path = location.slot(asset, slot, preparation)?;
        result[state::index(asset)] = state::identity(&path, asset_directory(asset))?;
    }
    Ok(result)
}

fn build_manifest(
    location: &Location,
    work: &Path,
    preparation: &Preparation,
    plan: &Plan,
) -> Result<Manifest, Error> {
    verify_stage(location, preparation)?;
    state::require(&location.record, preparation.prior_record, true)?;
    let workspace = state::identity(work, true)?.ok_or(Error::InvalidDescriptor)?;
    let record = if let Some(record) = preparation.prior_record {
        record
    } else {
        let path = work.join("new-record");
        fs::create_dir(&path, 0o700)?;
        state::identity(&path, true)?.ok_or(Error::InvalidDescriptor)?
    };
    let active = observe_assets(location, preparation, Slot::Active)?;
    let candidate = observe_assets(location, preparation, Slot::Candidate)?;
    let manifest = Manifest {
        operation: plan.operation().into(),
        preparation: preparation.clone(),
        workspace,
        record,
        active,
        candidate,
        path: Vec::new(),
    };
    verify_manifest(&manifest, plan)?;
    if plan.operation() == Operation::ReplaceUnmanaged {
        state::require(&location.backup(preparation)?, None, false)?;
    }
    Ok(manifest)
}

fn verify_manifest(manifest: &Manifest, plan: &Plan) -> Result<(), Error> {
    let mut active_required = [false; ASSETS.len()];
    let mut candidate_required = [false; ASSETS.len()];
    for step in plan.steps() {
        if let Effect::Move { asset, from, .. } = step.apply {
            match from {
                Slot::Active => active_required[state::index(asset)] = true,
                Slot::Candidate => candidate_required[state::index(asset)] = true,
                Slot::Retired | Slot::UnmanagedBackup => return Err(Error::InvalidDescriptor),
            }
        }
    }
    let existing_record_required = active_required[state::index(Asset::Record)];
    if manifest.preparation.prior_record.is_some() != existing_record_required
        || manifest
            .preparation
            .prior_record
            .is_some_and(|identity| identity != manifest.record)
    {
        return Err(Error::InvalidDescriptor);
    }
    for asset in ASSETS {
        let index = state::index(asset);
        let active = manifest.active[index];
        let candidate = manifest.candidate[index];
        if active.is_some() != active_required[index]
            || candidate.is_some() != candidate_required[index]
            || (active.is_some() && active == candidate)
        {
            return Err(Error::InvalidDescriptor);
        }
    }
    Ok(())
}

fn record_present(location: &Location, manifest: &Manifest) -> Result<(), Error> {
    state::require(&location.record, Some(manifest.record), true)
}

fn rename_effect(
    location: &Location,
    manifest: &Manifest,
    asset: Asset,
    from: Slot,
    to: Slot,
    reverse: bool,
) -> Result<(), Error> {
    let index = state::index(asset);
    let forward_source = if reverse { to } else { from };
    let expected = match forward_source {
        Slot::Active => manifest.active[index],
        Slot::Candidate => manifest.candidate[index],
        Slot::Retired | Slot::UnmanagedBackup => return Err(Error::InvalidDescriptor),
    }
    .ok_or(Error::InvalidDescriptor)?;
    let from_path = location.slot(asset, from, &manifest.preparation)?;
    let to_path = location.slot(asset, to, &manifest.preparation)?;
    let directory = asset_directory(asset);
    let source = state::identity_for(&from_path, directory, Some(expected))?;
    let destination = state::identity_for(&to_path, directory, Some(expected))?;
    if source == Some(expected) && destination.is_none() {
        fs::rename_noreplace(&from_path, &to_path)?;
        return Ok(());
    }
    // A previous rollback may have completed both inverse moves for the asset.
    if reverse
        && destination == Some(expected)
        && (source.is_none()
            || (from == Slot::Active
                && to == Slot::Candidate
                && state::identity_for(&from_path, directory, manifest.active[index])?
                    == manifest.active[index]))
    {
        // Retry the sync even when a prior attempt already performed the move.
        fs::sync_parent(&to_path)?;
        if from_path.parent() != to_path.parent() {
            fs::sync_parent(&from_path)?;
        }
        return Ok(());
    }
    let changed = if source == Some(expected) {
        to_path
    } else {
        from_path
    };
    Err(Error::Changed(changed))
}

fn path_work(manifest: &Manifest, index: usize) -> Result<&PathWork, Error> {
    manifest.path.get(index).ok_or(Error::InvalidDescriptor)
}

fn apply(
    location: &Location,
    manifest: &Manifest,
    effect: Effect,
) -> Result<Option<Notice>, Error> {
    record_present(location, manifest)?;
    match effect {
        Effect::Move { asset, from, to } => {
            rename_effect(location, manifest, asset, from, to, false)?;
            Ok(None)
        }
        Effect::ApplyPath(index) => Ok(path_work(manifest, index)?.apply()?),
        Effect::RestorePath(_) => Err(Error::InvalidDescriptor),
    }
}

fn undo(location: &Location, manifest: &Manifest, effect: Effect) -> Result<(), Error> {
    record_present(location, manifest)?;
    match effect {
        Effect::Move { asset, from, to } => {
            rename_effect(location, manifest, asset, from, to, true)
        }
        Effect::RestorePath(index) => {
            if !cfg!(feature = "mutant-skip-path-rollback") {
                path_work(manifest, index)?.restore()?;
            }
            Ok(())
        }
        Effect::ApplyPath(_) => Err(Error::InvalidDescriptor),
    }
}

fn durable_row(
    file: &mut File,
    journal: &mut Journal<'_>,
    kind: EntryKind,
    hooks: &mut Hooks<'_>,
) -> Result<(), Error> {
    let seq = journal.next_sequence();
    (hooks.fault)(seq, FaultPhase::Before);
    let line = journal.encode_next(kind)?;
    file.write_all(line.as_bytes())?;
    fs::sync_file(file)?;
    (hooks.fault)(seq, FaultPhase::After);
    Ok(())
}

fn cancellation(hooks: &Hooks<'_>) -> Result<(), Error> {
    if (hooks.cancelled)() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn validate_active(location: &Location, manifest: &Manifest) -> Result<(), Error> {
    for asset in ASSETS {
        let slot = location.slot(asset, Slot::Active, &manifest.preparation)?;
        state::require(
            &slot,
            manifest.candidate[state::index(asset)],
            asset_directory(asset),
        )?;
    }
    Ok(())
}

/// Execute the plan under the product lock. Transfers ownership of prepared
/// PATH work to the durable manifest before writing the first journal row.
/// # Errors
/// Refuses missing locks or inconsistent staging. Failed precommit effects
/// roll back when safe. Ambiguous writes and failed recovery preserve evidence.
pub fn execute(
    stage: Stage,
    operation: Operation,
    path: Vec<PathWork>,
    mut hooks: Hooks<'_>,
) -> Result<Commit, Error> {
    let Stage {
        location,
        workspace,
        preparation,
    } = stage;
    let location = &location;
    let cleanup = |path: &[PathWork], error| {
        unpublished_failure(location, &preparation, path, hooks.path_lock, error)
    };
    let plan =
        Plan::new(operation, path.len()).map_err(|error| cleanup(&path, Error::Plan(error)))?;
    let mut manifest = build_manifest(location, &workspace, &preparation, &plan)
        .map_err(|error| cleanup(&path, error))?;
    manifest.path = path;
    let bytes = state::canonical_json(&manifest, MANIFEST_BYTES)
        .map_err(|error| cleanup(&manifest.path, error))?;
    if let Err(cause) = descriptor(&location.stage, MATERIALIZED, MANIFEST_TEMP, &bytes) {
        // A rename followed by a failed parent sync may have published the
        // descriptor. In that case recovery owns the staging work.
        return if matches!(state::exists(&location.stage.join(MATERIALIZED)), Ok(false)) {
            Err(cleanup(&manifest.path, cause))
        } else {
            Err(cause)
        };
    }
    if !manifest.path.is_empty() && hooks.path_lock.is_none() {
        return Err(Error::PathLockRequired);
    }
    if manifest.preparation.prior_record.is_none() {
        fs::rename_noreplace(&workspace.join("new-record"), &location.record)?;
    }
    record_present(location, &manifest)?;
    fs::write_exclusive(&location.journal, b"", 0o600)?;
    marker(location, Phase::Materialized, Phase::Applying)?;
    let mut file = fs::open_append(&location.journal)?;
    let mut journal = Journal::new(&plan, OperationId::from_manifest(&bytes));
    let mut notices = Vec::new();
    for step in plan.steps() {
        if let Err(cause) = cancellation(&hooks) {
            drop(file);
            return Err(rollback_failure(location, cause, hooks.path_lock));
        }
        durable_row(&mut file, &mut journal, EntryKind::Intent, &mut hooks)?;
        match apply(location, &manifest, step.apply) {
            Ok(notice) => notices.extend(notice),
            Err(cause) => {
                drop(file);
                return Err(rollback_failure(location, cause, hooks.path_lock));
            }
        }
        durable_row(&mut file, &mut journal, EntryKind::Done, &mut hooks)?;
    }
    if let Err(cause) = cancellation(&hooks).and_then(|()| validate_active(location, &manifest)) {
        drop(file);
        return Err(rollback_failure(location, cause, hooks.path_lock));
    }
    durable_row(&mut file, &mut journal, EntryKind::Commit, &mut hooks)
        .map_err(|error| Error::CommitUnconfirmed(Box::new(error)))?;
    drop(file);
    Ok(commit(location, &manifest, notices, true))
}

fn unpublished_failure(
    location: &Location,
    preparation: &Preparation,
    path: &[PathWork],
    path_lock: Option<&PathLock>,
    cause: Error,
) -> Error {
    let cleanup = (|| {
        if !path.is_empty() && path_lock.is_none() {
            return Err(Error::PathLockRequired);
        }
        for work in path {
            work.cleanup()?;
        }
        clean_preparation(location, Some(preparation))
    })();
    match cleanup {
        Ok(()) => cause,
        Err(recovery) => Error::RecoveryFailed {
            cause: Box::new(cause),
            recovery: Box::new(recovery),
        },
    }
}

fn rollback_failure(location: &Location, cause: Error, path_lock: Option<&PathLock>) -> Error {
    match recover(location, path_lock) {
        Ok(RecoveryStatus::RolledBack) => cause,
        Ok(RecoveryStatus::Idle | RecoveryStatus::Committed(_)) => Error::RecoveryFailed {
            cause: Box::new(cause),
            recovery: Box::new(Error::InvalidDescriptor),
        },
        Err(recovery) => Error::RecoveryFailed {
            cause: Box::new(cause),
            recovery: Box::new(recovery),
        },
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Materialized,
    Applying,
    Committed,
    RolledBack,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Materialized => MATERIALIZED,
            Self::Applying => MANIFEST,
            Self::Committed => COMMITTED,
            Self::RolledBack => ROLLED_BACK,
        }
    }
}

fn marker(location: &Location, from: Phase, to: Phase) -> Result<(), Error> {
    fs::rename_noreplace(
        &location.stage.join(from.name()),
        &location.stage.join(to.name()),
    )?;
    Ok(())
}

fn commit(location: &Location, manifest: &Manifest, notices: Vec<Notice>, mark: bool) -> Commit {
    let backup = if Operation::from(manifest.operation) == Operation::ReplaceUnmanaged {
        location.backup(&manifest.preparation).ok()
    } else {
        None
    };
    let mut result = Commit {
        backup,
        notices,
        retained: Vec::new(),
        cleanup: Ok(()),
    };
    result.cleanup = (|| {
        if mark {
            marker(location, Phase::Applying, Phase::Committed)?;
        }
        #[cfg(windows)]
        windows::retain_mapped_images(location, manifest, &mut result.retained)?;
        clean_finished(location, manifest, Phase::Committed)
    })();
    result
}

fn get_marker(location: &Location) -> Result<Option<(Phase, Manifest, Vec<u8>)>, Error> {
    let mut found = None;
    for phase in [
        Phase::Materialized,
        Phase::Applying,
        Phase::Committed,
        Phase::RolledBack,
    ] {
        if let Some((manifest, bytes)) =
            state::read(&location.stage.join(phase.name()), MANIFEST_BYTES)?
        {
            if found.is_some() {
                return Err(Error::InvalidDescriptor);
            }
            found = Some((phase, manifest, bytes));
        }
    }
    Ok(found)
}

enum ObservedStage {
    Idle,
    Preparing(Option<Preparation>),
    Ready {
        phase: Phase,
        manifest: Box<Manifest>,
        plan: Plan,
        bytes: Vec<u8>,
    },
}

fn inspect_stage(location: &Location) -> Result<ObservedStage, Error> {
    if state::identity(&location.stage, true)?.is_none() {
        if state::exists(&location.journal)? {
            return Err(Error::InvalidDescriptor);
        }
        return Ok(ObservedStage::Idle);
    }
    let preparation: Option<(Preparation, _)> =
        state::read(&location.stage.join(PREPARATION), PREPARATION_BYTES)?;
    let Some((phase, manifest, bytes)) = get_marker(location)? else {
        if state::exists(&location.journal)? {
            return Err(Error::InvalidDescriptor);
        }
        return Ok(ObservedStage::Preparing(
            preparation.map(|(value, _)| value),
        ));
    };
    if preparation
        .as_ref()
        .is_some_and(|(value, _)| value != &manifest.preparation)
        || (matches!(phase, Phase::Materialized | Phase::Applying) && preparation.is_none())
    {
        return Err(Error::InvalidDescriptor);
    }
    verify_stage(location, &manifest.preparation)?;
    let plan = Plan::new(manifest.operation.into(), manifest.path.len()).map_err(Error::Plan)?;
    verify_manifest(&manifest, &plan)?;
    Ok(ObservedStage::Ready {
        phase,
        manifest: Box::new(manifest),
        plan,
        bytes,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingPaths {
    pub stage: PathBuf,
    pub journal: Option<PathBuf>,
}

impl PendingPaths {
    fn new(location: &Location, journal_confirmed: bool) -> Self {
        Self {
            stage: location.stage.clone(),
            journal: journal_confirmed.then(|| location.journal.clone()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Observation {
    Idle,
    PendingRecovery(PendingPaths),
    CommittedCleanupPending(PendingPaths),
}

/// Interpret transaction state under the product lock without preparing or
/// syncing any files. An applying marker does not itself establish a commit.
///
/// # Errors
/// Refuses inconsistent descriptors and propagates I/O failures.
pub fn observe(location: &Location) -> Result<Observation, Error> {
    match inspect_stage(location)? {
        ObservedStage::Idle => Ok(Observation::Idle),
        ObservedStage::Preparing(preparation) => {
            if let Some(preparation) = preparation.as_ref() {
                verify_stage(location, preparation)?;
                state::require(&location.record, preparation.prior_record, true)?;
            } else if fs::read_dir(&location.stage)?.next().transpose()?.is_some() {
                // A vacant stage can precede its descriptor. No payload in an
                // undescribed stage can be confirmed as belonging to recovery.
                return Err(Error::InvalidDescriptor);
            }
            Ok(Observation::PendingRecovery(PendingPaths::new(
                location, false,
            )))
        }
        ObservedStage::Ready {
            phase: Phase::Materialized,
            manifest,
            ..
        } => {
            let journal = verify_materialized_journal(location, &manifest)?;
            Ok(Observation::PendingRecovery(PendingPaths::new(
                location, journal,
            )))
        }
        ObservedStage::Ready {
            phase,
            manifest,
            plan,
            bytes,
        } => {
            let decision = journal_decision(location, &manifest, &plan, &bytes, false)?;
            let paths = PendingPaths::new(location, decision.is_some());
            match (phase, decision) {
                (Phase::Committed, Some(Recovery::RollForward) | None) => {
                    Ok(Observation::CommittedCleanupPending(paths))
                }
                (Phase::Applying, Some(_))
                | (Phase::RolledBack, Some(Recovery::RollBack(_)) | None) => {
                    Ok(Observation::PendingRecovery(paths))
                }
                (Phase::Applying, None)
                | (Phase::Materialized, _)
                | (Phase::Committed, Some(Recovery::RollBack(_)))
                | (Phase::RolledBack, Some(Recovery::RollForward)) => Err(Error::InvalidDescriptor),
            }
        }
    }
}

/// Recover a prior operation under its product lock. Pass the PATH lock when
/// the durable stage contains PATH work; recovery asks before touching live state.
/// # Errors
/// Refuses inconsistent descriptors, foreign file identities and I/O failures.
pub fn recover(location: &Location, path_lock: Option<&PathLock>) -> Result<RecoveryStatus, Error> {
    let (phase, manifest, plan, bytes) = match inspect_stage(location)? {
        ObservedStage::Idle => return Ok(RecoveryStatus::Idle),
        ObservedStage::Preparing(preparation) => {
            clean_preparation(location, preparation.as_ref())?;
            return Ok(RecoveryStatus::RolledBack);
        }
        ObservedStage::Ready {
            phase,
            manifest,
            plan,
            bytes,
        } => (phase, manifest, plan, bytes),
    };
    if !manifest.path.is_empty() && path_lock.is_none() {
        return Err(Error::PathLockRequired);
    }
    if phase == Phase::Materialized {
        verify_materialized_journal(location, &manifest)?;
        marker(location, Phase::Materialized, Phase::RolledBack)?;
        clean_finished(location, &manifest, Phase::RolledBack)?;
        return Ok(RecoveryStatus::RolledBack);
    }
    let decision = journal_decision(location, &manifest, &plan, &bytes, true)?;
    match (phase, decision) {
        (Phase::Applying, Some(Recovery::RollForward)) => Ok(RecoveryStatus::Committed(commit(
            location,
            &manifest,
            Vec::new(),
            true,
        ))),
        (Phase::Applying, Some(Recovery::RollBack(effects))) => {
            state::require(&location.workspace(), Some(manifest.workspace), true)?;
            for effect in effects {
                undo(location, &manifest, effect)?;
            }
            marker(location, Phase::Applying, Phase::RolledBack)?;
            clean_finished(location, &manifest, Phase::RolledBack)?;
            Ok(RecoveryStatus::RolledBack)
        }
        (Phase::Committed, Some(Recovery::RollForward) | None) => Ok(RecoveryStatus::Committed(
            commit(location, &manifest, Vec::new(), false),
        )),
        (Phase::RolledBack, Some(Recovery::RollBack(_)) | None) => {
            clean_finished(location, &manifest, Phase::RolledBack)?;
            Ok(RecoveryStatus::RolledBack)
        }
        (Phase::Applying, None)
        | (Phase::Materialized, _)
        | (Phase::Committed, Some(Recovery::RollBack(_)))
        | (Phase::RolledBack, Some(Recovery::RollForward)) => Err(Error::InvalidDescriptor),
    }
}

fn verify_materialized_journal(location: &Location, manifest: &Manifest) -> Result<bool, Error> {
    // The journal can only be missing or empty before the marker permits effects.
    match fs::read_regular(&location.journal, 0) {
        Ok(_) => {
            record_present(location, manifest)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn journal_decision(
    location: &Location,
    manifest: &Manifest,
    plan: &Plan,
    bytes: &[u8],
    durable: bool,
) -> Result<Option<Recovery>, Error> {
    let journal = match fs::read_regular(&location.journal, Journal::maximum_file_bytes(plan)) {
        Ok(journal) => journal,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    record_present(location, manifest)?;
    let journal = Journal::decode(plan, OperationId::from_manifest(bytes), &journal)?;
    // A prior process may have stopped while syncing a complete row. Flush
    // the visible prefix before using it to decide live effects.
    if durable {
        fs::sync_file(&fs::open_append(&location.journal)?)?;
    }
    Ok(Some(journal.recovery()?))
}

fn remove_regular_if_present(path: &Path) -> Result<(), Error> {
    if state::identity(path, false)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn clean_preparation(location: &Location, preparation: Option<&Preparation>) -> Result<(), Error> {
    if let Some(preparation) = preparation {
        verify_stage(location, preparation)?;
        state::require(&location.record, preparation.prior_record, true)?;
        let workspace = location.workspace();
        if state::identity(&workspace, true)?.is_some() {
            fs::remove_dir_all(&workspace)?;
        }
        remove_regular_if_present(&location.stage.join(MANIFEST_TEMP))?;
        remove_regular_if_present(&location.stage.join(PREPARATION))?;
    }
    // A stopped process may leave an empty reserved directory. Do not remove
    // any entries without durable ownership evidence.
    fs::remove_dir(&location.stage)?;
    Ok(())
}

fn clean_finished(location: &Location, manifest: &Manifest, phase: Phase) -> Result<(), Error> {
    verify_stage(location, &manifest.preparation)?;
    for work in &manifest.path {
        work.cleanup()?;
    }
    let workspace = location.workspace();
    if state::identity(&workspace, true)?.is_some() {
        state::require(&workspace, Some(manifest.workspace), true)?;
        fs::remove_dir_all(&workspace)?;
    }
    let current_record = state::identity_for(&location.record, true, Some(manifest.record))?;
    if current_record.is_some() && current_record != Some(manifest.record) {
        return Err(Error::Changed(location.record.clone()));
    }
    remove_regular_if_present(&location.journal)?;
    let remove_record = match phase {
        Phase::Materialized | Phase::Applying => return Err(Error::InvalidDescriptor),
        Phase::Committed => Operation::from(manifest.operation) == Operation::Uninstall,
        Phase::RolledBack => manifest.preparation.prior_record.is_none(),
    };
    if remove_record {
        if current_record.is_some() {
            fs::remove_dir(&location.record)?;
        }
    } else {
        record_present(location, manifest)?;
    }
    for entry in std::fs::read_dir(&location.stage)? {
        let entry = entry?;
        if entry.file_name() != phase.name() && entry.file_name() != PREPARATION {
            return Err(Error::Changed(entry.path()));
        }
    }
    remove_regular_if_present(&location.stage.join(PREPARATION))?;
    // Keep the final descriptor until stage workspace, journal and record
    // cleanup have finished. The last directory deletion never removes entries.
    fs::remove_file(&location.stage.join(phase.name()))?;
    fs::remove_dir(&location.stage)?;
    Ok(())
}
