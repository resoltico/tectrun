// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native PATH preimages and journal-replayable changes. The transaction
//! runner holds the PATH lock whenever it calls this module.

use std::{io, path::Path};

use serde::{Deserialize, Serialize};
use tectrun_core::path_edit::{PathAdmission, PathRequest};
use tectrun_record::record::{NativePath, PathEdit};

#[cfg(unix)]
#[path = "path_transaction/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "path_transaction/windows.rs"]
mod platform;

#[derive(Debug)]
pub enum Error {
    InvalidDescriptor,
    Changed,
    MissingHome,
    #[cfg(unix)]
    Startup(crate::startup::Error),
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(unix)]
impl From<crate::startup::Error> for Error {
    fn from(error: crate::startup::Error) -> Self {
        Self::Startup(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetainedReason {
    MissingOrChanged,
    Duplicate,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Notice {
    Admission(PathAdmission),
    Retained {
        file: Option<NativePath>,
        reason: RetainedReason,
    },
    CreatedFileKept(NativePath),
    ExplorerWarning,
}

const MAX_OBSERVED_PATH_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathLocation {
    StartupFile(std::path::PathBuf),
    WindowsUserPath,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathState {
    Present,
    Missing,
    Edited,
    Unverifiable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathObservation {
    pub location: PathLocation,
    pub state: PathState,
}

/// Observe each recorded edit without staging a rewrite or querying the PATH
/// of the calling process. Report unreadable or moving configuration as
/// unverifiable while preserving the installation observation.
#[must_use]
pub fn observe_recorded(
    install_dir: &Path,
    product: &str,
    command: &str,
    edits: &[PathEdit],
) -> Vec<PathObservation> {
    platform::observe_recorded(install_dir, product, command, edits)
}

/// The exact native before/after pair for one journal step. A descriptor is
/// bound to the operation ID derived from the durable stage manifest.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "platform",
    content = "work",
    rename_all = "kebab-case",
    deny_unknown_fields
)]
pub enum PathWork {
    #[cfg(unix)]
    Unix(platform::Work),
    #[cfg(windows)]
    Windows(platform::Work),
}

impl PathWork {
    /// Applies a staged edit under the PATH lock. An already-applied edit is
    /// accepted when the observed state is the exact postimage.
    /// # Errors
    /// Refuses unverified locators, identities and contents, or reports I/O failure.
    pub fn apply(&self) -> Result<Option<Notice>, Error> {
        match self {
            #[cfg(unix)]
            Self::Unix(work) => work.apply(),
            #[cfg(windows)]
            Self::Windows(work) => work.apply(),
        }
    }

    /// Restores an edit under the PATH lock after a rollback decision. A
    /// durable intent may describe an unapplied or already-restored step.
    /// # Errors
    /// Refuses an unrelated or ambiguous edit and preserves the observed bytes.
    pub fn restore(&self) -> Result<Option<Notice>, Error> {
        match self {
            #[cfg(unix)]
            Self::Unix(work) => work.restore(),
            #[cfg(windows)]
            Self::Windows(work) => work.restore(),
        }
    }

    /// Discards remaining owned staging files after transaction convergence.
    /// # Errors
    /// Leaves unrelated entries alone and reports errors removing owned entries.
    pub fn cleanup(&self) -> Result<(), Error> {
        match self {
            #[cfg(unix)]
            Self::Unix(work) => work.cleanup(),
            #[cfg(windows)]
            Self::Windows(_) => Ok(()),
        }
    }
}

/// Prepared edits and their future installation-record ownership.
#[derive(Debug, Default)]
pub struct Prepared {
    pub work: Vec<PathWork>,
    pub edits: Vec<PathEdit>,
    pub notices: Vec<Notice>,
}

impl Prepared {
    fn unchanged(edits: &[PathEdit], admission: Option<PathAdmission>) -> Self {
        Self {
            work: Vec::new(),
            edits: edits.to_vec(),
            notices: admission.into_iter().map(Notice::Admission).collect(),
        }
    }

    /// Transfers staging ownership to the transaction runner.
    #[must_use]
    pub fn into_parts(mut self) -> (Vec<PathWork>, Vec<PathEdit>, Vec<Notice>) {
        (
            std::mem::take(&mut self.work),
            std::mem::take(&mut self.edits),
            std::mem::take(&mut self.notices),
        )
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        for work in &self.work {
            let _ = work.cleanup();
        }
    }
}

/// Prepares native PATH work for an installation. `existing` distinguishes a
/// managed installation with an empty ownership list from a fresh install.
/// # Errors
/// Refuses inaccessible or changed configuration and reports staging failures.
pub fn prepare_install(
    install_dir: &Path,
    product: &str,
    command: &str,
    existing: Option<&[PathEdit]>,
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    platform::prepare_install(install_dir, product, command, existing, request, shared)
}

/// Prepares removal of uniquely identifiable owned entries. Changes are
/// staged before the uninstall's first intent is written.
/// # Errors
/// Refuses an invalid descriptor and propagates staging failures.
pub fn prepare_uninstall(
    install_dir: &Path,
    product: &str,
    command: &str,
    edits: &[PathEdit],
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    platform::prepare_uninstall(install_dir, product, command, edits, request, shared)
}
