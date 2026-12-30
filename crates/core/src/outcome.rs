// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Outcomes visible to the installation and publishing interfaces.

use crate::lifecycle;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Signal {
    Interrupt,
    Terminate,
}

/// A precondition that prevents the requested operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Installation(lifecycle::Refusal),
    UnsupportedPlatform,
    UnsupportedTarget,
    RequestedReleaseMismatch,
    AmbientUninstall,
    InvalidInstallDirectory,
    NonlocalInstallDirectory,
    ReparsePointAncestor,
    InstallationBusy,
    InstallationLockMissing,
    InstallationNeedsRecovery,
    PathBusy,
    UnsupportedRecordFormat,
    RecordIntegrity,
    JournalIntegrity,
    SourceRepositoryMismatch,
    ReleasePlanIntegrity,
    ReleaseTagMismatch,
    InvalidDownloadBase,
    DigestMismatch,
    UnsafeArchive,
    ProbeMismatch,
    ProbeTimedOut,
}

/// The disposition after running an operation. Unexpected errors retain their
/// adapter error for diagnostics before being mapped to `Failed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Completed,
    Committed,
    Refused(Refusal),
    Failed,
    Unconfirmed,
    CommittedCleanupIncomplete,
    Interrupted(Signal),
}
