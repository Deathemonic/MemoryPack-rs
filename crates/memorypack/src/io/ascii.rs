#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m128i,
    _mm_loadu_si128,
    _mm_movemask_epi8,
    _mm_or_si128,
    _mm_setzero_si128,
    _mm_storeu_si128
};
use std::{ptr, slice, str};

use simd_utf16_len::utf16_len;
use simdutf8::basic;

use crate::error::MemoryPackError;

#[inline(always)]
pub fn is_ascii_fast(bytes: &[u8]) -> bool {
    bytes.is_empty() || is_ascii_nonempty(bytes)
}

#[inline(always)]
pub fn is_ascii_nonempty(bytes: &[u8]) -> bool {
    let len = bytes.len();
    let ptr = bytes.as_ptr();
    if len < 4 {
        // SAFETY: caller guarantees len >= 1, so len is 1..=3 and 0, len >> 1, len - 1 are in bounds.
        return unsafe { (*ptr | *ptr.add(len >> 1) | *ptr.add(len - 1)) < 0x80 };
    }

    if len < 8 {
        // SAFETY: len is 4..=7, so two overlapping u32 reads stay in bounds.
        let (first, last) = unsafe {
            (
                ptr.cast::<u32>().read_unaligned(),
                ptr.add(len - 4).cast::<u32>().read_unaligned()
            )
        };
        return ((first | last) & 0x8080_8080) == 0;
    }

    if len <= 16 {
        // SAFETY: len is 8..=16, so two overlapping u64 reads stay in bounds.
        let (first, last) = unsafe {
            (
                ptr.cast::<u64>().read_unaligned(),
                ptr.add(len - 8).cast::<u64>().read_unaligned()
            )
        };
        return ((first | last) & 0x8080_8080_8080_8080) == 0;
    }

    is_ascii_long(bytes)
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn is_ascii_long(bytes: &[u8]) -> bool {
    let len = bytes.len();
    let ptr = bytes.as_ptr();

    if len <= 32 {
        // SAFETY: SSE2 is baseline on x86_64 and len is 17..=32.
        let mask = unsafe {
            let a = _mm_loadu_si128(ptr.cast::<__m128i>());
            let b = _mm_loadu_si128(ptr.add(len - 16).cast::<__m128i>());
            _mm_movemask_epi8(_mm_or_si128(a, b))
        };
        return mask == 0;
    }

    if len <= 64 {
        // SAFETY: SSE2 is baseline on x86_64 and len is 33..=64.
        let mask = unsafe {
            let v0 = _mm_loadu_si128(ptr.cast::<__m128i>());
            let v1 = _mm_loadu_si128(ptr.add(16).cast::<__m128i>());
            let v2 = _mm_loadu_si128(ptr.add(len - 32).cast::<__m128i>());
            let v3 = _mm_loadu_si128(ptr.add(len - 16).cast::<__m128i>());
            _mm_movemask_epi8(_mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)))
        };
        return mask == 0;
    }

    let mut acc = unsafe { _mm_setzero_si128() };
    let mut offset = 0_usize;
    while offset + 64 <= len {
        // SAFETY: offset + 64 <= len, all four 16-byte loads are in bounds.
        unsafe {
            let p = ptr.add(offset);
            let v0 = _mm_loadu_si128(p.cast::<__m128i>());
            let v1 = _mm_loadu_si128(p.add(16).cast::<__m128i>());
            let v2 = _mm_loadu_si128(p.add(32).cast::<__m128i>());
            let v3 = _mm_loadu_si128(p.add(48).cast::<__m128i>());
            acc = _mm_or_si128(acc, _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)));
        }
        offset += 64;
    }

    // SAFETY: len > 64, so len - 64 is in bounds for a trailing 64-byte overlapping check.
    unsafe {
        let p = ptr.add(len - 64);
        let v0 = _mm_loadu_si128(p.cast::<__m128i>());
        let v1 = _mm_loadu_si128(p.add(16).cast::<__m128i>());
        let v2 = _mm_loadu_si128(p.add(32).cast::<__m128i>());
        let v3 = _mm_loadu_si128(p.add(48).cast::<__m128i>());
        acc = _mm_or_si128(acc, _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)));
        _mm_movemask_epi8(acc) == 0
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[inline]
fn is_ascii_long(bytes: &[u8]) -> bool { bytes.is_ascii() }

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
fn validate_utf8_cold(bytes: &[u8]) -> Result<&str, MemoryPackError> {
    basic::from_utf8(bytes).map_err(|_| MemoryPackError::InvalidUtf8)?;
    // SAFETY: `basic::from_utf8` verified valid UTF-8.
    Ok(unsafe { str::from_utf8_unchecked(bytes) })
}

