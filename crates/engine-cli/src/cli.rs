// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native argv grammar for both the bootstrap and installed engine.

use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

use tectrun_core::grammar::Version;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Action {
    #[default]
    Install,
    Update,
    Uninstall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Flag {
    PlanFile,
    RecordDir,
    InstallDir,
    Version,
    Language,
    NoModifyPath,
    ReplaceUnmanaged,
    Uninstall,
    Help,
    Quick,
}

impl Flag {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::PlanFile => "--plan-file",
            Self::RecordDir => "--record-dir",
            Self::InstallDir => "--install-dir",
            Self::Version => "--version",
            Self::Language => "--language",
            Self::NoModifyPath => "--no-modify-path",
            Self::ReplaceUnmanaged => "--replace-unmanaged",
            Self::Uninstall => "--uninstall",
            Self::Help => "--help",
            Self::Quick => "--quick",
        }
    }

    const fn takes_value(self) -> bool {
        match self {
            Self::PlanFile
            | Self::RecordDir
            | Self::InstallDir
            | Self::Version
            | Self::Language => true,
            Self::NoModifyPath
            | Self::ReplaceUnmanaged
            | Self::Uninstall
            | Self::Help
            | Self::Quick => false,
        }
    }

    fn from_bytes(value: &[u8]) -> Option<Self> {
        [
            Self::PlanFile,
            Self::RecordDir,
            Self::InstallDir,
            Self::Version,
            Self::Language,
            Self::NoModifyPath,
            Self::ReplaceUnmanaged,
            Self::Uninstall,
            Self::Help,
            Self::Quick,
        ]
        .into_iter()
        .find(|flag| flag.name().as_bytes() == value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Grammar {
    UnknownArgument(OsString),
    MissingValue(Flag),
    UnexpectedValue(Flag),
    InvalidVersion,
    InvalidLanguage,
    ConflictingActions,
    Inapplicable(Flag),
    Duplicate(Flag),
    PlanRequired,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Arguments {
    pub(crate) action: Action,
    pub(crate) plan_file: Option<PathBuf>,
    pub(crate) record_dir: Option<PathBuf>,
    pub(crate) install_dir: Option<PathBuf>,
    pub(crate) version: Option<Version>,
    pub(crate) no_modify_path: bool,
    pub(crate) replace_unmanaged: bool,
    pub(crate) help: bool,
    pub(crate) language: Option<String>,
    pub(crate) quick: bool,
}

impl Arguments {
    fn choose(&mut self, action: Action) -> Result<(), Grammar> {
        if self.action != Action::Install && self.action != action {
            return Err(Grammar::ConflictingActions);
        }
        self.action = action;
        Ok(())
    }

    fn check(&self) -> Result<(), Grammar> {
        if self.record_dir.is_some()
            && (self.action != Action::Uninstall
                || self.plan_file.is_some()
                || self.install_dir.is_some())
        {
            return Err(Grammar::Inapplicable(Flag::RecordDir));
        }
        if self.action == Action::Uninstall {
            if self.version.is_some() {
                return Err(Grammar::Inapplicable(Flag::Version));
            }
            if self.replace_unmanaged {
                return Err(Grammar::Inapplicable(Flag::ReplaceUnmanaged));
            }
        }
        if self.quick {
            if self.action != Action::Install {
                return Err(Grammar::Inapplicable(Flag::Quick));
            }
            if self.plan_file.is_none() {
                return Err(Grammar::PlanRequired);
            }
        }
        Ok(())
    }
}

pub(crate) fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Arguments, Grammar> {
    let mut options = Arguments::default();
    let mut argv = arguments.into_iter();
    while let Some(argument) = argv.next() {
        let bytes = argument.as_encoded_bytes();
        match bytes {
            b"update" => {
                options.choose(Action::Update)?;
                continue;
            }
            b"uninstall" => {
                options.choose(Action::Uninstall)?;
                continue;
            }
            _ => {}
        }

        let equal = bytes.iter().position(|byte| *byte == b'=');
        let token = equal.map_or(bytes, |index| &bytes[..index]);
        let Some(flag) = Flag::from_bytes(token) else {
            return Err(Grammar::UnknownArgument(argument));
        };
        let attached = equal.map(|index| {
            // SAFETY: bytes came from this native string. Splitting immediately
            // after an ASCII delimiter preserves a native encoding boundary.
            unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[index + 1..]) }.to_os_string()
        });
        if attached.is_some() && !flag.takes_value() {
            return Err(Grammar::UnexpectedValue(flag));
        }
        match flag {
            Flag::PlanFile => {
                let path = value(&mut argv, flag, attached)?;
                if options.plan_file.replace(path.into()).is_some() {
                    return Err(Grammar::Duplicate(flag));
                }
            }
            Flag::RecordDir => {
                let path = value(&mut argv, flag, attached)?;
                if options.record_dir.replace(path.into()).is_some() {
                    return Err(Grammar::Duplicate(flag));
                }
            }
            Flag::InstallDir => {
                options.install_dir = Some(value(&mut argv, flag, attached)?.into());
            }
            Flag::Version => {
                let version = value(&mut argv, flag, attached)?;
                options.version = Some(
                    version
                        .to_str()
                        .and_then(|text| Version::parse_tag(text).ok())
                        .ok_or(Grammar::InvalidVersion)?,
                );
            }
            Flag::Language => {
                let language = value(&mut argv, flag, attached)?;
                options.language = Some(
                    language
                        .into_string()
                        .map_err(|_| Grammar::InvalidLanguage)?,
                );
            }
            Flag::NoModifyPath => options.no_modify_path = true,
            Flag::ReplaceUnmanaged => options.replace_unmanaged = true,
            Flag::Uninstall => options.choose(Action::Uninstall)?,
            Flag::Help => options.help = true,
            Flag::Quick => options.quick = true,
        }
    }
    options.check()?;
    Ok(options)
}

fn value(
    argv: &mut impl Iterator<Item = OsString>,
    flag: Flag,
    attached: Option<OsString>,
) -> Result<OsString, Grammar> {
    attached
        .or_else(|| {
            argv.next()
                .filter(|value| !value.as_encoded_bytes().starts_with(b"-"))
        })
        .filter(|value| !OsStr::is_empty(value))
        .ok_or(Grammar::MissingValue(flag))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(arguments: &[&str]) -> Result<Arguments, Grammar> {
        parse(arguments.iter().map(OsString::from))
    }

    #[test]
    fn one_grammar_preserves_forwarded_gnu_arguments() -> Result<(), Grammar> {
        let unix = parse_text(&[
            "--plan-file",
            "/tmp/release plan",
            "--install-dir=/home/User/sample dir",
            "--version",
            "v1.2.3",
            "--no-modify-path",
            "--replace-unmanaged",
            "--language=lv",
        ])?;
        assert_eq!(unix.action, Action::Install);
        assert_eq!(unix.plan_file, Some(PathBuf::from("/tmp/release plan")));
        assert_eq!(
            unix.install_dir,
            Some(PathBuf::from("/home/User/sample dir"))
        );
        assert_eq!(
            unix.version.map(|version| version.to_string()),
            Some("1.2.3".into())
        );
        assert!(unix.no_modify_path && unix.replace_unmanaged);
        assert_eq!(unix.language.as_deref(), Some("lv"));

        let windows = parse_text(&[
            "--install-dir",
            r"C:\Example Path",
            "update",
            "--version=v2.0.0",
        ])?;
        assert_eq!(windows.action, Action::Update);
        assert_eq!(windows.install_dir, Some(PathBuf::from(r"C:\Example Path")));
        assert_eq!(
            windows.version.map(|version| version.to_string()),
            Some("2.0.0".into())
        );
        assert_eq!(
            parse_text(&["--uninstall", "--install-dir", r"C:\Example Path"])?,
            parse_text(&["uninstall", "--install-dir", r"C:\Example Path"])?
        );
        assert_eq!(parse_text(&[])?, Arguments::default());
        let help = parse_text(&["--help", "--language", "ja"])?;
        assert!(help.help);
        assert_eq!(help.language.as_deref(), Some("ja"));
        Ok(())
    }

    #[test]
    fn rejects_bad_values_removed_flags_and_invalid_combinations() {
        for (arguments, expected) in [
            (
                &["--install-dir"][..],
                Grammar::MissingValue(Flag::InstallDir),
            ),
            (
                &["--install-dir=", "--help"][..],
                Grammar::MissingValue(Flag::InstallDir),
            ),
            (
                &["--version", "--help"][..],
                Grammar::MissingValue(Flag::Version),
            ),
            (&["--version", "1.2.3"][..], Grammar::InvalidVersion),
            (&["--version=v01.2.3"][..], Grammar::InvalidVersion),
            (
                &["--no-modify-path=1"][..],
                Grammar::UnexpectedValue(Flag::NoModifyPath),
            ),
            (
                &["--public"][..],
                Grammar::UnknownArgument("--public".into()),
            ),
            (
                &["-InstallDir"][..],
                Grammar::UnknownArgument("-InstallDir".into()),
            ),
            (&["update", "--uninstall"][..], Grammar::ConflictingActions),
            (&["--uninstall", "update"][..], Grammar::ConflictingActions),
            (
                &["uninstall", "--version", "v1.2.3"][..],
                Grammar::Inapplicable(Flag::Version),
            ),
            (
                &["uninstall", "--replace-unmanaged"][..],
                Grammar::Inapplicable(Flag::ReplaceUnmanaged),
            ),
            (
                &["--plan-file=good", "--plan-file=other"][..],
                Grammar::Duplicate(Flag::PlanFile),
            ),
            (
                &["--record-dir=/tmp/record"][..],
                Grammar::Inapplicable(Flag::RecordDir),
            ),
            (
                &[
                    "uninstall",
                    "--record-dir=/tmp/record",
                    "--install-dir=/tmp/other",
                ][..],
                Grammar::Inapplicable(Flag::RecordDir),
            ),
            (&["--quick"][..], Grammar::PlanRequired),
            (
                &["--quick", "uninstall", "--plan-file=plan"][..],
                Grammar::Inapplicable(Flag::Quick),
            ),
        ] {
            assert_eq!(parse_text(arguments), Err(expected), "{arguments:?}");
        }
    }

    #[test]
    fn internal_bootstrap_and_reexec_arguments_have_narrow_scope() -> Result<(), Grammar> {
        let quick = parse_text(&[
            "--quick",
            "--plan-file=/tmp/plan",
            "--install-dir=/tmp/install",
        ])?;
        assert!(quick.quick);
        assert_eq!(quick.action, Action::Install);
        assert_eq!(quick.plan_file, Some(PathBuf::from("/tmp/plan")));
        let reexec = parse_text(&["uninstall", "--record-dir=/tmp/record"])?;
        assert_eq!(reexec.action, Action::Uninstall);
        assert_eq!(reexec.record_dir, Some(PathBuf::from("/tmp/record")));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn attached_and_separate_paths_preserve_unix_bytes() -> Result<(), Grammar> {
        use std::os::unix::ffi::OsStringExt;
        let path = OsString::from_vec(b"/tmp/caf\xe9".to_vec());
        let mut attached = b"--install-dir=".to_vec();
        attached.extend(b"/tmp/caf\xe9");
        let direct = parse([OsString::from("--install-dir"), path.clone()])?;
        let inline = parse([OsString::from_vec(attached)])?;
        assert_eq!(direct.install_dir, Some(PathBuf::from(path)));
        assert_eq!(direct, inline);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn attached_and_separate_paths_preserve_windows_code_units() -> Result<(), Grammar> {
        use std::os::windows::ffi::OsStringExt;
        let mut path_units: Vec<_> = r"C:\fixture\".encode_utf16().collect();
        path_units.push(0xd800);
        let path = OsString::from_wide(&path_units);
        let mut inline: Vec<_> = "--install-dir=".encode_utf16().collect();
        inline.extend(path_units);
        let direct = parse([OsString::from("--install-dir"), path.clone()])?;
        let inline = parse([OsString::from_wide(&inline)])?;
        assert_eq!(direct.install_dir, Some(PathBuf::from(path)));
        assert_eq!(direct, inline);
        Ok(())
    }
}
