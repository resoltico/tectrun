// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Fixed-cost preflight before archive libraries materialize metadata.

use std::io::{self, Read, Seek, SeekFrom};

use super::{ExtractError, MAX_ENTRIES};

const MAX_GZIP_HEADER: usize = 64 * 1024;
const MAX_ZIP_DIRECTORY: u64 = 2 * 1024 * 1024;
const ZIP_END: [u8; 4] = *b"PK\x05\x06";
const ZIP64_LOCATOR: [u8; 4] = *b"PK\x06\x07";

/// Gzip's original-name and comment fields are NUL-terminated. Bound both
/// before flate2 parses its header. The decoder still validates it and its CRC.
pub(super) fn gzip(input: &mut (impl Read + Seek)) -> Result<(), ExtractError> {
    let mut prefix = Vec::new();
    input
        .take(MAX_GZIP_HEADER as u64)
        .read_to_end(&mut prefix)?;
    let Some(header) = prefix.get(..10) else {
        return Err(ExtractError::InvalidLayout);
    };
    if header[..3] != [0x1f, 0x8b, 8] || header[3] & 0b1110_0000 != 0 {
        return Err(ExtractError::InvalidLayout);
    }
    let flags = header[3];
    let mut rest = &prefix[10..];
    if flags & 4 != 0 {
        let length = usize::from(u16::from_le_bytes(
            rest.first_chunk()
                .copied()
                .ok_or(ExtractError::InvalidLayout)?,
        ));
        rest = rest.get(length + 2..).ok_or(ExtractError::ResourceLimit)?;
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let end = rest
                .iter()
                .position(|byte| *byte == 0)
                .ok_or(ExtractError::ResourceLimit)?;
            rest = &rest[end + 1..];
        }
    }
    if flags & 2 != 0 && rest.len() < 2 {
        return Err(ExtractError::ResourceLimit);
    }
    input.rewind()?;
    Ok(())
}

/// Require a bounded, single-disk ZIP32 directory that ends at its
/// authoritative end record. This supplies the allocation bound the index
/// constructor does not accept as a parameter. ZIP still parses the entries
/// and verifies the local headers.
pub(super) fn zip(input: &mut (impl Read + Seek)) -> Result<(u64, usize), ExtractError> {
    const END_LEN: usize = 22;
    const LOCATOR_LEN: usize = 20;
    let size = input.seek(SeekFrom::End(0))?;
    let tail_size = size.min((END_LEN + usize::from(u16::MAX)) as u64);
    input.seek(SeekFrom::Start(size - tail_size))?;
    let mut tail = Vec::new();
    input.take(tail_size).read_to_end(&mut tail)?;
    let (at, end) = tail
        .windows(4)
        .rposition(|window| window == ZIP_END)
        .and_then(|at| tail.get(at..).map(|end| (at, end)))
        .and_then(|(at, end)| end.first_chunk::<END_LEN>().map(|fixed| (at, fixed)))
        .ok_or(ExtractError::InvalidLayout)?;
    let end_at = size - tail_size + at as u64;
    let comment = usize::from(u16::from_le_bytes([end[20], end[21]]));
    let members = u16::from_le_bytes([end[10], end[11]]);
    let disk_members = u16::from_le_bytes([end[8], end[9]]);
    let directory_size = u64::from(u32::from_le_bytes([end[12], end[13], end[14], end[15]]));
    let directory_at = u64::from(u32::from_le_bytes([end[16], end[17], end[18], end[19]]));
    if at + END_LEN + comment != tail.len()
        || end[4..8] != [0; 4]
        || members != disk_members
        || directory_at + directory_size != end_at
        || directory_size < 46 * u64::from(members)
    {
        return Err(ExtractError::InvalidLayout);
    }
    if let Some(locator_at) = end_at.checked_sub(LOCATOR_LEN as u64) {
        input.seek(SeekFrom::Start(locator_at))?;
        let mut magic = [0; 4];
        input.read_exact(&mut magic)?;
        if magic == ZIP64_LOCATOR {
            return Err(ExtractError::InvalidLayout);
        }
    }
    let count = usize::from(members);
    if count > MAX_ENTRIES || directory_size > MAX_ZIP_DIRECTORY {
        return Err(ExtractError::ResourceLimit);
    }
    // Count actual central headers, so a false declared count cannot cause one
    // implementation to see entries ignored by another.
    input.seek(SeekFrom::Start(directory_at))?;
    let mut position = directory_at;
    for _ in 0..count {
        let mut header = [0; 46];
        if end_at - position < header.len() as u64 {
            return Err(ExtractError::InvalidLayout);
        }
        input.read_exact(&mut header)?;
        if header[..4] != *b"PK\x01\x02" {
            return Err(ExtractError::InvalidLayout);
        }
        let name = u16::from_le_bytes([header[28], header[29]]);
        let extra = u16::from_le_bytes([header[30], header[31]]);
        let comment = u16::from_le_bytes([header[32], header[33]]);
        position += 46 + u64::from(name) + u64::from(extra) + u64::from(comment);
        if position > end_at {
            return Err(ExtractError::InvalidLayout);
        }
        input.seek(SeekFrom::Start(position))?;
    }
    if position != end_at {
        return Err(ExtractError::InvalidLayout);
    }
    input.rewind()?;
    Ok((directory_at, count))
}

