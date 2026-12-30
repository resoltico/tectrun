// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{
    borrow::Cow,
    ffi::{OsString, c_void},
    fs::{self, File, Metadata, OpenOptions},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{NonNull, null_mut},
    thread,
    time::Duration,
};

use tectrun_core::grammar::is_windows_reserved;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_INVALID_FUNCTION,
        ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED, ERROR_SHARING_VIOLATION, LocalFree,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL_SIZE_INFORMATION, AclSizeInformation,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            ConvertStringSidToSidW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetSecurityDescriptorControl, GetTokenInformation, IsWellKnownSid, OBJECT_INHERIT_ACE,
        OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, FILE_ALL_ACCESS,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_FLAG_WRITE_THROUGH, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDriveTypeW, GetFileInformationByHandle, GetFullPathNameW, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW, QueryDosDeviceW, READ_CONTROL,
    },
    System::{
        Threading::{GetCurrentProcess, OpenProcessToken},
        WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    },
};

use super::{FileIdentity, RenameError, ResolveError};

const MAX_COMPONENT_UNITS: usize = 255;
const SEPARATOR: u16 = b'\\' as u16;
const WIDE_PREFIX: [u16; 4] = [SEPARATOR, SEPARATOR, b'?' as u16, SEPARATOR];

fn terminated(path: &Path) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    units.push(0);
    Ok(units)
}

fn full_path(units: &[u16]) -> io::Result<Vec<u16>> {
    let mut resolved = vec![0; 512];
    loop {
        let capacity = u32::try_from(resolved.len()).map_err(io::Error::other)?;
        // SAFETY: units is terminated, and the output has capacity writable code units.
        let length = unsafe {
            GetFullPathNameW(units.as_ptr(), capacity, resolved.as_mut_ptr(), null_mut())
        };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < capacity {
            resolved.truncate(length as usize);
            return Ok(resolved);
        }
        resolved.resize(length as usize + 1, 0);
    }
}

pub(crate) fn native_path(path: &Path) -> io::Result<Cow<'_, Path>> {
    let units = terminated(path)?;
    if units.starts_with(&WIDE_PREFIX) {
        return Ok(Cow::Borrowed(path));
    }
    let units = if path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && !path
            .components()
            .any(|component| component == Component::ParentDir)
    {
        // Bypass GetFullPathNameW for ordinary absolute paths so a path beyond
        // MAX_PATH gets its extended prefix before any Win32 call sees it.
        let normalized: PathBuf = path.components().collect();
        normalized.as_os_str().encode_wide().collect()
    } else {
        full_path(&units)?
    };
    let mut native = WIDE_PREFIX.to_vec();
    if let Some(local_share) = units.strip_prefix(&[SEPARATOR, SEPARATOR]) {
        native.extend("UNC\\".encode_utf16());
        native.extend_from_slice(local_share);
    } else {
        native.extend_from_slice(&units);
    }
    Ok(Cow::Owned(PathBuf::from(OsString::from_wide(&native))))
}

fn assert_local_drive(drive: u8) -> Result<(), ResolveError> {
    let volume = [u16::from(drive), u16::from(b':'), SEPARATOR, 0];
    // SAFETY: volume is a drive root followed by a NUL.
    let kind = unsafe { GetDriveTypeW(volume.as_ptr()) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
        return Err(ResolveError::NotLocalVolume);
    }
    let name = [volume[0], volume[1], 0];
    let mut target = [0; 32_768];
    // SAFETY: name is terminated and target has the supplied writable length.
    let read = unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), 32_768) };
    if read == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SUBST aliases map to a DOS path, while a local drive maps to its device.
    let local: Vec<_> = "\\Device\\".encode_utf16().collect();
    if !target.starts_with(&local) {
        return Err(ResolveError::NotLocalVolume);
    }
    Ok(())
}

