// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#![cfg(unix)]

use std::io;
use tectrun_core::outcome::Signal;
use tectrun_os::cancellation::Cancellation;

#[test]
fn traps_signals_without_interruption_and_keeps_the_first_cause() -> io::Result<()> {
    let handlers = Cancellation::install()?;
    assert!(Cancellation::install().is_err());
    assert_eq!(handlers.signal(), None);
    // SAFETY: The registration above handles these signals for this test process.
    assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
    assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
    assert_eq!(handlers.signal(), Some(Signal::Terminate));
    drop(handlers);
    assert_eq!(Cancellation::install()?.signal(), None);
    Ok(())
}
