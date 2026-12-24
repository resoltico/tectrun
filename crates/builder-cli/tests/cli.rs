// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    fs, io,
    path::PathBuf,
    process::{Command, Output},
};

const SIX_ENGINES: [&str; 6] = [
    "tectrun-engine-0.4.0-linux-aarch64",
    "tectrun-engine-0.4.0-linux-x86_64",
    "tectrun-engine-0.4.0-macos-aarch64",
    "tectrun-engine-0.4.0-macos-x86_64",
    "tectrun-engine-0.4.0-windows-aarch64.exe",
    "tectrun-engine-0.4.0-windows-x86_64.exe",
];

struct Fixture {
    root: tempfile::TempDir,
    output: PathBuf,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        let root = tempfile::tempdir()?;
        let output = root.path().join("bundle");
        fs::create_dir(root.path().join("archives"))?;
        fs::create_dir(root.path().join("engines"))?;
        fs::write(
            root.path().join("product.toml"),
            include_bytes!("../../../tests/cases/profiles/valid/libc.toml"),
        )?;
        for file in ["gnu-1.2.3.tar.gz", "static.tar.gz", "win.zip"] {
            fs::write(root.path().join("archives").join(file), b"abc")?;
        }
        for file in SIX_ENGINES {
            fs::write(root.path().join("engines").join(file), file.as_bytes())?;
        }
        Ok(Self { root, output })
    }

    fn run(&self, action: &str, engines: bool) -> io::Result<Output> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tectrun"));
        command.current_dir(self.root.path()).args([
            action,
            "--profile",
            "product.toml",
            "--tag",
            "v1.2.3",
            "--product-revision",
            "b123456789012345678901234567890123456789",
            "--archives",
            "archives",
            "--output",
            "bundle",
        ]);
        if engines {
            command.args(["--engines", "engines"]);
        }
        command.output()
    }
}

fn assert_code(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn publisher_names_an_unsupported_field_without_echoing_its_value() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let path = fixture.root.path().join("product.toml");
    let template = fs::read_to_string(&path)?;
    let mut profile = template;
    profile.push_str("\nsha256 = \"sensitive-fixture-value\"\n");
    fs::write(path, profile)?;
    let output = fixture.run("build", true)?;
    assert_code(&output, 1);
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains("UnknownProfileField (sha256)"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains("sensitive-fixture-value"));
    assert!(!fixture.output.exists());
    Ok(())
}

#[test]
fn build_and_verify_publish_exact_files_and_anchor_plan_bytes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    assert_code(&fixture.run("build", true)?, 0);
    assert_code(&fixture.run("verify", true)?, 0);
    let mut names = fs::read_dir(&fixture.output)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    let mut expected = SIX_ENGINES
        .into_iter()
        .chain([
            "release-plan.json",
            "install.sh",
            "install.ps1",
            "quick-install.sh",
            "quick-install.ps1",
        ])
        .map(std::ffi::OsString::from)
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(names, expected);
    let bytes = fs::read(fixture.output.join("release-plan.json"))?;
    let Ok(plan) = tectrun_plan::decode_json(&bytes) else {
        panic!("publisher emits a canonical plan")
    };
    assert_eq!(plan.product_version.to_string(), "1.2.3");
    assert_eq!(plan.tectrun_version.to_string(), "0.4.0");
    assert_eq!(
        plan.tectrun_revision.as_str(),
        "0000000000000000000000000000000000000000"
    );
    assert_eq!(plan.engines.len(), 6);
    for target in &plan.targets {
        // NIST SHA-256 example for exactly three ASCII bytes abc.
        assert_eq!(
            target.archive_sha256.as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
    for name in SIX_ENGINES {
        assert_eq!(fs::read(fixture.output.join(name))?, name.as_bytes());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&fixture.output)?.permissions().mode() & 0o777,
            0o755
        );
        for (name, mode) in [
            ("install.sh", 0o755),
            ("quick-install.sh", 0o755),
            ("install.ps1", 0o644),
            ("release-plan.json", 0o644),
            (SIX_ENGINES[0], 0o755),
            (SIX_ENGINES[4], 0o644),
        ] {
            assert_eq!(
                fs::metadata(fixture.output.join(name))?
                    .permissions()
                    .mode()
                    & 0o777,
                mode,
                "{name}"
            );
        }
    }
    Ok(())
}

