// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Private application boundary for validating and preparing a publisher bundle.

mod bootstrap;
mod builder;
mod profile;
mod release_metadata;

use std::path::PathBuf;
use tectrun_core::grammar::{Revision, Version};

pub use builder::{Error, Publisher};
pub use profile::Error as ProfileError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Build,
    Verify,
}

#[derive(Debug)]
pub struct Request {
    pub action: Action,
    pub profile: PathBuf,
    pub version: Version,
    pub revision: Revision,
    pub archives: PathBuf,
    pub output: PathBuf,
    pub engines: Option<PathBuf>,
}
