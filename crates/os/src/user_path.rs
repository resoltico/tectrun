// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! The unexpanded Windows user PATH and its registry value kind.

use std::{io, ptr};

use tectrun_core::path_edit::{WindowsKind, WindowsValue};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ,
            REG_OPTION_NON_VOLATILE, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegFlushKey, RegGetValueW,
            RegSetValueExW,
        },
    },
    UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    },
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn status(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(i32::try_from(code).map_or_else(
            |_| io::Error::other(format!("Windows registry error {code}.")),
            io::Error::from_raw_os_error,
        ))
    }
}

/// # Errors
///
/// Refuses unreadable PATH values and values outside the supported string kinds.
pub fn read_user_path() -> io::Result<Option<WindowsValue>> {
    read_value(HKEY_CURRENT_USER, &wide("Environment"), None)
}

pub(crate) fn read_user_path_bounded(limit: u64) -> io::Result<Option<WindowsValue>> {
    read_value(HKEY_CURRENT_USER, &wide("Environment"), Some(limit))
}

fn read_value(root: HKEY, subkey: &[u16], limit: Option<u64>) -> io::Result<Option<WindowsValue>> {
    let value = wide("Path");
    let flags = RRF_NOEXPAND | RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    for _ in 0..3 {
        let mut bytes = 0u32;
        // SAFETY: subkey and value are terminated. The size query supplies no data buffer.
        let result = unsafe {
            RegGetValueW(
                root,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                ptr::null_mut(),
                ptr::null_mut(),
                &raw mut bytes,
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        status(result)?;
        if limit.is_some_and(|limit| u64::from(bytes) > limit) {
            return Err(io::Error::other("User PATH exceeds the observation limit."));
        }
        // RegGetValueW can add one terminator to a string stored without one.
        let units = (bytes as usize).div_ceil(2) + 1;
        let mut data = Vec::new();
        data.try_reserve_exact(units).map_err(io::Error::other)?;
        data.resize(units, 0u16);
        bytes = u32::try_from(units * 2).map_err(io::Error::other)?;
        let mut kind = 0;
        // SAFETY: data points to bytes writable for this call and outputs
        // identify their initialized data. The registry returns UTF-16 units.
        let result = unsafe {
            RegGetValueW(
                root,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                &raw mut kind,
                data.as_mut_ptr().cast(),
                &raw mut bytes,
            )
        };
        if result == ERROR_MORE_DATA || result == ERROR_FILE_NOT_FOUND {
            continue;
        }
        status(result)?;
        let count = bytes as usize / 2;
        if bytes % 2 != 0 || count == 0 || count > units || data[count - 1] != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "User PATH has invalid UTF-16 storage.",
            ));
        }
        data.truncate(count - 1);
        let kind = match kind {
            REG_SZ => WindowsKind::String,
            REG_EXPAND_SZ => WindowsKind::Expandable,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "User PATH is not a registry string.",
                ));
            }
        };
        return Ok(Some(WindowsValue { units: data, kind }));
    }
    Err(io::Error::other("User PATH changed while it was read."))
}

/// Check the Windows ordinal comparison form of a raw PATH snapshot.
///
/// # Errors
///
/// Propagates an error while expanding a registry string.
pub fn contains_directory(value: &WindowsValue, directory: &[u16]) -> io::Result<bool> {
    let expanded;
    let path = match value.kind {
        WindowsKind::String => &value.units,
        WindowsKind::Expandable => {
            expanded = expanded_units(&value.units)?;
            &expanded
        }
    };
    Ok(path
        .split(|unit| *unit == u16::from(b';'))
        .any(|entry| equal_directory(entry, directory)))
}

fn expanded_units(units: &[u16]) -> io::Result<Vec<u16>> {
    // Neither expansion nor comparison should discard a suffix containing NUL.
    // Such raw values still pass through untouched when edited.
    if units.contains(&0) {
        return Ok(units.to_vec());
    }
    let source: Vec<_> = units.iter().copied().chain([0]).collect();
    // SAFETY: source is terminated and the size-only query writes no buffer.
    let count = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), ptr::null_mut(), 0) };
    if count == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut expanded = vec![0; count as usize];
    // SAFETY: source remains valid and expanded is writable for count units.
    let written =
        unsafe { ExpandEnvironmentStringsW(source.as_ptr(), expanded.as_mut_ptr(), count) };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    if written > count {
        return Err(io::Error::other(
            "Environment changed while expanding user PATH.",
        ));
    }
    expanded.truncate(written as usize - 1);
    Ok(expanded)
}

