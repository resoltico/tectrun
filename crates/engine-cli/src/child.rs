// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native argv for a typed application handoff and its public retry.

use std::ffi::OsString;

use tectrun_core::lifecycle::Selection;
use tectrun_lifecycle::{ChildCommand, ChildRequest, child_outcome};

use crate::cli::{Action, Flag};

pub(crate) fn arguments(command: &ChildCommand, private: bool) -> Vec<OsString> {
    let mut args = Vec::new();
    match &command.request {
        ChildRequest::Apply {
            plan,
            directory,
            version,
            selection,
            update,
            replace,
        } => {
            args.extend([
                Flag::PlanFile.name().into(),
                plan.as_os_str().to_owned(),
                Flag::Version.name().into(),
                format!("v{version}").into(),
            ]);
            if *selection != Selection::Saved {
                let intent = if *selection == Selection::Latest {
                    "latest"
                } else {
                    "exact"
                };
                args.push(
                    format!(
                        "{}={}:{intent}",
                        Flag::Handoff.name(),
                        child_outcome::VERSION
                    )
                    .into(),
                );
            }
            if *update {
                args.push(Action::Update.name().into());
            }
            args.extend([
                Flag::InstallDir.name().into(),
                directory.as_os_str().to_owned(),
            ]);
            if *replace {
                args.push(Flag::ReplaceUnmanaged.name().into());
            }
        }
        ChildRequest::Uninstall { record } => args.extend([
            Action::Uninstall.name().into(),
            Flag::RecordDir.name().into(),
            record.as_os_str().to_owned(),
        ]),
    }
    if private {
        args.push(format!("{}={}", Flag::PrivateOutcome.name(), child_outcome::VERSION).into());
    }
    if !command.modify_path {
        args.push(Flag::NoModifyPath.name().into());
    }
    if let Some(language) = &command.language {
        args.push(format!("{}={language}", Flag::Language.name()).into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Grammar, parse};

    #[test]
    fn child_and_retry_preserve_native_destination_and_release_intent() -> Result<(), Grammar> {
        let version = "1.2.3"
            .parse()
            .unwrap_or_else(|_| panic!("fixture version"));
        let directory = "/chosen dir".into();
        let command = ChildCommand {
            executable: "/temporary stage/engine".into(),
            request: ChildRequest::Apply {
                plan: "/temporary stage/release.plan".into(),
                directory,
                version,
                selection: Selection::Latest,
                update: true,
                replace: false,
            },
            modify_path: false,
            language: Some("-custom".into()),
        };
        for private in [false, true] {
            let parsed = parse(arguments(&command, private))?;
            assert_eq!(parsed.action, Action::Update);
            assert_eq!(
                parsed.install_dir.as_deref(),
                Some(std::path::Path::new("/chosen dir"))
            );
            assert_eq!(parsed.version, Some(version));
            assert_eq!(parsed.handoff, Some(Selection::Latest));
            assert_eq!(parsed.private_child, private);
            assert!(parsed.no_modify_path);
            assert_eq!(parsed.language.as_deref(), Some("-custom"));
        }
        Ok(())
    }
}
