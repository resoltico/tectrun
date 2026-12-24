// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Handoff to a release's verified native engine.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use tectrun_core::{
    grammar::Version,
    profile::{EngineAsset, INSTALL_PS1, INSTALL_SH, Os, Plan, Platform, Repository},
};
use tectrun_os::{
    cancellation::Cancellation,
    download::{DownloadBase, DownloadError, fetch_verified, latest_version, read_https},
    fs::write_exclusive,
    scratch::Scratch,
    session::{ChildExit, run_engine},
};
use tectrun_plan::{BootstrapKind, MAX_BOOTSTRAP_BYTES, extract_bootstrap_plan};

#[derive(Clone, Copy)]
pub(crate) struct Identity<'a> {
    pub(crate) repository: &'a Repository,
    pub(crate) id: &'a str,
    pub(crate) command: &'a str,
    pub(crate) environment_prefix: &'a str,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Mode {
    Installed,
    Quick,
}

#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub(crate) source: Identity<'a>,
    pub(crate) mode: Mode,
    pub(crate) platform: Platform,
    pub(crate) version: Option<Version>,
    pub(crate) scratch_parent: &'a Path,
    pub(crate) install_dir: Option<&'a Path>,
    pub(crate) language: Option<&'a str>,
    pub(crate) modify_path: bool,
    pub(crate) replace_unmanaged: bool,
}

#[derive(Debug)]
pub(crate) enum Error {
    Download(DownloadError),
    Plan(tectrun_plan::Error),
    IdentityMismatch,
    VersionMismatch,
    MissingEngine,
    MissingInstallDir,
    Io(io::Error),
}

impl From<DownloadError> for Error {
    fn from(value: DownloadError) -> Self {
        Self::Download(value)
    }
}

impl From<tectrun_plan::Error> for Error {
    fn from(value: tectrun_plan::Error) -> Self {
        Self::Plan(value)
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug)]
pub(crate) struct Retry {
    pub(crate) directory: PathBuf,
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<OsString>,
}

#[derive(Debug)]
pub(crate) enum Execution {
    Child {
        exit: ChildExit,
        retained: Option<Retry>,
        cleanup: Option<io::Error>,
    },
    LaunchFailed {
        error: io::Error,
        retry: Retry,
    },
}

pub(crate) fn handoff(
    request: Request<'_>,
    cancellation: &Cancellation,
) -> Result<Execution, Error> {
    if request.mode == Mode::Installed && request.install_dir.is_none() {
        return Err(Error::MissingInstallDir);
    }
    let repository = request.source.repository;
    repository.validate().map_err(|_| Error::IdentityMismatch)?;
    let version = match request.version {
        Some(version) => version,
        None => latest_version(repository, Some(cancellation))?,
    };
    let (filename, kind) = match request.platform.os {
        Os::Macos | Os::Linux => (INSTALL_SH, BootstrapKind::Sh),
        Os::Windows => (INSTALL_PS1, BootstrapKind::PowerShell),
    };
    let url = format!(
        "https://github.com/{}/{}/releases/download/v{version}/{filename}",
        repository.owner, repository.name,
    );
    let script = read_https(&url, MAX_BOOTSTRAP_BYTES, Some(cancellation))?;
    let (plan, envelope) = extract_bootstrap_plan(&script, kind)?;
    let engine = checked_engine(&plan, request.source, version, request.platform)?;

    let scratch = Scratch::near_or_temporary(request.scratch_parent)?;
    let plan_file = scratch.path().join("release.plan");
    let asset = request.platform.engine_asset(plan.tectrun_version);
    let executable = scratch.path().join(&asset);
    let source = DownloadBase::for_release(repository, version);
    fetch_verified(
        &source,
        &asset,
        &executable,
        &engine.sha256,
        0o755,
        Some(cancellation),
    )?;
    write_exclusive(&plan_file, &envelope, 0o600)?;

    let arguments = child_arguments(&request, &plan_file, version);
    match run_engine(&executable, &arguments, cancellation) {
        Ok(exit @ ChildExit::Code(0 | 3)) => Ok(Execution::Child {
            exit,
            retained: None,
            cleanup: scratch.close().err(),
        }),
        Ok(exit) => Ok(Execution::Child {
            exit,
            retained: Some(Retry {
                directory: scratch.retain(),
                executable,
                arguments,
            }),
            cleanup: None,
        }),
        Err(error) => Ok(Execution::LaunchFailed {
            error,
            retry: Retry {
                directory: scratch.retain(),
                executable,
                arguments,
            },
        }),
    }
}

fn checked_engine<'a>(
    plan: &'a Plan,
    identity: Identity<'_>,
    version: Version,
    platform: Platform,
) -> Result<&'a EngineAsset, Error> {
    if !plan.repository.same_origin(identity.repository)
        || plan.product.id != identity.id
        || plan.product.command != identity.command
        || plan.product.environment_prefix != identity.environment_prefix
    {
        return Err(Error::IdentityMismatch);
    }
    if plan.product_version != version {
        return Err(Error::VersionMismatch);
    }
    plan.engines
        .iter()
        .find(|engine| engine.platform == platform)
        .ok_or(Error::MissingEngine)
}

