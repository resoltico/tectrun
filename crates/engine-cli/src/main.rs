// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

mod child;
mod cli;
mod exit;
mod help;
mod presentation;
mod shell;
mod status;

use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use tectrun_core::{messages::Message, outcome::Outcome, profile::Os};
use tectrun_lifecycle::{
    ChildOutcome, ChildReport, CommitEffect, CommitReport, InstalledActions, Invocation, Operation,
    Profile, Retry, Source, finish_bootstrap,
};

use crate::{
    cli::{Action, Arguments, Grammar},
    exit::Status,
    presentation::{Failure, Presentation, display},
};

fn main() -> ExitCode {
    let mut presentation = Presentation::new();
    let mut keep_bootstrap = false;
    let arguments = cli::parse(tectrun_terminal::arguments());
    let (status, plan, private) = match &arguments {
        Ok(arguments) => {
            let status = run(arguments, &mut presentation, &mut keep_bootstrap)
                .unwrap_or_else(|failure| presentation.finish(failure));
            (
                status,
                arguments.plan_file.as_deref(),
                arguments.private_child,
            )
        }
        Err(grammar) => (
            presentation.finish(Failure::Usage(grammar.clone())),
            None,
            false,
        ),
    };
    let finish = finish_bootstrap(plan, status.bootstrap_outcome(), keep_bootstrap);
    if let Some(path) = finish.retained.as_deref() {
        report_retained(&[path.to_owned()], &presentation);
    }
    if let Some(detail) = finish.diagnostic {
        let _ = presentation.diagnostic(Message::OperationFailed { detail: &detail });
    }
    finish
        .outcome
        .map_or(status, Status::Operation)
        .code(private)
}

fn run(
    args: &Arguments,
    presentation: &mut Presentation,
    keep_bootstrap: &mut bool,
) -> Result<Status, Failure> {
    let source = if let Some(plan) = &args.plan_file {
        Source::Saved(plan)
    } else if let Some(record) = &args.record_dir {
        Source::RemovalCopy(record)
    } else if args.action == Action::Install && !args.help {
        return Err(Failure::Usage(Grammar::PlanRequired));
    } else {
        Source::Installed
    };
    let invocation = Invocation::open(source);
    if args.help {
        let profile = invocation
            .as_ref()
            .map_or_else(|_| Profile::default(), Invocation::profile);
        presentation.select(args.language.as_deref(), &profile.languages)?;
        presentation.announce_locale();
        help::show(&profile.name, presentation)?;
        return Ok(Status::Operation(Outcome::Completed));
    }
    let invocation = invocation.map_err(|error| presentation.application_failure(error))?;
    let request = args.request();
    if args.action == Action::Status {
        let status = invocation
            .inspect(&request, args.online)
            .map_err(|error| presentation.application_failure(error))?;
        return status::render(status, args.language.as_deref(), presentation)
            .map(Status::Operation);
    }
    let execution = invocation.execute(&request, child::arguments);
    // Rendering starts after the application has released its installation locks.
    let _ = presentation.select(args.language.as_deref(), &execution.profile.languages);
    presentation.announce_locale();
    report_retained(&execution.recovered_paths, presentation);
    let report = execution
        .result
        .map_err(|error| presentation.application_failure(error))?;
    match report {
        Operation::Committed(report) => Ok(Status::Operation(render_commit(
            report,
            invocation.os(),
            presentation,
        ))),
        Operation::Child(report) => Ok(Status::Child(render_child(
            report,
            invocation.os(),
            presentation,
        ))),
        Operation::Replacement { failure, retry } => {
            *keep_bootstrap = retry.bootstrap_directory.is_some();
            #[cfg(windows)]
            if let Some(directory) = &retry.bootstrap_directory {
                report_retained(&[directory.clone()], presentation);
            }
            let _ = presentation.diagnostic(Message::ReplacementCommand);
            let _ = render_retry(&retry, invocation.os(), true, presentation);
            Err(presentation.application_failure(failure))
        }
    }
}

