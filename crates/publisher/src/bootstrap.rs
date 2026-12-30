// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Release-plan rendering into the two launchers.

use std::fmt::Write as _;

use tectrun_core::{
    messages::{Language, Message},
    profile::{Arch, Os, Plan, Platform},
};
use tectrun_plan::{BootstrapKind, MAX_BOOTSTRAP_BODY_BYTES, embedding_line};

const SH: &str = include_str!("../../../bootstrap/install.sh.in");
const POWERSHELL: &str = include_str!("../../../bootstrap/install.ps1.in");
const BOOTSTRAP_LINES: usize = 165;

#[derive(Debug)]
pub enum Error {
    Plan(tectrun_plan::Error),
    InvalidTemplate,
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plan(error) => write!(out, "{error:?}"),
            Self::InvalidTemplate => out.write_str("InvalidTemplate"),
            Self::TooLarge => out.write_str("TooLarge"),
        }
    }
}

impl std::error::Error for Error {}

/// Renders one launcher from the validated release plan. Only validated
/// repository components, platform asset names and digests enter shell code.
/// # Errors
/// Refuses an invalid release plan or a template exceeding the launcher budget.
pub fn render(plan: &Plan, kind: BootstrapKind, quick: bool) -> Result<String, Error> {
    let embedding = embedding_line(plan, kind).map_err(Error::Plan)?;
    let template = match kind {
        BootstrapKind::Sh => SH,
        BootstrapKind::PowerShell => POWERSHELL,
    };
    let table = assets(plan, kind)?;
    let words = words(kind)?;
    let release_url = format!(
        "https://github.com/{}/{}/releases/download/v{}",
        plan.repository.owner, plan.repository.name, plan.product_version,
    );
    let download_variable = format!("{}_DOWNLOAD_BASE", plan.product.environment_prefix);
    let mode = match (kind, quick) {
        (BootstrapKind::Sh, false) => "false",
        (BootstrapKind::Sh, true) => "true",
        (BootstrapKind::PowerShell, false) => "$false",
        (BootstrapKind::PowerShell, true) => "$true",
    };
    let resolved = template
        .replace("@@MESSAGES@@\n", &words)
        .replace("@@ASSETS@@\n", &table)
        .replace("@@DOWNLOAD_VARIABLE@@", &download_variable)
        .replace("@@RELEASE_URL@@", &release_url)
        .replace("@@QUICK@@", mode);
    let Some((head, tail)) = resolved.split_once("@@PLAN@@\n") else {
        return Err(Error::InvalidTemplate);
    };
    if head.contains("@@")
        || tail.contains("@@")
        || (kind == BootstrapKind::PowerShell && !resolved.is_ascii())
    {
        return Err(Error::InvalidTemplate);
    }
    check_budget(head, tail)?;
    Ok([head, &embedding, tail].concat())
}

fn check_budget(head: &str, tail: &str) -> Result<(), Error> {
    if head.len() + tail.len() > MAX_BOOTSTRAP_BODY_BYTES
        || head.lines().count() + tail.lines().count() > BOOTSTRAP_LINES
    {
        return Err(Error::TooLarge);
    }
    Ok(())
}

fn assets(plan: &Plan, kind: BootstrapKind) -> Result<String, Error> {
    let mut table = String::new();
    for platform in Platform::ALL {
        let asset = platform.engine_asset(plan.tectrun_version);
        let entry = plan
            .engines
            .iter()
            .find(|entry| entry.platform == platform)
            .ok_or(Error::InvalidTemplate)?;
        let digest = entry.sha256.as_str();
        let size = entry.size;
        match (kind, platform.os) {
            (BootstrapKind::Sh, Os::Macos | Os::Linux) => {
                let kernel = match platform.os {
                    Os::Macos => "Darwin",
                    Os::Linux => "Linux",
                    Os::Windows => return Err(Error::InvalidTemplate),
                };
                let (machine, alias) = match platform.arch {
                    Arch::X86_64 => ("x86_64", "amd64"),
                    Arch::Aarch64 => ("arm64", "aarch64"),
                };
                writeln!(table, "    {kernel}/{machine} | {kernel}/{alias})\n        asset='{asset}'\n        expected='{digest}' size={size}\n        ;;")
                    .map_err(|_| Error::InvalidTemplate)?;
            }
            (BootstrapKind::PowerShell, Os::Windows) => {
                let architecture = match platform.arch {
                    Arch::X86_64 => "AMD64",
                    Arch::Aarch64 => "ARM64",
                };
                writeln!(table, "            '{architecture}' {{ $asset = '{asset}'; $expected = '{digest}'; $size = {size}; break }}")
                    .map_err(|_| Error::InvalidTemplate)?;
            }
            (BootstrapKind::Sh, Os::Windows)
            | (BootstrapKind::PowerShell, Os::Macos | Os::Linux) => {}
        }
    }
    Ok(table)
}

