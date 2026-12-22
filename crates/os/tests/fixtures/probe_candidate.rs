// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

fn await_marker(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.exists() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

#[cfg(unix)]
fn escape_process_group() -> io::Result<()> {
    unsafe extern "C" {
        fn setsid() -> i32;
    }
    // SAFETY: setsid has no pointer arguments and affects the fixture only.
    if unsafe { setsid() } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .ok_or_else(|| io::Error::other("Fixture has no directory."))?;
    match std::env::args().nth(1).as_deref() {
        Some("--hold") => {
            #[cfg(unix)]
            if directory.ends_with("escaped") {
                escape_process_group()?;
            }
            fs::write(directory.join("started"), b"held output")?;
            if await_marker(&directory.join("release")) {
                fs::write(directory.join("finished"), b"released")?;
            }
        }
        Some("--version") => {
            if directory.ends_with("crlf") {
                io::stdout().write_all(b"demo 1.2.3\r\n")?;
            } else if directory.ends_with("flood") {
                let output = thread::spawn(|| io::stdout().write_all(&[b'a'; 128 * 1024]));
                io::stderr().write_all(&[b'b'; 128 * 1024])?;
                output
                    .join()
                    .map_err(|_| io::Error::other("Fixture writer panicked."))??;
            } else if directory.ends_with("timeout") || directory.ends_with("cancel") {
                fs::write(directory.join("started"), b"waiting")?;
                let _ = await_marker(&directory.join("release"));
            } else {
                if directory.ends_with("descendant") || directory.ends_with("escaped") {
                    let child = Command::new(&executable).arg("--hold").spawn()?;
                    if !await_marker(&directory.join("started")) {
                        return Err(io::Error::other("Fixture child did not start."));
                    }
                    // The surrounding engine owns the process tree. Keep
                    // both inherited output streams open in this fixture.
                    drop(child);
                }
                if io::stdin().read(&mut [0])? != 0 {
                    return Err(io::Error::other("Version probe fixture received input."));
                }
                io::stdout().write_all(b"demo 1.2.3\n")?;
            }
        }
        _ => return Err(io::Error::other("Unexpected fixture argv.")),
    }
    Ok(())
}
