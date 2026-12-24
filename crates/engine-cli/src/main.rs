// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

mod activation;
mod cli;
mod exit;
mod options;
mod presentation;
mod update;

use crate::{
    activation::{
        Install, Locked, check_owner, engine_name, inspect_lock, present, read_installed,
        resolve_directory,
    },
    cli::{Action, Arguments, Grammar},
    exit::Status,
    options::Options,
    presentation::{Failure, Presentation, display},
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};
use tectrun_core::{
    language::Language,
    lifecycle,
    messages::Message,
    outcome::{Outcome, Refusal, Signal},
    profile::{Os, Plan, Platform},
};
use tectrun_os::{
    cancellation::Cancellation,
    download, fs, host, installed,
    session::{self, ChildExit},
    transaction::Location,
};
use tectrun_record::record::Record;

fn main() -> ExitCode {
    let mut presentation = Presentation::new();
    let arguments = cli::parse(session::arguments()).map_err(Failure::Usage);
    #[cfg(unix)]
    let operation = arguments.as_ref().is_ok_and(|arguments| !arguments.help);
    #[cfg(unix)]
    let mut retain_bootstrap = false;
    let result = arguments.and_then(|arguments| {
        run(
            &arguments,
            &mut presentation,
            #[cfg(unix)]
            &mut retain_bootstrap,
        )
    });
    #[cfg(unix)]
    let result = if retain_bootstrap {
        result
    } else {
        finish_bootstrap(result, operation, &presentation)
    };
    result
        .map_or_else(|failure| presentation.finish(failure), Status::Operation)
        .code()
}

#[cfg(unix)]
fn finish_bootstrap(
    result: Result<Outcome, Failure>,
    operation: bool,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    if session::variable("TECTRUN_BOOTSTRAP_DIR").is_none() {
        return result;
    }
    let directory = session::executable()
        .and_then(|executable| session::bootstrap_directory(&executable, None));
    let cleanup = match directory {
        Ok(Some(path)) => session::clean_bootstrap(&path).inspect_err(|_| {
            let _ = presentation.diagnostic(Message::TemporaryFilesRetained {
                path: &display(&path),
            });
        }),
        Ok(None) => return result,
        Err(error) => Err(error),
    };
    match (result, cleanup) {
        (Ok(Outcome::Completed | Outcome::CommittedCleanupIncomplete), Err(error)) if operation => {
            Err(Failure::Cleanup(error.to_string()))
        }
        (Ok(Outcome::Completed), Err(error)) => Err(error.into()),
        (Err(failure @ Failure::ResultAfterCommit(_)), Err(error)) => {
            let _ = presentation.finish(failure);
            Err(Failure::Cleanup(error.to_string()))
        }
        (result, Err(error)) => {
            let _ = presentation.finish(error.into());
            result
        }
        (result, Ok(())) => result,
    }
}

