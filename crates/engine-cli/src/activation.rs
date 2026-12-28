// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use crate::{
    cli::Action,
    options::Options,
    presentation::{Failure, Presentation, display},
};
use std::{
    io,
    path::{Path, PathBuf},
};
use tectrun_core::{
    archive::Names,
    grammar::Version,
    lifecycle::{self, Asset, Operation, Request},
    messages::Message,
    outcome::{Outcome, Refusal},
    path_edit::PathRequest,
    profile::{Os, Plan, PlanTarget, Platform, Repository, select_target},
};
use tectrun_os::{
    archive::{self, ExtractedMember},
    cancellation::Cancellation,
    download::{self, DownloadBase},
    fs, host, installed, libc_detection,
    locks::{self, LockError, PathLock, ProductLock},
    path_transaction,
    probe::{self, ProbeStatus},
    scratch::Scratch,
    session,
    transaction::{self, Location, Stage},
};
use tectrun_record::record::{
    self, PathEdit, Record, RecordFile, RecordFormat, RecordProduct, RecordTarget, RecordedEngine,
    Role,
};

pub(crate) struct Locked {
    _product: ProductLock,
    path: Option<PathLock>,
}

impl Locked {
    pub(crate) fn acquire(
        location: &Location,
        presentation: &Presentation,
    ) -> Result<Self, Failure> {
        // The original installer may use the same path for a different lock.
        if let Some(format) = installed::legacy_record(location).map_err(Failure::unexpected)? {
            return Err(Failure::refusal(Refusal::LegacyRecord, format));
        }
        let product = locks::acquire_product_lock(location.install_dir(), location.command())
            .map_err(product_lock_error)?;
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
            report_retained(&commit, presentation);
            commit
                .cleanup
                .map_err(|error| Failure::Cleanup(format!("{error:?}")))?;
        }
        Ok(locked)
    }

    fn lock_path(&mut self) -> Result<(), Failure> {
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

pub(crate) fn inspect_lock(location: &Location) -> Result<ProductLock, Failure> {
    locks::acquire_existing_product_lock(location.install_dir(), location.command()).map_err(
        |error| {
            if matches!(&error, LockError::Io(cause) if cause.kind() == io::ErrorKind::NotFound) {
                Failure::from(Refusal::InstallationLockMissing)
            } else {
                product_lock_error(error)
            }
        },
    )
}

fn product_lock_error(error: LockError) -> Failure {
    match error {
        LockError::Busy => Failure::from(Refusal::InstallationBusy),
        LockError::InvalidCommand | LockError::UserStateUnavailable | LockError::Io(_) => {
            Failure::unexpected(error)
        }
    }
}

fn journal_error(error: transaction::Error) -> Failure {
    Failure::refusal(Refusal::JournalIntegrity, format!("{error:?}"))
}

pub(crate) fn read_installed(location: &Location) -> Result<Option<Record>, Failure> {
    installed::load(location).map_err(|error| match error {
        installed::Error::Legacy(format) => Failure::refusal(Refusal::LegacyRecord, format),
        installed::Error::Invalid(record::RecordError::UnsupportedFormat) => {
            Failure::refusal(Refusal::UnsupportedRecordFormat, "unknown")
        }
        installed::Error::Invalid(_) | installed::Error::Inventory(_) | installed::Error::Io(_) => {
            Failure::refusal(Refusal::RecordIntegrity, format!("{error:?}"))
        }
    })
}

pub(crate) fn resolve_directory(path: &Path) -> Result<PathBuf, Failure> {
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
        Failure::refusal(kind, display(path))
    })
}

