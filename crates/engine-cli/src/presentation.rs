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
use tectrun_lifecycle::PathNotice;
use tectrun_terminal::console::{self, Stream};

use crate::{
    cli::{Flag, Grammar},
    exit::Status,
};

#[derive(Debug)]
pub(crate) enum Failure {
    Usage(Grammar),
    Refusal(Refusal, String),
    Unexpected(String),
    PriorCleanup(String),
    CommitUnconfirmed(String),
    Interrupted(Signal),
}

impl Failure {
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
        let environment = tectrun_terminal::language_override();
        self.language = tectrun_terminal::locale::resolve(
            preference,
            environment.as_deref().and_then(std::ffi::OsStr::to_str),
            allowed,
        )?;
        Ok(())
    }

    pub(crate) fn announce_locale(&self) {
        if let Some(notice) = self.language.translation_notice() {
            let _ = write(Stream::Diagnostic, &notice);
        }
    }

    pub(crate) fn result(&self, message: Message<'_>) -> io::Result<()> {
        write(Stream::Result, &message.render(self.language))
    }

    pub(crate) fn diagnostic(&self, message: Message<'_>) -> io::Result<()> {
        write(Stream::Diagnostic, &message.render(self.language))
    }

    pub(crate) fn application_failure(&self, error: tectrun_lifecycle::Failure) -> Failure {
        use tectrun_lifecycle::Failure as Application;
        match error {
            Application::Refusal(kind, detail) => Failure::Refusal(kind, detail),
            Application::Unexpected(detail) => Failure::Unexpected(detail),
            Application::InstalledEngineRequired => Failure::Usage(Grammar::PlanRequired),
            Application::InapplicableReplacement => {
                Failure::Usage(Grammar::Inapplicable(Flag::ReplaceUnmanaged))
            }
            Application::TransferInterrupted { signal, cleanup } => {
                let _ = self.diagnostic(Message::OperationFailed {
                    detail: &inert(&cleanup),
                });
                Failure::Interrupted(signal)
            }
            Application::PriorCleanup(error) => Failure::PriorCleanup(format!("{error:?}")),
            Application::CommitUnconfirmed(error) => {
                Failure::CommitUnconfirmed(format!("{error:?}"))
            }
            Application::ProbeMismatch {
                command,
                version,
                output,
            } => {
                let _ = self.diagnostic(Message::ExpectedTheDownloadedProgramToReport {
                    command_name: &command,
                    version: &version.to_string(),
                });
                Failure::refusal(Refusal::ProbeMismatch, output)
            }
            Application::Interrupted(signal) => Failure::Interrupted(signal),
        }
    }

    pub(crate) fn committed_result(&self, message: Message<'_>) {
        if let Err(error) = self.result(message) {
            let _ = self.diagnostic(Message::OperationFailed {
                detail: &error.to_string(),
            });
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
                    Refusal::UnsupportedRecordFormat => {
                        Message::RecordFormatUnsupported { format: &detail }
                    }
                    Refusal::ReleasePlanIntegrity => {
                        Message::InvalidReleasePlan { detail: &detail }
                    }
                    Refusal::ReleaseTagMismatch => Message::ReleaseTagMismatch,
                    Refusal::SourceRepositoryMismatch => {
                        Message::ReleaseSourceMismatch { product: &detail }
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
                    Refusal::Installation(lifecycle::Refusal::ImplicitDowngrade) => {
                        Message::ImplicitDowngrade
                    }
                    Refusal::Installation(lifecycle::Refusal::OwnershipChanged) => {
                        Message::ManagedExecutableWasModified { binary: &detail }
                    }
                    Refusal::Installation(
                        lifecycle::Refusal::NotInstalled | lifecycle::Refusal::TooManyPathEdits,
                    )
                    | Refusal::UnsafeArchive
                    | Refusal::ProbeMismatch => Message::OperationFailed { detail: &detail },
                };
                let _ = self.diagnostic(message);
                Status::Operation(Outcome::Refused(kind))
            }
            Failure::Unexpected(error) => {
                let _ = self.diagnostic(Message::OperationFailed {
                    detail: &inert(&error),
                });
                Status::Operation(Outcome::Failed)
            }
            Failure::CommitUnconfirmed(detail) => {
                let _ = self.diagnostic(Message::CommitUnconfirmed {
                    detail: &inert(&detail),
                });
                Status::Operation(Outcome::Unconfirmed)
            }
            Failure::PriorCleanup(detail) => {
                let _ = self.diagnostic(Message::PriorCleanupIncomplete {
                    detail: &inert(&detail),
                });
                Status::Operation(Outcome::Failed)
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
                Grammar::UnsupportedHandoff => Message::UnsupportedHandoff,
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

    pub(crate) fn notice(&self, notice: &PathNotice) -> io::Result<()> {
        let file_name;
        let message = match notice {
            PathNotice::ExplorerNotificationFailed => Message::PathWasSavedExplorerNotificationDid,
            PathNotice::Admission(PathAdmission::AlreadyPresent | PathAdmission::Edit) => {
                return Ok(());
            }
            PathNotice::Admission(PathAdmission::Disabled) => Message::LeftUnchangedByNoModifyPath,
            PathNotice::Admission(PathAdmission::Unrepresentable) => {
                Message::AColonCannotBeRepresentedIn
            }
            PathNotice::Admission(PathAdmission::SharedDirectory) => {
                Message::LeftUnchangedBecauseOtherFilesShare
            }
            PathNotice::StartupFileKept(file) => {
                file_name = display(file);
                Message::StartupFilePreservedAfterRemoval { file: &file_name }
            }
            PathNotice::StartupEntryChanged(file) => {
                file_name = display(file);
                Message::RecordedStartupEntryWasEditedOr { file: &file_name }
            }
            PathNotice::DuplicateStartupEntries(file) => {
                file_name = display(file);
                Message::MultipleIdenticalStartupEntriesWereLeft { file: &file_name }
            }
            PathNotice::UserPathRetained => Message::RetainedPathAfterUninstall,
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
