// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Mapping from command outcomes to the public engine exit status.

use std::process::ExitCode;

use tectrun_core::outcome::{Outcome, Signal};

use crate::cli::Grammar;
use tectrun_lifecycle::ChildOutcome;

#[derive(Debug)]
pub(crate) enum Status {
    Usage(Grammar),
    Operation(Outcome),
    Child(ChildOutcome),
}

impl Status {
    pub(crate) fn bootstrap_outcome(&self) -> Option<Outcome> {
        match self {
            Self::Operation(outcome) => Some(*outcome),
            Self::Child(ChildOutcome::Committed) => Some(Outcome::Committed),
            Self::Child(ChildOutcome::CleanupPending) => Some(Outcome::CommittedCleanupIncomplete),
            Self::Usage(_)
            | Self::Child(
                ChildOutcome::Refused
                | ChildOutcome::PrecommitFailure
                | ChildOutcome::Interrupted
                | ChildOutcome::Terminated
                | ChildOutcome::Unconfirmed
                | ChildOutcome::ReplacementAvailable,
            ) => None,
        }
    }

    pub(crate) fn code(self, private: bool) -> ExitCode {
        let value = match self {
            Self::Usage(_) => 2,
            Self::Operation(outcome) if private => ChildOutcome::from_operation(outcome) as u8,
            Self::Operation(Outcome::Completed | Outcome::Committed)
            | Self::Child(ChildOutcome::Committed) => 0,
            Self::Operation(Outcome::Refused(_) | Outcome::Failed | Outcome::Unconfirmed)
            | Self::Child(
                ChildOutcome::Refused
                | ChildOutcome::PrecommitFailure
                | ChildOutcome::Unconfirmed
                | ChildOutcome::ReplacementAvailable,
            ) => 1,
            Self::Operation(Outcome::CommittedCleanupIncomplete)
            | Self::Child(ChildOutcome::CleanupPending) => 3,
            Self::Operation(Outcome::Interrupted(Signal::Interrupt))
            | Self::Child(ChildOutcome::Interrupted) => 130,
            Self::Operation(Outcome::Interrupted(Signal::Terminate))
            | Self::Child(ChildOutcome::Terminated) => 143,
        };
        ExitCode::from(value)
    }
}

#[cfg(test)]
mod tests {
    use tectrun_core::outcome::Refusal;

    use super::*;

    #[test]
    fn every_outcome_has_the_declared_engine_exit_status() {
        for (status, code) in [
            (Status::Operation(Outcome::Completed), 0),
            (
                Status::Operation(Outcome::Refused(Refusal::InvalidInstallDirectory)),
                1,
            ),
            (Status::Operation(Outcome::Failed), 1),
            (Status::Operation(Outcome::Unconfirmed), 1),
            (Status::Usage(Grammar::PlanRequired), 2),
            (Status::Operation(Outcome::CommittedCleanupIncomplete), 3),
            (
                Status::Operation(Outcome::Interrupted(Signal::Interrupt)),
                130,
            ),
            (
                Status::Operation(Outcome::Interrupted(Signal::Terminate)),
                143,
            ),
        ] {
            assert_eq!(status.code(false), ExitCode::from(code));
        }
    }
}
