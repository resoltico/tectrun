// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Native locale sources for the core language resolver.

use std::io;

use tectrun_core::language::{Language, Locale, resolve as select_language};

/// Resolve the caller's explicit overrides and the host's locale preferences.
///
/// # Errors
/// On macOS and Windows, reports failure to read native language preferences.
pub fn resolve(
    cli: Option<&str>,
    environment: Option<&str>,
    allowed: &[Language],
) -> io::Result<Language> {
    #[cfg(unix)]
    let (lc_all, lc_messages, lang) = (
        std::env::var("LC_ALL").ok(),
        std::env::var("LC_MESSAGES").ok(),
        std::env::var("LANG").ok(),
    );
    #[cfg(target_os = "linux")]
    let language = std::env::var("LANGUAGE").ok();
    #[cfg(target_os = "linux")]
    let locale = Locale::Linux {
        language: language.as_deref(),
        lc_all: lc_all.as_deref(),
        lc_messages: lc_messages.as_deref(),
        lang: lang.as_deref(),
    };
    #[cfg(any(target_os = "macos", windows))]
    let preferred = if cli.is_none() && environment.is_none_or(str::is_empty) {
        preferred_languages()?
    } else {
        Vec::new()
    };
    #[cfg(any(target_os = "macos", windows))]
    let preferred: Vec<_> = preferred.iter().map(String::as_str).collect();
    #[cfg(target_os = "macos")]
    let locale = Locale::MacOs {
        lc_all: lc_all.as_deref(),
        lc_messages: lc_messages.as_deref(),
        preferred: &preferred,
        lang: lang.as_deref(),
    };
    #[cfg(windows)]
    let locale = Locale::Windows {
        preferred: &preferred,
    };
    Ok(select_language(cli, environment, locale, allowed))
}

#[cfg(target_os = "macos")]
fn preferred_languages() -> io::Result<Vec<String>> {
    use std::ffi::{CStr, c_char, c_void};

    const SIZE: isize = 385;
    const UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(value: *const c_void);
    }

    struct RetainedLanguages(*const c_void);
    impl Drop for RetainedLanguages {
        fn drop(&mut self) {
            // SAFETY: this wrapper owns the retained CFArray reference.
            unsafe { CFRelease(self.0) };
        }
    }

    // SAFETY: CoreFoundation returns its thread-safe language preferences.
    let array = unsafe { CFLocaleCopyPreferredLanguages() };
    if array.is_null() {
        return Err(io::Error::other(
            "Could not read the macOS language preferences.",
        ));
    }
    let languages = RetainedLanguages(array);
    // SAFETY: the live CFArray is returned by CFLocaleCopyPreferredLanguages.
    let count = unsafe { CFArrayGetCount(languages.0) };
    let mut output = Vec::new();
    for index in 0..count {
        // SAFETY: index is within the live CFArray of CFString preferences.
        let language = unsafe { CFArrayGetValueAtIndex(languages.0, index) };
        let mut bytes = [0u8; SIZE as usize];
        // SAFETY: the CFString stays live with the array while bytes is writable.
        let copied = unsafe { CFStringGetCString(language, bytes.as_mut_ptr().cast(), SIZE, UTF8) };
        if copied != 0 {
            let utf8 = CStr::from_bytes_until_nul(&bytes)
                .map_err(io::Error::other)?
                .to_str()
                .map_err(io::Error::other)?;
            output.push(utf8.to_owned());
        }
    }
    Ok(output)
}

#[cfg(windows)]
fn preferred_languages() -> io::Result<Vec<String>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

    let mut count = 0;
    let mut size = 0;
    // SAFETY: a null buffer requests size only. Both counters are writable.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &raw mut count, null_mut(), &raw mut size)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut utf16 = vec![0; usize::try_from(size).map_err(io::Error::other)?];
    // SAFETY: the buffer supplies size UTF-16 code units and the counters are valid.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &raw mut count,
            utf16.as_mut_ptr(),
            &raw mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    utf16
        .split(|unit| *unit == 0)
        .take_while(|tag| !tag.is_empty())
        .map(|tag| String::from_utf16(tag).map_err(io::Error::other))
        .collect()
}
