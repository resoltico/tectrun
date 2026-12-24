// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Instant;

use super::POLL_INTERVAL;

pub(super) struct Process {
    child: Option<Child>,
    group: Option<libc::pid_t>,
}

impl Process {
    pub(super) fn spawn(path: &Path) -> io::Result<(Self, ChildStdout, ChildStderr)> {
        let child = Command::new(path)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let group = libc::pid_t::try_from(child.id())
            .map_err(|_| io::Error::other("Version probe process ID exceeds pid_t."))?;
        let mut process = Self {
            child: Some(child),
            group: Some(group),
        };
        let child = process
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("Missing version probe process."))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing version probe stdout."))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Missing version probe stderr."))?;
        Ok((process, stdout, stderr))
    }

    pub(super) fn exited(&mut self) -> io::Result<bool> {
        let Some(pid) = self.group else {
            return Ok(true);
        };
        let id = libc::id_t::try_from(pid)
            .map_err(|_| io::Error::other("Invalid version probe process ID."))?;
        // SAFETY: zero is a valid initial siginfo_t and waitid writes it when
        // a child has changed state. WNOWAIT keeps the ID reserved for killpg.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: info is writable and its lifetime covers this call.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                &raw mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            // SAFETY: waitid either populated siginfo_t or left the PID zero.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        if error.raw_os_error() == Some(libc::ECHILD) {
            // An outside reaper could already have released this PID.
            self.group = None;
        }
        Err(error)
    }

    pub(super) fn terminate(&mut self) -> io::Result<()> {
        let Some(group) = self.group else {
            return Ok(());
        };
        // SAFETY: group is the live or unreaped child PID established by process_group(0).
        if unsafe { libc::killpg(group, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            let vanished = error.raw_os_error() == Some(libc::ESRCH);
            #[cfg(target_os = "macos")]
            let vanished = vanished
                || (error.raw_os_error() == Some(libc::EPERM)
                    && self.exited()?
                    && group_exited(group));
            if !vanished {
                return Err(error);
            }
        }
        self.group = None;
        Ok(())
    }

    pub(super) fn reap(&mut self, deadline: Instant) -> io::Result<Option<bool>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Some(status.success()));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            thread::sleep(POLL_INTERVAL.min(remaining));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.terminate();
        if let Some(mut child) = self.child.take()
            && matches!(child.try_wait(), Ok(None))
        {
            // SIGKILL is already pending. Reap asynchronously if the
            // process has not exited within the caller's cleanup budget.
            let _ = thread::Builder::new().spawn(move || child.wait());
        }
    }
}

#[cfg(target_os = "macos")]
fn group_exited(group: libc::pid_t) -> bool {
    // Darwin excludes zombies when signaling groups and reports EPERM when it
    // found nothing signalable. Check the reserved group before treating that
    // ambiguous error as successful cleanup.
    let mut members = [0; 64];
    let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(&members)) else {
        return false;
    };
    // SAFETY: members supplies bytes of writable, correctly aligned PID slots.
    let count = unsafe { libc::proc_listpgrppids(group, members.as_mut_ptr().cast(), bytes) };
    let Ok(count) = usize::try_from(count) else {
        return false;
    };
    if count == 0 || count >= members.len() {
        return false;
    }
    let Ok(group_id) = u32::try_from(group) else {
        return false;
    };
    let Ok(info_size) = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()) else {
        return false;
    };
    members[..count].iter().all(|member| {
        if *member == group {
            return true;
        } // The leader's exit was observed with WNOWAIT.
        if *member <= 0 {
            return false;
        }
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        // SAFETY: proc_pidinfo writes one info record for this flavor, with
        // storage aligned and sized for that record.
        let read = unsafe {
            libc::proc_pidinfo(
                *member,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                info_size,
            )
        };
        if read == info_size {
            // SAFETY: proc_pidinfo reported filling the complete record.
            let info = unsafe { info.assume_init() };
            info.pbi_status == libc::SZOMB || info.pbi_pgid != group_id
        } else {
            read == 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    })
}
