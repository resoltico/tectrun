// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Tectrun's platform-independent installation rules.

#![no_std]

extern crate alloc;

pub mod archive;
pub mod grammar;
pub mod language;
pub mod lifecycle;
pub mod messages;
pub mod outcome;
pub mod path_edit;
pub mod profile;