pub(crate) fn present(directory: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) => Ok(metadata.is_dir() && !fs::is_alias(&metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn check_owner(
    location: &Location,
    record: &Record,
    plan: Option<&Plan>,
) -> Result<(), Failure> {
    let physical = session::path_to_record(location.install_dir());
    if physical != record.install_dir || record.product.command != location.command() {
        return Err(Failure::refusal(
            Refusal::RecordIntegrity,
            display(location.record_dir()),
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

struct Payload<'a> {
    target: &'a PlanTarget,
    members: Vec<ExtractedMember>,
    engine: tectrun_core::grammar::Sha256,
}

fn acquire_payload<'a>(
    request: &Install<'a>,
    scratch: &Scratch,
    names: Names,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Payload<'a>, Failure> {
    let plan = request.plan;
    let platform = request.platform;
    let executable = request.executable;
    let system = format!("{} {}", platform.os.name(), platform.arch.name());
    let target = select_target(&plan.targets, platform, libc_detection::host_libc()?)
        .map_err(|_| Failure::refusal(Refusal::UnsupportedTarget, system.clone()))?;
    let engine = download::hash_file(executable)?;
    let expected = plan
        .engines
        .iter()
        .find(|row| row.platform == platform)
        .ok_or_else(|| Failure::refusal(Refusal::UnsupportedPlatform, system))?;
    if engine != expected.sha256 {
        return Err(Failure::refusal(
            Refusal::DigestMismatch,
            display(executable),
        ));
    }

    check_cancel(cancellation)?;
    let default = DownloadBase::for_release(&plan.repository, plan.product_version);
    let base = request.options.download_base.as_ref().unwrap_or(&default);
    let archive_path = scratch.path().join("archive");
    download::fetch_verified(
        base,
        &target.target.asset,
        &archive_path,
        &target.archive_sha256,
        0o600,
        Some(cancellation),
    )
    .map_err(|error| {
        if matches!(error, download::DownloadError::DigestMismatch) {
            Failure::refusal(Refusal::DigestMismatch, target.target.asset.clone())
        } else {
            presentation.download_failure(error)
        }
    })?;
    let extraction = scratch.path().join("members");
    fs::create_dir(&extraction, 0o700)?;
    let members = archive::extract(&archive_path, &target.target, &extraction, names)
        .map_err(|error| Failure::refusal(Refusal::UnsafeArchive, format!("{error:?}")))?;
    let program = extraction.join(&target.target.executable);
    let report = probe::run(
        &program,
        &plan.product.command,
        plan.product_version,
        || cancellation.signal().is_some(),
    )?;
    match report.status {
        ProbeStatus::Match => {}
        ProbeStatus::TimedOut => return Err(Refusal::ProbeTimedOut.into()),
        ProbeStatus::Cancelled => check_cancel(cancellation)?,
        ProbeStatus::Mismatch | ProbeStatus::Failed => {
            presentation.diagnostic(Message::ExpectedTheDownloadedProgramToReport {
                command_name: &plan.product.command,
                version: &plan.product_version.to_string(),
            })?;
            return Err(Failure::refusal(
                Refusal::ProbeMismatch,
                format!("{}\n{}", report.stdout, report.stderr),
            ));
        }
    }
    check_cancel(cancellation)?;
    Ok(Payload {
        target,
        members,
        engine,
    })
}

pub(crate) fn check_cancel(cancellation: &Cancellation) -> Result<(), Failure> {
    cancellation
        .signal()
        .map_or(Ok(()), |signal| Err(Failure::Interrupted(signal)))
}

fn stage_payload(
    stage: &Stage,
    payload: &Payload<'_>,
    plan: &Plan,
    location: &Location,
    executable: &Path,
    created_dir: bool,
    path_edits: Vec<PathEdit>,
) -> Result<(), Failure> {
    let legal = stage.candidate(Asset::LegalFiles);
    let engine = stage.candidate(Asset::Engine);
    fs::create_dir(&legal, 0o700)?;
    fs::create_dir(&engine, 0o700)?;
    let os = payload.target.target.key.platform.os;
    let engine_name = engine_name(os);
    let mut files = Vec::new();
    for member in &payload.members {
        let (destination, relpath, role, mode) = match member.role {
            archive::Role::Executable => (
                stage.candidate(Asset::Executable),
                plan.product.executable_name(os),
                Role::Executable,
                0o755,
            ),
            archive::Role::Legal => {
                let name = member
                    .path
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .ok_or_else(|| Failure::from(Refusal::UnsafeArchive))?;
                (
                    legal.join(name),
                    format!("{}/{name}", record::LEGAL_DIRECTORY),
                    Role::Legal,
                    0o644,
                )
            }
        };
        fs::copy_exclusive(&member.path, &destination, mode)?;
        files.push(RecordFile {
            relpath,
            sha256: member.sha256.as_str().into(),
            role,
        });
    }
    fs::copy_exclusive(executable, &engine.join(engine_name), 0o755)?;
    files.push(RecordFile {
        relpath: format!("{}/{engine_name}", record::ENGINE_DIRECTORY),
        sha256: payload.engine.as_str().into(),
        role: Role::Engine,
    });
    let json = tectrun_plan::encode_json(plan).map_err(Failure::unexpected)?;
    let key = payload.target.target.key;
    let record = Record {
        format: RecordFormat::V1,
        product: RecordProduct {
            id: plan.product.id.clone(),
            command: plan.product.command.clone(),
            environment_prefix: plan.product.environment_prefix.clone(),
            name: plan.product.name.clone(),
            repository: format!("{}/{}", plan.repository.owner, plan.repository.name),
            languages: plan
                .languages
                .iter()
                .map(|language| language.tag().into())
                .collect(),
        },
        install_dir: session::path_to_record(location.install_dir()),
        target: RecordTarget {
            os: os.name().into(),
            arch: key.platform.arch.name().into(),
            libc: key.libc.map(|libc| libc.name().into()),
        },
        version: format!("v{}", plan.product_version),
        files,
        path_edits,
        created_dir,
        engine: RecordedEngine {
            version: plan.tectrun_version.to_string(),
            sha256: payload.engine.as_str().into(),
        },
        plan_sha256: record::digest(&json),
    };
    let encoded = record::encode(&record).map_err(Failure::unexpected)?;
    fs::write_exclusive(&stage.candidate(Asset::Record), &encoded.json, 0o600)?;
    fs::write_exclusive(
        &stage.candidate(Asset::RecordDigest),
        &encoded.sha256,
        0o600,
    )?;
    Ok(())
}

pub(crate) const fn engine_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "tectrun-engine.exe",
        Os::Macos | Os::Linux => "tectrun-engine",
    }
}

pub(crate) struct Install<'a> {
    pub(crate) plan: &'a Plan,
    pub(crate) options: &'a Options,
    pub(crate) requested: &'a Path,
    pub(crate) platform: Platform,
    pub(crate) executable: &'a Path,
    pub(crate) action: Action,
    pub(crate) replace: bool,
}

pub(crate) fn install(
    request: Install<'_>,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    let plan = request.plan;
    let physical = resolve_directory(request.requested)?;
    let location = Location::new(physical, &plan.product.command).map_err(Failure::unexpected)?;
    let existed = present(location.install_dir())?;
    let mut locked = if existed {
        Some(Locked::acquire(&location, presentation)?)
    } else {
        None
    };
    if existed || request.action == Action::Update {
        let current = read_installed(&location)?;
        admit(&request, &location, current.as_ref())?;
    }
    // Keep an acquisition interrupted before the journal outside the install
    // directory, so an orphan cannot affect future PATH sharing decisions.
    let parent = location
        .install_dir()
        .parent()
        .ok_or(Refusal::InvalidInstallDirectory)?;
    let scratch = Scratch::near_or_temporary(parent)?;
    let lock_path = location.lock_path();
    let names = host::archive_names(
        scratch.path(),
        locked
            .as_ref()
            .map(|locked| (&locked._product, lock_path.as_path())),
    )?;
    let payload = acquire_payload(&request, &scratch, names, cancellation, presentation)?;
    if resolve_directory(request.requested)? != location.install_dir() {
        return Err(Failure::refusal(
            Refusal::Installation(lifecycle::Refusal::OwnershipChanged),
            display(location.executable()),
        ));
    }
    if !existed {
        fs::create_dirs(location.install_dir(), 0o700)?;
        locked = Some(Locked::acquire(&location, presentation)?);
    }
    let mut locked = locked.ok_or_else(|| Failure::unexpected("Missing product lock."))?;
    let current = read_installed(&location)?;
    let operation = admit(&request, &location, current.as_ref())?;
    let shared = installed::shared(&location)?;
    let modify = path_request(request.options.modify_path);
    if request.options.modify_path && !shared && current.is_none() {
        locked.lock_path()?;
    }
    let prepared = path_transaction::prepare_install(
        location.install_dir(),
        &plan.product.id,
        &plan.product.command,
        current.as_ref().map(|record| record.path_edits.as_slice()),
        modify,
        shared,
    )
    .map_err(Failure::unexpected)?;
    let stage = transaction::prepare(&location).map_err(Failure::unexpected)?;
    let created_dir = current
        .as_ref()
        .map_or(!existed, |record| record.created_dir);
    if let Err(failure) = stage_payload(
        &stage,
        &payload,
        plan,
        &location,
        request.executable,
        created_dir,
        prepared.edits.clone(),
    ) {
        if let Err(cleanup) = transaction::discard(stage) {
            presentation.diagnostic(Message::OperationFailed {
                detail: &format!("{cleanup:?}"),
            })?;
        }
        return Err(failure);
    }
    // Acquisition has finished. Remove the scratch directory while the product
    // and its startup files are still untouched by activation.
    if let Err(error) = scratch.close() {
        transaction::discard(stage).map_err(Failure::unexpected)?;
        return Err(error.into());
    }
    let commit = execute(
        stage,
        operation,
        prepared,
        &locked,
        cancellation,
        presentation,
    )?;
    let status = report_cleanup(commit.cleanup, false, &location, presentation);
    presentation
        .result(Message::InstalledAt {
            binary: &display(location.executable()),
        })
        .map_err(|error| Failure::result_after_commit(error, status))?;
    if let Some(backup) = commit.backup {
        presentation
            .result(Message::KeepTheOriginalExecutableAt {
                command_name: location.command(),
                recovery: &display(&backup),
            })
            .map_err(|error| Failure::result_after_commit(error, status))?;
    }
    Ok(status)
}

fn admit(
    request: &Install<'_>,
    location: &Location,
    record: Option<&Record>,
) -> Result<Operation, Failure> {
    let (observed, version) = match record {
        Some(record) => {
            check_owner(location, record, Some(request.plan))?;
            let installed = Version::parse_tag(&record.version).map_err(Failure::unexpected)?;
            (
                lifecycle::Installation::Managed,
                request.plan.product_version.cmp(&installed),
            )
        }
        None if request.action == Action::Update => {
            return Err(Failure::refusal(
                Refusal::Installation(lifecycle::Refusal::NotInstalled),
                display(location.install_dir()),
            ));
        }
        None => (installed::unmanaged(location)?, std::cmp::Ordering::Equal),
    };
    lifecycle::classify(
        observed,
        Request::Install {
            version,
            replace_unmanaged: request.replace,
        },
    )
    .map_err(|error| Failure::refusal(Refusal::Installation(error), display(location.executable())))
}

pub(crate) fn uninstall(
    location: &Location,
    record: &Record,
    mut locked: Locked,
    modify: bool,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    let shared = installed::shared(location)?;
    if modify && !shared && !record.path_edits.is_empty() {
        locked.lock_path()?;
    }
    let prepared = path_transaction::prepare_uninstall(
        location.install_dir(),
        &record.product.id,
        &record.product.command,
        &record.path_edits,
        path_request(modify),
        shared,
    )
    .map_err(Failure::unexpected)?;
    let stage = transaction::prepare(location).map_err(Failure::unexpected)?;
    let commit = execute(
        stage,
        Operation::Uninstall,
        prepared,
        &locked,
        cancellation,
        presentation,
    )?;
    let status = report_cleanup(commit.cleanup, true, location, presentation);
    presentation
        .result(Message::HasBeenUninstalled {
            name: &record.product.name,
        })
        .map_err(|error| Failure::result_after_commit(error, status))?;
    Ok(status)
}

fn path_request(modify: bool) -> PathRequest {
    if modify {
        PathRequest::Modify
    } else {
        PathRequest::Keep
    }
}

fn execute(
    stage: Stage,
    operation: Operation,
    prepared: path_transaction::Prepared,
    locked: &Locked,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<transaction::Commit, Failure> {
    let (work, _, notices) = prepared.into_parts();
    let mut fault = |sequence, phase| {
        tectrun_os::session::inject_fault(sequence, phase == transaction::FaultPhase::After);
    };
    let hooks = transaction::Hooks {
        fault: &mut fault,
        cancelled: &|| cancellation.signal().is_some(),
        path_lock: locked.path.as_ref(),
    };
    let commit = transaction::execute(stage, operation, work, hooks).map_err(|error| {
        if matches!(error, transaction::Error::Cancelled)
            && let Some(signal) = cancellation.signal()
        {
            return Failure::Interrupted(signal);
        }
        Failure::unexpected(error)
    })?;
    for notice in notices.iter().chain(&commit.notices) {
        let _ = presentation.notice(notice);
    }
    report_retained(&commit, presentation);
    Ok(commit)
}

fn report_retained(commit: &transaction::Commit, presentation: &Presentation) {
    for path in &commit.retained {
        let _ = presentation.diagnostic(Message::TemporaryFilesRetained {
            path: &display(path),
        });
    }
}

fn report_cleanup(
    cleanup: Result<(), transaction::Error>,
    removal: bool,
    location: &Location,
    presentation: &Presentation,
) -> Outcome {
    match cleanup {
        Ok(()) => Outcome::Completed,
        Err(error) => {
            let path = display(location.install_dir());
            let _ = if removal {
                presentation
                    .diagnostic(Message::UninstallCommittedCleanupIncomplete { path: &path })
            } else {
                presentation.diagnostic(Message::InstallActiveCleanupIncomplete { path: &path })
            };
            let _ = presentation.diagnostic(Message::CleanupPathDetail {
                path: &path,
                detail: &format!("{error:?}"),
            });
            Outcome::CommittedCleanupIncomplete
        }
    }
}
