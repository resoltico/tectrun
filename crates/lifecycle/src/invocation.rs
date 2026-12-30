// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Bootstrap and installed-engine application entry points.

use std::path::{Path, PathBuf};

use tectrun_core::{
    grammar::Version,
    language::Language,
    lifecycle::{self, Capability, Selection},
    outcome::Refusal,
    profile::{Os, Plan, Platform},
};
use tectrun_os::{cancellation::Cancellation, download, fs, host, session, transaction::Location};
use tectrun_record::record::{self, Record};

use crate::{
    Failure,
    activation::{self, Install},
    bootstrap,
    handoff::{self, ChildCommand, ChildReport, ChildRequest, EncodeChild, RemoteInstall},
    options::{self, Options},
    ownership::{Locked, check_owner, inspect_lock, present, read_installed, resolve_directory},
    release::ReleaseIdentity,
    report::CommitReport,
    status::{self, Status},
    status_report::StatusReport,
};

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Request {
    pub action: Capability,
    pub install_dir: Option<PathBuf>,
    pub version: Option<Version>,
    pub no_modify_path: bool,
    pub replace_unmanaged: bool,
    pub language: Option<String>,
    pub quick: bool,
    pub selection: Option<Selection>,
    pub private_child: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationOrigin {
    Saved,
    Installed,
}

impl InvocationOrigin {
    #[must_use]
    pub const fn allows_replacement(self, action: Capability) -> bool {
        matches!((self, action), (Self::Saved, Capability::Install))
    }
}

pub enum Source<'a> {
    Saved(&'a Path),
    Installed,
    RemovalCopy(&'a Path),
}

enum Origin {
    Saved { path: PathBuf, plan: Box<Plan> },
    Installed { location: Location, copy: bool },
}

pub struct Invocation {
    executable: PathBuf,
    platform: Platform,
    origin: Origin,
}

pub struct Profile {
    pub name: String,
    pub languages: Vec<Language>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Tectrun".into(),
            languages: vec![Language::En],
        }
    }
}

impl Profile {
    pub(crate) fn from_record(record: &Record) -> Self {
        Self {
            name: record.product.name.clone(),
            languages: record
                .product
                .languages
                .iter()
                .filter_map(|tag| Language::from_tag(tag))
                .collect(),
        }
    }
}

pub struct Retry {
    pub command: ChildCommand,
    pub bootstrap_directory: Option<PathBuf>,
}

pub enum Operation {
    Committed(CommitReport),
    Child(ChildReport),
    Replacement { failure: Failure, retry: Retry },
}

pub struct Execution {
    pub result: Result<Operation, Failure>,
    pub profile: Profile,
    pub recovered_paths: Vec<PathBuf>,
}

impl Invocation {
    /// Resolve the release or installed location without modifying it.
    ///
    /// # Errors
    /// Refuses unrecognized installer inputs and propagates native I/O failures.
    pub fn open(source: Source<'_>) -> Result<Self, Failure> {
        let platform = host::platform()?;
        let executable = session::executable()?;
        let origin = match source {
            Source::Saved(path) => Origin::Saved {
                path: path.to_owned(),
                plan: Box::new(load_plan(path)?),
            },
            Source::Installed => Origin::Installed {
                location: installed_location(&executable, platform.os, None)?,
                copy: false,
            },
            Source::RemovalCopy(path) if platform.os == Os::Windows => Origin::Installed {
                location: installed_location(&executable, platform.os, Some(path))?,
                copy: true,
            },
            Source::RemovalCopy(_) => return Err(Failure::InstalledEngineRequired),
        };
        Ok(Self {
            executable,
            platform,
            origin,
        })
    }

    #[must_use]
    pub const fn origin(&self) -> InvocationOrigin {
        match self.origin {
            Origin::Saved { .. } => InvocationOrigin::Saved,
            Origin::Installed { .. } => InvocationOrigin::Installed,
        }
    }

    #[must_use]
    pub const fn os(&self) -> Os {
        self.platform.os
    }

    /// The installed profile is optional for help and failure rendering.
    #[must_use]
    pub fn profile(&self) -> Profile {
        match &self.origin {
            Origin::Saved { plan, .. } => Profile {
                name: plan.product.name.clone(),
                languages: plan.languages.clone(),
            },
            Origin::Installed { location, .. } => observed_profile(location).unwrap_or_default(),
        }
    }

