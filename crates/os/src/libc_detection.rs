// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Read the Linux shell's ELF interpreter without running it.

use std::io;

use tectrun_core::profile::Libc;

#[cfg(any(target_os = "linux", test))]
mod elf {
    use std::io::{self, Read, Seek, SeekFrom};

    use tectrun_core::profile::Libc;

    const PT_INTERP: u32 = 3;
    // Linux's load_elf_phdrs rejects tables larger than 65536 bytes.
    const MAX_PROGRAM_TABLE_BYTES: usize = 65_536;
    const MAX_INTERPRETER_BYTES: usize = 4096;

    #[derive(Clone, Copy)]
    enum Class {
        Elf32,
        Elf64,
    }

    #[derive(Clone, Copy)]
    enum Endian {
        Little,
        Big,
    }

    impl Endian {
        fn u16(self, bytes: &[u8], offset: usize) -> io::Result<u16> {
            let value = read_bytes(bytes, offset)?;
            Ok(match self {
                Self::Little => u16::from_le_bytes(value),
                Self::Big => u16::from_be_bytes(value),
            })
        }

        fn u32(self, bytes: &[u8], offset: usize) -> io::Result<u32> {
            let value = read_bytes(bytes, offset)?;
            Ok(match self {
                Self::Little => u32::from_le_bytes(value),
                Self::Big => u32::from_be_bytes(value),
            })
        }

        fn u64(self, bytes: &[u8], offset: usize) -> io::Result<u64> {
            let value = read_bytes(bytes, offset)?;
            Ok(match self {
                Self::Little => u64::from_le_bytes(value),
                Self::Big => u64::from_be_bytes(value),
            })
        }
    }

    fn read_bytes<const N: usize>(bytes: &[u8], offset: usize) -> io::Result<[u8; N]> {
        bytes
            .get(offset..offset + N)
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())
    }

    fn invalid() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "invalid ELF program headers")
    }

    pub(super) fn detect(shell: &mut (impl Read + Seek)) -> io::Result<Option<Libc>> {
        let mut identification = [0; 16];
        match shell.read_exact(&mut identification) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        if &identification[..4] != b"\x7fELF" {
            return Ok(None);
        }
        let (class, header_size, program_size) = match identification[4] {
            1 => (Class::Elf32, 52, 32),
            2 => (Class::Elf64, 64, 56),
            _ => return Err(invalid()),
        };
        let endian = match identification[5] {
            1 => Endian::Little,
            2 => Endian::Big,
            _ => return Err(invalid()),
        };
        if identification[6] != 1 {
            return Err(invalid());
        }
        let mut header = [0; 64];
        shell.read_exact(&mut header[16..header_size])?;
        let (table_offset, entry_size, count) = match class {
            Class::Elf32 => (
                u64::from(endian.u32(&header, 28)?),
                endian.u16(&header, 42)?,
                endian.u16(&header, 44)?,
            ),
            Class::Elf64 => (
                endian.u64(&header, 32)?,
                endian.u16(&header, 54)?,
                endian.u16(&header, 56)?,
            ),
        };
        if count == 0 {
            return Ok(None);
        }
        if usize::from(entry_size) != program_size
            || usize::from(count) * program_size > MAX_PROGRAM_TABLE_BYTES
        {
            return Err(invalid());
        }
        let table_size = u64::from(entry_size) * u64::from(count);
        let file_size = shell.seek(SeekFrom::End(0))?;
        if table_offset < header_size as u64
            || table_offset
                .checked_add(table_size)
                .is_none_or(|end| end > file_size)
        {
            return Err(invalid());
        }
        shell.seek(SeekFrom::Start(table_offset))?;
        let mut program = [0; 56];
        let mut found = None;
        for _ in 0..count {
            shell.read_exact(&mut program[..program_size])?;
            if endian.u32(&program, 0)? != PT_INTERP {
                continue;
            }
            let (offset, size) = match class {
                Class::Elf32 => (
                    u64::from(endian.u32(&program, 4)?),
                    u64::from(endian.u32(&program, 16)?),
                ),
                Class::Elf64 => (endian.u64(&program, 8)?, endian.u64(&program, 32)?),
            };
            if found.replace((offset, size)).is_some() {
                return Err(invalid());
            }
        }
        let Some((offset, size)) = found else {
            return Ok(None);
        };
        read_interpreter(shell, file_size, offset, size)
    }

    fn read_interpreter(
        shell: &mut (impl Read + Seek),
        file_size: u64,
        offset: u64,
        size: u64,
    ) -> io::Result<Option<Libc>> {
        let size = usize::try_from(size).map_err(|_| invalid())?;
        if !(2..=MAX_INTERPRETER_BYTES).contains(&size)
            || offset
                .checked_add(size as u64)
                .is_none_or(|end| end > file_size)
        {
            return Err(invalid());
        }
        let mut interpreter = [0; MAX_INTERPRETER_BYTES];
        shell.seek(SeekFrom::Start(offset))?;
        shell.read_exact(&mut interpreter[..size])?;
        let path = interpreter[..size]
            .strip_suffix(b"\0")
            .ok_or_else(invalid)?;
        if path.contains(&0) || path.is_empty() {
            return Err(invalid());
        }
        let name = path
            .rsplit(|byte| *byte == b'/')
            .next()
            .ok_or_else(invalid)?;
        if name.starts_with(b"ld-musl-") {
            Ok(Some(Libc::Musl))
        } else if name.starts_with(b"ld-linux") {
            Ok(Some(Libc::Gnu))
        } else {
            Ok(None)
        }
    }
}

