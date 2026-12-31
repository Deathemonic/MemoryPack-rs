use std::mem::MaybeUninit;
use std::str;

use simd_utf16_len::utf16_len;
use simdutf8::basic;
use wide::u8x16;

use crate::error::MemoryPackError;

#[inline(always)]
pub fn is_ascii_fast(bytes: &[u8]) -> bool { bytes.is_empty() || is_ascii_nonempty(bytes) }

#[inline(always)]
pub fn is_ascii_nonempty(bytes: &[u8]) -> bool {
    let len = bytes.len();

    if len < 4 {
        return (bytes[0] | bytes[len >> 1] | bytes[len - 1]) < 0x80;
    }

    if len < 8 {
        return check_u32(bytes);
    }

    if len <= 16 {
        return check_u64(bytes);
    }

    check_long(bytes)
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

#[inline(always)]
pub fn copy_ascii_slice(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> bool {
    let len = src.len();

    if len <= 16 {
        return copy_short(src, dst);
    }

    if len <= 32 {
        return copy_or_32(src, dst).to_bitmask() == 0;
    }

    if len <= 64 {
        return copy_64(src, dst);
    }

    copy_long(src, dst)
}

#[inline(always)]
const fn check_u32(bytes: &[u8]) -> bool {
    let (Some(first), Some(last)) = (bytes.first_chunk::<4>(), bytes.last_chunk::<4>()) else {
        return true;
    };

    ((u32::from_ne_bytes(*first) | u32::from_ne_bytes(*last)) & 0x8080_8080) == 0
}

#[inline(always)]
const fn check_u64(bytes: &[u8]) -> bool {
    let (Some(first), Some(last)) = (bytes.first_chunk::<8>(), bytes.last_chunk::<8>()) else {
        return true;
    };

    ((u64::from_ne_bytes(*first) | u64::from_ne_bytes(*last)) & 0x8080_8080_8080_8080) == 0
}

#[cold]
#[inline(never)]
fn validate_utf8_cold(bytes: &[u8]) -> Result<&str, MemoryPackError> {
    basic::from_utf8(bytes).map_err(|_| MemoryPackError::InvalidUtf8)?;
    // SAFETY: `basic::from_utf8` verified valid UTF-8.
    Ok(unsafe { str::from_utf8_unchecked(bytes) })
}

#[inline(always)]
fn load_or_32(bytes: &[u8]) -> u8x16 {
    let (Some(first), Some(last)) = (bytes.first_chunk::<16>(), bytes.last_chunk::<16>()) else {
        return u8x16::ZERO;
    };

    u8x16::from_array(*first) | u8x16::from_array(*last)
}

#[inline(always)]
fn load_or_64(chunk: &[u8; 64]) -> u8x16 {
    let (lo, hi) = chunk.split_at(32);

    load_or_32(lo) | load_or_32(hi)
}

#[inline]
fn check_long(bytes: &[u8]) -> bool {
    let len = bytes.len();

    if len <= 32 {
        return load_or_32(bytes).to_bitmask() == 0;
    }

    if len <= 64 {
        return (load_or_32(&bytes[..32]) | load_or_32(&bytes[len - 32..])).to_bitmask() == 0;
    }

    check_loop(bytes)
}

#[inline(always)]
fn check_loop(bytes: &[u8]) -> bool {
    let mut acc = u8x16::ZERO;

    for chunk in bytes.as_chunks::<64>().0 {
        acc |= load_or_64(chunk);
    }

    if let Some(tail) = bytes.last_chunk::<64>() {
        acc |= load_or_64(tail);
    }

    acc.to_bitmask() == 0
}

#[inline(always)]
fn copy_short(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> bool {
    for (slot, &byte) in dst.iter_mut().zip(src) {
        slot.write(byte);
    }

    is_ascii_fast(src)
}

#[inline(always)]
fn copy_or_32(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> u8x16 {
    let (Some(s0), Some(s1)) = (src.first_chunk::<16>(), src.last_chunk::<16>()) else {
        return u8x16::ZERO;
    };

    if let Some(d0) = dst.first_chunk_mut::<16>() {
        *d0 = s0.map(MaybeUninit::new);
    }

    if let Some(d1) = dst.last_chunk_mut::<16>() {
        *d1 = s1.map(MaybeUninit::new);
    }

    u8x16::from_array(*s0) | u8x16::from_array(*s1)
}

#[inline(always)]
fn copy_64(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> bool {
    let tail = src.len() - 32;
    let lo = copy_or_32(&src[..32], &mut dst[..32]);
    let hi = copy_or_32(&src[tail..], &mut dst[tail..]);

    (lo | hi).to_bitmask() == 0
}

#[inline(always)]
fn copy_or_64(src: &[u8; 64], dst: &mut [MaybeUninit<u8>; 64]) -> u8x16 {
    let (src_lo, src_hi) = src.split_at(32);
    let (dst_lo, dst_hi) = dst.split_at_mut(32);

    copy_or_32(src_lo, dst_lo) | copy_or_32(src_hi, dst_hi)
}

#[inline(always)]
fn copy_long(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> bool {
    let mut acc = u8x16::ZERO;

    for (src_chunk, dst_chunk) in src.as_chunks::<64>().0.iter().zip(dst.as_chunks_mut::<64>().0) {
        acc |= copy_or_64(src_chunk, dst_chunk);
    }

    if let (Some(src_tail), Some(dst_tail)) = (src.last_chunk::<64>(), dst.last_chunk_mut::<64>()) {
        acc |= copy_or_64(src_tail, dst_tail);
    }

    acc.to_bitmask() == 0
}