pub(super) fn resolve_install_dir(path: &Path) -> Result<PathBuf, ResolveError> {
    if !path.is_absolute() {
        return Err(ResolveError::NotAbsolute);
    }
    if path
        .as_os_str()
        .encode_wide()
        .any(|unit| matches!(unit, 10 | 13))
    {
        return Err(ResolveError::LineBreak);
    }
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(ResolveError::NotAbsolute);
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(ResolveError::NotLocalVolume);
    };
    assert_local_drive(drive)?;
    let root = PathBuf::from(format!("{}:\\", char::from(drive)));
    let mut resolved = root.clone();
    for component in components {
        match component {
            Component::Normal(name) => {
                let view = name.to_string_lossy();
                if name.encode_wide().count() > MAX_COMPONENT_UNITS || is_windows_reserved(&view) {
                    return Err(ResolveError::InvalidComponent);
                }
                resolved.push(name);
            }
            Component::ParentDir => {
                resolved.pop();
                continue;
            }
            Component::RootDir | Component::CurDir => continue,
            Component::Prefix(_) => return Err(ResolveError::InvalidComponent),
        }
        let native = native_path(&resolved)?;
        match fs::symlink_metadata(&native) {
            Ok(metadata) if is_alias(&metadata) => return Err(ResolveError::ReparsePoint),
            Ok(metadata) if !metadata.is_dir() => return Err(ResolveError::NotDirectory),
            Ok(_) => {
                let physical = fs::canonicalize(native)?;
                let units: Vec<_> = physical.as_os_str().encode_wide().collect();
                let conventional = units
                    .strip_prefix(&WIDE_PREFIX)
                    .ok_or(ResolveError::InvalidComponent)?;
                let canonical = PathBuf::from(OsString::from_wide(conventional));
                if !matches!(canonical.components().next(), Some(Component::Prefix(p)) if p.kind() == Prefix::Disk(drive))
                {
                    return Err(ResolveError::NotLocalVolume);
                }
                resolved = canonical;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if resolved == root {
        return Err(ResolveError::Root);
    }
    Ok(resolved)
}

pub(super) fn is_alias(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub(super) fn identity(path: &Path) -> io::Result<FileIdentity> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(native_path(path)?)?;
    file_identity(&file)
}

pub(super) fn file_identity(file: &File) -> io::Result<FileIdentity> {
    // SAFETY: the C output struct accepts zero initialization.
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: the open File owns the live handle and information is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(FileIdentity {
        device: u64::from(information.dwVolumeSerialNumber),
        inode: (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow),
    })
}

fn ensure_regular(file: File) -> io::Result<File> {
    let metadata = file.metadata()?;
    if is_alias(&metadata) || !metadata.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(file)
}

pub(super) fn open_regular(path: &Path, append: bool) -> io::Result<File> {
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | if append { FILE_FLAG_WRITE_THROUGH } else { 0 };
    ensure_regular(
        OpenOptions::new()
            .read(!append)
            .append(append)
            .custom_flags(flags)
            .open(native_path(path)?)?,
    )
}

pub(crate) fn open_lock_file(path: &Path, mode: crate::locks::OpenMode) -> io::Result<File> {
    // OpenOptions uses CreateFileW. Share mode zero rejects other opens until the handle closes.
    ensure_regular(
        OpenOptions::new()
            .read(true)
            .write(mode != crate::locks::OpenMode::Existing)
            .create(mode == crate::locks::OpenMode::Create)
            .create_new(mode == crate::locks::OpenMode::FirstWriter)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(native_path(path)?)?,
    )
}

pub(super) fn create_exclusive(path: &Path, _mode: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .open(native_path(path)?)
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: the pointer was allocated by a Windows LocalAlloc-based API.
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn current_user_sid() -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: the pseudo process handle is valid and token points to writable storage.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcessToken returned a new owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut length = 0;
    // SAFETY: the documented size query uses a null buffer and zero capacity.
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut length) };
    if (length as usize) < size_of::<TOKEN_USER>() {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_usize; (length as usize).div_ceil(size_of::<usize>())];
    // SAFETY: buffer is aligned and at least length bytes per the size query.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call initialized an aligned TOKEN_USER and its SID in buffer.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut string = null_mut();
    // SAFETY: sid is maintained in buffer, and string is an output pointer.
    if unsafe { ConvertSidToStringSidW(sid, &mut string) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _memory = LocalMemory(string.cast());
    let mut length = 0;
    // SAFETY: the successful conversion returned a NUL-terminated UTF-16 string.
    let units = unsafe {
        while *string.add(length) != 0 {
            length += 1;
        }
        std::slice::from_raw_parts(string, length)
    };
    String::from_utf16(units).map_err(io::Error::other)
}

pub(crate) fn open_private_directory(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(native_path(path)?)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_alias(&metadata) {
        return Ok(None);
    }

    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut dacl = null_mut();
    // SAFETY: the live directory handle has READ_CONTROL and all supplied output pointers are writable.
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &raw mut owner,
            null_mut(),
            &raw mut dacl,
            null_mut(),
            &raw mut descriptor,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(result).map_err(io::Error::other)?,
        ));
    }
    let descriptor = NonNull::new(descriptor).ok_or(io::ErrorKind::InvalidData)?;
    let _descriptor = LocalMemory(descriptor.as_ptr());
    let (Some(owner), Some(dacl)) = (NonNull::new(owner), NonNull::new(dacl)) else {
        return Ok(None);
    };

    let sid: Vec<_> = current_user_sid()?.encode_utf16().chain([0]).collect();
    let mut current = null_mut();
    // SAFETY: the SID string is NUL-terminated and current is writable.
    if unsafe { ConvertStringSidToSidW(sid.as_ptr(), &raw mut current) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let current = NonNull::new(current).ok_or(io::ErrorKind::InvalidData)?;
    let _current = LocalMemory(current.as_ptr());
    // SAFETY: both SIDs remain live in their OS-owned allocations.
    let trusted_owner = unsafe {
        EqualSid(owner.as_ptr(), current.as_ptr()) != 0
            || IsWellKnownSid(owner.as_ptr(), WinBuiltinAdministratorsSid) != 0
    };
    if !trusted_owner {
        return Ok(None);
    }
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: the validated security descriptor is live and both output pointers are writable.
    if unsafe {
        GetSecurityDescriptorControl(descriptor.as_ptr(), &raw mut control, &raw mut revision)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if control & SE_DACL_PROTECTED == 0 {
        return Ok(None);
    }

    let mut info = ACL_SIZE_INFORMATION::default();
    let length = u32::try_from(size_of::<ACL_SIZE_INFORMATION>()).map_err(io::Error::other)?;
    // SAFETY: the DACL is owned by the live descriptor and info is writable.
    if unsafe {
        GetAclInformation(
            dacl.as_ptr(),
            (&raw mut info).cast(),
            length,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.AceCount != 1 {
        return Ok(None);
    }

    let mut ace = null_mut();
    // SAFETY: the DACL is live, contains one ACE, and ace is writable.
    if unsafe { GetAce(dacl.as_ptr(), 0, &raw mut ace) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ace = NonNull::new(ace).ok_or(io::ErrorKind::InvalidData)?;
    // SAFETY: GetAce returned an ACE in the live DACL with at least an ACE_HEADER.
    let header = unsafe { ace.cast::<ACE_HEADER>().as_ref() };
    // Zero identifies ACCESS_ALLOWED_ACE_TYPE in a Windows ACL.
    if header.AceType != 0
        || u32::from(header.AceFlags) != OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
        || (header.AceSize as usize) < size_of::<ACCESS_ALLOWED_ACE>()
    {
        return Ok(None);
    }
    // SAFETY: type and size identify an access-allowed ACE, with its valid SID starting at SidStart.
    let permitted = unsafe {
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>().as_ref();
        ace.Mask == FILE_ALL_ACCESS
            && EqualSid(
                (&raw const ace.SidStart).cast_mut().cast(),
                current.as_ptr(),
            ) != 0
    };
    Ok(permitted.then_some(file))
}

pub(super) fn create_dir(path: &Path, mode: u32) -> io::Result<()> {
    let path = native_path(path)?;
    if mode != 0o700 {
        return fs::create_dir(path);
    }
    create_directory_with_dacl(&path, &format!("D:P(A;OICI;FA;;;{})", current_user_sid()?))
}

fn create_directory_with_dacl(path: &Path, sddl: &str) -> io::Result<()> {
    let path = terminated(path)?;
    let sddl: Vec<_> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: the access list string is NUL-terminated and descriptor is an output pointer.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let _memory = LocalMemory(descriptor);
    let security = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).map_err(io::Error::other)?,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: path is terminated and the live security structure references descriptor.
    if unsafe { CreateDirectoryW(path.as_ptr(), &security) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    // Win32 supplies no standard-user directory fsync. Verify the directory
    // still exists; writes and renames separately use the documented flush APIs.
    let actual = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    let metadata = fs::symlink_metadata(native_path(actual)?)?;
    if !metadata.is_dir() || is_alias(&metadata) {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    Ok(())
}

pub(super) fn rename(from: &Path, to: &Path, replace: bool) -> Result<(), RenameError> {
    rename_with_retry(from, to, replace, thread::sleep)
}

fn rename_with_retry(
    from: &Path,
    to: &Path,
    replace: bool,
    mut wait: impl FnMut(Duration),
) -> Result<(), RenameError> {
    let source = native_path(from).map_err(RenameError::Io)?;
    let from = terminated(&source).map_err(RenameError::Io)?;
    let to = terminated(&native_path(to).map_err(RenameError::Io)?).map_err(RenameError::Io)?;
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    let mut delays = [25, 50, 100, 200].into_iter();
    loop {
        // SAFETY: both paths are NUL-terminated; no cross-volume copy is permitted.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
        {
            Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => {
                return Err(RenameError::DestinationExists);
            }
            Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_NOT_SAME_DEVICE) => {
                return Err(RenameError::UnsupportedFilesystem(error));
            }
            // Windows can report an open descendant of the source directory
            // as access denied. Retry only ordinary directories for that code.
            Some(code)
                if code == ERROR_SHARING_VIOLATION
                    || (code == ERROR_ACCESS_DENIED
                        && fs::symlink_metadata(&source)
                            .is_ok_and(|metadata| metadata.is_dir() && !is_alias(&metadata))) =>
            {
                let Some(delay) = delays.next() else {
                    return Err(RenameError::Io(error));
                };
                wait(Duration::from_millis(delay));
            }
            _ => return Err(RenameError::Io(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    #[test]
    fn private_directory_requires_the_exact_protected_dacl() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let private = scratch.path().join("private");
        create_dir(&private, 0o700)?;
        assert!(open_private_directory(&private)?.is_some());

        let sid = current_user_sid()?;
        for (name, sddl) in [
            (
                "extra-ace",
                format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;SY)"),
            ),
            ("wrong-flags", format!("D:P(A;;FA;;;{sid})")),
            ("wrong-mask", format!("D:P(A;OICI;FRSD;;;{sid})")),
        ] {
            let path = scratch.path().join(name);
            create_directory_with_dacl(&native_path(&path)?, &sddl)?;
            assert!(open_private_directory(&path)?.is_none(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn no_replace_rename_retries_a_file_without_delete_sharing() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("source");
        assert_rename_retries(&source, &source, ERROR_SHARING_VIOLATION)
    }

    #[test]
    fn no_replace_rename_retries_a_directory_with_a_locked_descendant() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("source");
        fs::create_dir(&source)?;
        assert_rename_retries(&source, &source.join("child"), ERROR_ACCESS_DENIED)
    }

    fn assert_rename_retries(
        source: &Path,
        locked_file: &Path,
        expected_error: u32,
    ) -> io::Result<()> {
        let parent = source
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let destination = parent.join("vacant");
        let occupied = parent.join("occupied");
        let suffix = locked_file.strip_prefix(source).map_err(io::Error::other)?;
        let destination_file = if suffix.as_os_str().is_empty() {
            destination.clone()
        } else {
            destination.join(suffix)
        };
        fs::write(locked_file, b"source bytes")?;
        let mut handle = Some(
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(locked_file)?,
        );

        let mut waits = 0;
        let blocked = rename_with_retry(source, &destination, false, |_| waits += 1);
        assert!(matches!(
            blocked,
            Err(RenameError::Io(error))
                if error.raw_os_error().and_then(|code| u32::try_from(code).ok())
                    == Some(expected_error)
        ));
        assert_eq!(waits, 4);
        assert_eq!(fs::read(locked_file)?, b"source bytes");
        assert!(!destination.exists());

        let mut waits = 0;
        let retried = rename_with_retry(source, &destination, false, |_| {
            waits += 1;
            drop(handle.take());
        });
        assert!(retried.is_ok(), "{retried:?}");
        assert_eq!(waits, 1);
        assert!(!source.exists());
        assert_eq!(fs::read(&destination_file)?, b"source bytes");

        let occupied_file = if suffix.as_os_str().is_empty() {
            occupied.clone()
        } else {
            fs::create_dir(&occupied)?;
            occupied.join(suffix)
        };
        fs::write(&occupied_file, b"destination bytes")?;
        assert!(matches!(
            rename(&destination, &occupied, false),
            Err(RenameError::DestinationExists)
        ));
        assert_eq!(fs::read(&destination_file)?, b"source bytes");
        assert_eq!(fs::read(&occupied_file)?, b"destination bytes");
        Ok(())
    }
}