/// # Errors
/// Returns I/O or invalid-data errors while reading the Linux shell. Other hosts
/// and Linux shells without a recognized dynamic interpreter return `None`.
pub fn host_libc() -> io::Result<Option<Libc>> {
    #[cfg(target_os = "linux")]
    {
        let mut shell = match std::fs::File::open("/bin/sh") {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        elf::detect(&mut shell)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, ErrorKind};

    use tectrun_core::profile::Libc;

    use super::elf::detect;

    fn elf64_little(interpreter: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 120];
        bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        bytes[32..40].copy_from_slice(&64_u64.to_le_bytes());
        bytes[54..56].copy_from_slice(&56_u16.to_le_bytes());
        bytes[56..58].copy_from_slice(&1_u16.to_le_bytes());
        bytes[64..68].copy_from_slice(&3_u32.to_le_bytes());
        bytes[72..80].copy_from_slice(&120_u64.to_le_bytes());
        bytes[96..104].copy_from_slice(&(interpreter.len() as u64).to_le_bytes());
        bytes.extend_from_slice(interpreter);
        bytes
    }

    fn elf32_big(interpreter: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 84];
        bytes[..7].copy_from_slice(b"\x7fELF\x01\x02\x01");
        bytes[28..32].copy_from_slice(&52_u32.to_be_bytes());
        bytes[42..44].copy_from_slice(&32_u16.to_be_bytes());
        bytes[44..46].copy_from_slice(&1_u16.to_be_bytes());
        bytes[52..56].copy_from_slice(&3_u32.to_be_bytes());
        bytes[56..60].copy_from_slice(&84_u32.to_be_bytes());
        let Ok(length) = u32::try_from(interpreter.len()) else {
            panic!("oversized fixture")
        };
        bytes[68..72].copy_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(interpreter);
        bytes
    }

    #[test]
    fn interpreters_use_elf_byte_order_and_class() -> std::io::Result<()> {
        for (elf, libc) in [
            (elf64_little(b"/lib64/ld-linux-x86-64.so.2\0"), Libc::Gnu),
            (elf64_little(b"/lib/ld-musl-aarch64.so.1\0"), Libc::Musl),
            (elf32_big(b"/lib/ld-linux-armhf.so.3\0"), Libc::Gnu),
            (elf32_big(b"/lib/ld-musl-powerpc.so.1\0"), Libc::Musl),
        ] {
            assert_eq!(detect(&mut Cursor::new(elf))?, Some(libc));
        }
        Ok(())
    }

    #[test]
    fn no_recognized_interpreter_allows_only_static_fallback() -> std::io::Result<()> {
        let mut static_shell = elf64_little(b"/unused\0");
        static_shell[64..68].copy_from_slice(&1_u32.to_le_bytes());
        let unknown = elf64_little(b"/lib/ld-other.so.0\0");
        for input in [static_shell, unknown, b"#!/usr/bin/env bash\n".to_vec()] {
            assert_eq!(detect(&mut Cursor::new(input))?, None);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_interpreter_size_offsets_and_termination() {
        let mut overflow = elf64_little(b"/lib/ld-musl.so\0");
        overflow[72..80].copy_from_slice(&u64::MAX.to_le_bytes());
        let mut table_too_large = elf64_little(b"/lib/ld-musl.so\0");
        table_too_large[56..58].copy_from_slice(&u16::MAX.to_le_bytes());
        let mut header_too_short = elf64_little(b"/lib/ld-musl.so\0");
        header_too_short[54..56].copy_from_slice(&1_u16.to_le_bytes());
        for malformed in [
            overflow,
            table_too_large,
            header_too_short,
            elf64_little(b"/lib/ld-musl.so"),
            elf64_little(b"/lib/ld-musl.so\0wrong\0"),
            elf64_little(&vec![0; 4097]),
        ] {
            assert!(matches!(
                detect(&mut Cursor::new(malformed)),
                Err(error) if error.kind() == ErrorKind::InvalidData
            ));
        }
    }
}