#[cold]
#[inline(never)]
pub fn utf16_len_cold(value: &str, ascii_prefix: usize) -> usize {
    ascii_prefix + utf16_len(&value[ascii_prefix..])
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub unsafe fn copy_and_check_ascii(src: *const u8, dst: *mut u8, len: usize) -> bool {
    if len <= 16 {
        // SAFETY: caller guarantees `src` and `dst` cover `len` valid non-overlapping bytes.
        unsafe { ptr::copy_nonoverlapping(src, dst, len); }
        // SAFETY: `src..src + len` is readable.
        return is_ascii_fast(unsafe { slice::from_raw_parts(src, len) });
    }

    if len <= 32 {
        // SAFETY: SSE2 is baseline on x86_64 and `len` is 17..=32.
        let mask = unsafe {
            let a = _mm_loadu_si128(src.cast::<__m128i>());
            let b = _mm_loadu_si128(src.add(len - 16).cast::<__m128i>());
            _mm_storeu_si128(dst.cast::<__m128i>(), a);
            _mm_storeu_si128(dst.add(len - 16).cast::<__m128i>(), b);
            _mm_movemask_epi8(_mm_or_si128(a, b))
        };
        return mask == 0;
    }

    if len <= 64 {
        // SAFETY: SSE2 is baseline on x86_64, `len` is 33..=64, non-overlapping `src` and `dst`.
        let mask = unsafe {
            let v0 = _mm_loadu_si128(src.cast::<__m128i>());
            let v1 = _mm_loadu_si128(src.add(16).cast::<__m128i>());
            let v2 = _mm_loadu_si128(src.add(len - 32).cast::<__m128i>());
            let v3 = _mm_loadu_si128(src.add(len - 16).cast::<__m128i>());
            _mm_storeu_si128(dst.cast::<__m128i>(), v0);
            _mm_storeu_si128(dst.add(16).cast::<__m128i>(), v1);
            _mm_storeu_si128(dst.add(len - 32).cast::<__m128i>(), v2);
            _mm_storeu_si128(dst.add(len - 16).cast::<__m128i>(), v3);
            _mm_movemask_epi8(_mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)))
        };
        return mask == 0;
    }

    let mut acc = unsafe { _mm_setzero_si128() };
    let mut offset = 0_usize;
    while offset + 64 <= len {
        // SAFETY: `offset + 64 <= len`, non-overlapping `src` and `dst`.
        unsafe {
            let sp = src.add(offset);
            let dp = dst.add(offset);
            let v0 = _mm_loadu_si128(sp.cast::<__m128i>());
            let v1 = _mm_loadu_si128(sp.add(16).cast::<__m128i>());
            let v2 = _mm_loadu_si128(sp.add(32).cast::<__m128i>());
            let v3 = _mm_loadu_si128(sp.add(48).cast::<__m128i>());
            _mm_storeu_si128(dp.cast::<__m128i>(), v0);
            _mm_storeu_si128(dp.add(16).cast::<__m128i>(), v1);
            _mm_storeu_si128(dp.add(32).cast::<__m128i>(), v2);
            _mm_storeu_si128(dp.add(48).cast::<__m128i>(), v3);
            acc = _mm_or_si128(acc, _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)));
        }
        offset += 64;
    }

    // SAFETY: `len > 64`, non-overlapping `src` and `dst`, so `len - 64` tail is in bounds.
    unsafe {
        let sp = src.add(len - 64);
        let dp = dst.add(len - 64);
        let v0 = _mm_loadu_si128(sp.cast::<__m128i>());
        let v1 = _mm_loadu_si128(sp.add(16).cast::<__m128i>());
        let v2 = _mm_loadu_si128(sp.add(32).cast::<__m128i>());
        let v3 = _mm_loadu_si128(sp.add(48).cast::<__m128i>());
        _mm_storeu_si128(dp.cast::<__m128i>(), v0);
        _mm_storeu_si128(dp.add(16).cast::<__m128i>(), v1);
        _mm_storeu_si128(dp.add(32).cast::<__m128i>(), v2);
        _mm_storeu_si128(dp.add(48).cast::<__m128i>(), v3);
        acc = _mm_or_si128(acc, _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3)));
        _mm_movemask_epi8(acc) == 0
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn copy_and_check_ascii(src: *const u8, dst: *mut u8, len: usize) -> bool {
    // SAFETY: caller guarantees `src` and `dst` cover `len` non-overlapping bytes.
    unsafe { ptr::copy_nonoverlapping(src, dst, len); }
    // SAFETY: `src..src + len` is readable.
    unsafe { slice::from_raw_parts(src, len) }.is_ascii()
}