fn run(
    args: &Arguments,
    presentation: &mut Presentation,
    #[cfg(unix)] retain_bootstrap: &mut bool,
) -> Result<Outcome, Failure> {
    let platform = host::platform()?;
    let executable = session::executable()?;
    if let Some(path) = &args.plan_file {
        let plan = load_plan(path)?;
        presentation.select(args.language.as_deref(), &plan.languages)?;
        if args.help {
            presentation.result(Message::InstallerHelp {
                product_name: &plan.product.name,
            })?;
            return Ok(Outcome::Completed);
        }
        let cancellation = Cancellation::install_for_process()?;
        let result = with_plan(
            args,
            &plan,
            platform,
            &executable,
            &cancellation,
            presentation,
            #[cfg(unix)]
            retain_bootstrap,
        );
        #[cfg(windows)]
        if matches!(
            result,
            Ok(Outcome::Completed) | Err(Failure::ResultAfterCommit(_))
        ) && let Err(error) =
            session::mark_bootstrap(&executable, path, session::BootstrapMarker::Committed)
        {
            if let Err(failure) = result {
                let _ = presentation.finish(failure);
            }
            return Err(Failure::Cleanup(error.to_string()));
        }
        return result;
    }
    if args.action == Action::Install && !args.help {
        return Err(Failure::Usage(Grammar::PlanRequired));
    }
    let location = match installed_location(args, &executable, platform.os) {
        Err(Failure::Usage(Grammar::PlanRequired))
            if args.help && args.action == Action::Install =>
        {
            presentation.result(Message::InstallerHelp {
                product_name: "Tectrun",
            })?;
            return Ok(Outcome::Completed);
        }
        result => result?,
    };
    if args.help {
        let _lock = inspect_lock(&location)?;
        if location.transaction_exists().map_err(Failure::unexpected)? {
            return Err(Refusal::InstallationNeedsRecovery.into());
        }
        let record = verified_installation(&location, &executable, args, presentation)?;
        presentation.result(Message::InstallerHelp {
            product_name: &record.product.name,
        })?;
        return Ok(Outcome::Completed);
    }
    let cancellation = Cancellation::install_for_process()?;
    from_installed(
        args,
        platform,
        &executable,
        location,
        &cancellation,
        presentation,
    )
}

fn load_plan(path: &Path) -> Result<Plan, Failure> {
    let bytes = fs::read_regular(path, tectrun_plan::MAX_PLAN_ENVELOPE_BYTES)?;
    let plan = if bytes.starts_with(b"{") {
        tectrun_plan::decode_json(&bytes)
    } else {
        tectrun_plan::decode_envelope(&bytes)
    };
    plan.map_err(|error| Failure::refusal(Refusal::RecordIntegrity, format!("{error:?}")))
}

fn installation_options(
    args: &Arguments,
    prefix: &str,
    version: Option<tectrun_core::grammar::Version>,
) -> Result<Options, Failure> {
    options::resolve(args, prefix, version, session::variable).map_err(|kind| {
        let detail = if kind == Refusal::AmbientUninstall {
            format!("{prefix}_UNINSTALL")
        } else if kind == Refusal::RequestedReleaseMismatch {
            version.map_or_else(String::new, |version| version.to_string())
        } else {
            return Failure::from(kind);
        };
        Failure::refusal(kind, detail)
    })
}

fn default_directory(os: Os, plan: &Plan) -> Result<PathBuf, Failure> {
    match os {
        Os::Windows => {
            let local = session::variable("LOCALAPPDATA").ok_or_else(|| {
                Failure::refusal(Refusal::InvalidInstallDirectory, "LOCALAPPDATA")
            })?;
            let folder = plan
                .product
                .windows_folder
                .as_deref()
                .ok_or_else(|| Failure::refusal(Refusal::UnsupportedTarget, "Windows"))?;
            Ok(PathBuf::from(local).join("Programs").join(folder))
        }
        Os::Macos | Os::Linux => {
            if let Some(path) = session::variable("XDG_BIN_HOME") {
                return Ok(PathBuf::from(path));
            }
            let home = session::variable("HOME")
                .ok_or_else(|| Failure::refusal(Refusal::InvalidInstallDirectory, "HOME"))?;
            Ok(PathBuf::from(home).join(".local").join("bin"))
        }
    }
}

