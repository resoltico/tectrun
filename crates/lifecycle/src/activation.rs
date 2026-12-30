// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use crate::{
    Failure, check_cancel,
    ownership::{Locked, present, read_installed, resolve_directory},
    release::EligibleRelease,
};
use std::path::{Path, PathBuf};
use tectrun_core::{
    lifecycle::{self, Asset, Operation, Request, Selection},
    outcome::Refusal,
    path_edit::PathRequest,
    profile::{Plan, PlanTarget, Platform},
};
use tectrun_os::{
    archive::{self, ExtractedMember},
    cancellation::Cancellation,
    download::{self, DownloadBase},
    fs, installed, path_transaction,
    probe::{self, ProbeStatus},
    scratch::Scratch,
    session,
    transaction::{self, Location, Stage},
};
use tectrun_record::record::{
    self, PathEdit, Record, RecordFile, RecordFormat, RecordProduct, RecordTarget, RecordedEngine,
    Role,
};

struct Payload<'a> {
    target: &'a PlanTarget,
    members: Vec<ExtractedMember>,
    engine: tectrun_core::grammar::Sha256,
}

fn acquire_payload<'a>(
    request: &Install<'a>,
    eligible: &EligibleRelease<'a>,
    scratch: &Scratch,
    cancellation: &Cancellation,
) -> Result<Payload<'a>, Failure> {
    let plan = request.plan;
    let executable = request.executable;
    let target = eligible.target;
    let expected = eligible.engine;
    let engine = download::hash_file(executable)?;
    if engine != expected.sha256 || fs::open_regular(executable)?.metadata()?.len() != expected.size
    {
        return Err(Failure::refusal(
            Refusal::DigestMismatch,
            executable.to_string_lossy(),
        ));
    }

    check_cancel(cancellation)?;
    let default = DownloadBase::for_release(&plan.repository, plan.product_version);
    let base = request.download_base.unwrap_or(&default);
    let archive_path = scratch.path().join("archive");
    download::fetch_verified(
        base,
        &target.target.asset,
        &archive_path,
        &target.archive_sha256,
        target.archive_size,
        0o600,
        Some(cancellation),
    )
    .map_err(|error| {
        if matches!(error, download::DownloadError::DigestMismatch) {
            Failure::refusal(Refusal::DigestMismatch, target.target.asset.clone())
        } else {
            Failure::download(error)
        }
    })?;
    let extraction = scratch.path().join("members");
    fs::create_dir(&extraction, 0o700)?;
    let members = archive::extract(&archive_path, &target.target, &extraction)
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
            return Err(Failure::ProbeMismatch {
                command: plan.product.command.clone(),
                version: plan.product_version,
                output: format!("{}\n{}", report.stdout, report.stderr),
            });
        }
    }
    check_cancel(cancellation)?;
    Ok(Payload {
        target,
        members,
        engine,
    })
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
    let engine_name = record::engine_basename(os);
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
        relpath: record::engine_relative_path(os),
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

#[derive(Clone, Copy)]
pub struct Install<'a> {
    pub plan: &'a Plan,
    pub download_base: Option<&'a DownloadBase>,
    pub modify_path: bool,
    pub requested: &'a Path,
    pub platform: Platform,
    pub executable: &'a Path,
    pub selection: Selection,
    pub require_installed: bool,
    pub replace: bool,
}

/// Install the verified release at its resolved destination.
///
/// # Errors
/// Refuses unsupported release or installation state and propagates I/O failures.
pub fn install(
    request: Install<'_>,
    cancellation: &Cancellation,
    recovered_paths: &mut Vec<PathBuf>,
) -> Result<Committed, Failure> {
    let plan = request.plan;
    let physical = resolve_directory(request.requested)?;
    let location = Location::new(physical, &plan.product.command).map_err(Failure::unexpected)?;
    let existed = present(location.install_dir())?;
    let mut locked = if existed {
        Some(Locked::acquire(
            &location,
            !request.require_installed,
            recovered_paths,
        )?)
    } else {
        None
    };
    let current = if locked.is_some() {
        read_installed(&location)?
    } else {
        None
    };
    let eligible = EligibleRelease::for_platform(plan, request.platform)?;
    admit(&request, &eligible, &location, current.as_ref())?;

    // Keep an interrupted acquisition outside the installation. An existing
    // location is serialized through the probe as well as activation.
    let parent = location
        .install_dir()
        .parent()
        .ok_or(Refusal::InvalidInstallDirectory)?;
    let scratch = Scratch::near_or_temporary(parent)?;
    let payload = acquire_payload(&request, &eligible, &scratch, cancellation)?;
    if resolve_directory(request.requested)? != location.install_dir() {
        return Err(Failure::refusal(
            Refusal::Installation(lifecycle::Refusal::OwnershipChanged),
            location.executable().to_string_lossy(),
        ));
    }
    if !existed {
        fs::create_dirs(location.install_dir(), 0o700)?;
        locked = Some(Locked::acquire(
            &location,
            !request.require_installed,
            recovered_paths,
        )?);
    }
    let mut locked = locked.ok_or_else(|| Failure::unexpected("Missing product lock."))?;
    let current = read_installed(&location)?;
    let operation = admit(&request, &eligible, &location, current.as_ref())?;
    let shared = installed::shared(&location)?;
    let modify = path_request(request.modify_path);
    if request.modify_path && !shared && current.is_none() {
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
        transaction::discard(stage).map_err(Failure::unexpected)?;
        return Err(failure);
    }
    // Acquisition has finished. Remove the scratch directory while the product
    // and its startup files are still untouched by activation.
    if let Err(error) = scratch.close() {
        transaction::discard(stage).map_err(Failure::unexpected)?;
        return Err(error.into());
    }
    let commit = execute(stage, operation, prepared, &locked, cancellation)?;
    drop(locked);
    Ok(Committed { location, commit })
}

#[derive(Debug)]
pub struct Committed {
    pub location: Location,
    pub commit: transaction::Commit,
}

fn admit(
    request: &Install<'_>,
    eligible: &EligibleRelease<'_>,
    location: &Location,
    record: Option<&Record>,
) -> Result<Operation, Failure> {
    let (observed, version) = match record {
        Some(record) => {
            let version = eligible.compare_installation(request.selection, location, record)?;
            (lifecycle::Installation::Managed, version)
        }
        None if request.require_installed => {
            return Err(Failure::refusal(
                Refusal::Installation(lifecycle::Refusal::NotInstalled),
                location.install_dir().to_string_lossy(),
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
    .map_err(|error| {
        Failure::refusal(
            Refusal::Installation(error),
            location.executable().to_string_lossy(),
        )
    })
}

/// Remove only the verified installation observed under the supplied lock.
///
/// # Errors
/// Refuses invalid or unsupported state and propagates transaction failures.
pub fn uninstall(
    location: &Location,
    record: &Record,
    mut locked: Locked,
    modify: bool,
    cancellation: &Cancellation,
) -> Result<Committed, Failure> {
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
    let commit = execute(stage, Operation::Uninstall, prepared, &locked, cancellation)?;
    drop(locked);
    Ok(Committed {
        location: location.clone(),
        commit,
    })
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
    let mut commit = transaction::execute(stage, operation, work, hooks).map_err(|error| {
        if matches!(error, transaction::Error::Cancelled)
            && let Some(signal) = cancellation.signal()
        {
            return Failure::Interrupted(signal);
        }
        if let transaction::Error::CommitUnconfirmed(cause) = error {
            return Failure::CommitUnconfirmed(*cause);
        }
        Failure::unexpected(error)
    })?;
    commit.notices.splice(..0, notices);
    Ok(commit)
}
