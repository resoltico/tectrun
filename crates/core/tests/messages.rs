// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_core::messages::{Language, Message};

#[derive(serde::Deserialize)]
struct Cases {
    install: String,
    inline_rtl_in_english: String,
    bootstrap_unsupported: String,
    japanese_help: String,
    probe_timeout: Vec<TimeoutCase>,
}

#[derive(serde::Deserialize)]
struct TimeoutCase {
    language: String,
    seconds: u64,
    message: String,
}

fn cases() -> Cases {
    toml::from_str(include_str!("../../../tests/cases/messages.toml"))
        .unwrap_or_else(|error| panic!("Invalid message case table: {error}"))
}

#[test]
fn english_messages_use_complete_templates() {
    assert_eq!(
        Message::PlanInstall {
            product_name: "Demo",
            version: "2.0.0",
            path: "/tmp/bin"
        }
        .render(Language::En),
        cases().install
    );
    assert_eq!(
        Message::BootstrapUnsupportedPlatform.render(Language::En),
        cases().bootstrap_unsupported
    );
}

#[test]
fn right_to_left_messages_isolate_inline_values_only() {
    let rendered = Message::RequiredCommandIsMissing {
        required_command: "curl",
    }
    .render(Language::Ar);
    assert!(rendered.starts_with('\u{200f}'));
    assert!(rendered.contains("\u{2068}curl\u{2069}"));
    let rendered = Message::InstallerFailed {
        detail: "example\nsecond line",
    }
    .render(Language::Ar);
    assert!(rendered.ends_with("example\nsecond line"));
}

#[test]
fn english_messages_isolate_right_to_left_user_text() {
    assert_eq!(
        Message::PlanInstall {
            product_name: "Demo",
            version: "2.0.0",
            path: "/tmp/مرحبا",
        }
        .render(Language::En),
        cases().inline_rtl_in_english,
    );
}

#[test]
fn translation_notices_follow_review_status() {
    assert_eq!(Language::En.translation_notice(), None);
    assert!(Language::Ja.translation_notice().is_some());
}

#[test]
fn localized_help_preserves_the_cli_grammar() {
    let message = Message::InstallerHelp {
        product_name: "Demo",
    };
    assert_eq!(message.render(Language::Ja), cases().japanese_help);

    let english = message.render(Language::En);
    let install_grammar = "install [--install-dir DIR] [--version vX.Y.Z] [--no-modify-path] [--replace-unmanaged] [--uninstall] [--language TAG] [--help]";
    for language in [
        Language::Ar,
        Language::De,
        Language::Es,
        Language::Ja,
        Language::Ko,
        Language::Lv,
        Language::ZhHans,
        Language::ZhHant,
    ] {
        let help = message.render(language);
        assert_ne!(help, english, "{}", language.tag());
        assert!(
            help.lines().any(|line| line.ends_with(install_grammar)),
            "{}",
            language.tag()
        );
        assert!(
            help.contains("update [--version vX.Y.Z]"),
            "{}",
            language.tag()
        );
        assert!(
            language.translation_notice().is_some(),
            "{}",
            language.tag()
        );
    }
}

#[test]
fn cardinal_rules_select_whole_messages_and_format_counts() {
    for case in cases().probe_timeout {
        let language = Language::from_tag(&case.language)
            .unwrap_or_else(|| panic!("Unknown fixture language: {}", case.language));
        assert_eq!(
            Message::ProbeTimedOut {
                seconds: case.seconds
            }
            .render(language),
            case.message,
            "{} at {} seconds",
            case.language,
            case.seconds
        );
    }
}

#[test]
fn message_signature_rejects_unknown_messages_and_arguments() {
    let test = trybuild::TestCases::new();
    test.compile_fail("../../tests/gates/catalogs/unknown_message.rs");
    test.compile_fail("../../tests/gates/catalogs/wrong_argument.rs");
}
