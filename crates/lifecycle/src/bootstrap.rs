// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Report disposition to the owning saved launcher, or clean its exec stage.

use std::{
    io,
    path::{Path, PathBuf},
};

use tectrun_core::outcome::Outcome;
use tectrun_os::session;

#[derive(Default)]
pub struct BootstrapFinish {
    pub outcome: Option<Outcome>,
    pub retained: Option<PathBuf>,
    pub diagnostic: Option<String>,
}

pub fn retain(executable: &Path, plan: &Path) -> io::Result<Option<PathBuf>> {
    #[cfg(unix)]
    return session::bootstrap_directory(executable, Some(plan));
    #[cfg(windows)]
    session::mark_bootstrap(executable, plan, session::BootstrapMarker::Retain)
}

/// Finish only a stage verified as belonging to this invocation.
#[must_use]
pub fn finish_bootstrap(
    plan: Option<&Path>,
    outcome: Option<Outcome>,
    keep: bool,
) -> BootstrapFinish {
    let mut result = BootstrapFinish::default();
    if keep {
        return result;
    }
    let committed = matches!(
        outcome,
        Some(Outcome::Committed | Outcome::CommittedCleanupIncomplete)
    );
    #[cfg(unix)]
    let cleanup = (|| {
        if session::variable("TECTRUN_BOOTSTRAP_DIR").is_none() {
            return Ok(());
        }
        let executable = session::executable()?;
        if let Some(directory) = session::bootstrap_directory(&executable, plan)? {
            if let Err(error) = session::clean_bootstrap(&directory) {
                result.retained = Some(directory);
                return Err(error);
            }
        }
        Ok(())
    })();
    #[cfg(windows)]
    let cleanup = if let Some(plan) = plan.filter(|_| committed) {
        session::executable().and_then(|executable| {
            session::mark_bootstrap(&executable, plan, session::BootstrapMarker::Committed)
                .map(|_| ())
        })
    } else {
        Ok(())
    };
    if let Err(error) = cleanup {
        result.diagnostic = Some(error.to_string());
        result.outcome = if committed {
            Some(Outcome::CommittedCleanupIncomplete)
        } else if outcome == Some(Outcome::Completed) {
            Some(Outcome::Failed)
        } else {
            None
        };
    }
    result
}