fn with_plan(
    args: &Arguments,
    plan: &Plan,
    platform: Platform,
    executable: &Path,
    cancellation: &Cancellation,
    presentation: &Presentation,
    #[cfg(unix)] retain_bootstrap: &mut bool,
) -> Result<Outcome, Failure> {
    let options = installation_options(
        args,
        &plan.product.environment_prefix,
        Some(plan.product_version),
    )?;
    if args.action == Action::Update
        && options
            .version
            .is_some_and(|version| version != plan.product_version)
    {
        return Err(Failure::refusal(
            Refusal::RequestedReleaseMismatch,
            plan.product_version.to_string(),
        ));
    }
    if args.quick {
        let parent = session::temporary_directory();
        let handoff = update::Request {
            source: update::Identity {
                repository: &plan.repository,
                id: &plan.product.id,
                command: &plan.product.command,
                environment_prefix: &plan.product.environment_prefix,
            },
            mode: update::Mode::Quick,
            platform,
            version: options.version,
            scratch_parent: &parent,
            install_dir: options.install_dir.as_deref(),
            language: args.language.as_deref(),
            modify_path: options.modify_path,
            replace_unmanaged: args.replace_unmanaged,
        };
        return run_handoff(handoff, cancellation, presentation);
    }
    let requested = match &options.install_dir {
        Some(path) => path.clone(),
        None => default_directory(platform.os, plan)?,
    };
    if args.action == Action::Uninstall {
        let location = Location::new(resolve_directory(&requested)?, &plan.product.command)
            .map_err(Failure::unexpected)?;
        return uninstall_plan(
            &location,
            plan,
            options.modify_path,
            cancellation,
            presentation,
        );
    }
    let result = activation::install(
        Install {
            plan,
            options: &options,
            requested: &requested,
            platform,
            executable,
            action: args.action,
            replace: args.replace_unmanaged,
        },
        cancellation,
        presentation,
    );
    if matches!(
        &result,
        Err(Failure::Refusal(
            Refusal::Installation(lifecycle::Refusal::UnmanagedExecutable),
            _
        ))
    ) {
        if let Some(plan_file) = &args.plan_file {
            let mut original = vec![
                "--plan-file".into(),
                plan_file.as_os_str().to_owned(),
                "--install-dir".into(),
                requested.as_os_str().to_owned(),
                "--version".into(),
                format!("v{}", plan.product_version).into(),
                "--replace-unmanaged".into(),
            ];
            if !options.modify_path {
                original.push("--no-modify-path".into())
            }
            if let Some(language) = &args.language {
                original.push(format!("--language={language}").into())
            }
            let command = shell_command(platform.os, executable, &original);
            #[cfg(unix)]
            let (command, keep) = match session::bootstrap_directory(executable, Some(plan_file))? {
                Some(directory) => (
                    format!(
                        "TECTRUN_BOOTSTRAP_DIR={} {command}",
                        shell_word(platform.os, directory.as_os_str())
                    ),
                    true,
                ),
                None => (command, false),
            };
            #[cfg(windows)]
            if let Some(directory) =
                session::mark_bootstrap(executable, plan_file, session::BootstrapMarker::Retain)?
            {
                presentation.diagnostic(Message::TemporaryFilesRetained {
                    path: &display(&directory),
                })?;
            }
            presentation.diagnostic(Message::ReplacementCommand)?;
            presentation.command(&command)?;
            #[cfg(unix)]
            {
                *retain_bootstrap = keep;
            }
        }
    }
    result
}

fn uninstall_plan(
    location: &Location,
    plan: &Plan,
    modify: bool,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    if !present(location.install_dir())? {
        return Err(not_installed(location));
    }
    if let Some(format) = installed::legacy_record(location).map_err(Failure::unexpected)? {
        return Err(Failure::refusal(Refusal::LegacyRecord, format));
    }
    let locked = Locked::acquire(location, presentation)?;
    let record = read_installed(location)?.ok_or_else(|| not_installed(location))?;
    check_owner(location, &record, Some(plan))?;
    activation::uninstall(
        location,
        &record,
        locked,
        modify,
        cancellation,
        presentation,
    )
}

fn not_installed(location: &Location) -> Failure {
    Failure::refusal(
        Refusal::Installation(lifecycle::Refusal::NotInstalled),
        display(location.install_dir()),
    )
}

