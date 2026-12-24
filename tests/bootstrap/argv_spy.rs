// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native stand-in which records arguments and the delivered plan before the
//! launcher can remove its scratch files. The prefix widths are little endian.

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::process::ExitCode;

fn capture(output: &mut File, value: &OsStr) -> io::Result<()> {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt as _;
        value.as_bytes()
    };
    #[cfg(windows)]
    let units: Vec<_> = {
        use std::os::windows::ffi::OsStrExt as _;
        value.encode_wide().flat_map(u16::to_le_bytes).collect()
    };
    #[cfg(windows)]
    let bytes = units.as_slice();
    let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    output.write_all(&size.to_le_bytes())?;
    output.write_all(bytes)
}

fn main() -> io::Result<ExitCode> {
    let mut args = env::args_os().skip(1);
    let kind = args
        .next()
        .ok_or_else(|| io::Error::other("Missing plan flag."))?;
    let plan = args
        .next()
        .ok_or_else(|| io::Error::other("Missing plan path."))?;
    let witness = env::var_os("TECTRUN_BOOT_WITNESS")
        .ok_or_else(|| io::Error::other("Missing fixture destination."))?;
    let mut output = File::create(&witness)?;
    capture(&mut output, &kind)?;
    capture(&mut output, &plan)?;
    for arg in args {
        capture(&mut output, &arg)?;
    }
    let plan_copy = env::var_os("TECTRUN_BOOT_WITNESS_PLAN")
        .ok_or_else(|| io::Error::other("Missing fixture plan destination."))?;
    fs::copy(plan, plan_copy)?;
    let exit = env::var("TECTRUN_BOOT_WITNESS_EXIT").map_err(io::Error::other)?;
    Ok(ExitCode::from(
        exit.parse::<u8>().map_err(io::Error::other)?,
    ))
}