fn report_retained(paths: &[PathBuf], presentation: &Presentation) {
    for path in paths {
        let _ = presentation.diagnostic(Message::TemporaryFilesRetained {
            path: &display(path),
        });
    }
}

fn render_commit(report: CommitReport, os: Os, presentation: &Presentation) -> Outcome {
    for notice in &report.notices {
        let _ = presentation.notice(notice);
    }
    report_retained(&report.retained, presentation);
    let removed = match report.effect {
        CommitEffect::Removed { product_name } => {
            presentation.committed_result(Message::HasBeenUninstalled {
                name: &product_name,
            });
            true
        }
        CommitEffect::Installed {
            executable,
            command,
            backup,
            actions,
        } => {
            presentation.committed_result(Message::InstalledAt {
                binary: &display(&executable),
            });
            if let Some(backup) = backup {
                presentation.committed_result(Message::KeepTheOriginalExecutableAt {
                    command_name: &command,
                    recovery: &display(&backup),
                });
            }
            show_installed_actions(&actions, os, presentation);
            false
        }
    };
    if let Some(detail) = report.cleanup_error {
        let path = display(&report.directory);
        let message = if removed {
            Message::UninstallCommittedCleanupIncomplete { path: &path }
        } else {
            Message::InstallActiveCleanupIncomplete { path: &path }
        };
        let _ = presentation.diagnostic(message);
        let _ = presentation.diagnostic(Message::CleanupPathDetail {
            path: &path,
            detail: &detail,
        });
        Outcome::CommittedCleanupIncomplete
    } else {
        Outcome::Committed
    }
}

fn show_installed_actions(actions: &InstalledActions, os: Os, presentation: &Presentation) {
    let [update, uninstall] = actions
        .commands()
        .map(|command| shell::command(os, command.executable, &[command.action.name().into()]));
    if let (Some(update), Some(uninstall)) = (update, uninstall) {
        presentation.committed_result(Message::InstalledEngineCommands {
            update: &update,
            uninstall: &uninstall,
        });
    } else {
        presentation.committed_result(Message::InstalledEngineManual {
            engine: &display(actions.engine()),
        });
    }
}

fn render_child(mut report: ChildReport, os: Os, presentation: &Presentation) -> ChildOutcome {
    if let Some(path) = report.retained.take() {
        report_retained(&[path], presentation);
    }
    if let Some(detail) = report.diagnostic {
        let _ = presentation.diagnostic(Message::OperationFailed { detail: &detail });
    }
    if report.outcome == ChildOutcome::Unconfirmed {
        let _ = presentation.diagnostic(Message::HandoffUnconfirmed);
    }
    if let Some(command) = report.retry {
        let replacement = report.outcome == ChildOutcome::ReplacementAvailable;
        if replacement {
            let _ = presentation.diagnostic(Message::ReplacementCommand);
        }
        let _ = render_retry(
            &Retry {
                command,
                bootstrap_directory: None,
            },
            os,
            replacement,
            presentation,
        );
    }
    report.outcome
}

fn render_retry(
    retry: &Retry,
    os: Os,
    replacement: bool,
    presentation: &Presentation,
) -> io::Result<()> {
    let command = shell::command(
        os,
        &retry.command.executable,
        &child::arguments(&retry.command, false),
    );
    let command = if let Some(directory) = retry
        .bootstrap_directory
        .as_deref()
        .filter(|_| os != Os::Windows)
    {
        command
            .zip(shell::word(os, Path::as_os_str(directory)))
            .map(|(command, directory)| format!("TECTRUN_BOOTSTRAP_DIR={directory} {command}"))
    } else {
        command
    };
    match (replacement, command) {
        (true, Some(command)) => presentation.command(&command),
        (true, None) => presentation.diagnostic(Message::ManualReplacementRoute),
        (false, Some(command)) => {
            presentation.diagnostic(Message::BootstrapRetry { command: &command })
        }
        (false, None) => presentation.diagnostic(Message::ManualRetryRoute),
    }
}
