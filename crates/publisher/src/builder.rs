// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Build and verify a single immutable-release bundle from publisher inputs.

use std::{fmt, io, path::Path};

use tectrun_core::{
    grammar::{GrammarError, MAX_PROFILE_BYTES, Revision, Version},
    profile::{
        EngineAsset, INSTALL_PS1, INSTALL_SH, MAX_ARCHIVE_BYTES, MAX_ENGINE_BYTES, Os, Plan,
        PlanTarget, Platform, QUICK_INSTALL_PS1, QUICK_INSTALL_SH, Repository,
    },
};
use tectrun_os::{
    archive,
    download::{self, DownloadBase},
    fs, publication,
    scratch::Scratch,
    session,
};
use tectrun_plan::{BootstrapKind, RELEASE_PLAN};

use crate::{Action, Request, bootstrap, profile, release_metadata};

const DEV_REVISION: &str = "0000000000000000000000000000000000000000";

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Profile(profile::Error),
    ProfileRead(io::Error),
    ReleaseMetadata(release_metadata::Error),
    MachineValue(GrammarError),
    MissingDevelopmentEngines,
    Source(download::DownloadError),
    Archive {
        name: String,
        error: archive::ExtractError,
    },
    ArchiveInput {
        name: String,
        error: download::DownloadError,
    },

    EngineTransfer {
        name: String,
        error: download::DownloadError,
    },
    Plan(tectrun_plan::Error),
    Bootstrap {
        name: &'static str,
        error: bootstrap::Error,
    },
    Publication(Box<publication::Error<Self>>),
    Inventory(publication::InventoryError),
    OutputRead {
        name: String,
        error: io::Error,
    },
    ContentMismatch(String),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<GrammarError> for Error {
    fn from(error: GrammarError) -> Self {
        Self::MachineValue(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) | Self::ProfileRead(error) => write!(out, "{error}"),
            Self::Profile(error) => match error {
                profile::Error::TooLarge => {
                    write!(out, "ProfileTooLarge ({MAX_PROFILE_BYTES} bytes)")
                }
                profile::Error::InvalidUtf8(error) => {
                    write!(out, "InvalidProfileUtf8 (byte {})", error.valid_up_to())
                }
                profile::Error::InvalidToml(error) | profile::Error::Fields(error) => {
                    if let Some(field) = error
                        .message()
                        .strip_prefix("unknown field `")
                        .and_then(|message| message.split_once('`'))
                        .map(|(field, _)| field)
                        .filter(|field| {
                            !field.is_empty()
                                && field.len() <= 64
                                && field.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                                })
                        })
                    {
                        return write!(out, "UnknownProfileField ({field})");
                    }
                    if let Some(span) = error.span() {
                        write!(out, "InvalidProfileToml (byte {})", span.start)
                    } else {
                        out.write_str("InvalidProfileToml")
                    }
                }
                profile::Error::SchemaVersionRequired => out.write_str("MissingSchemaVersion"),
                profile::Error::UnsupportedSchema(version) => {
                    write!(out, "UnsupportedSchema ({version})")
                }
                profile::Error::InvalidProfile(reason) => write!(out, "{reason:?}"),
            },
            Self::ReleaseMetadata(error) => write!(out, "{error:?}"),
            Self::MachineValue(error) => write!(out, "{error:?}"),
            Self::MissingDevelopmentEngines => out.write_str("--engines"),
            Self::Source(error) => write!(out, "{error:?}"),
            Self::OutputRead { name, error } => write!(out, "{name:?} ({error})"),
            Self::Archive { name, error } => write!(out, "{name:?} ({error:?})"),
            Self::ArchiveInput { name, error } | Self::EngineTransfer { name, error } => {
                write!(out, "{name:?} ({error:?})")
            }
            Self::Plan(error) => write!(out, "{error:?}"),
            Self::Bootstrap { name, error } => write!(out, "{name} ({error})"),
            Self::Publication(error) => write!(out, "{error:?}"),
            Self::Inventory(error) => write!(out, "{error:?}"),
            Self::ContentMismatch(name) => write!(out, "{name:?} (ContentMismatch)"),
        }
    }
}

struct Inputs {
    version: Version,
    revision: Revision,
    release: Option<release_metadata::Release>,
}