fn child_arguments(request: &Request<'_>, plan_file: &Path, version: Version) -> Vec<OsString> {
    let mut args = vec![
        "--plan-file".into(),
        plan_file.as_os_str().to_owned(),
        "--version".into(),
        format!("v{version}").into(),
    ];
    if request.mode == Mode::Installed {
        args.push("update".into());
    }
    if let Some(directory) = request.install_dir {
        args.extend([
            OsString::from("--install-dir"),
            directory.as_os_str().to_owned(),
        ]);
    }
    if !request.modify_path {
        args.push("--no-modify-path".into());
    }
    if request.mode == Mode::Quick && request.replace_unmanaged {
        args.push("--replace-unmanaged".into());
    }
    if let Some(language) = request.language {
        args.push(format!("--language={language}").into());
    }
    args
}

#[cfg(test)]
mod tests {
    use tectrun_core::profile::Arch;
    use tectrun_plan::decode_json;

    use super::*;
    use crate::cli::{Action, Grammar, parse};

    const LINUX: Platform = Platform {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    const PLAN: &[u8] = include_bytes!("../../../tests/cases/plans/release.json");

    fn source(repository: &Repository) -> Identity<'_> {
        Identity {
            repository,
            id: "fixture",
            command: "fixture",
            environment_prefix: "FIXTURE",
        }
    }

    fn selected_version() -> Version {
        let Ok(tag) = Version::parse_tag("v1.2.3") else {
            panic!("valid fixture tag")
        };
        tag
    }

    #[test]
    fn selects_only_matching_release_identity_and_platform() -> Result<(), Error> {
        let plan = decode_json(PLAN)?;
        let repository = Repository {
            owner: "fixture".into(),
            name: ".GitHub".into(),
        };
        let identity = source(&repository);
        let tag = selected_version();
        let engine = checked_engine(&plan, identity, tag, LINUX)?;
        assert_eq!(
            engine.sha256.as_str(),
            "0000000000000000000000000000000000000000000000000000000000000003"
        );

        let different_repo = Repository {
            owner: "other".into(),
            name: ".GitHub".into(),
        };
        for wrong in [
            source(&different_repo),
            Identity {
                id: "other",
                ..identity
            },
            Identity {
                command: "different",
                ..identity
            },
            Identity {
                environment_prefix: "OTHER",
                ..identity
            },
        ] {
            assert!(matches!(
                checked_engine(&plan, wrong, tag, LINUX),
                Err(Error::IdentityMismatch)
            ));
        }
        let Ok(wrong_tag) = Version::parse_tag("v1.2.4") else {
            panic!("valid mismatched tag")
        };
        assert!(matches!(
            checked_engine(&plan, identity, wrong_tag, LINUX),
            Err(Error::VersionMismatch)
        ));
        Ok(())
    }

    #[test]
    fn installed_update_invokes_the_apply_action_with_exact_arguments() -> Result<(), Grammar> {
        let repository = Repository {
            owner: "fixture".into(),
            name: ".github".into(),
        };
        let directory = Path::new("/chosen dir");
        let plan = Path::new("/temporary stage/release.plan");
        let request = Request {
            source: source(&repository),
            mode: Mode::Installed,
            platform: LINUX,
            version: None,
            scratch_parent: Path::new("/temporary stage"),
            install_dir: Some(directory),
            language: Some("-custom"),
            modify_path: false,
            replace_unmanaged: true,
        };
        let args = child_arguments(&request, plan, selected_version());
        assert_eq!(
            args,
            [
                "--plan-file",
                "/temporary stage/release.plan",
                "--version",
                "v1.2.3",
                "update",
                "--install-dir",
                "/chosen dir",
                "--no-modify-path",
                "--language=-custom"
            ]
        );
        let parsed = parse(args)?;
        assert_eq!(parsed.action, Action::Update);
        assert_eq!(parsed.plan_file.as_deref(), Some(plan));
        assert_eq!(parsed.install_dir.as_deref(), Some(directory));
        assert_eq!(parsed.version, Some(selected_version()));
        assert!(parsed.no_modify_path);
        assert!(!parsed.replace_unmanaged);
        Ok(())
    }

    #[test]
    fn quick_install_requests_normal_install_with_selected_version() -> Result<(), Grammar> {
        let repository = Repository {
            owner: "fixture".into(),
            name: ".github".into(),
        };
        let request = Request {
            source: source(&repository),
            mode: Mode::Quick,
            platform: LINUX,
            version: None,
            scratch_parent: Path::new("/temporary stage"),
            install_dir: None,
            language: None,
            modify_path: true,
            replace_unmanaged: true,
        };
        let args = child_arguments(
            &request,
            Path::new("/temporary stage/release.plan"),
            selected_version(),
        );
        assert_eq!(
            args,
            [
                "--plan-file",
                "/temporary stage/release.plan",
                "--version",
                "v1.2.3",
                "--replace-unmanaged"
            ]
        );
        let parsed = parse(args)?;
        assert_eq!(parsed.action, Action::Install);
        assert!(!parsed.quick);
        assert!(parsed.replace_unmanaged);
        Ok(())
    }

    #[test]
    fn installed_handoff_requires_a_destination_before_network_access() -> io::Result<()> {
        let repository = Repository {
            owner: "fixture".into(),
            name: ".github".into(),
        };
        let request = Request {
            source: source(&repository),
            mode: Mode::Installed,
            platform: LINUX,
            version: None,
            scratch_parent: Path::new("/temporary stage"),
            install_dir: None,
            language: None,
            modify_path: true,
            replace_unmanaged: false,
        };
        let cancellation = Cancellation::install()?;
        assert!(matches!(
            handoff(request, &cancellation),
            Err(Error::MissingInstallDir)
        ));
        Ok(())
    }
}