fn words(kind: BootstrapKind) -> Result<String, Error> {
    let messages = [
        ("unsupported", Message::BootstrapUnsupportedPlatform),
        ("download_failed", Message::BootstrapDownloadFailed),
        ("digest_failed", Message::BootstrapDigestMismatch),
        ("cannot_execute", Message::BootstrapCannotExecute),
        ("missing_curl", Message::BootstrapMissingCurl),
        ("temp_failed", Message::BootstrapTempDirectoryFailed),
    ];
    let mut table = String::new();
    for (name, message) in messages {
        let text = message.render(Language::En);
        write_word(&mut table, kind, name, &text)?;
    }
    if kind == BootstrapKind::Sh {
        write_word(
            &mut table,
            kind,
            "missing_digest",
            &Message::BootstrapMissingDigestTool.render(Language::En),
        )?;
        write_word(
            &mut table,
            kind,
            "missing_utility",
            &Message::BootstrapMissingUtility { tool: "@" }.render(Language::En),
        )?;
    }
    if kind == BootstrapKind::PowerShell {
        write_word(
            &mut table,
            kind,
            "hash_unavailable",
            &Message::BootstrapHashUnavailable.render(Language::En),
        )?;
        write_word(
            &mut table,
            kind,
            "retained_stage",
            &Message::BootstrapRetainedStage { path: "@" }.render(Language::En),
        )?;
    }
    write_word(
        &mut table,
        kind,
        "cleanup_failed",
        &Message::BootstrapCleanupFailed.render(Language::En),
    )?;
    Ok(table)
}

