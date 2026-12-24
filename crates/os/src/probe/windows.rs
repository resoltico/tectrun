// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, PipeReader};
use std::mem::{size_of, size_of_val};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess, GetExitCodeProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, UpdateProcThreadAttribute, WaitForSingleObject,
};

pub(super) struct Process {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
}

impl Process {
    pub(super) fn spawn(path: &Path) -> io::Result<(Self, PipeReader, PipeReader)> {
        let (application_name, mut command_line) = command_line(path)?;
        let job = job_object()?;
        let stdin = File::open("NUL")?;
        let (stdout_read, stdout_write) = io::pipe()?;
        let (stderr_read, stderr_write) = io::pipe()?;
        let inheritable = [
            inheritable_copy(stdin.as_raw_handle())?,
            inheritable_copy(stdout_write.as_raw_handle())?,
            inheritable_copy(stderr_write.as_raw_handle())?,
        ];
        let [stdin, stdout, stderr] = inheritable.each_ref().map(OwnedHandle::as_raw_handle);
        let child_handles = [stdin, stdout, stderr];
        let jobs = [job.as_raw_handle()];
        let mut attributes = AttributeList::new()?;
        // SAFETY: both arrays and every referenced handle stay live through
        // CreateProcessW and until the attribute list is dropped.
        unsafe {
            attributes.insert(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
            attributes.insert(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &child_handles)?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: u32::try_from(size_of::<STARTUPINFOEXW>())
                    .map_err(|_| io::Error::other("STARTUPINFOEXW is too large."))?,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: stdin,
                hStdOutput: stdout,
                hStdError: stderr,
                ..Default::default()
            },
            lpAttributeList: attributes.as_ptr(),
        };
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: the name and command line are NUL-terminated, command_line
        // is writable, startup and all of its attributes outlive this call,
        // and info is writable. Only the listed handles are inherited.
        let created = unsafe {
            CreateProcessW(
                application_name.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
                null(),
                null(),
                &raw const startup.StartupInfo,
                &raw mut info,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: creation transferred ownership of both returned handles.
        let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        // SAFETY: the thread handle is returned separately and may be closed now.
        let _thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
        Ok((
            Self {
                process,
                job: Some(job),
            },
            stdout_read,
            stderr_read,
        ))
    }

    pub(super) fn exited(&mut self) -> io::Result<bool> {
        self.wait(0)
    }

    pub(super) fn terminate(&mut self) -> io::Result<()> {
        let Some(job) = self.job.take() else {
            return Ok(());
        };
        // SAFETY: job is our live private job handle. It also has
        // KILL_ON_JOB_CLOSE, including during early returns or process exit.
        if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn reap(&mut self, deadline: Instant) -> io::Result<Option<bool>> {
        let timeout = u32::try_from(
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis(),
        )
        .unwrap_or(u32::MAX - 1);
        if !self.wait(timeout)? {
            return Ok(None);
        }
        let mut code = 0;
        // SAFETY: process is valid and code is writable.
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &raw mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(code == 0))
    }

    fn wait(&self, millis: u32) -> io::Result<bool> {
        // SAFETY: process is the owned HANDLE returned by CreateProcessW.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), millis) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

fn command_line(path: &Path) -> io::Result<(Vec<u16>, Vec<u16>)> {
    let native = crate::fs::native_path(path)?;
    let mut name: Vec<_> = native.as_os_str().encode_wide().collect();
    if name.contains(&0) || name.contains(&u16::from(b'"')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Version probe path contains a quote or NUL.",
        ));
    }
    // Windows filesystem names cannot contain quotes. argv[0] is quoted as a
    // program name, and the sole fixed argument needs no escaping.
    let mut line = Vec::with_capacity(name.len() + 14);
    line.push(u16::from(b'"'));
    line.extend_from_slice(&name);
    line.extend("\" --version\0".encode_utf16());
    name.push(0);
    Ok((name, line))
}

fn job_object() -> io::Result<OwnedHandle> {
    // SAFETY: null attributes and name create a private noninheritable job.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful creation transferred ownership of the job handle.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut settings = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    settings.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(size_of_val(&settings))
        .map_err(|_| io::Error::other("Job limit information is too large."))?;
    // SAFETY: job is valid and the pointer and length match the information class.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const settings).cast(),
            size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn inheritable_copy(handle: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: GetCurrentProcess returns a process pseudohandle requiring no close.
    let current = unsafe { GetCurrentProcess() };
    let mut duplicate = null_mut();
    // SAFETY: handle is live in the current process and duplicate is writable.
    if unsafe {
        DuplicateHandle(
            current,
            handle,
            current,
            &raw mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: duplication transferred ownership of the new distinct handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
}

struct AttributeList(Vec<usize>);

impl AttributeList {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: null list asks Windows for its required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &raw mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut slots = vec![0; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: slots is pointer-aligned and supplies at least the reported size.
        if unsafe {
            InitializeProcThreadAttributeList(slots.as_mut_ptr().cast(), 2, 0, &raw mut bytes)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(slots))
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// The value slice and any handles it contains must remain usable until
    /// this attribute list is deleted.
    unsafe fn insert(&mut self, attribute: u32, handles: &[HANDLE]) -> io::Result<()> {
        // SAFETY: self holds an initialized list and caller keeps handles live.
        if unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                handles.as_ptr().cast::<c_void>(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the allocation contains an initialized list created by new().
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}
