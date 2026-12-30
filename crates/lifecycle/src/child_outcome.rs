// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Versioned disposition protocol between a verified child and its parent.
//! Ordinary command exit statuses are outside this protocol.

use tectrun_core::outcome::{Outcome, Refusal, Signal};

pub const VERSION: &str = "2";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ChildOutcome {
    Committed = 64,
    CleanupPending = 65,
    Refused = 66,
    PrecommitFailure = 67,
    Interrupted = 68,
    Terminated = 69,
    Unconfirmed = 70,
    ReplacementAvailable = 71,
}

impl ChildOutcome {
    #[must_use]
    pub const fn from_code(code: i32) -> Option<Self> {
        match code {
            value if value == Self::Committed as i32 => Some(Self::Committed),
            value if value == Self::CleanupPending as i32 => Some(Self::CleanupPending),
            value if value == Self::Refused as i32 => Some(Self::Refused),
            value if value == Self::PrecommitFailure as i32 => Some(Self::PrecommitFailure),
            value if value == Self::Interrupted as i32 => Some(Self::Interrupted),
            value if value == Self::Terminated as i32 => Some(Self::Terminated),
            value if value == Self::Unconfirmed as i32 => Some(Self::Unconfirmed),
            value if value == Self::ReplacementAvailable as i32 => Some(Self::ReplacementAvailable),
            _ => None,
        }
    }

    #[must_use]
    pub const fn from_operation(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Committed => Self::Committed,
            Outcome::CommittedCleanupIncomplete => Self::CleanupPending,
            Outcome::Refused(Refusal::Installation(
                tectrun_core::lifecycle::Refusal::UnmanagedExecutable,
            )) => Self::ReplacementAvailable,
            Outcome::Refused(_) => Self::Refused,
            Outcome::Interrupted(Signal::Interrupt) => Self::Interrupted,
            Outcome::Interrupted(Signal::Terminate) => Self::Terminated,
            Outcome::Unconfirmed => Self::Unconfirmed,
            Outcome::Failed | Outcome::Completed => Self::PrecommitFailure,
        }
    }

    #[must_use]
    pub const fn from_signal(signal: Signal) -> Self {
        Self::from_operation(Outcome::Interrupted(signal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_exit_status_and_foreign_protocol_codes_do_not_confirm_a_child() {
        for status in [0, 1, 2, 3, 63, 72, 130, 143] {
            assert_eq!(ChildOutcome::from_code(status), None);
        }
        for disposition in [
            ChildOutcome::Committed,
            ChildOutcome::CleanupPending,
            ChildOutcome::Refused,
            ChildOutcome::PrecommitFailure,
            ChildOutcome::Interrupted,
            ChildOutcome::Terminated,
            ChildOutcome::Unconfirmed,
            ChildOutcome::ReplacementAvailable,
        ] {
            assert_eq!(
                ChildOutcome::from_code(disposition as i32),
                Some(disposition)
            );
        }
    }
}