#[test]
fn tampered_scripts_and_engines_and_unexpected_files_fail_verify() -> io::Result<()> {
    let fixture = Fixture::new()?;
    assert_code(&fixture.run("build", true)?, 0);
    for name in [
        "install.sh",
        "install.ps1",
        "release-plan.json",
        SIX_ENGINES[0],
    ] {
        let path = fixture.output.join(name);
        let bytes = fs::read(&path)?;
        fs::write(&path, b"foreign output")?;
        let failed = fixture.run("verify", true)?;
        assert_code(&failed, 1);
        assert!(String::from_utf8_lossy(&failed.stderr).contains(name));
        assert_eq!(failed.stdout, b"");
        fs::write(path, bytes)?;
    }
    fs::write(fixture.output.join("foreign.txt"), b"keep")?;
    let failed = fixture.run("verify", true)?;
    assert_code(&failed, 1);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("foreign.txt"));
    Ok(())
}

#[test]
fn existing_destination_and_schema_one_are_refused_without_publication() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir(&fixture.output)?;
    fs::write(fixture.output.join("keep"), b"foreign")?;
    let failed = fixture.run("build", true)?;
    assert_code(&failed, 1);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("DestinationExists"));
    assert_eq!(fs::read(fixture.output.join("keep"))?, b"foreign");
    fs::remove_dir_all(&fixture.output)?;
    fs::write(
        fixture.root.path().join("product.toml"),
        b"schema_version = 1\n",
    )?;
    let failed = fixture.run("build", false)?;
    assert_code(&failed, 1);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("schema_version = 2"));
    assert!(!fixture.output.exists());
    Ok(())
}

#[test]
fn offline_development_requires_an_explicit_engine_directory() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let failed = fixture.run("build", false)?;
    assert_code(&failed, 1);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("--engines"));
    assert!(!fixture.output.exists());
    Ok(())
}

#[test]
fn publisher_arguments_get_exit_two_and_help_and_version_get_zero() -> io::Result<()> {
    let builder = env!("CARGO_BIN_EXE_tectrun");
    for (args, text) in [
        (&["build"][..], "Supply --tag."),
        (&["verify", "--unknown"][..], "Unknown option '--unknown'."),
        (
            &["build", "--profile", "--output", "foreign"][..],
            "--profile requires a value.",
        ),
    ] {
        let failed = Command::new(builder).args(args).output()?;
        assert_code(&failed, 2);
        assert!(String::from_utf8_lossy(&failed.stderr).contains(text));
        assert_eq!(failed.stdout, b"");
    }
    for (flag, text) in [("--help", "tectrun build"), ("--version", "tectrun 0.4.0")] {
        let output = Command::new(builder).arg(flag).output()?;
        assert_code(&output, 0);
        assert!(String::from_utf8_lossy(&output.stdout).contains(text));
        assert_eq!(output.stderr, b"");
    }
    Ok(())
}

#[test]
fn publication_loses_a_destination_race_without_replacing_the_winner() -> io::Result<()> {
    use tectrun_os::publication::{Error, publish};

    let parent = tempfile::tempdir()?;
    let output = parent.path().join("bundle");
    let attempt = publish(&output, |stage| -> io::Result<()> {
        tectrun_os::fs::write_exclusive(&stage.join("candidate"), b"new", 0o644)?;
        fs::create_dir(&output)?;
        fs::write(output.join("winner"), b"other publisher")
    });
    assert!(matches!(attempt, Err(Error::DestinationExists)));
    assert_eq!(fs::read(output.join("winner"))?, b"other publisher");
    assert!(!output.join("candidate").exists());
    assert_eq!(fs::read_dir(parent.path())?.count(), 1);
    Ok(())
}