    /// Snapshot local state and optionally compare it with the online release.
    ///
    /// # Errors
    /// Refuses invalid options and propagates local observation failures.
    pub fn inspect(&self, request: &Request, online: bool) -> Result<StatusReport, Failure> {
        let owned;
        let location = match &self.origin {
            Origin::Saved { plan, .. } => {
                let options =
                    installation_options(request, &plan.product.environment_prefix, None)?;
                let directory =
                    destination(self.platform.os, plan, options.install_dir.as_deref())?;
                owned =
                    Location::new(directory, &plan.product.command).map_err(Failure::unexpected)?;
                &owned
            }
            Origin::Installed { location, .. } => {
                check_destination(location, request.install_dir.as_deref())?;
                location
            }
        };
        StatusReport::read(location, self.platform, online)
    }

    /// Run a mutating use case with the interface's private child argv codec.
    /// Reports and locale metadata are available after installation locks drop.
    #[must_use]
    pub fn execute(&self, request: &Request, encode: EncodeChild) -> Execution {
        let mut profile = match &self.origin {
            Origin::Saved { plan, .. } => Profile {
                name: plan.product.name.clone(),
                languages: plan.languages.clone(),
            },
            Origin::Installed { .. } => Profile::default(),
        };
        let mut recovered_paths = Vec::new();
        if request.replace_unmanaged && !self.origin().allows_replacement(request.action) {
            return Execution {
                result: Err(Failure::InapplicableReplacement),
                profile,
                recovered_paths,
            };
        }
        let result = Cancellation::install_for_process()
            .map_err(Failure::from)
            .and_then(|cancellation| match &self.origin {
                Origin::Saved { path, plan } => self.apply_saved(
                    request,
                    path,
                    plan,
                    &cancellation,
                    encode,
                    &mut recovered_paths,
                ),
                Origin::Installed { location, copy } => self.apply_installed(
                    request,
                    location,
                    *copy,
                    &cancellation,
                    encode,
                    &mut profile,
                    &mut recovered_paths,
                ),
            });
        Execution {
            result,
            profile,
            recovered_paths,
        }
    }

    fn apply_saved(
        &self,
        request: &Request,
        plan_file: &Path,
        plan: &Plan,
        cancellation: &Cancellation,
        encode: EncodeChild,
        recovered_paths: &mut Vec<PathBuf>,
    ) -> Result<Operation, Failure> {
        let options = installation_options(
            request,
            &plan.product.environment_prefix,
            Some(plan.product_version),
        )?;
        if request.action == Capability::Update
            && options
                .version
                .is_some_and(|version| version != plan.product_version)
        {
            return Err(Failure::refusal(
                Refusal::RequestedReleaseMismatch,
                plan.product_version.to_string(),
            ));
        }
        let directory = destination(self.platform.os, plan, options.install_dir.as_deref())?;
        if request.quick {
            return self.quick(request, plan, &directory, &options, cancellation, encode);
        }
        match request.action {
            Capability::Install | Capability::Update => {}
            Capability::Uninstall => {
                let location = Location::new(resolve_directory(&directory)?, &plan.product.command)
                    .map_err(Failure::unexpected)?;
                return remove_saved(
                    &location,
                    plan,
                    options.modify_path,
                    cancellation,
                    recovered_paths,
                );
            }
            Capability::Status => return Err(Failure::unexpected("Status requires inspection.")),
        };
        let report = activation::install(
            Install {
                plan,
                download_base: options.download_base.as_ref(),
                modify_path: options.modify_path,
                requested: &directory,
                platform: self.platform,
                executable: &self.executable,
                selection: request.selection.unwrap_or(Selection::Saved),
                require_installed: request.action == Capability::Update,
                replace: request.replace_unmanaged,
            },
            cancellation,
            recovered_paths,
        );
        match report {
            Ok(report) => Ok(Operation::Committed(CommitReport::installed(
                report,
                self.platform.os,
            ))),
            Err(
                failure @ Failure::Refusal(
                    Refusal::Installation(lifecycle::Refusal::UnmanagedExecutable),
                    _,
                ),
            ) if !request.private_child => {
                let bootstrap_directory = bootstrap::retain(&self.executable, plan_file)?;
                Ok(Operation::Replacement {
                    failure,
                    retry: Retry {
                        bootstrap_directory,
                        command: ChildCommand {
                            executable: self.executable.clone(),
                            request: ChildRequest::Apply {
                                plan: plan_file.to_owned(),
                                directory,
                                version: plan.product_version,
                                selection: request.selection.unwrap_or(Selection::Saved),
                                update: false,
                                replace: true,
                            },
                            modify_path: options.modify_path,
                            language: request.language.clone(),
                        },
                    },
                })
            }
            Err(error) => Err(error),
        }
    }