fn write_word(
    table: &mut String,
    kind: BootstrapKind,
    name: &str,
    text: &str,
) -> Result<(), Error> {
    match kind {
        BootstrapKind::Sh => writeln!(table, "{name}='{}'", text.replace('\'', "'\\''")),
        BootstrapKind::PowerShell => {
            writeln!(table, "    ${name} = '{}'", text.replace('\'', "''"))
        }
    }
    .map_err(|_| Error::InvalidTemplate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &[u8] = include_bytes!("../../../tests/cases/plans/release.json");
    const GOLDEN_SH: &str = include_str!("../../../tests/cases/bootstrap/install.sh.snapshot");
    const GOLDEN_PS: &str = include_str!("../../../tests/cases/bootstrap/install.ps1.snapshot");

    fn fixture() -> Plan {
        tectrun_plan::decode_json(PLAN)
            .unwrap_or_else(|error| panic!("Invalid release-plan fixture: {error:?}"))
    }

    #[test]
    fn golden_launchers_embed_the_same_plan_and_only_quick_adds_its_option() -> Result<(), Error> {
        let plan = fixture();
        for (kind, expected, plain_flag, quick_flag) in [
            (BootstrapKind::Sh, GOLDEN_SH, "if false;", "if true;"),
            (
                BootstrapKind::PowerShell,
                GOLDEN_PS,
                "if ($false)",
                "if ($true)",
            ),
        ] {
            let normal = render(&plan, kind, false)?;
            assert_eq!(normal, expected);
            assert!(normal.is_ascii());
            let quick = render(&plan, kind, true)?;
            assert_eq!(quick, expected.replacen(plain_flag, quick_flag, 1));
            for script in [normal, quick] {
                let envelope = tectrun_plan::encode_envelope(&plan).map_err(Error::Plan)?;
                assert_eq!(script.matches(envelope.trim_ascii_end()).count(), 1);
                assert!(!script.contains(&plan.product.name));
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn shell_launcher_passes_arguments_only_after_digest_verification()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::{fs, process::Command};

        let mut plan = fixture();
        let temp = tempfile::tempdir()?;
        let mirror = temp.path().join("mirror with spaces");
        let scratch = temp.path().join("temp with spaces");
        let output = temp.path().join("received");
        fs::create_dir(&mirror)?;
        fs::create_dir(&scratch)?;
        let engine = b"#!/bin/sh\n[ \"${LC_ALL+x}\" != x ] || exit 49\nprintf '%s\\0' \"$@\" > \"$TECTRUN_TEST_ARGV\"\n";
        for entry in &mut plan.engines {
            let asset = mirror.join(entry.platform.engine_asset(plan.tectrun_version));
            fs::write(&asset, engine)?;
            entry.sha256 = tectrun_os::download::hash_file(&asset)?;
            entry.size = engine.len() as u64;
        }
        let args = [
            "--install-dir",
            "spaces and '$`",
            "",
            r"ending\",
            "two\nlines",
        ];
        let run = |script: &str| -> std::io::Result<std::process::Output> {
            let file = temp.path().join("install.sh");
            fs::write(&file, script)?;
            Command::new("/bin/sh")
                .arg(file)
                .args(args)
                .env_remove("LC_ALL")
                .env("TMPDIR", &scratch)
                .env("FIXTURE_DOWNLOAD_BASE", &mirror)
                .env("TECTRUN_TEST_ARGV", &output)
                .output()
        };
        let normal = render(&plan, BootstrapKind::Sh, false)?;
        let report = run(&normal)?;
        assert!(
            report.status.success(),
            "Launcher rejected local mirror: {}",
            String::from_utf8_lossy(&report.stderr)
        );
        let arguments = fs::read(&output)?;
        let received: Vec<_> = arguments
            .strip_suffix(&[0])
            .unwrap_or(&arguments)
            .split(|byte| *byte == 0)
            .collect();
        assert_eq!(received[0], b"--plan-file");
        let plan_path = std::str::from_utf8(received[1])?;
        let envelope = fs::read(plan_path)?;
        assert_eq!(
            tectrun_plan::decode_envelope(&envelope).map_err(Error::Plan)?,
            plan
        );
        assert_eq!(received[2..], args.map(str::as_bytes));

        let quick = render(&plan, BootstrapKind::Sh, true)?;
        assert!(run(&quick)?.status.success());
        let arguments = fs::read(&output)?;
        let received: Vec<_> = arguments
            .strip_suffix(&[0])
            .unwrap_or(&arguments)
            .split(|byte| *byte == 0)
            .collect();
        assert_eq!(received[2], b"--quick");
        assert_eq!(received[3..], args.map(str::as_bytes));

        // The rejecting fixture deliberately discards argument boundaries.
        let broken = include_str!("../../../tests/gates/bootstrap-broken.sh")
            .lines()
            .last()
            .unwrap_or_default();
        let modified = normal.replace("exec \"$engine\" --plan-file \"$plan_file\" \"$@\"", broken);
        assert_ne!(modified, normal);
        assert!(run(&modified)?.status.success());
        let arguments = fs::read(&output)?;
        let received: Vec<_> = arguments
            .strip_suffix(&[0])
            .unwrap_or(&arguments)
            .split(|byte| *byte == 0)
            .collect();
        assert_ne!(received[2..], args.map(str::as_bytes));

        fs::remove_file(&output)?;
        for entry in &plan.engines {
            fs::write(
                mirror.join(entry.platform.engine_asset(plan.tectrun_version)),
                std::iter::once(b'X')
                    .chain(engine.iter().copied().skip(1))
                    .collect::<Vec<_>>(),
            )?;
        }
        let report = run(&normal)?;
        assert_eq!(report.status.code(), Some(1));
        assert_eq!(
            report.stderr,
            b"The SHA-256 digest differs for the Tectrun engine.\n"
        );
        assert!(!output.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn shell_os_limit_bounds_transfer_even_if_curl_ignores_its_size_option()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

        let temp = tempfile::tempdir()?;
        let scratch = temp.path().join("scratch");
        let witnessed = temp.path().join("bytes-written");
        fs::create_dir(&scratch)?;
        let curl = temp.path().join("curl");
        fs::write(
            &curl,
            r#"#!/bin/sh
set -eu
ulimit -c 0
while [ "$#" -gt 0 ]; do
    if [ "$1" = --output ]; then
        dd if=/dev/zero of="$2" bs=256 count=16 2>/dev/null || :
        wc -c <"$2" >"$WITNESS"
        exit 0
    fi
    shift
done
exit 1
"#,
        )?;
        fs::set_permissions(&curl, fs::Permissions::from_mode(0o700))?;
        let mut plan = fixture();
        for engine in &mut plan.engines {
            engine.size = 3;
        }
        let stock = render(&plan, BootstrapKind::Sh, false)?;
        let controlled = stock.replace("curl=/usr/bin/curl", "curl=curl");
        assert_ne!(controlled, stock);
        let script = temp.path().join("install.sh");
        fs::write(&script, controlled)?;
        let path = env::join_paths([
            temp.path(),
            std::path::Path::new("/usr/bin"),
            std::path::Path::new("/bin"),
        ])?;
        let output = Command::new("/bin/sh")
            .arg(script)
            .env("PATH", path)
            .env("TMPDIR", &scratch)
            .env_remove("FIXTURE_DOWNLOAD_BASE")
            .env("WITNESS", &witnessed)
            .output()?;
        assert_eq!(output.status.code(), Some(1));
        assert!(
            output
                .stderr
                .ends_with(b"Could not download the Tectrun engine.\n")
        );
        let count = fs::read_to_string(&witnessed)?
            .trim_ascii()
            .parse::<usize>()?;
        assert!(
            count > 3 && count <= 1024,
            "unexpected size-limit witness: {count}"
        );
        assert_eq!(fs::read_dir(scratch)?.count(), 0);
        Ok(())
    }

    #[test]
    fn budget_rejects_excess_lines_and_bytes() {
        assert!(matches!(
            check_budget("", &"\n".repeat(BOOTSTRAP_LINES + 1)),
            Err(Error::TooLarge)
        ));
        assert!(matches!(
            check_budget(&" ".repeat(MAX_BOOTSTRAP_BODY_BYTES + 1), ""),
            Err(Error::TooLarge)
        ));
    }
}
