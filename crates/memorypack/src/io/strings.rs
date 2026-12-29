use std::mem::ManuallyDrop;
use std::slice;

use simdutf8::basic;

use super::ascii::{copy_and_check_ascii, validate_utf8_fast_nonempty};
use super::helpers::{alloc_nonempty_bytes, err_eof, err_invalid_utf8, err_utf16_zero_copy};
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
    let rem = unsafe { end.offset_from_unsigned(*ptr) };
    if rem >= UTF8_STRING_HEADER_SIZE {
        // SAFETY: `rem >= 8`.
        let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
        if marker < NULL_COLLECTION_LENGTH {
            // SAFETY: `rem >= 8` and `marker < -1`.
            return unsafe { read_utf8_owned_from_marker(ptr, rem, marker) };
        }
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_string_slow_cursor(ptr, end) }
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[inline(always)]
pub unsafe fn read_nullable_string_from_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<String>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let rem = unsafe { end.offset_from_unsigned(*ptr) };
    if rem >= UTF8_STRING_HEADER_SIZE {
        // SAFETY: `rem >= 8`.
        let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
        if marker < NULL_COLLECTION_LENGTH {
            // SAFETY: `rem >= 8` and `marker < -1`.
            return unsafe { read_utf8_owned_from_marker(ptr, rem, marker) }.map(Some);
        }
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_nullable_string_slow_cursor(ptr, end) }
}

/// # Safety
/// `*ptr..end` must bound a single live, readable byte slice valid for `'a`.
#[inline(always)]
pub unsafe fn read_str_from_cursor<'a>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<&'a str, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let rem = unsafe { end.offset_from_unsigned(*ptr) };

    if rem >= UTF8_STRING_HEADER_SIZE {
        // SAFETY: `rem >= 8`.
        let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });

        if marker < NULL_COLLECTION_LENGTH {
            // SAFETY: `rem >= 8` within `'a` and `marker < -1`.
            return unsafe { read_utf8_borrowed_from_marker(ptr, rem, marker) };
        }
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_str_slow_cursor(ptr, end) }
}

/// # Safety
/// `*ptr..end` must bound a single live, readable byte slice valid for `'a`.
#[inline(always)]
pub unsafe fn read_nullable_str_from_cursor<'a>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'a str>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let rem = unsafe { end.offset_from_unsigned(*ptr) };

    if rem >= UTF8_STRING_HEADER_SIZE {
        // SAFETY: `rem >= 8`.
        let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });

        if marker < NULL_COLLECTION_LENGTH {
            // SAFETY: `rem >= 8` within `'a` and `marker < -1`.
            return unsafe { read_utf8_borrowed_from_marker(ptr, rem, marker) }.map(Some);
        }
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_nullable_str_slow_cursor(ptr, end) }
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
    if byte_len <= 16 {
        // SAFETY: caller guarantees `1 <= byte_len <= 16` and `src..src +
        // byte_len` is readable.
        unsafe { read_utf8_owned_short(src, byte_len) }
    } else {
        // SAFETY: caller guarantees `16 < byte_len <= isize::MAX as usize` and
        // `src..src + byte_len` is readable.
        unsafe { read_utf8_owned_long(src, byte_len) }
    }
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

/// # Safety
/// `*ptr` must have `rem >= 8` readable bytes and `marker < -1`.
#[inline(always)]
unsafe fn read_utf8_owned_from_marker(
    ptr: &mut *const u8,
    rem: usize,
    marker: i32
) -> Result<String, MemoryPackError> {
    let byte_len = (!marker) as usize;

    if rem - UTF8_STRING_HEADER_SIZE < byte_len {
        return Err(err_eof());
    }
    // SAFETY: `8 + byte_len <= rem`.
    let src = unsafe { ptr.add(UTF8_STRING_HEADER_SIZE) };
    // SAFETY: `src + byte_len <= end`.
    *ptr = unsafe { src.add(byte_len) };
    // SAFETY: `src..src + byte_len` is readable and `byte_len >= 1`.
    unsafe { read_utf8_owned_unchecked(src, byte_len) }
}