    fn quick(
        &self,
        request: &Request,
        plan: &Plan,
        directory: &Path,
        options: &Options,
        cancellation: &Cancellation,
        encode: EncodeChild,
    ) -> Result<Operation, Failure> {
        let location = Location::new(resolve_directory(directory)?, &plan.product.command)
            .map_err(Failure::unexpected)?;
        let observed = match status::status(&location)? {
            Status::Installed { record, .. } => Some(record),
            Status::Busy => return Err(Refusal::InstallationBusy.into()),
            Status::Unverified(kind) => return Err(kind.into()),
            Status::Vacant { .. }
            | Status::PendingRecovery(_)
            | Status::CommittedCleanupPending(_) => None,
        };
        handoff::install(
            RemoteInstall {
                source: ReleaseIdentity {
                    repository: &plan.repository,
                    id: &plan.product.id,
                    command: &plan.product.command,
                    environment_prefix: &plan.product.environment_prefix,
                },
                update: false,
                platform: self.platform,
                version: options.version,
                baseline: observed.as_deref(),
                scratch_parent: &session::temporary_directory(),
                location: &location,
                language: request.language.as_deref(),
                modify_path: options.modify_path,
                replace: request.replace_unmanaged,
            },
            cancellation,
            encode,
        )
        .map(Operation::Child)
    }

    fn apply_installed(
        &self,
        request: &Request,
        location: &Location,
        copy: bool,
        cancellation: &Cancellation,
        encode: EncodeChild,
        profile: &mut Profile,
        recovered_paths: &mut Vec<PathBuf>,
    ) -> Result<Operation, Failure> {
        let locked = Locked::acquire(location, false, recovered_paths)?;
        let record = verified_installation(location, &self.executable)?;
        *profile = Profile::from_record(&record);
        let options = installation_options(request, &record.product.environment_prefix, None)?;
        check_destination(location, options.install_dir.as_deref())?;
        match request.action {
            Capability::Update => {
                let repository = record
                    .product
                    .repository
                    .parse()
                    .map_err(Failure::unexpected)?;
                let parent = location
                    .install_dir()
                    .parent()
                    .ok_or_else(|| not_installed(location))?;
                drop(locked);
                handoff::install(
                    RemoteInstall {
                        source: ReleaseIdentity {
                            repository: &repository,
                            id: &record.product.id,
                            command: &record.product.command,
                            environment_prefix: &record.product.environment_prefix,
                        },
                        update: true,
                        platform: self.platform,
                        version: options.version,
                        baseline: Some(&record),
                        scratch_parent: parent,
                        location,
                        language: request.language.as_deref(),
                        modify_path: options.modify_path,
                        replace: false,
                    },
                    cancellation,
                    encode,
                )
                .map(Operation::Child)
            }
            Capability::Uninstall => {
                #[cfg(windows)]
                if !copy {
                    drop(locked);
                    return handoff::remove(
                        location,
                        &self.executable,
                        &record,
                        options.modify_path,
                        request.language.as_deref(),
                        cancellation,
                        encode,
                    )
                    .map(Operation::Child);
                }
                #[cfg(not(windows))]
                let _ = copy;
                complete_removal(location, record, locked, options.modify_path, cancellation)
            }
            Capability::Install | Capability::Status => Err(Failure::InstalledEngineRequired),
        }
    }
}

fn load_plan(path: &Path) -> Result<Plan, Failure> {
    let bytes = fs::read_regular(path, tectrun_plan::MAX_PLAN_ENVELOPE_BYTES)?;
    let plan = if bytes.starts_with(b"{") {
        tectrun_plan::decode_json(&bytes)
    } else {
        tectrun_plan::decode_envelope(&bytes)
    };
    plan.map_err(|error| Failure::refusal(Refusal::ReleasePlanIntegrity, format!("{error:?}")))
}

