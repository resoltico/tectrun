// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    fs, io,
    path::PathBuf,
    process::{Command, Output},
};

const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

fn engine_names() -> [String; 6] {
    [
        "linux-aarch64",
        "linux-x86_64",
        "macos-aarch64",
        "macos-x86_64",
        "windows-aarch64.exe",
        "windows-x86_64.exe",
    ]
    .map(|platform| format!("tectrun-engine-{VERSION}-{platform}"))
}

const ARCHIVES: [(&str, &[u8], &str); 3] = [
    (
        "gnu-1.2.3.tar.gz",
        include_bytes!("../../../tests/cases/publisher/gnu.tar.gz"),
        "ff7dfe4d2b6a3235338f07531d4069133ef09ae92339f31b4bb490c630d26a5e",
    ),
    (
        "static.tar.gz",
        include_bytes!("../../../tests/cases/publisher/static.tar.gz"),
        "7eac783e46c45f260cc092b87d68a31cafbd6578cefdff149cd253e8a65235ba",
    ),
    (
        "win.zip",
        include_bytes!("../../../tests/cases/publisher/win.zip"),
        "b8122a573b49e4a1bd9f1ff47f9bdf895766a7e7727d6ee2f8eeb3e0062dd7bf",
    ),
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
        for (file, bytes, _) in ARCHIVES {
            fs::write(root.path().join("archives").join(file), bytes)?;
        }
        for file in engine_names() {
            fs::write(root.path().join("engines").join(&file), file.as_bytes())?;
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
    let engine_names = engine_names();
    let mut expected = engine_names
        .iter()
        .map(String::as_str)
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
    assert_eq!(plan.tectrun_version.to_string(), VERSION);
    assert_eq!(
        plan.tectrun_revision.as_str(),
        "0000000000000000000000000000000000000000"
    );
    assert_eq!(plan.engines.len(), 6);
    for target in &plan.targets {
        let Some((_, bytes, digest)) = ARCHIVES.iter().find(|row| row.0 == target.target.asset)
        else {
            panic!("Unexpected target {:?}.", target.target.asset);
        };
        assert_eq!(target.archive_sha256.as_str(), *digest);
        assert_eq!(target.archive_size, bytes.len() as u64);
    }
    for name in &engine_names {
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
            (engine_names[0].as_str(), 0o755),
            (engine_names[4].as_str(), 0o644),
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
fn rejects_malformed_archive_before_publishing_output() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.root.path().join("archives/static.tar.gz"), b"abc")?;
    let failed = fixture.run("build", true)?;
    assert_code(&failed, 1);
    let diagnostic = String::from_utf8_lossy(&failed.stderr);
    assert!(diagnostic.contains("static.tar.gz"));
    assert!(diagnostic.contains("InvalidLayout"));
    assert!(!fixture.output.exists());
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
        engine_names()[0].as_str(),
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
    for (flag, text) in [("--help", "tectrun build"), ("--version", VERSION)] {
        let output = Command::new(builder).arg(flag).output()?;
        assert_code(&output, 0);
        assert!(String::from_utf8_lossy(&output.stdout).contains(text));
        assert_eq!(output.stderr, b"");
    }
    Ok(())
}
