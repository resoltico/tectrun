// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::io;

use tectrun_core::messages::Message;
use tectrun_lifecycle::InvocationOrigin;

use crate::{
    cli::{Action, Flag},
    presentation::Presentation,
};

pub(crate) fn show(product_name: &str, presentation: &Presentation) -> io::Result<()> {
    presentation.result(Message::InstallerHelp { product_name })?;
    let saved = syntax(
        "<saved-installer>",
        InvocationOrigin::Saved,
        Action::Install,
    );
    let installed = [Action::Update, Action::Uninstall, Action::Status]
        .map(|action| syntax("<installed-engine>", InvocationOrigin::Installed, action))
        .join("\n");
    presentation.result(Message::InstallerSyntax {
        saved: &saved,
        installed: &installed,
    })?;
    let remove_saved = format!("<saved-installer> {}", Flag::Uninstall.name());
    let inspect_saved = format!("<saved-installer> {}", Action::Status.name());
    presentation.result(Message::InstallerSavedActions {
        remove: &remove_saved,
        inspect: &inspect_saved,
    })?;
    let example = format!(
        "tectrun-engine {} {}",
        Action::Status.name(),
        Flag::Online.name()
    );
    presentation.result(Message::InstallerExample { example: &example })?;
    presentation.result(Message::InstallerEnvironmentHelp)?;
    presentation.result(Message::InstallerExitHelp)
}

fn syntax(program: &str, origin: InvocationOrigin, action: Action) -> String {
    let mut syntax = program.to_owned();
    if action != Action::Install {
        syntax.push(' ');
        syntax.push_str(action.name());
    }
    for flag in Flag::PUBLIC
        .into_iter()
        .filter(|flag| flag.available(origin, action))
    {
        syntax.push_str(" [");
        syntax.push_str(flag.name());
        if let Some(argument) = flag.argument() {
            syntax.push(' ');
            syntax.push_str(argument);
        }
        syntax.push(']');
    }
    syntax
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_only_lists_options_accepted_for_each_action() {
        let status = syntax(
            "<installed-engine>",
            InvocationOrigin::Installed,
            Action::Status,
        );
        let update = syntax(
            "<installed-engine>",
            InvocationOrigin::Installed,
            Action::Update,
        );
        let remove = syntax(
            "<installed-engine>",
            InvocationOrigin::Installed,
            Action::Uninstall,
        );
        assert!(status.contains("--online"));
        assert!(!status.contains("--version"));
        assert!(update.contains("--version"));
        assert!(!update.contains("--online"));
        assert!(!update.contains("--replace-unmanaged"));
        assert!(
            syntax(
                "<saved-installer>",
                InvocationOrigin::Saved,
                Action::Install
            )
            .contains("--replace-unmanaged")
        );
        assert!(remove.starts_with("<installed-engine> uninstall"));
        assert!(remove.contains("--no-modify-path"));
        assert!(!remove.contains("--replace-unmanaged"));
    }
}