fn equal_directory(entry: &[u16], directory: &[u16]) -> bool {
    let normalized = |path: &[u16]| {
        let mut units = path.to_vec();
        for unit in &mut units {
            if *unit == u16::from(b'/') {
                *unit = u16::from(b'\\');
            }
        }
        while units.len() > 3 && units.last() == Some(&u16::from(b'\\')) {
            units.pop();
        }
        units
    };
    let (entry, directory) = (normalized(entry), normalized(directory));
    let (Ok(left), Ok(right)) = (i32::try_from(entry.len()), i32::try_from(directory.len())) else {
        return false;
    };
    if left == 0 || right == 0 || entry.contains(&0) {
        return false;
    }
    // SAFETY: Both pointers span their respective explicit UTF-16 lengths.
    unsafe {
        CompareStringOrdinal(entry.as_ptr(), left, directory.as_ptr(), right, 1) == CSTR_EQUAL
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Key owns a successful RegCreateKeyExW result.
        unsafe { RegCloseKey(self.0) };
    }
}

fn write_value(subkey: &[u16], replacement: Option<&WindowsValue>) -> io::Result<()> {
    let mut key = ptr::null_mut();
    // SAFETY: subkey is terminated and key receives an owned handle on success.
    status(unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            ptr::null(),
            &raw mut key,
            ptr::null_mut(),
        )
    })?;
    let key = Key(key);
    let name = wide("Path");
    if let Some(value) = replacement {
        let units: Vec<_> = value.units.iter().copied().chain([0]).collect();
        let bytes = u32::try_from(units.len() * 2).map_err(io::Error::other)?;
        let kind = match value.kind {
            WindowsKind::String => REG_SZ,
            WindowsKind::Expandable => REG_EXPAND_SZ,
        };
        // SAFETY: The handle is live and name/units have the API's required terminators.
        status(unsafe {
            RegSetValueExW(key.0, name.as_ptr(), 0, kind, units.as_ptr().cast(), bytes)
        })?;
    } else {
        // SAFETY: The handle and terminated value name remain valid for this call.
        status(unsafe { RegDeleteValueW(key.0, name.as_ptr()) })?;
    }
    // SAFETY: The handle remains live through the synchronous flush.
    status(unsafe { RegFlushKey(key.0) })
}

/// Compare and write the registry value under the caller's user PATH lock.
///
/// Returns whether Explorer acknowledged the environment change notification.
///
/// # Errors
///
/// Refuses a concurrent change and reports registry write or flush failures.
pub fn change_user_path(
    expected: Option<&WindowsValue>,
    replacement: Option<&WindowsValue>,
) -> io::Result<bool> {
    if read_user_path()?.as_ref() != expected {
        return Err(io::Error::other("User PATH changed since it was read."));
    }
    if expected == replacement {
        return Ok(true);
    }
    let environment = wide("Environment");
    write_value(&environment, replacement)?;
    let mut result = 0;
    // SAFETY: WM_SETTINGCHANGE takes a terminated string address. It remains
    // live for the bounded synchronous call and Windows marshals this message.
    let sent = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            environment.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &raw mut result,
        )
    };
    Ok(sent != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::RegDeleteKeyW;

    struct Fixture(Vec<u16>);

    impl Drop for Fixture {
        fn drop(&mut self) {
            // SAFETY: The fixture owns this unique key and supplies a terminated name.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.0.as_ptr()) };
        }
    }

    #[test]
    fn reads_and_writes_registry_path_without_expansion_or_type_changes() -> io::Result<()> {
        let mut token = [0; 16];
        getrandom::fill(&mut token).map_err(|error| io::Error::other(error.to_string()))?;
        let name = format!("Software\\Tectrun-test-{:032x}", u128::from_le_bytes(token));
        let fixture = Fixture(wide(&name));
        assert_eq!(read_value(HKEY_CURRENT_USER, &fixture.0, None)?, None);
        for kind in [WindowsKind::Expandable, WindowsKind::String] {
            let value = WindowsValue {
                units: r"%SystemRoot%;C:\Mixed;C:\Mixed;;"
                    .encode_utf16()
                    .chain([0xd800])
                    .collect(),
                kind,
            };
            write_value(&fixture.0, Some(&value))?;
            assert_eq!(
                read_value(HKEY_CURRENT_USER, &fixture.0, None)?,
                Some(value)
            );
        }
        write_value(&fixture.0, None)?;
        assert_eq!(read_value(HKEY_CURRENT_USER, &fixture.0, None)?, None);
        Ok(())
    }

    #[test]
    fn ordinal_comparison_ignores_path_case_and_separator_style() -> io::Result<()> {
        let value = WindowsValue {
            units: r"C:\Tools;C:\MiXeD\;;".encode_utf16().collect(),
            kind: WindowsKind::String,
        };
        assert!(contains_directory(
            &value,
            &"c:/mixed".encode_utf16().collect::<Vec<_>>()
        )?);
        assert!(!contains_directory(
            &value,
            &"c:/mix".encode_utf16().collect::<Vec<_>>()
        )?);
        Ok(())
    }
}