fn verified_installation(
    location: &Location,
    executable: &Path,
    args: &Arguments,
    presentation: &mut Presentation,
) -> Result<Record, Failure> {
    let record = read_installed(location)?.ok_or_else(|| not_installed(location))?;
    check_owner(location, &record, None)?;
    if download::hash_file(executable)?.as_str() != record.engine.sha256 {
        return Err(Failure::refusal(
            Refusal::DigestMismatch,
            display(executable),
        ));
    }
    let languages: Vec<_> = record
        .product
        .languages
        .iter()
        .filter_map(|tag| Language::from_tag(tag))
        .collect();
    presentation.select(args.language.as_deref(), &languages)?;
    Ok(record)
}

fn from_installed(
    args: &Arguments,
    platform: Platform,
    executable: &Path,
    location: Location,
    cancellation: &Cancellation,
    presentation: &mut Presentation,
) -> Result<Outcome, Failure> {
    let locked = Locked::acquire(&location, presentation)?;
    let record = verified_installation(&location, executable, args, presentation)?;
    let options = installation_options(args, &record.product.environment_prefix, None)?;
    if let Some(requested) = &options.install_dir {
        if resolve_directory(requested)? != location.install_dir() {
            return Err(Failure::refusal(
                Refusal::InvalidInstallDirectory,
                display(requested),
            ));
        }
    }
    if args.action == Action::Update {
        let repository = record
            .product
            .repository
            .parse()
            .map_err(Failure::unexpected)?;
        let parent = location
            .install_dir()
            .parent()
            .ok_or_else(|| not_installed(&location))?;
        drop(locked);
        return run_handoff(
            update::Request {
                source: update::Identity {
                    repository: &repository,
                    id: &record.product.id,
                    command: &record.product.command,
                    environment_prefix: &record.product.environment_prefix,
                },
                mode: update::Mode::Installed,
                platform,
                version: options.version,
                scratch_parent: parent,
                install_dir: Some(location.install_dir()),
                language: args.language.as_deref(),
                modify_path: options.modify_path,
                replace_unmanaged: false,
            },
            cancellation,
            presentation,
        );
    }
    #[cfg(windows)]
    if args.record_dir.is_none() {
        drop(locked);
        return reexec_for_uninstall(
            args,
            &location,
            executable,
            &record,
            options.modify_path,
            cancellation,
            presentation,
        );
    }
    activation::uninstall(
        &location,
        &record,
        locked,
        options.modify_path,
        cancellation,
        presentation,
    )
}

fn installed_location(args: &Arguments, executable: &Path, os: Os) -> Result<Location, Failure> {
    let usage = || Failure::Usage(Grammar::PlanRequired);
    let directory = if let Some(directory) = &args.record_dir {
        if os != Os::Windows {
            return Err(usage());
        }
        directory.clone()
    } else {
        if executable.file_name() != Some(std::ffi::OsStr::new(engine_name(os))) {
            return Err(usage());
        }
        let engine = executable.parent().ok_or_else(usage)?;
        if engine.file_name() != Some(std::ffi::OsStr::new("engine")) {
            return Err(usage());
        }
        engine.parent().ok_or_else(usage)?.to_path_buf()
    };
    let command = directory
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.strip_prefix('.'))
        .and_then(|name| name.strip_suffix("-install"))
        .ok_or_else(usage)?;
    let parent = directory.parent().ok_or_else(usage)?;
    Location::new(resolve_directory(parent)?, command).map_err(Failure::unexpected)
}

#[cfg(windows)]
fn reexec_for_uninstall(
    args: &Arguments,
    location: &Location,
    executable: &Path,
    record: &Record,
    modify: bool,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    let scratch = tectrun_os::scratch::Scratch::near(&session::temporary_directory())?;
    let copy = scratch.path().join(engine_name(Os::Windows));
    fs::copy_exclusive(executable, &copy, 0o755)?;
    if download::hash_file(&copy)?.as_str() != record.engine.sha256 {
        return Err(Failure::refusal(Refusal::DigestMismatch, display(&copy)));
    }
    let _kept = scratch.retain();
    let mut child = vec![
        "uninstall".into(),
        "--record-dir".into(),
        location.record_dir().as_os_str().to_owned(),
    ];
    if !modify {
        child.push("--no-modify-path".into())
    }
    if let Some(tag) = &args.language {
        child.push(format!("--language={tag}").into())
    }
    presentation.diagnostic(Message::TemporaryFilesRetained {
        path: &display(&copy),
    })?;
    Ok(child_outcome(session::run_engine(
        &copy,
        &child,
        cancellation,
    )?))
}

