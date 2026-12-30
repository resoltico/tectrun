// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Private application boundary for installation operations.

mod activation;
mod bootstrap;
pub mod child_outcome;
mod handoff;
mod invocation;
mod options;
mod ownership;
mod release;
mod report;
mod status;
mod status_report;

pub use bootstrap::{BootstrapFinish, finish_bootstrap};
pub use child_outcome::ChildOutcome;
pub use handoff::{ChildCommand, ChildReport, ChildRequest, EncodeChild};
pub use invocation::{
    Execution, Invocation, InvocationOrigin, Operation, Profile, Request, Retry, Source,
};
pub use report::{CommitEffect, CommitReport, InstalledActions, InstalledCommand, PathNotice};
pub use status_report::{
    OnlineRelease, PendingPaths, ReleaseAvailability, StatusReport, StatusView,
};
pub use tectrun_os::path_transaction::{PathLocation, PathObservation, PathState};

use std::io;

use tectrun_core::outcome::{Refusal, Signal};
use tectrun_os::{cancellation::Cancellation, download::DownloadError, transaction};

#[derive(Debug)]
pub enum Failure {
    Refusal(Refusal, String),
    Unexpected(String),
    InstalledEngineRequired,
    InapplicableReplacement,
    TransferInterrupted {
        signal: Signal,
        cleanup: String,
    },
    PriorCleanup(transaction::Error),
    CommitUnconfirmed(transaction::Error),
    ProbeMismatch {
        command: String,
        version: tectrun_core::grammar::Version,
        output: String,
    },
    Interrupted(Signal),
}

impl Failure {
    pub(crate) fn download(error: DownloadError) -> Self {
        if let Some(signal) = error.interruption() {
            if matches!(error, DownloadError::Cleanup { .. }) {
                return Self::TransferInterrupted {
                    signal,
                    cleanup: format!("{error:?}"),
                };
            }
            return Self::Interrupted(signal);
        }
        Self::unexpected(error)
    }

    pub fn unexpected(error: impl std::fmt::Debug) -> Self {
        Self::Unexpected(format!("{error:?}"))
    }

    pub fn refusal(kind: Refusal, detail: impl Into<String>) -> Self {
        Self::Refusal(kind, detail.into())
    }
}

impl From<Refusal> for Failure {
    fn from(kind: Refusal) -> Self {
        Self::refusal(kind, String::new())
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Unexpected(error.to_string())
    }
}

/// # Errors
/// Returns the interruption observed by the cancellation adapter.
pub fn check_cancel(cancellation: &Cancellation) -> Result<(), Failure> {
    cancellation
        .signal()
        .map_or(Ok(()), |signal| Err(Failure::Interrupted(signal)))
}
