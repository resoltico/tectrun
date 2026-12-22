// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{fmt::Debug, io, path::Path};

use tectrun_core::{
    grammar::VERSION_PROBE_SECONDS,
    language::Language,
    lifecycle,
    messages::Message,
    outcome::{Outcome, Refusal, Signal},
    path_edit::PathAdmission,
};
use tectrun_os::{
    console::{self, Stream},
    download::DownloadError,
    path_transaction::{Notice, RetainedReason},
    session,
};

use crate::{cli::Grammar, exit::Status};

#[derive(Debug)]
pub(crate) enum Failure {
    Usage(Grammar),
    Refusal(Refusal, String),
    Unexpected(String),
    Cleanup(String),
    ResultAfterCommit(String),
    Interrupted(Signal),
}

impl Failure {
    pub(crate) fn result_after_commit(error: io::Error, status: Outcome) -> Self {
        if status == Outcome::CommittedCleanupIncomplete {
            Self::Cleanup(error.to_string())
        } else {
            Self::ResultAfterCommit(error.to_string())
        }
    }

    pub(crate) fn unexpected(error: impl Debug) -> Self {
        Self::Unexpected(format!("{error:?}"))
    }

    pub(crate) fn refusal(kind: Refusal, detail: impl Into<String>) -> Self {
        Self::Refusal(kind, detail.into())
    }
}

impl From<Refusal> for Failure {
    fn from(kind: Refusal) -> Self {
        Self::refusal(kind, String::new())
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Unexpected(error.to_string())
    }
}

pub(crate) struct Presentation {
    language: Language,
}

impl Presentation {
    pub(crate) fn new() -> Self {
        Self {
            language: Language::En,
        }
    }

    pub(crate) fn select(
        &mut self,
        preference: Option<&str>,
        allowed: &[Language],
    ) -> io::Result<()> {
        let environment = session::variable("TECTRUN_LANG");
        self.language = tectrun_os::locale::resolve(
            preference,
            environment.as_deref().and_then(std::ffi::OsStr::to_str),
            allowed,
        )?;
        if let Some(notice) = self.language.translation_notice() {
            write(Stream::Diagnostic, &notice)?;
        }
        Ok(())
    }

    pub(crate) fn result(&self, message: Message<'_>) -> io::Result<()> {
        write(Stream::Result, &message.render(self.language))
    }

    pub(crate) fn diagnostic(&self, message: Message<'_>) -> io::Result<()> {
        write(Stream::Diagnostic, &message.render(self.language))
    }

    pub(crate) fn download_failure(&self, error: DownloadError) -> Failure {
        if let Some(signal) = error.interruption() {
            if matches!(error, DownloadError::Cleanup { .. }) {
                let _ = self.diagnostic(Message::OperationFailed {
                    detail: &inert(&format!("{error:?}")),
                });
            }
            Failure::Interrupted(signal)
        } else {
            Failure::unexpected(error)
        }
    }

    pub(crate) fn command(&self, command: &str) -> io::Result<()> {
        write(Stream::Diagnostic, command)
    }

