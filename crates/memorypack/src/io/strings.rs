use std::mem::MaybeUninit;
use std::slice;

use simdutf8::basic;

use super::ascii::{copy_ascii_slice, validate_utf8_fast_nonempty};
use super::helpers::{err_eof, err_invalid_utf8, err_utf16_zero_copy};
use super::reader::MemoryPackReader;
use crate::error::MemoryPackError;
use crate::serialization::format::{
    COLLECTION_HEADER_SIZE,
    NULL_COLLECTION_LENGTH,
    UTF8_STRING_HEADER_SIZE
};

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[doc(hidden)]
#[inline(always)]
pub unsafe fn read_string_from_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    if let Some(payload) = unsafe { take_utf8_payload(ptr, end)? } {
        return decode_utf8(payload);
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_string_slow(ptr, end) }
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[inline(always)]
pub unsafe fn read_nullable_string_from_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<String>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    if let Some(payload) = unsafe { take_utf8_payload(ptr, end)? } {
        return decode_utf8(payload).map(Some);
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_nullable_string_slow(ptr, end) }
}

/// # Safety
/// `*ptr..end` must bound a single live, readable byte slice valid for `'a`.
#[inline(always)]
pub unsafe fn read_str_from_cursor<'a>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<&'a str, MemoryPackError> {
    // SAFETY: caller maintains `*ptr..end` within `'a`.
    if let Some(payload) = unsafe { take_utf8_payload(ptr, end)? } {
        return validate_utf8_fast_nonempty(payload);
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_str_slow(ptr, end) }
}

/// # Safety
/// `*ptr..end` must bound a single live, readable byte slice valid for `'a`.
#[inline(always)]
pub unsafe fn read_nullable_str_from_cursor<'a>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'a str>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr..end` within `'a`.
    if let Some(payload) = unsafe { take_utf8_payload(ptr, end)? } {
        return validate_utf8_fast_nonempty(payload).map(Some);
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_nullable_str_slow(ptr, end) }
}

/// # Safety
/// `1 <= byte_len <= isize::MAX as usize` and `src..src + byte_len` must be
/// readable.
#[doc(hidden)]
#[inline(always)]
pub unsafe fn read_utf8_owned_unchecked(
    src: *const u8,
    byte_len: usize
) -> Result<String, MemoryPackError> {
    // SAFETY: caller guarantees `src..src + byte_len` is readable and nonempty.
    decode_utf8(unsafe { slice::from_raw_parts(src, byte_len) })
}

pub fn read_units<'a>(
    reader: &mut MemoryPackReader<'a>,
    count: usize
) -> Result<&'a [[u8; 2]], MemoryPackError> {
    let length = count.checked_mul(size_of::<u16>()).ok_or_else(err_eof)?;
    Ok(reader.read_bytes(length)?.as_chunks::<2>().0)
}

pub fn ascii_units(units: &[[u8; 2]]) -> bool {
    units.iter().all(|&[lo, hi]| hi == 0 && lo.is_ascii())
}

pub fn decode_units(units: &[[u8; 2]]) -> impl Iterator<Item = Result<char, MemoryPackError>> {
    char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
        .map(|c| c.map_err(|_| err_invalid_utf8()))
}

#[inline(always)]
pub fn decode_utf8(bytes: &[u8]) -> Result<String, MemoryPackError> {
    if bytes.len() <= 16 { decode_short(bytes) } else { decode_long(bytes) }
}

/// # Safety
/// `*ptr..end` must bound a single live, readable byte slice valid for `'a`.
#[inline(always)]
unsafe fn take_utf8_payload<'a>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'a [u8]>, MemoryPackError> {
    // SAFETY: caller guarantees `*ptr..end` is a readable slice for `'a`.
    let rem = unsafe { slice::from_raw_parts(*ptr, end.offset_from_unsigned(*ptr)) };

    let Some((header, rest)) = rem.split_first_chunk::<UTF8_STRING_HEADER_SIZE>() else {
        return Ok(None);
    };

    let marker = i32::from_le_bytes([header[0], header[1], header[2], header[3]]);

    if marker >= NULL_COLLECTION_LENGTH {
        return Ok(None);
    }

    let payload = rest.get(..(!marker) as usize).ok_or_else(err_eof)?;

    // SAFETY: `UTF8_STRING_HEADER_SIZE + payload.len() <= rem.len()`.
    *ptr = unsafe { ptr.add(UTF8_STRING_HEADER_SIZE + payload.len()) };

    Ok(Some(payload))
}

#[inline(always)]
fn decode_short(bytes: &[u8]) -> Result<String, MemoryPackError> {
    let (word0, word1, ascii_ok) = load_short(bytes);

    if !ascii_ok {
        return decode_non_ascii(bytes);
    }

    let byte_len = bytes.len();
    let mut buf = Vec::with_capacity(byte_len);
    store_short(&mut buf.spare_capacity_mut()[..byte_len], (word0, word1));

    // SAFETY: `store_short` initialized all `byte_len` ASCII bytes.
    unsafe {
        buf.set_len(byte_len);
        Ok(String::from_utf8_unchecked(buf))
    }
}

#[inline(always)]
const fn load_short(bytes: &[u8]) -> (u64, u64, bool) {
    if let (Some(a), Some(b)) = (bytes.first_chunk::<8>(), bytes.last_chunk::<8>()) {
        let (first, last) = (u64::from_ne_bytes(*a), u64::from_ne_bytes(*b));
        return (first, last, ((first | last) & 0x8080_8080_8080_8080) == 0);
    }

    load_sub8(bytes)
}