/// # Safety
/// `*ptr` must have `rem >= 8` readable bytes valid for `'a` and `marker < -1`.
#[inline(always)]
unsafe fn read_utf8_borrowed_from_marker<'a>(
    ptr: &mut *const u8,
    rem: usize,
    marker: i32
) -> Result<&'a str, MemoryPackError> {
    let byte_len = (!marker) as usize;

    if rem - UTF8_STRING_HEADER_SIZE < byte_len {
        return Err(err_eof());
    }
    // SAFETY: `8 + byte_len <= rem` within `'a`.
    let bytes = unsafe { slice::from_raw_parts(ptr.add(UTF8_STRING_HEADER_SIZE), byte_len) };
    // SAFETY: `8 + byte_len <= rem`.
    *ptr = unsafe { ptr.add(UTF8_STRING_HEADER_SIZE + byte_len) };

    validate_utf8_fast_nonempty(bytes)
}

/// # Safety
/// `1 <= byte_len <= 16` and `src..src + byte_len` must be readable.
#[inline(always)]
unsafe fn read_utf8_owned_short(
    src: *const u8,
    byte_len: usize
) -> Result<String, MemoryPackError> {
    // SAFETY: caller guarantees `1 <= byte_len <= 16` and `src..src + byte_len`
    // is readable.
    let (word0, word1, ascii_ok) = unsafe { load_short_ascii(src, byte_len) };

    if !ascii_ok {
        // SAFETY: `src..src + byte_len` is readable.
        return unsafe { read_non_ascii_utf8_string(src, byte_len) };
    }

    // SAFETY: `1 <= byte_len <= 16` and all loaded bytes are ASCII.
    unsafe {
        let dst = alloc_nonempty_bytes(byte_len);
        store_short_bytes(dst, byte_len, (word0, word1));
        Ok(String::from_raw_parts(dst, byte_len, byte_len))
    }
}

/// # Safety
/// `1 <= byte_len <= 16` and `src..src + byte_len` must be readable.
#[inline(always)]
const unsafe fn load_short_ascii(src: *const u8, byte_len: usize) -> (u64, u64, bool) {
    // SAFETY: caller guarantees `1 <= byte_len <= 16` and `src..src + byte_len`
    // is readable.
    unsafe {
        if byte_len >= 8 {
            let first = src.cast::<u64>().read_unaligned();
            let last = src.add(byte_len - 8).cast::<u64>().read_unaligned();
            return (first, last, ((first | last) & 0x8080_8080_8080_8080) == 0);
        }

        load_short_ascii_sub8(src, byte_len)
    }
}

/// # Safety
/// `1 <= byte_len <= 7` and `src..src + byte_len` must be readable.
#[inline(always)]
const unsafe fn load_short_ascii_sub8(src: *const u8, byte_len: usize) -> (u64, u64, bool) {
    // SAFETY: caller guarantees `1 <= byte_len <= 7` and `src..src + byte_len`
    // is readable.
    unsafe {
        if byte_len >= 4 {
            let first = src.cast::<u32>().read_unaligned() as u64;
            let last = src.add(byte_len - 4).cast::<u32>().read_unaligned() as u64;
            return (first, last, ((first | last) & 0x8080_8080) == 0);
        }

        let (b0, b1, b2) = (*src, *src.add(byte_len >> 1), *src.add(byte_len - 1));

        ((b0 as u64) | ((b1 as u64) << 8) | ((b2 as u64) << 16), 0, (b0 | b1 | b2) < 0x80)
    }
}

/// # Safety
/// `1 <= byte_len <= 16` and `dst..dst + byte_len` must be writable.
#[inline(always)]
const unsafe fn store_short_bytes(dst: *mut u8, byte_len: usize, words: (u64, u64)) {
    // SAFETY: caller guarantees `dst` has `byte_len` writable bytes (1..=16).
    unsafe {
        if byte_len >= 8 {
            dst.cast::<u64>().write_unaligned(words.0);
            dst.add(byte_len - 8).cast::<u64>().write_unaligned(words.1);
        } else if byte_len >= 4 {
            dst.cast::<u32>().write_unaligned(words.0 as u32);
            dst.add(byte_len - 4).cast::<u32>().write_unaligned(words.1 as u32);
        } else {
            *dst = words.0 as u8;
            *dst.add(byte_len >> 1) = (words.0 >> 8) as u8;
            *dst.add(byte_len - 1) = (words.0 >> 16) as u8;
        }
    }
}