/// Build inputs compiled into the CLI and supplied explicitly to the application.
pub struct Publisher<'a> {
    version: &'a str,
    release: &'a [u8],
}

impl<'a> Publisher<'a> {
    #[must_use]
    pub const fn new(version: &'a str, release: &'a [u8]) -> Self {
        Self { version, release }
    }

    /// # Errors
    /// Returns an error when the compiled version or release manifest is invalid.
    pub fn version(&self) -> Result<Version, Error> {
        Ok(self.inputs()?.version)
    }

    fn inputs(&self) -> Result<Inputs, Error> {
        let version = self.version.parse()?;
        if self.release.is_empty() {
            return Ok(Inputs {
                version,
                revision: DEV_REVISION.parse()?,
                release: None,
            });
        }
        let release = release_metadata::parse(self.release).map_err(Error::ReleaseMetadata)?;
        if release.version.parse::<Version>()? != version {
            return Err(Error::ReleaseMetadata(release_metadata::Error::Version));
        }
        Ok(Inputs {
            version,
            revision: release.revision.parse()?,
            release: Some(release),
        })
    }

    /// Prepare a validated bundle and either publish it locally or verify its exact contents.
    ///
    /// # Errors
    /// Refuses invalid profiles, archives, engines, or a destination that cannot
    /// be published or verified.
    pub fn run(&self, request: &Request) -> Result<(), Error> {
        let inputs = self.inputs()?;
        let bundle = prepare(request, inputs)?;
        match request.action {
            Action::Build => {
                publication::publish(&request.output, |directory| bundle.write(directory))
                    .map_err(|error| Error::Publication(Box::new(error)))
            }
            Action::Verify => bundle.verify(&request.output),
        }
    }
}

struct TextAsset {
    name: &'static str,
    bytes: Vec<u8>,
    mode: u32,
}

struct Bundle {
    texts: Vec<TextAsset>,
    engines: Vec<EngineAsset>,
    version: Version,
    source: DownloadBase,
}