fn run_handoff(
    request: update::Request<'_>,
    cancellation: &Cancellation,
    presentation: &Presentation,
) -> Result<Outcome, Failure> {
    let execution = update::handoff(request, cancellation).map_err(|error| match error {
        update::Error::Download(error) => presentation.download_failure(error),
        update::Error::Plan(error) => {
            Failure::refusal(Refusal::RecordIntegrity, format!("{error:?}"))
        }
        update::Error::Io(error) => Failure::from(error),
        update::Error::IdentityMismatch => Failure::refusal(
            Refusal::SourceRepositoryMismatch,
            format!("Release source changed for {}.", request.source.id),
        ),
        update::Error::VersionMismatch
        | update::Error::MissingEngine
        | update::Error::MissingInstallDir => Failure::unexpected(error),
    })?;
    match execution {
        update::Execution::Child {
            exit,
            retained,
            cleanup,
        } => {
            if let Some(retry) = retained {
                show_retry(&retry, request.platform.os, presentation)?;
            }
            if let Some(error) = cleanup {
                let _ = presentation.diagnostic(Message::OperationFailed {
                    detail: &error.to_string(),
                });
                return Ok(Outcome::CommittedCleanupIncomplete);
            }
            Ok(child_outcome(exit))
        }
        update::Execution::LaunchFailed { error, retry } => {
            show_retry(&retry, request.platform.os, presentation)?;
            Err(error.into())
        }
    }
}

fn show_retry(retry: &update::Retry, os: Os, presentation: &Presentation) -> Result<(), Failure> {
    presentation.diagnostic(Message::TemporaryFilesRetained {
        path: &display(&retry.directory),
    })?;
    let command = shell_command(os, &retry.executable, &retry.arguments);
    presentation.diagnostic(Message::BootstrapRetry { command: &command })?;
    Ok(())
}

fn shell_command(os: Os, executable: &Path, arguments: &[std::ffi::OsString]) -> String {
    let command = std::iter::once(executable.as_os_str())
        .chain(arguments.iter().map(std::ffi::OsString::as_os_str))
        .map(|word| shell_word(os, word))
        .collect::<Vec<_>>()
        .join(" ");
    if os == Os::Windows {
        format!("& {command}")
    } else {
        command
    }
}

fn shell_word(os: Os, word: &std::ffi::OsStr) -> String {
    if os == Os::Windows {
        return format!("'{}'", word.to_string_lossy().replace('\'', "''"));
    }
    if let Some(value) = word
        .to_str()
        .filter(|value| !value.chars().any(char::is_control))
    {
        return format!("'{}'", value.replace('\'', "'\\''"));
    }
    use std::fmt::Write as _;
    let mut octal = String::new();
    for byte in word.as_encoded_bytes() {
        let _ = write!(octal, "\\0{byte:03o}");
    }
    format!("\"$(printf '%b' '{octal}')\"")
}

fn child_outcome(exit: ChildExit) -> Outcome {
    match exit {
        ChildExit::Code(0) => Outcome::Completed,
        ChildExit::Code(3) => Outcome::CommittedCleanupIncomplete,
        ChildExit::CancelledBeforeLaunch(signal) => Outcome::Interrupted(signal),
        ChildExit::Code(130) | ChildExit::Signal(2) => Outcome::Interrupted(Signal::Interrupt),
        ChildExit::Code(143) | ChildExit::Signal(1 | 15) => Outcome::Interrupted(Signal::Terminate),
        ChildExit::Code(_) | ChildExit::Signal(_) | ChildExit::Unknown => Outcome::Failed,
    }
}
