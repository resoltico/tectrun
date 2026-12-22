// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Private acquisition directories created on the relevant filesystem.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{fs, session};

pub struct Scratch {
    path: PathBuf,
    cleanup: bool,
}

impl Scratch {
    /// Create a private directory at the nearest existing physical ancestor.
    ///
    /// # Errors
    ///
    /// Refuses an ancestor that is inaccessible or an alias.
    pub fn near(path: &Path) -> io::Result<Self> {
        for ancestor in path.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) if metadata.is_dir() && !fs::is_alias(&metadata) => {
                    return Ok(Self {
                        path: fs::create_private_temp(ancestor, "tectrun-")?,
                        cleanup: true,
                    });
                }
                Ok(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::NotFound))
    }

    /// Create acquisition scratch near the installation when possible.
    ///
    /// # Errors
    ///
    /// If permission is denied, use the session's temporary directory. Propagate
    /// other acquisition failures or a failure to create temporary scratch there.
    pub fn near_or_temporary(path: &Path) -> io::Result<Self> {
        match Self::near(path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                Self::near(&session::temporary_directory())
            }
            result => result,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Keeps the verified files for a manual retry.
    #[must_use]
    pub fn retain(mut self) -> PathBuf {
        self.cleanup = false;
        std::mem::take(&mut self.path)
    }

    /// # Errors
    ///
    /// Reports a failure to remove or sync the private directory.
    pub fn close(mut self) -> io::Result<()> {
        self.cleanup = false;
        fs::remove_dir_all(&self.path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
