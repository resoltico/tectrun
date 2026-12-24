// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Mapping from command outcomes to the public engine exit status.

use std::process::ExitCode;

use tectrun_core::outcome::{Outcome, Signal};

use crate::cli::Grammar;

#[derive(Debug)]
pub(crate) enum Status {
    Usage(Grammar),
    Operation(Outcome),
}

impl Status {
    pub(crate) fn code(self) -> ExitCode {
        let value = match self {
            Self::Usage(_) => 2,
            Self::Operation(Outcome::Completed) => 0,
            Self::Operation(Outcome::Refused(_) | Outcome::Failed) => 1,
            Self::Operation(Outcome::CommittedCleanupIncomplete) => 3,
            Self::Operation(Outcome::Interrupted(Signal::Interrupt)) => 130,
            Self::Operation(Outcome::Interrupted(Signal::Terminate)) => 143,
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
            assert_eq!(status.code(), ExitCode::from(code));
        }
    }
}
