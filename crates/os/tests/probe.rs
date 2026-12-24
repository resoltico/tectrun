// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(unix)]
use std::thread;
use std::time::{Duration, Instant};

use tectrun_core::grammar::{VERSION_DIAGNOSTIC_LIMIT, VERSION_PROBE_SECONDS};
use tectrun_os::probe::{ProbeStatus, run};

fn candidate(root: &Path, binary: &Path, scenario: &str) -> io::Result<(PathBuf, PathBuf)> {
    let dir = root.join(scenario);
    fs::create_dir(&dir)?;
    let program = dir.join(format!("probe with spaces{}", std::env::consts::EXE_SUFFIX));
    fs::copy(binary, &program)?;
    Ok((program, dir))
}

fn deadline(seconds: u64) -> Duration {
    let scale = std::env::var("TECTRUN_TEST_TIME_SCALE")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 10);
    Duration::from_secs(seconds) * scale
}

#[test]
fn native_probe_validates_output_deadline_cancellation_and_descendants() -> io::Result<()> {
    let work = tempfile::tempdir()?;
    let binary = work
        .path()
        .join(format!("candidate{}", std::env::consts::EXE_SUFFIX));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe_candidate.rs");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let build = Command::new(rustc)
        .arg("--edition=2024")
        .arg(fixture)
        .arg("-o")
        .arg(&binary)
        .output()?;
    assert!(
        build.status.success(),
        "Compiling probe fixture: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let version = "1.2.3"
        .parse()
        .map_err(|error| io::Error::other(format!("Probe fixture version: {error:?}")))?;
    let (program, _) = candidate(work.path(), &binary, "match")?;
    assert_eq!(
        run(&program, "demo", version, || false)?.status,
        ProbeStatus::Match
    );

    let (program, _) = candidate(work.path(), &binary, "crlf")?;
    assert_eq!(
        run(&program, "demo", version, || false)?.status,
        if cfg!(windows) {
            ProbeStatus::Match
        } else {
            ProbeStatus::Mismatch
        }
    );

    let (program, _) = candidate(work.path(), &binary, "flood")?;
    let output = run(&program, "demo", version, || false)?;
    assert_eq!(output.status, ProbeStatus::Mismatch);
    assert_eq!(output.stdout, "a".repeat(VERSION_DIAGNOSTIC_LIMIT));
    assert_eq!(output.stderr, "b".repeat(VERSION_DIAGNOSTIC_LIMIT));

    let (program, dir) = candidate(work.path(), &binary, "descendant")?;
    let report = run(&program, "demo", version, || false);
    // A surviving child keeps both pipes open, which would produce TimedOut.
    fs::write(dir.join("release"), b"")?;
    assert!(dir.join("started").is_file());
    assert_eq!(report?.status, ProbeStatus::Match);

    let (program, dir) = candidate(work.path(), &binary, "cancel")?;
    let started = Instant::now();
    let report = run(&program, "demo", version, || dir.join("started").is_file())?;
    assert_eq!(report.status, ProbeStatus::Cancelled);
    assert!(
        started.elapsed() < deadline(10),
        "Cancellation exceeded its test budget."
    );

    #[cfg(unix)]
    {
        let (program, dir) = candidate(work.path(), &binary, "escaped")?;
        let started = Instant::now();
        let report = run(&program, "demo", version, || false);
        fs::write(dir.join("release"), b"")?;
        while !dir.join("finished").exists() && started.elapsed() < deadline(10) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            dir.join("finished").is_file(),
            "The escaped fixture did not finish after release."
        );
        assert_eq!(report?.status, ProbeStatus::TimedOut);
        assert!(
            started.elapsed() < deadline(10),
            "An escaped writer blocked the probe."
        );
    }

    let (program, dir) = candidate(work.path(), &binary, "timeout")?;
    let started = Instant::now();
    let report = run(&program, "demo", version, || false)?;
    assert!(dir.join("started").is_file());
    assert_eq!(report.status, ProbeStatus::TimedOut);
    assert!(started.elapsed() >= Duration::from_secs(VERSION_PROBE_SECONDS));
    assert!(
        started.elapsed() < deadline(VERSION_PROBE_SECONDS + 5),
        "Version probe exceeded its deadline and cleanup budget."
    );
    Ok(())
}
