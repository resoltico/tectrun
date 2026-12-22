// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Cooperative cancellation. Handlers only set an atomic flag.

use std::{
    io,
    mem::ManuallyDrop,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};
use tectrun_core::outcome::Signal;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static RECEIVED: AtomicU8 = AtomicU8::new(0);

const INTERRUPT: u8 = 1;
const TERMINATE: u8 = 2;

/// Process-wide handler registration for one application lifetime.
pub struct Cancellation {
    #[cfg(unix)]
    original: Vec<(libc::c_int, libc::sigaction)>,
    #[cfg(windows)]
    registered: bool,
}

impl Cancellation {
    /// Keep cooperative signal handling through CLI teardown and process exit.
    ///
    /// # Errors
    ///
    /// Propagates handler registration failures.
    pub fn install_for_process() -> io::Result<ManuallyDrop<Self>> {
        Self::install().map(ManuallyDrop::new)
    }

    /// # Errors
    ///
    /// Fails if handlers cannot be installed or if this process already owns
    /// a cancellation registration.
    pub fn install() -> io::Result<Self> {
        if ACTIVE.swap(true, Ordering::AcqRel) {
            return Err(io::Error::other(
                "Cancellation handlers are already registered.",
            ));
        }
        RECEIVED.store(0, Ordering::Release);
        let mut handlers = Self {
            #[cfg(unix)]
            original: Vec::with_capacity(3),
            #[cfg(windows)]
            registered: false,
        };
        register(&mut handlers)?;
        Ok(handlers)
    }

    #[must_use]
    pub fn signal(&self) -> Option<Signal> {
        match RECEIVED.load(Ordering::Acquire) {
            INTERRUPT => Some(Signal::Interrupt),
            TERMINATE => Some(Signal::Terminate),
            _ => None,
        }
    }
}

fn receive(signal: u8) {
    // Keep the first cause when signals arrive close together.
    let _ = RECEIVED.compare_exchange(0, signal, Ordering::AcqRel, Ordering::Acquire);
}

#[cfg(unix)]
fn register(handlers: &mut Cancellation) -> io::Result<()> {
    unsafe extern "C" fn handle(signal: libc::c_int) {
        receive(if signal == libc::SIGINT {
            INTERRUPT
        } else {
            TERMINATE
        });
    }

    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: Both sigaction structures have a valid zero initialization.
        // The kernel fills the saved disposition. `handle` has the plain
        // signal-handler signature and calls only lock-free atomic operations.
        let prior = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            let mut prior = std::mem::zeroed();
            action.sa_sigaction = handle as *const () as usize;
            libc::sigemptyset(&raw mut action.sa_mask);
            if libc::sigaction(signal, &raw const action, &raw mut prior) != 0 {
                return Err(io::Error::last_os_error());
            }
            prior
        };
        handlers.original.push((signal, prior));
    }
    Ok(())
}

#[cfg(windows)]
unsafe extern "system" fn console_handler(kind: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    if matches!(kind, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        receive(INTERRUPT);
        1
    } else {
        0
    }
}

#[cfg(windows)]
fn register(handlers: &mut Cancellation) -> io::Result<()> {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    // SAFETY: The static callback has the documented ABI and touches only an atomic.
    if unsafe { SetConsoleCtrlHandler(Some(console_handler), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    handlers.registered = true;
    Ok(())
}

impl Drop for Cancellation {
    fn drop(&mut self) {
        #[cfg(unix)]
        for (signal, action) in &self.original {
            // SAFETY: Each disposition came from sigaction for this signal.
            unsafe { libc::sigaction(*signal, action, std::ptr::null_mut()) };
        }
        #[cfg(windows)]
        if self.registered {
            // SAFETY: This unregisters the same static callback installed by register.
            unsafe {
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(
                    Some(console_handler),
                    0,
                );
            }
        }
        ACTIVE.store(false, Ordering::Release);
    }
}
