// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Acquire, launch and observe verified native child engines.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use tectrun_core::{grammar::Version, lifecycle::Selection, profile::Platform};
use tectrun_os::{
    cancellation::Cancellation,
    download::{DownloadBase, fetch_verified},
    fs::write_exclusive,
    scratch::Scratch,
    session::{ChildExit, ChildFailure, run_engine},
    transaction::Location,
};
use tectrun_record::record::Record;

use crate::{
    ChildOutcome, Failure,
    release::{EligibleRelease, ReleaseIdentity, SelectedRelease, select_release},
};

/// Typed child request. The command-line adapter supplies the native argv.
#[derive(Clone, Debug)]
pub enum ChildRequest {
    Apply {
        plan: PathBuf,
        directory: PathBuf,
        version: Version,
        selection: Selection,
        update: bool,
        replace: bool,
    },
    Uninstall {
        record: PathBuf,
    },
}

#[derive(Clone, Debug)]
pub struct ChildCommand {
    pub executable: PathBuf,
    pub request: ChildRequest,
    pub modify_path: bool,
    pub language: Option<String>,
}

pub type EncodeChild = fn(&ChildCommand, bool) -> Vec<OsString>;

pub struct RemoteInstall<'a> {
    pub source: ReleaseIdentity<'a>,
    pub update: bool,
    pub platform: Platform,
    pub version: Option<Version>,
    pub baseline: Option<&'a Record>,
    pub scratch_parent: &'a Path,
    pub location: &'a Location,
    pub language: Option<&'a str>,
    pub modify_path: bool,
    pub replace: bool,
}

#[derive(Debug)]
pub struct ChildReport {
    pub outcome: ChildOutcome,
    pub retained: Option<PathBuf>,
    pub retry: Option<ChildCommand>,
    pub diagnostic: Option<String>,
}

pub fn install(
    request: RemoteInstall<'_>,
    cancellation: &Cancellation,
    encode: EncodeChild,
) -> Result<ChildReport, Failure> {
    let SelectedRelease { plan, bytes } =
        select_release(request.source, request.version, cancellation)
            .map_err(|error| error.into_failure(request.source.id))?;
    let eligible = EligibleRelease::for_platform(&plan, request.platform)?;
    let selection = if request.version.is_some() {
        Selection::Exact
    } else {
        Selection::Latest
    };
    if let Some(record) = request.baseline {
        eligible.compare_installation(selection, request.location, record)?;
    }

    let scratch = Scratch::near_or_temporary(request.scratch_parent)?;
    let plan_file = scratch.path().join("release.plan");
    let asset = request.platform.engine_asset(plan.tectrun_version);
    let executable = scratch.path().join(&asset);
    let source = DownloadBase::for_release(request.source.repository, plan.product_version);
    fetch_verified(
        &source,
        &asset,
        &executable,
        &eligible.engine.sha256,
        eligible.engine.size,
        0o755,
        Some(cancellation),
    )
    .map_err(Failure::download)?;
    write_exclusive(&plan_file, &bytes, 0o600)?;

    let command = ChildCommand {
        executable,
        request: ChildRequest::Apply {
            plan: plan_file,
            directory: request.location.install_dir().to_owned(),
            version: plan.product_version,
            selection,
            update: request.update,
            replace: request.replace,
        },
        modify_path: request.modify_path,
        language: request.language.map(str::to_owned),
    };
    Ok(execute(scratch, command, cancellation, encode))
}

#[cfg(windows)]
pub fn remove(
    location: &Location,
    executable: &Path,
    record: &Record,
    modify_path: bool,
    language: Option<&str>,
    cancellation: &Cancellation,
    encode: EncodeChild,
) -> Result<ChildReport, Failure> {
    use tectrun_core::{outcome::Refusal, profile::Os};

    let scratch = Scratch::near(&tectrun_os::session::temporary_directory())?;
    let copy = scratch
        .path()
        .join(tectrun_record::record::engine_basename(Os::Windows));
    tectrun_os::fs::copy_exclusive(executable, &copy, 0o755)?;
    if tectrun_os::download::hash_file(&copy)?.as_str() != record.engine.sha256 {
        return Err(Failure::refusal(
            Refusal::DigestMismatch,
            copy.to_string_lossy(),
        ));
    }
    let command = ChildCommand {
        executable: copy,
        request: ChildRequest::Uninstall {
            record: location.record_dir().to_owned(),
        },
        modify_path,
        language: language.map(str::to_owned),
    };
    Ok(execute(scratch, command, cancellation, encode))
}

fn execute(
    scratch: Scratch,
    mut command: ChildCommand,
    cancellation: &Cancellation,
    encode: EncodeChild,
) -> ChildReport {
    let (mut outcome, mut diagnostic) =
        match run_engine(&command.executable, &encode(&command, true), cancellation) {
            Ok(ChildExit::Code(code)) => (
                ChildOutcome::from_code(code).unwrap_or(ChildOutcome::Unconfirmed),
                None,
            ),
            Ok(ChildExit::CancelledBeforeLaunch(signal)) => {
                (ChildOutcome::from_signal(signal), None)
            }
            Ok(ChildExit::Signal(_) | ChildExit::Unknown) => (ChildOutcome::Unconfirmed, None),
            Err(ChildFailure::Wait(error)) => (ChildOutcome::Unconfirmed, Some(error.to_string())),
            Err(ChildFailure::Launch(error)) => {
                return ChildReport {
                    outcome: ChildOutcome::PrecommitFailure,
                    retained: Some(scratch.retain()),
                    retry: Some(command),
                    diagnostic: Some(error.to_string()),
                };
            }
        };
    let retry = match outcome {
        ChildOutcome::ReplacementAvailable => {
            if let ChildRequest::Apply { replace, .. } = &mut command.request {
                *replace = true;
            }
            Some(command)
        }
        ChildOutcome::Interrupted | ChildOutcome::Terminated => Some(command),
        ChildOutcome::Committed
        | ChildOutcome::CleanupPending
        | ChildOutcome::Refused
        | ChildOutcome::PrecommitFailure
        | ChildOutcome::Unconfirmed => None,
    };
    let retained = if retry.is_some() || outcome == ChildOutcome::Unconfirmed {
        Some(scratch.retain())
    } else {
        let path = scratch.path().to_owned();
        if let Err(error) = scratch.close() {
            diagnostic = Some(error.to_string());
            if outcome == ChildOutcome::Committed {
                outcome = ChildOutcome::CleanupPending;
            }
            Some(path)
        } else {
            None
        }
    };
    ChildReport {
        outcome,
        retained,
        retry,
        diagnostic,
    }
}
