// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_core::outcome::Outcome;

pub fn class(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Completed => 0,
        _ => 1,
    }
}