fn prepare(request: &Request, inputs: Inputs) -> Result<Bundle, Error> {
    let bytes =
        fs::read_regular(&request.profile, MAX_PROFILE_BYTES).map_err(Error::ProfileRead)?;
    let profile = profile::parse(&bytes, request.version).map_err(Error::Profile)?;
    let directory = request
        .engines
        .as_deref()
        .map(publication::absolute)
        .transpose()?;
    let source = if let Some(directory) = &directory {
        DownloadBase::parse(directory.as_os_str()).map_err(Error::Source)?
    } else if inputs.release.is_some() {
        DownloadBase::for_release(
            &Repository {
                owner: "resoltico".into(),
                name: "tectrun".into(),
            },
            inputs.version,
        )
    } else {
        return Err(Error::MissingDevelopmentEngines);
    };
    let engines = collect_engines(&inputs, directory.as_deref(), request.action)?;
    let targets = profile
        .targets
        .into_iter()
        .map(|target| {
            let scratch = Scratch::near(&session::temporary_directory())?;
            let snapshot = scratch.path().join("archive");
            let mut output = fs::create_exclusive(&snapshot, 0o600)?;
            let archive = request.archives.join(&target.asset);
            let measurement = download::measure_asset(&archive, &mut output, MAX_ARCHIVE_BYTES)
                .map_err(|error| Error::ArchiveInput {
                    name: target.asset.clone(),
                    error,
                })?;
            drop(output);
            archive::validate(&snapshot, &target).map_err(|error| Error::Archive {
                name: target.asset.clone(),
                error,
            })?;
            scratch.close()?;
            Ok(PlanTarget {
                target,
                archive_sha256: measurement.sha256,
                archive_size: measurement.size,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let plan = Plan {
        product: profile.product,
        repository: profile.repository,
        targets,
        engines,
        languages: profile.languages,
        tectrun_version: inputs.version,
        tectrun_revision: inputs.revision,
        product_version: request.version,
        product_revision: request.revision.clone(),
    };
    let mut texts = vec![TextAsset {
        name: RELEASE_PLAN,
        bytes: tectrun_plan::encode_json(&plan).map_err(Error::Plan)?,
        mode: 0o644,
    }];
    for (name, kind, quick, mode) in [
        (INSTALL_SH, BootstrapKind::Sh, false, 0o755),
        (INSTALL_PS1, BootstrapKind::PowerShell, false, 0o644),
        (QUICK_INSTALL_SH, BootstrapKind::Sh, true, 0o755),
        (QUICK_INSTALL_PS1, BootstrapKind::PowerShell, true, 0o644),
    ] {
        let bytes = bootstrap::render(&plan, kind, quick)
            .map_err(|error| Error::Bootstrap { name, error })?
            .into_bytes();
        texts.push(TextAsset { name, bytes, mode });
    }
    Ok(Bundle {
        texts,
        engines: plan.engines,
        version: inputs.version,
        source,
    })
}

fn collect_engines(
    inputs: &Inputs,
    directory: Option<&Path>,
    action: Action,
) -> Result<Vec<EngineAsset>, Error> {
    Platform::ALL
        .into_iter()
        .map(|platform| {
            let name = platform.engine_asset(inputs.version);
            let known = inputs
                .release
                .as_ref()
                .map(|release| {
                    release
                        .engines
                        .get(&name)
                        .ok_or(Error::ReleaseMetadata(release_metadata::Error::Engines))?
                        .try_into()
                })
                .transpose()?;
            let measurement = match (known, directory, action) {
                (Some(measurement), None, Action::Build | Action::Verify)
                | (Some(measurement), Some(_), Action::Build) => measurement,
                (expected, Some(directory), Action::Build | Action::Verify) => {
                    let observed = measure_engine(directory, &name)?;
                    if expected.is_some_and(|expected| observed != expected) {
                        return Err(Error::ContentMismatch(name));
                    }
                    observed
                }
                (None, None, Action::Build | Action::Verify) => {
                    return Err(Error::MissingDevelopmentEngines);
                }
            };
            Ok(EngineAsset {
                platform,
                size: measurement.size,
                sha256: measurement.sha256,
            })
        })
        .collect()
}

impl TryFrom<&release_metadata::Engine> for download::AssetMeasurement {
    type Error = Error;

    fn try_from(engine: &release_metadata::Engine) -> Result<Self, Self::Error> {
        Ok(Self {
            sha256: engine.sha256.parse()?,
            size: engine.size,
        })
    }
}

fn measure_engine(directory: &Path, name: &str) -> Result<download::AssetMeasurement, Error> {
    download::measure_asset(&directory.join(name), &mut io::sink(), MAX_ENGINE_BYTES).map_err(
        |error| Error::EngineTransfer {
            name: name.into(),
            error,
        },
    )
}

impl Bundle {
    fn write(&self, directory: &Path) -> Result<(), Error> {
        for engine in &self.engines {
            let name = engine.platform.engine_asset(self.version);
            let mode = if engine.platform.os == Os::Windows {
                0o644
            } else {
                0o755
            };
            download::fetch_verified(
                &self.source,
                &name,
                &directory.join(&name),
                &engine.sha256,
                engine.size,
                mode,
                None,
            )
            .map_err(|error| Error::EngineTransfer { name, error })?;
        }
        for artifact in &self.texts {
            fs::write_exclusive(
                &directory.join(artifact.name),
                &artifact.bytes,
                artifact.mode,
            )?;
        }
        Ok(())
    }

    fn verify(&self, directory: &Path) -> Result<(), Error> {
        let engine_names = self
            .engines
            .iter()
            .map(|asset| asset.platform.engine_asset(self.version))
            .collect::<Vec<_>>();
        let names = self
            .texts
            .iter()
            .map(|asset| asset.name)
            .chain(engine_names.iter().map(String::as_str));
        publication::verify_inventory(directory, names).map_err(Error::Inventory)?;
        for artifact in &self.texts {
            let bytes = fs::read_regular(&directory.join(artifact.name), artifact.bytes.len())
                .map_err(|error| Error::OutputRead {
                    name: artifact.name.into(),
                    error,
                })?;
            if bytes != artifact.bytes {
                return Err(Error::ContentMismatch(artifact.name.into()));
            }
        }
        for (engine, name) in self.engines.iter().zip(engine_names) {
            let observed = measure_engine(directory, &name)?;
            if observed.sha256 != engine.sha256 || observed.size != engine.size {
                return Err(Error::ContentMismatch(name));
            }
        }
        Ok(())
    }
}
