// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self as stdfs, Metadata},
    io,
    os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tectrun_core::path_edit::{
    self, Append, EntryPresence, PathAdmission, PathRequest, Removal, StartupInputs,
};
use tectrun_record::record::{FileIdentity, NativePath, PathEdit, digest};

use super::{
    Error, MAX_OBSERVED_PATH_BYTES, Notice, PathLocation, PathObservation, PathState, PathWork,
    Prepared, RetainedReason,
};
use crate::{
    fs, session,
    startup::{self, Image, Snapshot, Staged},
};

const STAGE_PREFIX: &[u8] = b"tectrun-path-";
const PREIMAGE: &str = "before";
const POSTIMAGE: &str = "startup";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    logical: NativePath,
    physical: NativePath,
    stage: NativePath,
    stage_identity: FileIdentity,
    before: Option<ImageSeal>,
    after: ImageSeal,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ImageSeal {
    identity: FileIdentity,
    mode: u32,
    sha256: String,
}

impl ImageSeal {
    fn capture(image: &Image) -> Self {
        Self {
            identity: image.durable,
            mode: image.mode,
            sha256: digest(&image.bytes),
        }
    }

    fn matches(&self, image: &Image) -> bool {
        image.matches_identity(self.identity)
            && self.mode == image.mode
            && self.sha256 == digest(&image.bytes)
    }
}