#[inline(always)]
const fn load_sub8(bytes: &[u8]) -> (u64, u64, bool) {
    if let (Some(a), Some(b)) = (bytes.first_chunk::<4>(), bytes.last_chunk::<4>()) {
        let first = u32::from_ne_bytes(*a) as u64;
        let last = u32::from_ne_bytes(*b) as u64;
        return (first, last, ((first | last) & 0x8080_8080) == 0);
    }

    let len = bytes.len();
    let (b0, b1, b2) = (bytes[0], bytes[len >> 1], bytes[len - 1]);

    ((b0 as u64) | ((b1 as u64) << 8) | ((b2 as u64) << 16), 0, (b0 | b1 | b2) < 0x80)
}

#[inline(always)]
fn store_short(dst: &mut [MaybeUninit<u8>], words: (u64, u64)) {
    let len = dst.len();

    if let Some(first) = dst.first_chunk_mut::<8>() {
        *first = words.0.to_ne_bytes().map(MaybeUninit::new);

        if let Some(last) = dst.last_chunk_mut::<8>() {
            *last = words.1.to_ne_bytes().map(MaybeUninit::new);
        }
    } else if let Some(first) = dst.first_chunk_mut::<4>() {
        *first = (words.0 as u32).to_ne_bytes().map(MaybeUninit::new);

        if let Some(last) = dst.last_chunk_mut::<4>() {
            *last = (words.1 as u32).to_ne_bytes().map(MaybeUninit::new);
        }
    } else {
        dst[0].write(words.0 as u8);
        dst[len >> 1].write((words.0 >> 8) as u8);
        dst[len - 1].write((words.0 >> 16) as u8);
    }
}

#[inline(never)]
fn decode_long(bytes: &[u8]) -> Result<String, MemoryPackError> {
    let byte_len = bytes.len();
    let mut buf = Vec::with_capacity(byte_len);
    let is_ascii = copy_ascii_slice(bytes, &mut buf.spare_capacity_mut()[..byte_len]);

    // SAFETY: `copy_ascii_slice` initialized all `byte_len` bytes.
    unsafe {
        buf.set_len(byte_len);
    }

    if is_ascii {
        // SAFETY: `copy_ascii_slice` returned `true` (all bytes < 0x80).
        return Ok(unsafe { String::from_utf8_unchecked(buf) });
    }

    finish_non_ascii(buf)
}

#[cold]
#[inline(never)]
fn finish_non_ascii(buf: Vec<u8>) -> Result<String, MemoryPackError> {
    basic::from_utf8(&buf).map_err(|_| err_invalid_utf8())?;

    // SAFETY: `basic::from_utf8(&buf)` succeeded.
    Ok(unsafe { String::from_utf8_unchecked(buf) })
}

#[cold]
#[inline(never)]
fn decode_non_ascii(bytes: &[u8]) -> Result<String, MemoryPackError> {
    basic::from_utf8(bytes).map(str::to_owned).map_err(|_| err_invalid_utf8())
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[inline(always)]
const unsafe fn read_slow_marker(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<i32, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let rem = unsafe { slice::from_raw_parts(*ptr, end.offset_from_unsigned(*ptr)) };

    let Some(header) = rem.first_chunk::<COLLECTION_HEADER_SIZE>() else {
        return Err(err_eof());
    };

    let marker = i32::from_le_bytes(*header);

    if marker < NULL_COLLECTION_LENGTH {
        return Err(err_eof());
    }

    // SAFETY: at least `COLLECTION_HEADER_SIZE` bytes remain.
    *ptr = unsafe { ptr.add(COLLECTION_HEADER_SIZE) };

    Ok(marker)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_string_slow(ptr: &mut *const u8, end: *const u8) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let marker = unsafe { read_slow_marker(ptr, end)? };

    if marker <= 0 {
        return Ok(String::new());
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_utf16(ptr, end, marker as usize) }
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_nullable_string_slow(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<String>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let marker = unsafe { read_slow_marker(ptr, end)? };

    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }

    if marker <= 0 {
        return Ok(Some(String::new()));
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_utf16(ptr, end, marker as usize) }.map(Some)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_str_slow(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<&'static str, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    decode_non_utf8_str(unsafe { read_slow_marker(ptr, end)? })
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_nullable_str_slow(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'static str>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let marker = unsafe { read_slow_marker(ptr, end)? };

    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }

    decode_non_utf8_str(marker).map(Some)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_utf16(
    ptr: &mut *const u8,
    end: *const u8,
    character_count: usize
) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr..end` is a valid readable slice.
    let bytes = unsafe { slice::from_raw_parts(*ptr, end.offset_from_unsigned(*ptr)) };
    let mut tmp = MemoryPackReader::new(bytes);
    let res = decode_utf16(&mut tmp, character_count);
    *ptr = tmp.as_ptr();

    res
}

#[cold]
#[inline(never)]
fn decode_utf16(
    reader: &mut MemoryPackReader<'_>,
    character_count: usize
) -> Result<String, MemoryPackError> {
    let units = read_units(reader, character_count)?;

    if ascii_units(units) {
        let value = units.iter().map(|unit| unit[0]).collect();

        // SAFETY: every unit has `hi == 0` and `lo < 0x80`.
        return Ok(unsafe { String::from_utf8_unchecked(value) });
    }

    let capacity = character_count.saturating_mul(3).min(isize::MAX as usize);
    decode_units(units).try_fold(String::with_capacity(capacity), |mut value, character| {
        value.push(character?);
        Ok(value)
    })
}

#[cold]
#[inline(never)]
const fn decode_non_utf8_str(marker: i32) -> Result<&'static str, MemoryPackError> {
    if marker == NULL_COLLECTION_LENGTH || marker == 0 {
        return Ok("");
    }

    Err(err_utf16_zero_copy())
}
