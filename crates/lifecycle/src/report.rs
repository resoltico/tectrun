// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native paths and disposition facts that can outlive the product lock.

use std::path::{Path, PathBuf};

use tectrun_core::{lifecycle::Capability, path_edit::PathAdmission, profile::Os};
use tectrun_os::{
    path_transaction::{Notice, RetainedReason},
    session,
    transaction::{Commit, Location},
};

use crate::activation::Committed;

pub enum PathNotice {
    Admission(PathAdmission),
    StartupFileKept(PathBuf),
    StartupEntryChanged(PathBuf),
    DuplicateStartupEntries(PathBuf),
    UserPathRetained,
    ExplorerNotificationFailed,
}

pub struct InstalledActions {
    engine: PathBuf,
}

pub struct InstalledCommand<'a> {
    pub executable: &'a Path,
    pub action: Capability,
}

impl InstalledActions {
    #[must_use]
    pub fn engine(&self) -> &Path {
        &self.engine
    }

    #[must_use]
    pub fn commands(&self) -> [InstalledCommand<'_>; 2] {
        [Capability::Update, Capability::Uninstall].map(|action| InstalledCommand {
            executable: self.engine(),
            action,
        })
    }
}

pub enum CommitEffect {
    Installed {
        executable: PathBuf,
        actions: InstalledActions,
        command: String,
        backup: Option<PathBuf>,
    },
    Removed {
        product_name: String,
    },
}

pub struct CommitReport {
    pub directory: PathBuf,
    pub effect: CommitEffect,
    pub notices: Vec<PathNotice>,
    pub retained: Vec<PathBuf>,
    pub cleanup_error: Option<String>,
}

impl CommitReport {
    pub(crate) fn installed(report: Committed, os: Os) -> Self {
        let Committed {
            location,
            mut commit,
        } = report;
        let effect = CommitEffect::Installed {
            executable: location.executable().to_owned(),
            actions: InstalledActions {
                engine: location.installed_engine(os),
            },
            command: location.command().to_owned(),
            backup: commit.backup.take(),
        };
        Self::from_commit(location, commit, effect)
    }

    pub(crate) fn removed(report: Committed, product_name: String) -> Self {
        let Committed { location, commit } = report;
        Self::from_commit(location, commit, CommitEffect::Removed { product_name })
    }

    fn from_commit(location: Location, commit: Commit, effect: CommitEffect) -> Self {
        Self {
            directory: location.install_dir().to_owned(),
            effect,
            retained: commit.retained,
            cleanup_error: commit.cleanup.err().map(|error| format!("{error:?}")),
            notices: commit
                .notices
                .into_iter()
                .filter_map(|notice| match notice {
                    Notice::Admission(admission) => Some(PathNotice::Admission(admission)),
                    Notice::CreatedFileKept(path) => {
                        session::path_from_record(&path).map(PathNotice::StartupFileKept)
                    }
                    Notice::Retained {
                        file: Some(path),
                        reason,
                    } => session::path_from_record(&path).map(|path| match reason {
                        RetainedReason::MissingOrChanged => PathNotice::StartupEntryChanged(path),
                        RetainedReason::Duplicate => PathNotice::DuplicateStartupEntries(path),
                    }),
                    Notice::Retained { file: None, .. } => Some(PathNotice::UserPathRetained),
                    Notice::ExplorerWarning => Some(PathNotice::ExplorerNotificationFailed),
                })
                .collect(),
        }
    }
}
