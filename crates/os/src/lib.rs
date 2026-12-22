// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Operating-system adapters for installation and publication.

pub mod archive;
pub mod cancellation;
pub mod console;
pub mod download;
pub mod fs;
pub mod libc_detection;
pub mod locale;
pub mod locks;
pub mod probe;
pub mod session;
#[cfg(unix)]
pub mod startup;
#[cfg(windows)]
pub mod user_path;
