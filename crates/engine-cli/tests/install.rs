// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#![cfg(unix)]

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tectrun_core::grammar::Version;

const ENGINE: &str = env!("CARGO_BIN_EXE_tectrun-engine");
const BASE: &[u8] = include_bytes!("../../../tests/cases/plans/release.json");

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        assert!(write!(hex, "{byte:02x}").is_ok());
    }
    hex
}

struct Fixture {
    root: tempfile::TempDir,
    install: PathBuf,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        let root = tempfile::tempdir()?;
        let install = root.path().join("bin");
        Ok(Self { root, install })
    }

    fn build_plan(&self, version: Version) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let mut plan: Value = serde_json::from_slice(BASE)?;
        let os = std::env::consts::OS;
        let arch = std::env::consts::ARCH;
        let asset = format!("fixture-{version}.tar.gz");
        let archive = self.root.path().join(&asset);
        let mut output = tar::Builder::new(GzEncoder::new(
            fs::File::create(&archive)?,
            Compression::default(),
        ));
        for (name, bytes) in [
            (
                "fixture",
                format!("#!/bin/sh\nprintf 'fixture {version}\\n'\n"),
            ),
            ("NOTICE", "Fixture legal notice\n".into()),
        ] {
            let mut header = tar::Header::new_ustar();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            output.append_data(&mut header, name, bytes.as_bytes())?;
        }
        output.into_inner()?.finish()?;
        plan["product_tag"] = json!(format!("v{version}"));
        let archive_bytes = fs::read(&archive)?;
        let executable = fs::read(ENGINE)?;
        plan["targets"] = json!([{
            "arch": arch,
            "archive_root": null,
            "archive_sha256": digest(&archive_bytes),
            "archive_size": archive_bytes.len(),
            "asset": asset,
            "executable": "fixture",
            "legal_files": ["NOTICE"],
            "libc": (os == "linux").then_some("static"),
            "os": os,
        }]);
        let engines = plan["engines"].as_array_mut().ok_or("fixture engines")?;
        let native = engines
            .iter_mut()
            .find(|row| row["arch"] == arch && row["os"] == os)
            .ok_or("native fixture engine")?;
        native["size"] = json!(executable.len());
        native["sha256"] = json!(digest(&executable));
        let source = self.root.path().join(format!("{version}.plan"));
        let mut bytes = serde_json::to_vec(&plan)?;
        bytes.push(b'\n');
        fs::write(&source, bytes)?;
        Ok(source)
    }

    fn command(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(self.root.path())
            .env_clear()
            .env("HOME", self.root.path())
            .env("SHELL", "/bin/sh")
            .env("FIXTURE_DOWNLOAD_BASE", self.root.path())
            .arg("--install-dir")
            .arg(&self.install);
        command
    }
}

fn success(output: Output) {
    assert!(
        output.status.success(),
        "exit {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn installs_reinstalls_updates_and_uninstalls_with_one_record()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let first = fixture.build_plan(
        "1.2.3"
            .parse()
            .unwrap_or_else(|error| panic!("Fixture version: {error:?}")),
    )?;
    let second = fixture.build_plan(
        "1.2.4"
            .parse()
            .unwrap_or_else(|error| panic!("Fixture version: {error:?}")),
    )?;
    let startup = fixture.root.path().join(".profile");
    fs::write(&startup, b"# retained \xe9\n")?;
    for (plan, expected, update) in [
        (&first, "1.2.3", false),
        (&first, "1.2.3", false),
        (&second, "1.2.4", true),
    ] {
        let mut command = fixture.command(Path::new(ENGINE));
        command.arg("--plan-file").arg(plan);
        if update {
            command.arg("update");
        }
        success(command.output()?);
        let binary = fixture.install.join("fixture");
        assert_eq!(
            Command::new(binary).output()?.stdout,
            format!("fixture {expected}\n").as_bytes()
        );
        assert_eq!(
            fs::read(fixture.install.join(".fixture-install/legal/NOTICE"))?,
            b"Fixture legal notice\n"
        );
        assert!(!fixture.install.join(".fixture-install/journal").exists());
    }
    let engine = fixture
        .install
        .join(".fixture-install/engine/tectrun-engine");
    success(
        fixture
            .command(&engine)
            .arg("uninstall")
            .env_remove("FIXTURE_DOWNLOAD_BASE")
            .output()?,
    );
    assert!(fixture.install.join(".fixture-install.lock").is_file());
    assert!(!fixture.install.join("fixture").exists());
    assert!(!fixture.install.join(".fixture-install").exists());
    assert_eq!(fs::read(startup)?, b"# retained \xe9\n");
    Ok(())
}