/// # Safety
/// `16 < byte_len <= isize::MAX as usize` and `src..src + byte_len` must be
/// readable.
#[inline(never)]
unsafe fn read_utf8_owned_long(src: *const u8, byte_len: usize) -> Result<String, MemoryPackError> {
    // SAFETY: caller guarantees `16 < byte_len <= isize::MAX as usize`.
    let dst = unsafe { alloc_nonempty_bytes(byte_len) };

    // SAFETY: `src..src + byte_len` and `dst..dst + byte_len` are valid
    // non-overlapping ranges.
    let is_ascii = unsafe { copy_and_check_ascii(src, dst, byte_len) };

    // SAFETY: `dst` was allocated with align 1 and capacity `byte_len`, and all
    // bytes are initialized.
    let buf = unsafe { Vec::from_raw_parts(dst, byte_len, byte_len) };

    if is_ascii {
        // SAFETY: `copy_and_check_ascii` returned `true` (all bytes < 0x80).
        return Ok(unsafe { String::from_utf8_unchecked(buf) });
    }

    finish_non_ascii_owned(buf)
}

#[cold]
#[inline(never)]
fn finish_non_ascii_owned(buf: Vec<u8>) -> Result<String, MemoryPackError> {
    basic::from_utf8(&buf).map_err(|_| err_invalid_utf8())?;

    // SAFETY: `basic::from_utf8(&buf)` succeeded.
    Ok(unsafe { String::from_utf8_unchecked(buf) })
}

/// # Safety
/// `src..src + byte_len` must be readable.
#[cold]
#[inline(never)]
unsafe fn read_non_ascii_utf8_string(
    src: *const u8,
    byte_len: usize
) -> Result<String, MemoryPackError> {
    // SAFETY: caller verified `src..src + byte_len` is readable.
    let bytes = unsafe { slice::from_raw_parts(src, byte_len) };
    basic::from_utf8(bytes).map(str::to_owned).map_err(|_| err_invalid_utf8())
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[inline(always)]
const unsafe fn read_slow_marker(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<i32, MemoryPackError> {
    // SAFETY: invariant `*ptr <= end`.
    if unsafe { end.offset_from_unsigned(*ptr) } < COLLECTION_HEADER_SIZE {
        return Err(err_eof());
    }

    // SAFETY: at least 4 bytes remain.
    let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });

    if marker < NULL_COLLECTION_LENGTH {
        return Err(err_eof());
    }

    // SAFETY: at least 4 bytes remain.
    *ptr = unsafe { ptr.add(COLLECTION_HEADER_SIZE) };

    Ok(marker)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_string_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let marker = unsafe { read_slow_marker(ptr, end)? };

    if marker <= 0 {
        return Ok(String::new());
    }

    // SAFETY: caller maintains `*ptr <= end`.
    unsafe { read_utf16_cursor(ptr, end, marker as usize) }
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_nullable_string_slow_cursor(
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
    unsafe { read_utf16_cursor(ptr, end, marker as usize) }.map(Some)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_str_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<&'static str, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    read_non_utf8_str(unsafe { read_slow_marker(ptr, end)? })
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_nullable_str_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'static str>, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let marker = unsafe { read_slow_marker(ptr, end)? };

    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }

    read_non_utf8_str(marker).map(Some)
}

/// # Safety
/// `*ptr <= end` must hold within a single live, readable byte slice.
#[cold]
#[inline(never)]
unsafe fn read_utf16_cursor(
    ptr: &mut *const u8,
    end: *const u8,
    character_count: usize
) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr..end` is a valid readable slice.
    let mut tmp = ManuallyDrop::new(unsafe { MemoryPackReader::from_raw_parts(*ptr, end, *ptr) });
    let res = read_utf16_string(&mut tmp, character_count);
    *ptr = tmp.as_ptr();

    res
}

#[cold]
#[inline(never)]
fn read_utf16_string(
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
const fn read_non_utf8_str(marker: i32) -> Result<&'static str, MemoryPackError> {
    if marker == NULL_COLLECTION_LENGTH || marker == 0 {
        return Ok("");
    }

    Err(err_utf16_zero_copy())
}