fn metadata_identity(metadata: &Metadata) -> fs::FileIdentity {
    fs::FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

fn observe_raw(path: &Path) -> Result<Option<Image>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !fs::is_alias(&metadata) => {
            let snapshot = startup::observe(path)?;
            if snapshot.physical != path
                || snapshot
                    .image
                    .as_ref()
                    .is_none_or(|image| image.identity != metadata_identity(&metadata))
            {
                return Err(Error::Changed);
            }
            Ok(snapshot.image)
        }
        Ok(_) => Err(Error::Changed),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Work {
    fn stage(logical: &Path, snapshot: &Snapshot, bytes: &[u8]) -> Result<Self, Error> {
        let staged = startup::stage(snapshot, bytes)?;
        let result = Self::seal(logical, snapshot, &staged, bytes);
        if result.is_err() {
            // No target was changed, and we just created this private directory.
            let _ = fs::remove_dir_all(&staged.directory);
        }
        result
    }

    fn seal(
        logical: &Path,
        snapshot: &Snapshot,
        staged: &Staged,
        bytes: &[u8],
    ) -> Result<Self, Error> {
        let before = snapshot.image.as_ref().map(ImageSeal::capture);
        let after = ImageSeal {
            identity: staged.identity,
            mode: before.as_ref().map_or(0o600, |image| image.mode),
            sha256: digest(bytes),
        };
        if let Some(before) = &before {
            // Unix hard_link does not follow a symlink at the source leaf.
            // Verify the identity and regular contents of the resulting link
            // before it can enter the durable descriptor.
            let retained = staged.directory.join(PREIMAGE);
            stdfs::hard_link(&snapshot.physical, &retained)?;
            if observe_raw(&retained)?.is_none_or(|image| !before.matches(&image)) {
                return Err(Error::Changed);
            }
            let preimage = fs::open_regular(&retained)?;
            if fs::durable_file_identity(&preimage, Some(before.identity))? != before.identity {
                return Err(Error::Changed);
            }
            // The user may have edited the old startup file without flushing
            // it. A durable link alone does not make that inode's bytes durable.
            fs::sync_file(&preimage)?;
            fs::sync_directory(&staged.directory)?;
        }
        if snapshot != &startup::observe(logical)? {
            return Err(Error::Changed);
        }
        Ok(Self {
            logical: session::path_to_record(logical),
            physical: session::path_to_record(&snapshot.physical),
            stage: session::path_to_record(&staged.directory),
            stage_identity: fs::durable_identity(&staged.directory, None)?,
            before,
            after,
        })
    }

    fn paths(&self) -> Result<(PathBuf, PathBuf, PathBuf), Error> {
        let logical = session::path_from_record(&self.logical).ok_or(Error::InvalidDescriptor)?;
        let physical = session::path_from_record(&self.physical).ok_or(Error::InvalidDescriptor)?;
        let stage = session::path_from_record(&self.stage).ok_or(Error::InvalidDescriptor)?;
        let stage_parent = stage.parent().ok_or(Error::InvalidDescriptor)?;
        let valid_stage = stage
            .file_name()
            .and_then(|leaf| leaf.as_bytes().strip_prefix(STAGE_PREFIX))
            .is_some_and(|suffix| {
                suffix.len() == 32
                    && suffix
                        .iter()
                        .all(|byte| matches!(*byte, b'0'..=b'9' | b'a'..=b'f'))
            });
        if !logical.is_absolute()
            || !absolute_native_path(&physical)
            || !absolute_native_path(&stage)
            || !valid_stage
            || !physical.starts_with(stage_parent)
            || physical.starts_with(&stage)
        {
            return Err(Error::InvalidDescriptor);
        }
        Ok((logical, physical, stage))
    }

    fn check_stage(&self, stage: &Path) -> Result<bool, Error> {
        match fs::symlink_metadata(stage) {
            Ok(metadata)
                if metadata.is_dir()
                    && !fs::is_alias(&metadata)
                    && fs::durable_identity(stage, Some(self.stage_identity))?
                        == self.stage_identity =>
            {
                if stdfs::canonicalize(stage)? != stage {
                    return Err(Error::Changed);
                }
                Ok(true)
            }
            Ok(_) => Err(Error::Changed),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn before_matches(&self, image: Option<&Image>) -> bool {
        match (&self.before, image) {
            (None, None) => true,
            (Some(before), Some(image)) => before.matches(image),
            _ => false,
        }
    }

    pub(super) fn apply(&self) -> Result<Option<Notice>, Error> {
        let (logical, physical, stage) = self.paths()?;
        let before = startup::observe(&logical)?;
        if before.physical != physical {
            return Err(Error::Changed);
        }
        if before
            .image
            .as_ref()
            .is_some_and(|image| self.after.matches(image))
        {
            return Ok(None);
        }
        if !self.before_matches(before.image.as_ref()) || !self.check_stage(&stage)? {
            return Err(Error::Changed);
        }
        let file = stage.join(POSTIMAGE);
        if observe_raw(&file)?.is_none_or(|image| !self.after.matches(&image)) {
            return Err(Error::Changed);
        }
        if let Some(known) = &self.before
            && observe_raw(&stage.join(PREIMAGE))?.is_none_or(|image| !known.matches(&image))
        {
            return Err(Error::Changed);
        }
        startup::apply(
            &logical,
            &before,
            &Staged {
                directory: stage,
                file,
                identity: self.after.identity,
            },
        )?;
        Ok(None)
    }

    pub(super) fn restore(&self) -> Result<Option<Notice>, Error> {
        let (logical, physical, stage) = self.paths()?;
        let current = startup::observe(&logical)?;
        if current.physical != physical {
            return Err(Error::Changed);
        }
        if self.before_matches(current.image.as_ref()) {
            return Ok(None);
        }
        if current
            .image
            .as_ref()
            .is_none_or(|image| !self.after.matches(image))
            || !self.check_stage(&stage)?
        {
            return Err(Error::Changed);
        }
        if let Some(before) = &self.before {
            let retained = stage.join(PREIMAGE);
            if observe_raw(&retained)?.is_none_or(|image| !before.matches(&image)) {
                return Err(Error::Changed);
            }
            startup::apply(
                &logical,
                &current,
                &Staged {
                    directory: stage,
                    file: retained,
                    identity: before.identity,
                },
            )?;
        } else {
            if startup::observe(&logical)? != current {
                return Err(Error::Changed);
            }
            fs::remove_file(&physical)?;
        }
        Ok(None)
    }

    pub(super) fn cleanup(&self) -> Result<(), Error> {
        let (_, _, stage) = self.paths()?;
        if !self.check_stage(&stage)? {
            return Ok(());
        }
        for (name, seal) in [
            (PREIMAGE, self.before.as_ref()),
            (POSTIMAGE, Some(&self.after)),
        ] {
            let path = stage.join(name);
            match fs::symlink_metadata(&path) {
                // Cleanup only owns this stage name and inode. The active
                // startup name may still link the same inode and contain
                // user edits, which are unaffected by unlinking this name.
                Ok(metadata)
                    if metadata.is_file()
                        && !fs::is_alias(&metadata)
                        && match seal {
                            Some(seal) => {
                                fs::durable_identity(&path, Some(seal.identity))? == seal.identity
                            }
                            None => false,
                        } =>
                {
                    fs::remove_file(&path)?;
                }
                Ok(_) => return Err(Error::Changed),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        fs::remove_dir(&stage)?;
        Ok(())
    }
}

fn absolute_native_path(path: &Path) -> bool {
    path.as_os_str()
        .as_bytes()
        .strip_prefix(b"/")
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest.split(|byte| *byte == b'/').all(|part| {
                    !matches!(part, b"" | b"." | b"..")
                        && !part.iter().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
                })
        })
}

pub(super) fn prepare_install(
    install_dir: &Path,
    product: &str,
    command: &str,
    existing: Option<&[PathEdit]>,
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    let directory = install_dir.as_os_str().as_bytes();
    let current_path = session::variable("PATH");
    let already_present = current_path
        .as_deref()
        .is_some_and(|value| path_edit::unix_path_contains(value.as_bytes(), directory));
    let admission = path_edit::path_admission(
        request,
        path_edit::can_edit_unix_path(directory),
        shared,
        already_present,
    );
    if existing.is_some() || admission != PathAdmission::Edit {
        return Ok(Prepared::unchanged(
            existing.unwrap_or_default(),
            (admission != PathAdmission::Edit).then_some(admission),
        ));
    }
    let home = session::variable("HOME").ok_or(Error::MissingHome)?;
    let shell = session::variable("SHELL").unwrap_or_default();
    let zdotdir = session::variable("ZDOTDIR");
    let config_home = session::variable("XDG_CONFIG_HOME");
    prepare_startup_files(
        directory,
        product,
        &StartupInputs {
            home: home.as_bytes(),
            shell: shell.as_bytes(),
            zdotdir: zdotdir.as_deref().map(OsStr::as_bytes),
            config_home: config_home.as_deref().map(OsStr::as_bytes),
            command,
        },
    )
}

fn prepare_startup_files(
    directory: &[u8],
    product: &str,
    inputs: &StartupInputs<'_>,
) -> Result<Prepared, Error> {
    let mut prepared = Prepared::default();
    let mut seen = BTreeMap::new();
    for selected in startup::select_files(inputs)? {
        let logical = Path::new(OsStr::from_bytes(&selected.path));
        let snapshot = startup::observe(logical)?;
        if let Some(previous_kind) = seen.insert(snapshot.physical.clone(), selected.fish) {
            if previous_kind != selected.fish {
                return Err(Error::Changed);
            }
            continue;
        }
        let line = path_edit::startup_line(directory, product, inputs.command, selected.fish);
        let contents = snapshot
            .image
            .as_ref()
            .map_or(&[][..], |image| image.bytes.as_slice());
        let Append::Added {
            bytes,
            inserted_separator,
        } = path_edit::append_startup_line(contents, &line)
        else {
            continue;
        };
        let work = Work::stage(logical, &snapshot, &bytes)?;
        prepared.edits.push(PathEdit::StartupLine {
            file: work.physical.clone(),
            line,
            identity: work.after.identity,
            created_file: snapshot.image.is_none(),
            prefix_sha256: inserted_separator.then(|| digest(contents)),
        });
        prepared.work.push(PathWork::Unix(work));
    }
    if prepared.work.is_empty() {
        prepared
            .notices
            .push(Notice::Admission(PathAdmission::AlreadyPresent));
    }
    Ok(prepared)
}

fn valid_startup_line(directory: &[u8], product: &str, command: &str, line: &[u8]) -> bool {
    [false, true]
        .into_iter()
        .any(|fish| path_edit::startup_line(directory, product, command, fish) == line)
}

pub(super) fn observe_recorded(
    install_dir: &Path,
    product: &str,
    command: &str,
    edits: &[PathEdit],
) -> Vec<PathObservation> {
    let directory = install_dir.as_os_str().as_bytes();
    edits
        .iter()
        .filter_map(|edit| {
            let PathEdit::StartupLine {
                file,
                identity,
                line,
                ..
            } = edit
            else {
                // Records for this platform can contain only startup-file edits.
                return None;
            };
            let path = session::path_from_record(file)?;
            let state = if valid_startup_line(directory, product, command, line) {
                observe_startup_line(&path, *identity, line)
            } else {
                PathState::Unverifiable
            };
            Some(PathObservation {
                location: PathLocation::StartupFile(path),
                state,
            })
        })
        .collect()
}

fn observe_startup_line(path: &Path, identity: FileIdentity, line: &[u8]) -> PathState {
    match startup::observe_bounded(path, MAX_OBSERVED_PATH_BYTES) {
        Ok(snapshot) if snapshot.physical != path => PathState::Edited,
        Ok(snapshot) => match snapshot.image {
            None => PathState::Missing,
            Some(image)
                if image.matches_identity(identity)
                    && path_edit::startup_line_presence(&image.bytes, line)
                        == EntryPresence::Unique =>
            {
                PathState::Present
            }
            Some(_) => PathState::Edited,
        },
        Err(_) => PathState::Unverifiable,
    }
}

pub(super) fn prepare_uninstall(
    install_dir: &Path,
    product: &str,
    command: &str,
    edits: &[PathEdit],
    request: PathRequest,
    shared: bool,
) -> Result<Prepared, Error> {
    let directory = install_dir.as_os_str().as_bytes();
    let admission = path_edit::path_admission(
        request,
        path_edit::can_edit_unix_path(directory),
        shared,
        false,
    );
    if admission != PathAdmission::Edit || edits.is_empty() {
        return Ok(Prepared::unchanged(
            edits,
            (admission != PathAdmission::Edit).then_some(admission),
        ));
    }
    let mut prepared = Prepared::default();
    for edit in edits {
        let PathEdit::StartupLine {
            file,
            line,
            identity,
            created_file,
            prefix_sha256,
        } = edit
        else {
            return Err(Error::InvalidDescriptor);
        };
        if !valid_startup_line(directory, product, command, line) {
            return Err(Error::InvalidDescriptor);
        }
        let logical = session::path_from_record(file).ok_or(Error::InvalidDescriptor)?;
        let snapshot = match startup::observe(&logical) {
            Ok(snapshot) => snapshot,
            Err(startup::Error::Resolve(
                fs::ResolveError::InvalidComponent | fs::ResolveError::NotDirectory,
            )) => {
                prepared.notices.push(Notice::Retained {
                    file: Some(file.clone()),
                    reason: RetainedReason::MissingOrChanged,
                });
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let outcome = snapshot
            .image
            .as_ref()
            .filter(|_| logical == snapshot.physical)
            .map_or(Removal::Unmatched, |image| {
                startup::remove_line(image, *identity, line, prefix_sha256.as_deref())
            });
        match outcome {
            Removal::Changed(bytes) => {
                let work = Work::stage(&logical, &snapshot, &bytes)?;
                prepared.work.push(PathWork::Unix(work));
                if *created_file {
                    prepared.notices.push(Notice::CreatedFileKept(file.clone()));
                }
            }
            Removal::Unmatched => prepared.notices.push(Notice::Retained {
                file: Some(file.clone()),
                reason: RetainedReason::MissingOrChanged,
            }),
            Removal::Duplicate => prepared.notices.push(Notice::Retained {
                file: Some(file.clone()),
                reason: RetainedReason::Duplicate,
            }),
        }
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write as _, os::unix::fs::PermissionsExt as _};

    const PRODUCT: &str = "fixture";
    const COMMAND: &str = "demo";

    fn prepare(home: &Path, install_dir: &Path) -> Result<Prepared, Error> {
        prepare_startup_files(
            install_dir.as_os_str().as_bytes(),
            PRODUCT,
            &StartupInputs {
                home: home.as_os_str().as_bytes(),
                shell: b"/bin/sh",
                zdotdir: None,
                config_home: None,
                command: COMMAND,
            },
        )
    }

    fn replay(work: &PathWork) -> PathWork {
        let bytes = serde_json::to_vec(work)
            .unwrap_or_else(|error| panic!("Encode PATH descriptor: {error}"));
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("Decode PATH descriptor: {error}"))
    }

    #[test]
    fn read_only_observation_distinguishes_recorded_and_live_startup_edits() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let home = stdfs::canonicalize(temp.path())?;
        let profile = home.join(".profile");
        let install_dir = home.join("bin");
        let prepared = prepare(&home, &install_dir)?;
        let [work] = prepared.work.as_slice() else {
            panic!("expected one startup edit");
        };
        work.apply()?;
        work.cleanup()?;
        let observe = |state| {
            assert_eq!(
                observe_recorded(&install_dir, PRODUCT, COMMAND, &prepared.edits),
                [PathObservation {
                    location: PathLocation::StartupFile(profile.clone()),
                    state
                }]
            );
        };

        let installed = stdfs::read(&profile)?;
        let identity = fs::identity(&profile)?;
        observe(PathState::Present);
        assert_eq!(stdfs::read(&profile)?, installed);
        assert_eq!(fs::identity(&profile)?, identity);

        stdfs::write(
            &profile,
            [installed.as_slice(), b"# unrelated edit\n"].concat(),
        )?;
        observe(PathState::Present);
        stdfs::write(&profile, [&installed[..], &installed[..]].concat())?;
        observe(PathState::Edited);
        stdfs::write(&profile, b"# replaced the Tectrun line\n")?;
        observe(PathState::Edited);
        assert_eq!(stdfs::read(&profile)?, b"# replaced the Tectrun line\n");
        assert_eq!(fs::identity(&profile)?, identity);

        stdfs::OpenOptions::new()
            .write(true)
            .open(&profile)?
            .set_len(MAX_OBSERVED_PATH_BYTES + 1)?;
        observe(PathState::Unverifiable);
        assert_eq!(
            stdfs::metadata(&profile)?.len(),
            MAX_OBSERVED_PATH_BYTES + 1
        );

        stdfs::remove_file(&profile)?;
        observe(PathState::Missing);
        assert!(!profile.exists());
        Ok(())
    }

    #[test]
    fn rollback_restores_native_identity_mode_and_bytes_from_durable_preimage() -> Result<(), Error>
    {
        let temp = tempfile::tempdir()?;
        let home = stdfs::canonicalize(temp.path())?;
        let profile = home.join(".profile");
        let install_dir = home.join(OsStr::from_bytes(b"directory \xff"));
        let contents = b"export INITIAL=present\xff";
        stdfs::write(&profile, contents)?;
        stdfs::set_permissions(&profile, stdfs::Permissions::from_mode(0o640))?;
        let before = fs::identity(&profile)?;
        let prepared = prepare(&home, &install_dir)?;
        assert_eq!(prepared.work.len(), 1);
        assert_eq!(stdfs::read(&profile)?, contents);
        let work = replay(&prepared.work[0]);
        // A crash could occur after an intent but before the rename.
        work.restore()?;
        work.apply()?;
        work.apply()?;
        let after = stdfs::read(&profile)?;
        assert!(after.starts_with(contents));
        assert!(
            after
                .windows(b"directory \xff".len())
                .any(|window| window == b"directory \xff")
        );
        let [
            PathEdit::StartupLine {
                identity,
                prefix_sha256,
                ..
            },
        ] = prepared.edits.as_slice()
        else {
            panic!("Expected one recorded startup edit")
        };
        assert_eq!(*identity, fs::durable_identity(&profile, None)?);
        assert_eq!(prefix_sha256.as_deref(), Some(digest(contents).as_str()));
        work.restore()?;
        work.restore()?;
        work.cleanup()?;
        work.cleanup()?;
        assert_eq!(fs::identity(&profile)?, before);
        assert_eq!(
            stdfs::metadata(&profile)?.permissions().mode() & 0o7777,
            0o640
        );
        assert_eq!(stdfs::read(&profile)?, contents);
        Ok(())
    }

    #[test]
    fn uninstall_keeps_user_bytes_and_a_file_created_by_install() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let home = stdfs::canonicalize(temp.path())?;
        let profile = home.join(".profile");
        let install_dir = home.join("bin");
        let installed = prepare(&home, &install_dir)?;
        let work = replay(&installed.work[0]);
        work.apply()?;
        work.cleanup()?;
        stdfs::OpenOptions::new()
            .append(true)
            .open(&profile)?
            .write_all(b"export USER_DATA='\xff'\n")?;
        let uninstall = prepare_uninstall(
            &install_dir,
            PRODUCT,
            COMMAND,
            &installed.edits,
            PathRequest::Modify,
            false,
        )?;
        assert_eq!(
            uninstall.notices.as_slice(),
            [Notice::CreatedFileKept(session::path_to_record(&profile))]
        );
        let work = replay(&uninstall.work[0]);
        work.apply()?;
        work.cleanup()?;
        assert_eq!(stdfs::read(&profile)?, b"export USER_DATA='\xff'\n");
        Ok(())
    }

    #[test]
    fn rollback_removes_only_an_unchanged_owned_creation() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let home = stdfs::canonicalize(temp.path())?;
        let profile = home.join(".profile");
        let install_dir = home.join("bin");
        let prepared = prepare(&home, &install_dir)?;
        let work = replay(&prepared.work[0]);
        work.apply()?;
        let installed = stdfs::read(&profile)?;
        stdfs::OpenOptions::new()
            .append(true)
            .open(&profile)?
            .write_all(b"additional bytes\n")?;
        assert!(matches!(work.restore(), Err(Error::Changed)));
        assert_eq!(
            stdfs::read(&profile)?,
            [installed.as_slice(), b"additional bytes\n"].concat()
        );
        stdfs::write(&profile, installed)?;
        work.restore()?;
        work.cleanup()?;
        assert!(!profile.exists());
        Ok(())
    }

    #[test]
    fn cleanup_preserves_unexpected_content_in_private_stage() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let home = stdfs::canonicalize(temp.path())?;
        let install_dir = home.join("bin");
        let prepared = prepare(&home, &install_dir)?;
        let PathWork::Unix(work) = &prepared.work[0];
        let stage = session::path_from_record(&work.stage).ok_or(Error::InvalidDescriptor)?;
        let foreign = stage.join("foreign");
        stdfs::write(&foreign, b"keep")?;
        assert!(matches!(work.cleanup(), Err(Error::Io(_))));
        assert_eq!(stdfs::read(foreign)?, b"keep");
        Ok(())
    }
}
