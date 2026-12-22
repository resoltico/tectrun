// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

mod bootstrap;
mod builder;
mod profile;
mod release_metadata;

use std::{ffi::OsString, path::PathBuf, process::ExitCode};
use tectrun_core::{
    grammar::{Revision, Version},
    language::Language,
    messages::Message,
};
use tectrun_os::{
    console::{self, Stream},
    session,
};

const HELP: &str = "Usage: tectrun build|verify --profile FILE --tag vX.Y.Z --product-revision SHA --archives DIR --output DIR [--engines DIR]\n       tectrun --help\n       tectrun --version\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Build,
    Verify,
}

#[derive(Debug)]
struct Request {
    action: Action,
    profile: PathBuf,
    version: Version,
    revision: Revision,
    archives: PathBuf,
    output: PathBuf,
    engines: Option<PathBuf>,
}

enum Input {
    Help,
    Version,
    Bundle(Request),
}

#[derive(Debug)]
enum Usage {
    UnknownAction,
    UnknownOption(OsString),
    MissingValue(String),
    Repeated(String),
    MissingOption(&'static str),
    InvalidTag,
    InvalidRevision,
}

impl Usage {
    fn text(&self) -> String {
        match self {
            Self::UnknownAction => "Choose build or verify.".into(),
            Self::UnknownOption(option) => format!(
                "Unknown option '{}'.",
                option.to_string_lossy().escape_debug()
            ),
            Self::MissingValue(option) => format!("{option} requires a value."),
            Self::Repeated(option) => format!("{option} may only appear once."),
            Self::MissingOption(option) => format!("Supply {option}."),
            Self::InvalidTag => "--tag requires a stable release tag in the form vX.Y.Z.".into(),
            Self::InvalidRevision => {
                "--product-revision requires a full lowercase Git object ID.".into()
            }
        }
    }
}

fn parse(input: impl Iterator<Item = OsString>) -> Result<Input, Usage> {
    let mut args = input.peekable();
    let first = args.next();
    let action = match first.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--help") if args.peek().is_none() => return Ok(Input::Help),
        Some("--version") if args.peek().is_none() => return Ok(Input::Version),
        Some("build") => Action::Build,
        Some("verify") => Action::Verify,
        Some(_) | None => return Err(Usage::UnknownAction),
    };
    if args.peek().is_some_and(|argument| argument == "--help") {
        args.next();
        if args.peek().is_none() {
            return Ok(Input::Help);
        }
        return Err(Usage::UnknownOption("--help".into()));
    }
    let mut profile = None;
    let mut version = None;
    let mut revision = None;
    let mut archives = None;
    let mut output = None;
    let mut engines = None;
    while let Some(argument) = args.next() {
        let (option, slot) = match argument.to_str() {
            Some("--profile") => ("--profile", &mut profile),
            Some("--tag") => ("--tag", &mut version),
            Some("--product-revision") => ("--product-revision", &mut revision),
            Some("--archives") => ("--archives", &mut archives),
            Some("--output") => ("--output", &mut output),
            Some("--engines") => ("--engines", &mut engines),
            Some(_) | None => return Err(Usage::UnknownOption(argument)),
        };
        if slot.is_some() {
            return Err(Usage::Repeated(option.into()));
        }
        let value = args
            .next()
            .filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"--"))
            .ok_or_else(|| Usage::MissingValue(option.into()))?;
        *slot = Some(value);
    }
    let raw_version = version.ok_or(Usage::MissingOption("--tag"))?;
    let version = Version::parse_tag(raw_version.to_str().ok_or(Usage::InvalidTag)?)
        .map_err(|_| Usage::InvalidTag)?;
    let raw_revision = revision.ok_or(Usage::MissingOption("--product-revision"))?;
    let revision = raw_revision
        .to_str()
        .ok_or(Usage::InvalidRevision)?
        .parse()
        .map_err(|_| Usage::InvalidRevision)?;
    Ok(Input::Bundle(Request {
        action,
        profile: profile.ok_or(Usage::MissingOption("--profile"))?.into(),
        version,
        revision,
        archives: archives.ok_or(Usage::MissingOption("--archives"))?.into(),
        output: output.ok_or(Usage::MissingOption("--output"))?.into(),
        engines: engines.map(PathBuf::from),
    }))
}

enum Status {
    Success,
    Failure,
    Usage,
}

impl Status {
    fn code(self) -> ExitCode {
        ExitCode::from(match self {
            Self::Success => 0,
            Self::Failure => 1,
            Self::Usage => 2,
        })
    }
}

fn report(error: &builder::Error) -> Status {
    let detail = error.to_string();
    let schema = tectrun_core::profile::PROFILE_SCHEMA.to_string();
    let message = if matches!(error, builder::Error::MissingDevelopmentEngines) {
        Message::PublisherDevelopmentEnginesRequired
    } else if matches!(
        error,
        builder::Error::Profile(profile::Error::UnsupportedSchema(_))
    ) {
        Message::PublisherProfileSchema {
            schema_version: &schema,
        }
    } else {
        Message::OperationFailed { detail: &detail }
    };
    let _ = console::write(
        Stream::Diagnostic,
        &format!("{}\n", message.render(Language::En)),
    );
    Status::Failure
}

fn result(text: &str) -> Status {
    match console::write(Stream::Result, text) {
        Ok(()) => Status::Success,
        Err(error) => report(&builder::Error::Io(error)),
    }
}

fn run(input: Input) -> Status {
    match input {
        Input::Help => result(HELP),
        Input::Version => match builder::version() {
            Ok(version) => result(&format!("tectrun {version}\n")),
            Err(error) => report(&error),
        },
        Input::Bundle(request) => {
            if let Err(error) = builder::run(&request) {
                return report(&error);
            }
            let output = request.output.to_string_lossy();
            let message = match request.action {
                Action::Build => Message::PublisherBuilt { output: &output },
                Action::Verify => Message::PublisherVerified { output: &output },
            };
            result(&format!("{}\n", message.render(Language::En)))
        }
    }
}

fn main() -> ExitCode {
    match parse(session::arguments()) {
        Ok(input) => run(input),
        Err(error) => {
            let _ = console::write(Stream::Diagnostic, &format!("{}\n{HELP}", error.text()));
            Status::Usage
        }
    }
    .code()
}