fn installation_options(
    request: &Request,
    prefix: &str,
    version: Option<Version>,
) -> Result<Options, Failure> {
    options::resolve(request, prefix, version, session::variable).map_err(|kind| {
        if kind == Refusal::AmbientUninstall {
            Failure::refusal(kind, format!("{prefix}_UNINSTALL"))
        } else if kind == Refusal::RequestedReleaseMismatch {
            Failure::refusal(
                kind,
                version.map_or_else(String::new, |version| version.to_string()),
            )
        } else {
            kind.into()
        }
    })
}

fn destination(os: Os, plan: &Plan, requested: Option<&Path>) -> Result<PathBuf, Failure> {
    if let Some(path) = requested {
        return Ok(path.to_owned());
    }
    let directory = match os {
        Os::Windows => {
            let local = session::variable("LOCALAPPDATA").ok_or_else(|| {
                Failure::refusal(Refusal::InvalidInstallDirectory, "LOCALAPPDATA")
            })?;
            let folder = plan
                .product
                .windows_folder
                .as_deref()
                .ok_or_else(|| Failure::refusal(Refusal::UnsupportedTarget, "Windows"))?;
            PathBuf::from(local).join("Programs").join(folder)
        }
        Os::Macos | Os::Linux => {
            if let Some(path) = session::variable("XDG_BIN_HOME") {
                return Ok(PathBuf::from(path));
            }
            let home = session::variable("HOME")
                .ok_or_else(|| Failure::refusal(Refusal::InvalidInstallDirectory, "HOME"))?;
            PathBuf::from(home).join(".local").join("bin")
        }
    };
    Ok(directory)
}

fn check_destination(location: &Location, requested: Option<&Path>) -> Result<(), Failure> {
    if let Some(requested) = requested
        && resolve_directory(requested)? != location.install_dir()
    {
        return Err(Failure::refusal(
            Refusal::InvalidInstallDirectory,
            requested.to_string_lossy(),
        ));
    }
    Ok(())
}

fn installed_location(
    executable: &Path,
    os: Os,
    record: Option<&Path>,
) -> Result<Location, Failure> {
    let failure = || Failure::InstalledEngineRequired;
    let directory = if let Some(record) = record {
        record
    } else {
        let directory = executable
            .parent()
            .and_then(Path::parent)
            .ok_or_else(failure)?;
        if executable.strip_prefix(directory).ok()
            != Some(Path::new(&record::engine_relative_path(os)))
        {
            return Err(failure());
        }
        directory
    };
    let command = directory
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(record::directory_command)
        .ok_or_else(failure)?;
    let parent = resolve_directory(directory.parent().ok_or_else(failure)?)?;
    Location::new(parent, command).map_err(Failure::unexpected)
}

fn verified_installation(location: &Location, executable: &Path) -> Result<Record, Failure> {
    let record = read_installed(location)?.ok_or_else(|| not_installed(location))?;
    check_owner(location, &record, None)?;
    if download::hash_file(executable)?.as_str() != record.engine.sha256 {
        return Err(Failure::refusal(
            Refusal::DigestMismatch,
            executable.to_string_lossy(),
        ));
    }
    Ok(record)
}

fn observed_profile(location: &Location) -> Option<Profile> {
    let _lock = inspect_lock(location).ok()?;
    if location.transaction_exists().ok()? {
        return None;
    }
    let record = read_installed(location).ok()??;
    check_owner(location, &record, None).ok()?;
    Some(Profile::from_record(&record))
}

fn not_installed(location: &Location) -> Failure {
    Failure::refusal(
        Refusal::Installation(lifecycle::Refusal::NotInstalled),
        location.install_dir().to_string_lossy(),
    )
}

fn remove_saved(
    location: &Location,
    plan: &Plan,
    modify: bool,
    cancellation: &Cancellation,
    recovered_paths: &mut Vec<PathBuf>,
) -> Result<Operation, Failure> {
    if !present(location.install_dir())? {
        return Err(not_installed(location));
    }
    let locked = Locked::acquire(location, false, recovered_paths)?;
    let record = read_installed(location)?.ok_or_else(|| not_installed(location))?;
    check_owner(location, &record, Some(plan))?;
    complete_removal(location, record, locked, modify, cancellation)
}

fn complete_removal(
    location: &Location,
    record: Record,
    locked: Locked,
    modify: bool,
    cancellation: &Cancellation,
) -> Result<Operation, Failure> {
    let result = activation::uninstall(location, &record, locked, modify, cancellation)?;
    Ok(Operation::Committed(CommitReport::removed(
        result,
        record.product.name,
    )))
}