pub(super) struct Decoded<R> {
    pub(super) input: R,
    pub(super) remaining: u64,
}

impl<R: Read> Read for Decoded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            return if self.input.read(&mut [0])? == 0 {
                Ok(0)
            } else {
                Err(io::Error::other("TAR decoded byte budget exceeded."))
            };
        }
        let size = buffer
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let count = self.input.read(&mut buffer[..size])?;
        self.remaining -= count as u64;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn decoded_budget_accepts_exact_bytes_and_rejects_first_extra() -> io::Result<()> {
        for input in [b"abc".as_slice(), b"abcd extra"] {
            let mut input = Decoded {
                input: Cursor::new(input),
                remaining: 3,
            };
            let mut output = [0; 3];
            input.read_exact(&mut output)?;
            assert_eq!(&output, b"abc");
            let more = input.read(&mut output);
            if input.input.get_ref().len() == 3 {
                assert_eq!(more?, 0);
                assert_eq!(input.input.position(), 3);
            } else {
                assert!(more.is_err());
                assert_eq!(input.input.position(), 4);
            }
        }
        Ok(())
    }

    #[test]
    fn gzip_name_is_bounded_before_its_decoder_allocates() -> Result<(), ExtractError> {
        let mut header = vec![b'x'; MAX_GZIP_HEADER + 1];
        header[..10].copy_from_slice(&[0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 0]);
        header[MAX_GZIP_HEADER] = 0;
        assert!(matches!(
            gzip(&mut Cursor::new(&header)),
            Err(ExtractError::ResourceLimit)
        ));
        header[MAX_GZIP_HEADER - 1] = 0;
        gzip(&mut Cursor::new(&header))?;
        Ok(())
    }

    #[test]
    fn zip_counts_actual_headers_before_index_allocation() -> Result<(), ExtractError> {
        fn directory(entries: usize) -> Vec<u8> {
            let mut header = [0; 46];
            header[..4].copy_from_slice(b"PK\x01\x02");
            let mut bytes = header.repeat(entries);
            let count = u16::try_from(entries).unwrap_or_default().to_le_bytes();
            let size = u32::try_from(bytes.len()).unwrap_or_default().to_le_bytes();
            bytes.extend_from_slice(&ZIP_END);
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(&count);
            bytes.extend_from_slice(&count);
            bytes.extend_from_slice(&size);
            bytes.extend_from_slice(&[0; 6]);
            bytes
        }
        assert_eq!(
            zip(&mut Cursor::new(directory(MAX_ENTRIES)))?,
            (0, MAX_ENTRIES)
        );
        assert!(matches!(
            zip(&mut Cursor::new(directory(MAX_ENTRIES + 1))),
            Err(ExtractError::ResourceLimit)
        ));
        let mut undercount = directory(2);
        let end = undercount.len() - 22;
        undercount[end + 8] = 1;
        undercount[end + 10] = 1;
        assert!(matches!(
            zip(&mut Cursor::new(undercount)),
            Err(ExtractError::InvalidLayout)
        ));
        Ok(())
    }
}
