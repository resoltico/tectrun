// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use tectrun_core::profile::Os;

/// Render native arguments as a copyable command where the shell can preserve
/// them. Give manual directions for values PowerShell's legacy native argv
/// marshalling cannot represent reliably.
pub(crate) fn command(os: Os, executable: &Path, arguments: &[OsString]) -> Option<String> {
    let words: Vec<_> = std::iter::once(executable.as_os_str())
        .chain(arguments.iter().map(OsString::as_os_str))
        .map(|value| word(os, value))
        .collect::<Option<_>>()?;
    let command = words.join(" ");
    Some(if os == Os::Windows {
        format!("& {command}")
    } else {
        command
    })
}

pub(crate) fn word(os: Os, word: &OsStr) -> Option<String> {
    if os == Os::Windows {
        let value = word.to_str()?;
        // Legacy mode drops empty native arguments. Native binding also consumes
        // a standalone --% even inside quotes.
        if value.is_empty()
            || value == "--%"
            || value.contains('"')
            || value.chars().any(char::is_control)
            || (value.ends_with('\\') && value.contains(char::is_whitespace))
        {
            return None;
        }
        // PowerShell treats the ASCII apostrophe and U+2018 through U+201B
        // as single-quote delimiters. Double each one in a verbatim literal.
        let mut literal = String::new();
        literal.push('\'');
        for character in value.chars() {
            if matches!(character, '\'' | '\u{2018}'..='\u{201b}') {
                literal.push(character);
            }
            literal.push(character);
        }
        literal.push('\'');
        return Some(literal);
    }
    if let Some(value) = word
        .to_str()
        .filter(|value| !value.chars().any(char::is_control))
    {
        return Some(format!("'{}'", value.replace('\'', "'\\''")));
    }
    let bytes = word.as_encoded_bytes();
    if bytes.ends_with(b"\n") {
        // POSIX command substitution would trim these bytes.
        return None;
    }
    use std::fmt::Write as _;
    let mut octal = String::new();
    for byte in bytes {
        write!(octal, "\\0{byte:03o}").ok()?;
    }
    Some(format!("\"$(printf '%b' '{octal}')\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn posix_round_trips_native_arguments() -> std::io::Result<()> {
        use std::{os::unix::ffi::OsStrExt, process::Command};

        for bytes in [
            b"space and ' quote".as_slice(),
            b"caf\xe9",
            b"line\nbreak",
            b"",
            b"--%",
        ] {
            let quoted = word(Os::Macos, OsStr::from_bytes(bytes))
                .unwrap_or_else(|| panic!("expected a representable shell word"));
            let result = Command::new("/bin/sh")
                .args(["-c", &format!("printf '%s' {quoted}")])
                .output()?;
            assert!(result.status.success());
            assert_eq!(result.stdout, bytes);
        }
        assert!(word(Os::Macos, OsStr::new("x\n")).is_none());
        Ok(())
    }

    #[test]
    fn powershell_uses_literal_words_or_requires_manual_entry() {
        for (value, expected) in [
            (r"C:\My Tools\it's.exe", Some(r"'C:\My Tools\it''s.exe'")),
            ("x'‘’‚‛“”„‟y", Some("'x''‘‘’’‚‚‛‛“”„‟y'")),
            (" ", Some("' '")),
            ("", None),
            ("--", Some("'--'")),
            ("--%", None),
            ("before--%", Some("'before--%'")),
            ("--%after", Some("'--%after'")),
            ("quoted \" word", None),
            ("C:\\space dir\\", None),
        ] {
            assert_eq!(
                word(Os::Windows, OsStr::new(value)).as_deref(),
                expected,
                "{value:?}"
            );
        }
        for value in ["", "--%"] {
            assert_eq!(
                command(
                    Os::Windows,
                    Path::new("tectrun-engine.exe"),
                    &["before".into(), value.into(), "after".into()],
                ),
                None,
                "{value:?}"
            );
        }
    }

    #[test]
    #[ignore = "requires an explicitly selected PowerShell executable"]
    fn powershell_round_trips_native_path_and_arguments() -> std::io::Result<()> {
        use std::{fs, io, process::Command};

        let powershell = std::env::var_os("TECTRUN_TEST_BOOT_PS")
            .ok_or_else(|| io::Error::other("Set TECTRUN_TEST_BOOT_PS to the shell under test."))?;
        let directory = tempfile::tempdir()?;
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/bootstrap/argv_spy.rs");
        let suffix = std::env::consts::EXE_SUFFIX;
        let spy = directory.path().join(format!("spy{suffix}"));
        let compiled = Command::new("rustc")
            .arg("--edition=2024")
            .arg(source)
            .arg("-o")
            .arg(&spy)
            .output()?;
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let executable = directory.path().join(format!("café 雪 '‘’‚‛ spy{suffix}"));
        fs::rename(spy, &executable)?;
        let plan = directory.path().join("plan ‘left’ “right”.txt");
        let content = b"native argument round-trip fixture\n";
        fs::write(&plan, content)?;
        let arguments = [
            "--plan-file".into(),
            plan.into_os_string(),
            "plain Unicode café 雪".into(),
            "single quotes ' ‘ ’ ‚ ‛ and a run '‘’‚‛".into(),
            "double smart quotes “ ” „ ‟".into(),
            "--".into(),
            "before--%".into(),
            "--%after".into(),
        ];
        let rendered = command(Os::Windows, &executable, &arguments)
            .unwrap_or_else(|| panic!("expected a representable PowerShell command"));
        let mut expected = Vec::new();
        for argument in &arguments {
            #[cfg(unix)]
            let bytes = {
                use std::os::unix::ffi::OsStrExt as _;
                argument.as_bytes()
            };
            #[cfg(windows)]
            let units: Vec<_> = {
                use std::os::windows::ffi::OsStrExt as _;
                argument.encode_wide().flat_map(u16::to_le_bytes).collect()
            };
            #[cfg(windows)]
            let bytes = units.as_slice();
            let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
            expected.extend(size.to_le_bytes());
            expected.extend_from_slice(bytes);
        }
        for (index, prefix) in ["", "$PSNativeCommandArgumentPassing = 'Legacy'; "]
            .into_iter()
            .enumerate()
        {
            let witness = directory.path().join(format!("arguments-{index}"));
            let copied_plan = directory.path().join(format!("plan-copy-{index}"));
            let script =
                format!("$ErrorActionPreference = 'Stop'; {prefix}{rendered}; exit $LASTEXITCODE");
            let result = Command::new(&powershell)
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &script,
                ])
                .env("TECTRUN_BOOT_WITNESS", &witness)
                .env("TECTRUN_BOOT_WITNESS_PLAN", &copied_plan)
                .env("TECTRUN_BOOT_WITNESS_EXIT", "0")
                .output()?;
            assert!(
                result.status.success(),
                "{script}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(fs::read(&witness)?, expected, "{script}");
            assert_eq!(fs::read(&copied_plan)?, content);
        }
        Ok(())
    }
}