    pub(crate) fn finish(&self, failure: Failure) -> Status {
        let status = match failure {
            Failure::Usage(grammar) => Status::Usage(grammar),
            Failure::Refusal(kind, detail) => {
                let detail = inert(&detail);
                let message = match kind {
                    Refusal::AmbientUninstall => {
                        Message::UseExplicitUninstall { variable: &detail }
                    }
                    Refusal::RequestedReleaseMismatch => Message::ThisInstallerIsForVObtain {
                        release_version: &detail,
                    },
                    Refusal::LegacyRecord => Message::RecordFormatObsolete { format: &detail },
                    Refusal::UnsupportedRecordFormat => {
                        Message::RecordFormatUnsupported { format: &detail }
                    }
                    Refusal::RecordIntegrity | Refusal::JournalIntegrity => {
                        Message::RecordInvalid { detail: &detail }
                    }
                    Refusal::UnsupportedTarget | Refusal::UnsupportedPlatform => {
                        Message::NoReleaseTargetFor { system: &detail }
                    }
                    Refusal::InstallationBusy => Message::OperationLocked,
                    Refusal::InstallationLockMissing => Message::OperationLockMissing,
                    Refusal::InstallationNeedsRecovery => Message::OperationNeedsRecovery,
                    Refusal::PathBusy => Message::PathEditBusy,
                    Refusal::InvalidDownloadBase => Message::TheReleaseMirrorMustBeHttps,
                    Refusal::InvalidInstallDirectory => Message::CouldNotResolveInstallDirectory {
                        install_dir: &detail,
                    },
                    Refusal::NonlocalInstallDirectory => Message::AFullyQualifiedOrdinaryLocalDrive,
                    Refusal::ReparsePointAncestor => Message::ReparsePointInInstallerState,
                    Refusal::DigestMismatch => Message::TheSha256DigestDiffersFor { item: &detail },
                    Refusal::ProbeTimedOut => Message::ProbeTimedOut {
                        seconds: VERSION_PROBE_SECONDS,
                    },
                    Refusal::Installation(lifecycle::Refusal::UnmanagedExecutable) => {
                        Message::UnmanagedTarget { path: &detail }
                    }
                    Refusal::Installation(lifecycle::Refusal::UnreadableExecutable) => {
                        Message::ReceiptlessTargetIsNotAReadable { binary: &detail }
                    }
                    Refusal::Installation(lifecycle::Refusal::NonRegularTarget) => {
                        Message::TargetIsNotAnOrdinaryFile { binary: &detail }
                    }
                    Refusal::Installation(lifecycle::Refusal::OwnershipChanged) => {
                        Message::ManagedExecutableWasModified { binary: &detail }
                    }
                    Refusal::Installation(
                        lifecycle::Refusal::NotInstalled | lifecycle::Refusal::TooManyPathEdits,
                    )
                    | Refusal::SourceRepositoryMismatch
                    | Refusal::UnsafeArchive
                    | Refusal::ProbeMismatch => Message::OperationFailed { detail: &detail },
                };
                let _ = self.diagnostic(message);
                Status::Operation(Outcome::Refused(kind))
            }
            Failure::Unexpected(error) | Failure::ResultAfterCommit(error) => {
                let _ = self.diagnostic(Message::OperationFailed {
                    detail: &inert(&error),
                });
                Status::Operation(Outcome::Failed)
            }
            Failure::Cleanup(error) => {
                let _ = self.diagnostic(Message::OperationFailed {
                    detail: &inert(&error),
                });
                Status::Operation(Outcome::CommittedCleanupIncomplete)
            }
            Failure::Interrupted(signal) => Status::Operation(Outcome::Interrupted(signal)),
        };
        if let Status::Usage(grammar) = &status {
            let detail;
            let message = match grammar {
                Grammar::UnknownArgument(arg) => {
                    detail = inert(&arg.to_string_lossy());
                    Message::UnknownOption { item: &detail }
                }
                Grammar::MissingValue(flag) => Message::ArgumentNeedsValue {
                    option: flag.name(),
                },
                Grammar::UnexpectedValue(flag) => Message::ArgumentUnexpectedValue {
                    option: flag.name(),
                },
                Grammar::Inapplicable(flag) => Message::ArgumentInapplicable {
                    option: flag.name(),
                },
                Grammar::Duplicate(flag) => Message::ArgumentDuplicate {
                    option: flag.name(),
                },
                Grammar::InvalidVersion => Message::ArgumentInvalid {
                    option: "--version",
                },
                Grammar::InvalidLanguage => Message::ArgumentInvalid {
                    option: "--language",
                },
                Grammar::ConflictingActions => Message::ArgumentConflict,
                Grammar::PlanRequired => Message::ReleasePlanRequired,
            };
            let _ = self.diagnostic(message);
            let _ = self.diagnostic(Message::RunWithHelpForOptions);
        }
        status
    }

    pub(crate) fn notice(&self, notice: &Notice) -> io::Result<()> {
        let file_name;
        let message = match notice {
            Notice::ExplorerWarning => Message::PathWasSavedExplorerNotificationDid,
            Notice::Admission(PathAdmission::AlreadyPresent | PathAdmission::Edit) => return Ok(()),
            Notice::Admission(PathAdmission::Disabled) => Message::LeftUnchangedByNoModifyPath,
            Notice::Admission(PathAdmission::Unrepresentable) => {
                Message::AColonCannotBeRepresentedIn
            }
            Notice::Admission(PathAdmission::SharedDirectory) => {
                Message::LeftUnchangedBecauseOtherFilesShare
            }
            Notice::CreatedFileKept(file) => {
                file_name = session::path_from_record(file)
                    .as_deref()
                    .map_or_else(String::new, display);
                Message::StartupFilePreservedAfterRemoval { file: &file_name }
            }
            Notice::Retained {
                file: Some(file),
                reason,
            } => {
                file_name = session::path_from_record(file)
                    .as_deref()
                    .map_or_else(String::new, display);
                match reason {
                    RetainedReason::MissingOrChanged => {
                        Message::RecordedStartupEntryWasEditedOr { file: &file_name }
                    }
                    RetainedReason::Duplicate => {
                        Message::MultipleIdenticalStartupEntriesWereLeft { file: &file_name }
                    }
                }
            }
            Notice::Retained { file: None, .. } => Message::RetainedPathAfterUninstall,
        };
        self.diagnostic(message)
    }
}

pub(crate) fn display(path: &Path) -> String {
    inert(&path.to_string_lossy()).replace('\n', "\\n")
}

pub(crate) fn inert(input: &str) -> String {
    let mut rendered = String::new();
    for character in input.chars() {
        if character.is_control() && character != '\n'
            || matches!(character, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            rendered.extend(character.escape_default());
        } else {
            rendered.push(character);
        }
    }
    rendered
}

fn write(stream: Stream, text: &str) -> io::Result<()> {
    console::write(stream, &format!("{text}\n"))
}