#[test]
fn unmanaged_replacement_preserves_the_original_after_opt_in()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new()?;
    let plan = fixture.build_plan(
        "1.2.3"
            .parse()
            .unwrap_or_else(|error| panic!("Fixture version: {error:?}")),
    )?;
    fs::create_dir(&fixture.install)?;
    let executable = fixture.install.join("fixture");
    let original = b"#!/bin/sh\nprintf 'owned by the user\\n'\n";
    fs::write(&executable, original)?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
    let refusal = fixture
        .command(Path::new(ENGINE))
        .args(["--no-modify-path", "--plan-file"])
        .arg(&plan)
        .output()?;
    assert_eq!(refusal.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refusal.stderr).contains("--replace-unmanaged"));
    assert_eq!(fs::read(&executable)?, original);
    success(
        fixture
            .command(Path::new(ENGINE))
            .args(["--no-modify-path", "--replace-unmanaged", "--plan-file"])
            .arg(&plan)
            .output()?,
    );
    assert!(
        fs::read_dir(fixture.root.path())?
            .filter_map(Result::ok)
            .any(|entry| fs::read(entry.path()).is_ok_and(|bytes| bytes == original))
    );
    Ok(())
}

#[test]
fn confirmed_launch_cleans_only_an_owned_bootstrap_directory()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let plan = fixture.build_plan(
        "1.2.3"
            .parse()
            .unwrap_or_else(|error| panic!("Fixture version: {error:?}")),
    )?;
    for (suffix, foreign) in [("1234567890", false), ("abcdefghij", true)] {
        use std::os::unix::fs::PermissionsExt as _;
        let stage = fixture.root.path().join(format!("tectrun-{suffix}"));
        fs::create_dir(&stage)?;
        fs::set_permissions(&stage, fs::Permissions::from_mode(0o700))?;
        let executable = stage.join("engine");
        fs::copy(ENGINE, &executable)?;
        let launch_plan = stage.join("plan");
        fs::copy(&plan, &launch_plan)?;
        if foreign {
            fs::write(stage.join("unrelated"), b"keep")?
        }
        let result = fixture
            .command(&executable)
            .args(["--no-modify-path", "--plan-file"])
            .arg(&launch_plan)
            .env("TECTRUN_BOOTSTRAP_DIR", &stage)
            .output()?;
        if foreign {
            assert_eq!(result.status.code(), Some(3));
            assert_eq!(fs::read(stage.join("unrelated"))?, b"keep");
        } else {
            success(result);
            assert!(!stage.exists());
        }
        assert!(
            fixture
                .install
                .join(".fixture-install/record.json")
                .is_file()
        );
    }
    Ok(())
}

#[cfg(feature = "fault-injection")]
#[test]
fn restarts_after_the_process_aborts_between_the_first_effect_and_done()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::process::ExitStatusExt as _;

    let fixture = Fixture::new()?;
    let version = "1.2.3"
        .parse()
        .unwrap_or_else(|error| panic!("Fixture version: {error:?}"));
    let plan = fixture.build_plan(version)?;
    let first = fixture
        .command(Path::new(ENGINE))
        .args(["--no-modify-path", "--plan-file"])
        .arg(&plan)
        .env("TECTRUN_FAULT", "2:before")
        .output()?;
    assert_eq!(
        first.status.signal(),
        Some(6),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        fixture.install.join("fixture").is_file(),
        "the first move ran before abort"
    );
    let journal = fixture.install.join(".fixture-install/journal");
    let entries = fs::read_to_string(&journal)?;
    assert_eq!(entries.lines().count(), 1);
    assert!(entries.contains(r#""kind":"intent""#));

    success(
        fixture
            .command(Path::new(ENGINE))
            .args(["--no-modify-path", "--plan-file"])
            .arg(&plan)
            .output()?,
    );
    assert!(!journal.exists());
    assert!(!fixture.install.join(".fixture-transaction").exists());
    assert_eq!(
        Command::new(fixture.install.join("fixture"))
            .output()?
            .stdout,
        b"fixture 1.2.3\n"
    );
    Ok(())
}
