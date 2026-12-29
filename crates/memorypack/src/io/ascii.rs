use std::{ptr, slice, str};

use simd_utf16_len::utf16_len;
use simdutf8::basic;
use wide::u8x16;

use crate::error::MemoryPackError;

#[inline(always)]
pub fn is_ascii_fast(bytes: &[u8]) -> bool { bytes.is_empty() || is_ascii_nonempty(bytes) }

#[inline(always)]
pub fn is_ascii_nonempty(bytes: &[u8]) -> bool {
    let len = bytes.len();
    let ptr = bytes.as_ptr();

    if len < 4 {
        // SAFETY: caller guarantees len >= 1, so 0, len >> 1, len - 1 are in
        // bounds.
        return unsafe { (*ptr | *ptr.add(len >> 1) | *ptr.add(len - 1)) < 0x80 };
    }

    if len < 8 {
        // SAFETY: len is 4..=7, so two overlapping u32 reads stay in bounds.
        return unsafe { is_ascii_u32_pair(ptr, len) };
    }

    if len <= 16 {
        // SAFETY: len is 8..=16, so two overlapping u64 reads stay in bounds.
        return unsafe { is_ascii_u64_pair(ptr, len) };
    }

    is_ascii_long(bytes)
}

#[inline(always)]
pub fn validate_utf8_fast_nonempty(bytes: &[u8]) -> Result<&str, MemoryPackError> {
    if is_ascii_nonempty(bytes) {
        // SAFETY: every byte in `bytes` was verified < 0x80.
        return Ok(unsafe { str::from_utf8_unchecked(bytes) });
    }

    validate_utf8_cold(bytes)
}

#[cold]
#[inline(never)]
pub fn utf16_len_cold(value: &str, ascii_prefix: usize) -> usize {
    ascii_prefix + utf16_len(&value[ascii_prefix..])
}

/// # Safety
/// `src..src + len` must be readable, `dst..dst + len` must be writable, and
/// the ranges must not overlap.
#[inline(always)]
pub unsafe fn copy_and_check_ascii(src: *const u8, dst: *mut u8, len: usize) -> bool {
    if len <= 16 {
        // SAFETY: caller guarantees `src` and `dst` cover `len` valid
        // non-overlapping bytes.
        return unsafe { copy_and_check_ascii_short(src, dst, len) };
    }

    if len <= 32 {
        // SAFETY: `len` is 17..=32 and caller guarantees valid ranges.
        return unsafe { copy_and_check_ascii_32(src, dst, len) };
    }

    if len <= 64 {
        // SAFETY: `len` is 33..=64 and caller guarantees valid ranges.
        return unsafe { copy_and_check_ascii_64(src, dst, len) };
    }

    // SAFETY: `len > 64` and caller guarantees valid ranges.
    unsafe { copy_and_check_ascii_long(src, dst, len) }
}

/// # Safety
/// `ptr..ptr + 16` must be readable.
#[inline(always)]
const unsafe fn load_u8x16(ptr: *const u8) -> u8x16 {
    // SAFETY: caller guarantees 16 readable bytes at `ptr`.
    unsafe { ptr.cast::<u8x16>().read_unaligned() }
}

/// # Safety
/// `ptr..ptr + 16` must be writable.
#[inline(always)]
const unsafe fn store_u8x16(ptr: *mut u8, value: u8x16) {
    // SAFETY: caller guarantees 16 writable bytes at `ptr`.
    unsafe {
        ptr.cast::<u8x16>().write_unaligned(value);
    }
}

/// # Safety
/// `ptr..ptr + len` must be readable and `len >= 4`.
#[inline(always)]
const unsafe fn is_ascii_u32_pair(ptr: *const u8, len: usize) -> bool {
    // SAFETY: caller guarantees `len >= 4` readable bytes at `ptr`.
    let (first, last) = unsafe {
        (ptr.cast::<u32>().read_unaligned(), ptr.add(len - 4).cast::<u32>().read_unaligned())
    };

    ((first | last) & 0x8080_8080) == 0
}

/// # Safety
/// `ptr..ptr + len` must be readable and `len >= 8`.
#[inline(always)]
const unsafe fn is_ascii_u64_pair(ptr: *const u8, len: usize) -> bool {
    // SAFETY: caller guarantees `len >= 8` readable bytes at `ptr`.
    let (first, last) = unsafe {
        (ptr.cast::<u64>().read_unaligned(), ptr.add(len - 8).cast::<u64>().read_unaligned())
    };

    ((first | last) & 0x8080_8080_8080_8080) == 0
}

#[cold]
#[inline(never)]
fn validate_utf8_cold(bytes: &[u8]) -> Result<&str, MemoryPackError> {
    basic::from_utf8(bytes).map_err(|_| MemoryPackError::InvalidUtf8)?;
    // SAFETY: `basic::from_utf8` verified valid UTF-8.
    Ok(unsafe { str::from_utf8_unchecked(bytes) })
}

#[inline]
fn is_ascii_long(bytes: &[u8]) -> bool {
    let len = bytes.len();
    let ptr = bytes.as_ptr();

    if len <= 32 {
        // SAFETY: len is 17..=32.
        return unsafe { is_ascii_simd_32(ptr, len) };
    }

    if len <= 64 {
        // SAFETY: len is 33..=64.
        return unsafe { is_ascii_simd_64(ptr, len) };
    }

    // SAFETY: len > 64.
    unsafe { is_ascii_simd_loop(ptr, len) }
}

