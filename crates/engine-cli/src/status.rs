// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_core::{lifecycle::Installation, messages::Message, outcome::Outcome};
use tectrun_lifecycle::{
    PathLocation, PathObservation, PathState, PendingPaths, ReleaseAvailability, StatusReport,
    StatusView,
};

use crate::presentation::{Failure, Presentation, display};

pub(crate) fn render(
    report: StatusReport,
    language: Option<&str>,
    presentation: &mut Presentation,
) -> Result<Outcome, Failure> {
    let directory = display(&report.directory);
    match report.view {
        StatusView::Vacant {
            installation,
            locked,
        } => {
            let message = match installation {
                Installation::Absent if locked => Message::StatusVacant { path: &directory },
                Installation::Absent => Message::StatusNoLock { path: &directory },
                Installation::Unmanaged
                | Installation::NonRegularTarget
                | Installation::UnreadableExecutable
                | Installation::Tampered
                | Installation::Managed => Message::StatusUnverifiedTarget { path: &directory },
            };
            presentation.result(message)?;
        }
        StatusView::PendingRecovery(paths) => {
            presentation.result(Message::OperationNeedsRecovery)?;
            show_pending(&paths, presentation)?;
        }
        StatusView::CommittedCleanupPending(paths) => {
            presentation.result(Message::StatusCleanupPending { path: &directory })?;
            show_pending(&paths, presentation)?;
        }
        StatusView::Installed {
            profile,
            version,
            engine,
            path,
            latest,
        } => {
            presentation.select(language, &profile.languages)?;
            presentation.announce_locale();
            presentation.result(Message::StatusInstalled {
                path: &directory,
                product: &profile.name,
                version: &version,
                engine: &engine,
            })?;
            presentation.result(Message::StatusPathEdits {
                count: u64::try_from(path.len()).map_err(Failure::unexpected)?,
            })?;
            for observation in &path {
                show_path(observation, presentation)?;
            }
            if let Some(latest) = latest {
                let latest = latest.map_err(|error| presentation.application_failure(error))?;
                presentation.result(Message::StatusLatest {
                    product: &format!("v{}", latest.product),
                    engine: &latest.engine.to_string(),
                })?;
                let message = match latest.availability {
                    ReleaseAvailability::UpdateAvailable => Message::StatusUpdateAvailable,
                    ReleaseAvailability::UpToDate => Message::StatusUpToDate,
                    ReleaseAvailability::Unavailable(error) => {
                        return Err(presentation.application_failure(error));
                    }
                };
                presentation.result(message)?;
            }
        }
    }
    Ok(Outcome::Completed)
}

fn show_pending(paths: &PendingPaths, presentation: &Presentation) -> std::io::Result<()> {
    presentation.result(Message::StatusTransactionStage {
        path: &display(&paths.stage),
    })?;
    if let Some(journal) = &paths.journal {
        presentation.result(Message::StatusTransactionJournal {
            path: &display(journal),
        })?;
    }
    Ok(())
}

fn show_path(observation: &PathObservation, presentation: &Presentation) -> std::io::Result<()> {
    let file;
    let message = match &observation.location {
        PathLocation::StartupFile(path) => {
            file = display(path);
            match observation.state {
                PathState::Present => Message::ConfiguredPathPresent { file: &file },
                PathState::Missing => Message::ConfiguredPathMissing { file: &file },
                PathState::Edited => Message::ConfiguredPathEdited { file: &file },
                PathState::Unverifiable => Message::ConfiguredPathUnverifiable { file: &file },
            }
        }
        PathLocation::WindowsUserPath => match observation.state {
            PathState::Present => Message::UserConfiguredPathPresent,
            PathState::Missing => Message::UserConfiguredPathMissing,
            PathState::Edited => Message::UserConfiguredPathEdited,
            PathState::Unverifiable => Message::UserConfiguredPathUnverifiable,
        },
    };
    presentation.result(message)
}
