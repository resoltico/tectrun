// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    fs::File,
    io,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::null,
    rc::Rc,
};

use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

use crate::fs::{current_user_sid, open_lock_file};

use super::{LockError, OpenMode};

pub(super) struct PathGuard {
    mutex: OwnedHandle,
    _owner_thread: PhantomData<Rc<()>>,
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        // SAFETY: the live guard owns the mutex on this thread until it drops.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) };
    }
}

pub(super) fn lock_file(path: &Path, mode: OpenMode) -> Result<File, LockError> {
    open_lock_file(path, mode).map_err(|error| {
        if error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
            == Some(ERROR_SHARING_VIOLATION)
        {
            LockError::Busy
        } else {
            LockError::Io(error)
        }
    })
}

pub(super) fn path_lock(
    _home: Option<&Path>,
    _xdg_state_home: Option<&Path>,
) -> Result<PathGuard, LockError> {
    let name: Vec<_> = format!("Global\\Tectrun.Path.{}", current_user_sid()?)
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: name is NUL-terminated; default security is read from the token.
    let mutex = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: CreateMutexW returned an owned handle whether the object existed or not.
    let mutex = unsafe { OwnedHandle::from_raw_handle(mutex) };
    // SAFETY: the handle remains live and the zero deadline makes the check nonblocking.
    match unsafe { WaitForSingleObject(mutex.as_raw_handle(), 0) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(PathGuard {
            mutex,
            _owner_thread: PhantomData,
        }),
        WAIT_TIMEOUT => Err(LockError::Busy),
        _ => Err(io::Error::last_os_error().into()),
    }
}
