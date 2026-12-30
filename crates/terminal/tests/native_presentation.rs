// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::io;
use std::process::Command;

use tectrun_core::language::Language;
use tectrun_terminal::{
    console::{Stream, color_enabled, write},
    locale,
};

#[test]
fn native_locale_source_and_explicit_override_are_available() -> io::Result<()> {
    locale::resolve(None, None, &Language::ALL)?;
    assert_eq!(
        locale::resolve(Some("es-MX"), Some("ja"), &Language::ALL)?,
        Language::Es
    );
    Ok(())
}

#[test]
fn redirected_console_preserves_utf8_and_streams() -> io::Result<()> {
    const CHILD: &str = "TECTRUN_TEST_NATIVE_PRESENTATION_CHILD";
    const RESULT: &str = "tectrun stdout Ω 😃\n";
    const DIAGNOSTIC: &str = "tectrun stderr 東京 \u{200f}مرحبا\n";
    if std::env::var_os(CHILD).is_some() {
        assert!(!color_enabled(Stream::Result));
        assert!(!color_enabled(Stream::Diagnostic));
        write(Stream::Result, RESULT)?;
        write(Stream::Diagnostic, DIAGNOSTIC)?;
    } else {
        let output = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "redirected_console_preserves_utf8_and_streams",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("NO_COLOR", "1")
            .output()?;
        assert!(
            output.status.success(),
            "Child presentation test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
        let stderr = std::str::from_utf8(&output.stderr).map_err(io::Error::other)?;
        assert!(stdout.contains(RESULT));
        assert!(!stdout.contains(DIAGNOSTIC));
        assert_eq!(stderr, DIAGNOSTIC);
    }
    Ok(())
}
