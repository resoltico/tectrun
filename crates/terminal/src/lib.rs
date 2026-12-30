// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native arguments, terminal streams and language preferences for command lines.

use std::{env, ffi::OsString};

pub mod console;
pub mod locale;

/// Read the native command-line arguments after the invoked program name.
pub fn arguments() -> impl Iterator<Item = OsString> {
    env::args_os().skip(1)
}

/// Obtain the optional explicit locale preference for the engine interface.
#[must_use]
pub fn language_override() -> Option<std::ffi::OsString> {
    std::env::var_os("TECTRUN_LANG").filter(|value| !value.is_empty())
}