/// # Safety
/// `ptr..ptr + len` must be readable and `len >= 16`.
#[inline(always)]
unsafe fn is_ascii_simd_32(ptr: *const u8, len: usize) -> bool {
    // SAFETY: `len >= 16`, so both 16-byte loads stay in bounds.
    unsafe {
        let first = load_u8x16(ptr);
        let last = load_u8x16(ptr.add(len - 16));
        (first | last).to_bitmask() == 0
    }
}

/// # Safety
/// `ptr..ptr + len` must be readable and `len >= 32`.
#[inline(always)]
unsafe fn is_ascii_simd_64(ptr: *const u8, len: usize) -> bool {
    // SAFETY: `len >= 32`, so all four 16-byte loads stay in bounds.
    unsafe {
        let v0 = load_u8x16(ptr);
        let v1 = load_u8x16(ptr.add(16));
        let v2 = load_u8x16(ptr.add(len - 32));
        let v3 = load_u8x16(ptr.add(len - 16));
        ((v0 | v1) | (v2 | v3)).to_bitmask() == 0
    }
}

/// # Safety
/// `ptr..ptr + 64` must be readable.
#[inline(always)]
unsafe fn load_or_64(ptr: *const u8) -> u8x16 {
    // SAFETY: `ptr..ptr + 64` is readable.
    unsafe {
        let v0 = load_u8x16(ptr);
        let v1 = load_u8x16(ptr.add(16));
        let v2 = load_u8x16(ptr.add(32));
        let v3 = load_u8x16(ptr.add(48));
        (v0 | v1) | (v2 | v3)
    }
}

/// # Safety
/// `ptr..ptr + len` must be readable and `len > 64`.
#[inline(always)]
unsafe fn is_ascii_simd_loop(ptr: *const u8, len: usize) -> bool {
    // SAFETY: `len > 64`, so every 64-byte chunk and tail load stay in bounds.
    unsafe {
        let mut acc = u8x16::ZERO;
        let mut offset = 0_usize;

        while offset + 64 <= len {
            acc |= load_or_64(ptr.add(offset));
            offset += 64;
        }

        acc |= load_or_64(ptr.add(len - 64));

        acc.to_bitmask() == 0
    }
}

/// # Safety
/// `src..src + len` and `dst..dst + len` must be valid non-overlapping ranges.
#[inline(always)]
unsafe fn copy_and_check_ascii_short(src: *const u8, dst: *mut u8, len: usize) -> bool {
    // SAFETY: caller guarantees `src` and `dst` cover `len` non-overlapping
    // bytes.
    unsafe {
        ptr::copy_nonoverlapping(src, dst, len);
    }

    // SAFETY: `src..src + len` is readable.
    is_ascii_fast(unsafe { slice::from_raw_parts(src, len) })
}

/// # Safety
/// `src..src + len` and `dst..dst + len` must be valid non-overlapping ranges
/// with `len >= 16`.
#[inline(always)]
unsafe fn copy_and_check_ascii_32(src: *const u8, dst: *mut u8, len: usize) -> bool {
    // SAFETY: `len >= 16`, so both 16-byte loads and stores stay in bounds.
    unsafe {
        let first = load_u8x16(src);
        let last = load_u8x16(src.add(len - 16));

        store_u8x16(dst, first);
        store_u8x16(dst.add(len - 16), last);

        (first | last).to_bitmask() == 0
    }
}

/// # Safety
/// `src..src + len` and `dst..dst + len` must be valid non-overlapping ranges
/// with `len >= 32`.
#[inline(always)]
unsafe fn copy_and_check_ascii_64(src: *const u8, dst: *mut u8, len: usize) -> bool {
    // SAFETY: `len >= 32`, so all four 16-byte loads and stores stay in bounds.
    unsafe {
        let v0 = load_u8x16(src);
        let v1 = load_u8x16(src.add(16));
        let v2 = load_u8x16(src.add(len - 32));
        let v3 = load_u8x16(src.add(len - 16));

        store_u8x16(dst, v0);
        store_u8x16(dst.add(16), v1);
        store_u8x16(dst.add(len - 32), v2);
        store_u8x16(dst.add(len - 16), v3);

        ((v0 | v1) | (v2 | v3)).to_bitmask() == 0
    }
}

/// # Safety
/// `src..src + 64` and `dst..dst + 64` must be valid non-overlapping ranges.
#[inline(always)]
unsafe fn copy_or_64(src: *const u8, dst: *mut u8) -> u8x16 {
    // SAFETY: `src` and `dst` cover 64 valid non-overlapping bytes.
    unsafe {
        let v0 = load_u8x16(src);
        let v1 = load_u8x16(src.add(16));
        let v2 = load_u8x16(src.add(32));
        let v3 = load_u8x16(src.add(48));

        store_u8x16(dst, v0);
        store_u8x16(dst.add(16), v1);
        store_u8x16(dst.add(32), v2);
        store_u8x16(dst.add(48), v3);

        (v0 | v1) | (v2 | v3)
    }
}

/// # Safety
/// `src..src + len` and `dst..dst + len` must be valid non-overlapping ranges
/// with `len > 64`.
#[inline(always)]
unsafe fn copy_and_check_ascii_long(src: *const u8, dst: *mut u8, len: usize) -> bool {
    // SAFETY: `len > 64`, so every 64-byte chunk and tail copy stay in bounds.
    unsafe {
        let mut acc = u8x16::ZERO;
        let mut offset = 0_usize;

        while offset + 64 <= len {
            acc |= copy_or_64(src.add(offset), dst.add(offset));
            offset += 64;
        }

        acc |= copy_or_64(src.add(len - 64), dst.add(len - 64));

        acc.to_bitmask() == 0
    }
}
