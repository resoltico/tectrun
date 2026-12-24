// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Operating-system adapters for installation and publication.

pub mod archive;
pub mod cancellation;
pub mod console;
pub mod download;
pub mod fs;
pub mod host;
pub mod installed;
pub mod libc_detection;
pub mod locale;
pub mod locks;
pub mod path_transaction;
pub mod probe;
pub mod publication;
pub mod scratch;
pub mod session;
#[cfg(unix)]
pub mod startup;
pub mod transaction;
#[cfg(windows)]
pub mod user_path;
