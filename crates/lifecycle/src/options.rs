// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Resolve product-scoped environment options over the parsed command.

use std::{ffi::OsString, path::PathBuf};

use tectrun_core::{grammar::Version, outcome::Refusal};
use tectrun_os::download::DownloadBase;

use crate::invocation::Request as Arguments;
use tectrun_core::lifecycle::Capability as Action;

#[derive(Debug)]
pub(super) struct Options {
    pub(crate) install_dir: Option<PathBuf>,
    pub(crate) version: Option<Version>,
    pub(crate) modify_path: bool,
    pub(crate) download_base: Option<DownloadBase>,
}

pub(super) fn resolve(
    args: &Arguments,
    prefix: &str,
    release: Option<Version>,
    mut variable: impl FnMut(&str) -> Option<OsString>,
) -> Result<Options, Refusal> {
    let mut get =
        |suffix| variable(&format!("{prefix}_{suffix}")).filter(|value| !value.is_empty());
    if get("UNINSTALL").is_some_and(|value| value == "1") {
        return Err(Refusal::AmbientUninstall);
    }

    let install_dir = args
        .install_dir
        .clone()
        .or_else(|| get("INSTALL_DIR").map(PathBuf::from));
    let modify_path =
        !args.no_modify_path && get("NO_MODIFY_PATH").is_none_or(|value| value != "1");
    let version = match args.action {
        Action::Install if !args.quick => {
            let requested = match args.version {
                Some(version) => Some(version),
                None => get("VERSION")
                    .map(|value| {
                        let version = value.to_str().ok_or(Refusal::RequestedReleaseMismatch)?;
                        let normalized = version.strip_prefix('v').unwrap_or(version);
                        normalized
                            .parse::<Version>()
                            .map_err(|_| Refusal::RequestedReleaseMismatch)
                    })
                    .transpose()?,
            };
            if release
                .zip(requested)
                .is_some_and(|(release, requested)| release != requested)
            {
                return Err(Refusal::RequestedReleaseMismatch);
            }
            release.or(requested)
        }
        Action::Install | Action::Update => args.version,
        Action::Uninstall | Action::Status => None,
    };
    let download_base = match args.action {
        Action::Install | Action::Update => get("DOWNLOAD_BASE")
            .map(|value| DownloadBase::parse(&value).map_err(|_| Refusal::InvalidDownloadBase))
            .transpose()?,
        Action::Uninstall | Action::Status => None,
    };

    Ok(Options {
        install_dir,
        version,
        modify_path,
        download_base,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve_fixture(args: &Arguments, environment: &[(&str, &str)]) -> Result<Options, Refusal> {
        let Ok(release) = "1.2.3".parse() else {
            panic!("valid fixture version")
        };
        resolve(args, "SAMPLE", Some(release), |name| {
            environment
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    #[test]
    fn install_matches_release_and_respects_argument_precedence() -> Result<(), Refusal> {
        let platform_path = if cfg!(windows) {
            r"C:\mirror"
        } else {
            "/media/mirror"
        };
        let environment = [
            ("SAMPLE_VERSION", "1.2.3"),
            ("SAMPLE_DOWNLOAD_BASE", platform_path),
            ("SAMPLE_INSTALL_DIR", platform_path),
            ("SAMPLE_NO_MODIFY_PATH", "1"),
            ("OTHER_UNINSTALL", "1"),
        ];
        let installed = resolve_fixture(&Arguments::default(), &environment)?;
        assert_eq!(installed.install_dir, Some(PathBuf::from(platform_path)));
        assert_eq!(
            installed.version.map(|version| version.to_string()),
            Some("1.2.3".into())
        );
        assert!(!installed.modify_path);
        assert!(installed.download_base.is_some());
        assert!(matches!(
            resolve_fixture(&Arguments::default(), &[("SAMPLE_VERSION", "v1.2.4")]),
            Err(Refusal::RequestedReleaseMismatch)
        ));
        assert!(matches!(
            resolve_fixture(&Arguments::default(), &[("SAMPLE_VERSION", "v1.02.3")]),
            Err(Refusal::RequestedReleaseMismatch)
        ));
        let Ok(version) = "1.2.3".parse() else {
            panic!("valid fixture version")
        };
        let explicit = Arguments {
            version: Some(version),
            install_dir: Some(PathBuf::from("chosen")),
            no_modify_path: true,
            ..Arguments::default()
        };
        let resolved = resolve_fixture(
            &explicit,
            &[
                ("SAMPLE_VERSION", "1.2.4"),
                ("SAMPLE_INSTALL_DIR", "ambient"),
            ],
        )?;
        assert_eq!(resolved.install_dir, Some(PathBuf::from("chosen")));
        assert_eq!(resolved.version, Some(version));
        assert!(!resolved.modify_path);
        Ok(())
    }

    #[test]
    fn rejects_ambient_removal_even_for_explicit_uninstall() {
        for action in [Action::Install, Action::Uninstall, Action::Update] {
            let args = Arguments {
                action,
                ..Arguments::default()
            };
            assert!(matches!(
                resolve_fixture(&args, &[("SAMPLE_UNINSTALL", "1")]),
                Err(Refusal::AmbientUninstall)
            ));
        }
    }

    #[test]
    fn installed_actions_ignore_ambient_version_and_uninstall_stays_offline() -> Result<(), Refusal>
    {
        let environment = [
            ("SAMPLE_VERSION", "999.0.0"),
            ("SAMPLE_DOWNLOAD_BASE", "invalid"),
        ];
        let uninstall = resolve_fixture(
            &Arguments {
                action: Action::Uninstall,
                ..Arguments::default()
            },
            &environment,
        )?;
        assert_eq!(uninstall.version, None);
        assert!(uninstall.download_base.is_none());

        let update = Arguments {
            action: Action::Update,
            ..Arguments::default()
        };
        assert_eq!(resolve_fixture(&update, &environment[..1])?.version, None);
        assert!(matches!(
            resolve_fixture(&update, &environment),
            Err(Refusal::InvalidDownloadBase)
        ));
        let Ok(version) = "999.0.0".parse() else {
            panic!("valid target version")
        };
        let update = Arguments {
            version: Some(version),
            ..update
        };
        assert_eq!(resolve_fixture(&update, &[])?.version, Some(version));
        Ok(())
    }

    #[test]
    fn invalid_download_base_is_a_refusal_not_a_usage_error() {
        assert!(matches!(
            resolve_fixture(
                &Arguments::default(),
                &[("SAMPLE_DOWNLOAD_BASE", "http://example.test")]
            ),
            Err(Refusal::InvalidDownloadBase)
        ));
    }
}
