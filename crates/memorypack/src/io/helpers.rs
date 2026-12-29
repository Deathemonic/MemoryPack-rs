use std::alloc::{Layout, alloc, handle_alloc_error};
use std::mem::ManuallyDrop;

use super::reader::MemoryPackReader;
use crate::error::MemoryPackError;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};

pub const TRUSTED_FAST_PATH: Option<TrustedFastPath> = Some(TrustedFastPath(()));

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct TrustedFastPath(());

impl TrustedFastPath {
    /// # Safety
    /// Caller must uphold every unchecked fast-path contract declared on the
    /// trait impl.
    #[inline(always)]
    pub const unsafe fn new() -> Self { Self(()) }
}

#[inline(always)]
pub const fn combine_trusted(
    a: Option<TrustedFastPath>,
    b: Option<TrustedFastPath>
) -> Option<TrustedFastPath> {
    if a.is_some() && b.is_some() { a } else { None }
}

#[inline(always)]
pub const fn all_trusted(items: &[Option<TrustedFastPath>]) -> Option<TrustedFastPath> {
    let mut index = 0_usize;

    while index < items.len() {
        if items[index].is_none() {
            return None;
        }

        index += 1;
    }

    Some(TrustedFastPath(()))
}

#[doc(hidden)]
#[inline(always)]
pub const fn ser_fixed_size<T: MemoryPackSerialize + ?Sized>() -> Option<usize> {
    if T::TRUSTED_FAST_PATH.is_some() { T::FIXED_SIZE } else { None }
}

#[doc(hidden)]
#[inline(always)]
pub const fn ser_nullable_fixed_size<T: MemoryPackSerialize + ?Sized>() -> Option<usize> {
    if T::TRUSTED_FAST_PATH.is_some() { T::NULLABLE_FIXED_SIZE } else { None }
}

#[doc(hidden)]
#[inline(always)]
pub const fn ser_supports_direct_utf8<T: MemoryPackSerialize + ?Sized>() -> bool {
    T::TRUSTED_FAST_PATH.is_some() && T::SUPPORTS_DIRECT_UTF8_WRITE
}

#[doc(hidden)]
#[inline(always)]
pub const fn ser_nullable_supports_direct_utf8<T: MemoryPackSerialize + ?Sized>() -> bool {
    T::TRUSTED_FAST_PATH.is_some() && T::NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE
}

#[doc(hidden)]
#[inline(always)]
pub const fn ser_is_unmanaged_le<T: MemoryPackSerialize + ?Sized>() -> bool {
    T::TRUSTED_FAST_PATH.is_some() && T::IS_UNMANAGED_LE
}

#[doc(hidden)]
#[inline(always)]
pub const fn de_fixed_size<'de, T: MemoryPackDeserialize<'de>>() -> Option<usize> {
    if T::TRUSTED_FAST_PATH.is_some() { T::FIXED_SIZE } else { None }
}

#[doc(hidden)]
#[inline(always)]
pub const fn de_nullable_fixed_size<'de, T: MemoryPackDeserialize<'de>>() -> Option<usize> {
    if T::TRUSTED_FAST_PATH.is_some() { T::NULLABLE_FIXED_SIZE } else { None }
}

#[doc(hidden)]
#[inline(always)]
pub const fn de_is_unmanaged_le<'de, T: MemoryPackDeserialize<'de>>() -> bool {
    T::TRUSTED_FAST_PATH.is_some() && T::IS_UNMANAGED_LE
}

#[doc(hidden)]
#[inline(always)]
pub const fn de_is_utf8_string<'de, T: MemoryPackDeserialize<'de>>() -> bool {
    T::TRUSTED_FAST_PATH.is_some() && T::IS_UTF8_STRING_DESER
}

#[doc(hidden)]
#[inline(always)]
pub const fn de_regular_fixed_body_size<'de, T: MemoryPackDeserialize<'de>>() -> Option<usize> {
    if T::TRUSTED_FAST_PATH.is_some() { T::REGULAR_FIXED_BODY_SIZE } else { None }
}

#[cold]
#[inline(never)]
pub const fn err_eof() -> MemoryPackError { MemoryPackError::UnexpectedEndOfBuffer }

#[cold]
#[inline(never)]
pub const fn err_invalid_bool(value: u8) -> MemoryPackError {
    MemoryPackError::InvalidBoolean(value)
}

#[cold]
#[inline(never)]
pub const fn err_invalid_utf8() -> MemoryPackError { MemoryPackError::InvalidUtf8 }

#[cold]
#[inline(never)]
pub const fn err_utf16_zero_copy() -> MemoryPackError {
    MemoryPackError::Utf16NotSupportedForZeroCopy
}

#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn deserialize_vt_slot_slow<'de, T: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>,
    expected_len: usize
) -> Result<T, MemoryPackError> {
    let start = reader.as_ptr();
    let value = T::deserialize(reader)?;
    let consumed = reader.as_ptr().addr().wrapping_sub(start.addr());
    if consumed != expected_len {
        reader.finish_version_tolerant_field(expected_len, consumed)?;
    }

    Ok(value)
}

#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn call_cold<T>(f: impl FnOnce() -> T) -> T { f() }

#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn deserialize_slice_cold<'de, T: MemoryPackDeserialize<'de>>(
    data: &'de [u8]
) -> Result<T, MemoryPackError> {
    let mut reader = MemoryPackReader::new(data);
    T::deserialize(&mut reader)
}

#[doc(hidden)]
#[inline(never)]
pub fn deserialize_slice_non_fixed<'de, T: MemoryPackDeserialize<'de>>(
    data: &'de [u8]
) -> Result<T, MemoryPackError> {
    let mut reader = MemoryPackReader::new(data);
    T::deserialize(&mut reader)
}

#[doc(hidden)]
#[inline(never)]
pub fn deserialize_slice_after_tag<'de, T: MemoryPackDeserialize<'de>>(
    data: &'de [u8]
) -> Result<T, MemoryPackError> {
    if data.is_empty() {
        return Err(err_eof());
    }

    let mut reader = MemoryPackReader::new(data);
    // SAFETY: `!data.is_empty()` guarantees at least 1 byte remains.
    unsafe {
        reader.advance_unchecked(1);
    }

    T::deserialize(&mut reader)
}

/// # Safety
/// `*start <= *ptr <= *end` must bound a single live, readable byte slice valid
/// for `'a`.
#[cold]
#[inline(never)]
pub unsafe fn call_cold_with_slice<'a, T>(
    (ptr, end, start): (&mut *const u8, &mut *const u8, &mut *const u8),
    f: impl FnOnce(&mut MemoryPackReader<'a>) -> Result<T, MemoryPackError>
) -> Result<T, MemoryPackError> {
    // SAFETY: caller guarantees `*start..*end` with cursor `*ptr` is valid for
    // `'a`.
    let mut tmp =
        ManuallyDrop::new(unsafe { MemoryPackReader::from_raw_parts(*ptr, *end, *start) });
    let res = f(&mut tmp);
    (*ptr, *end, *start) = tmp.raw_parts();

    res
}

/// # Safety
/// `*ptr <= end` must hold within a single allocated byte slice.
#[cold]
#[inline(never)]
pub const unsafe fn skip_vt_tail(
    ptr: &mut *const u8,
    end: *const u8,
    delta: Option<usize>
) -> Result<(), MemoryPackError> {
    let Some(delta) = delta else {
        return Err(err_eof());
    };

    // SAFETY: invariant `*ptr <= end`.
    let remaining = unsafe { end.offset_from_unsigned(*ptr) };

    if delta > remaining {
        return Err(err_eof());
    }

    // SAFETY: `delta <= remaining`.
    *ptr = unsafe { ptr.add(delta) };

    Ok(())
}

#[cold]
#[inline(never)]
pub fn oom(layout: Layout) -> ! { handle_alloc_error(layout) }

/// # Safety
/// `1 <= len <= isize::MAX as usize` must hold.
#[inline(always)]
pub unsafe fn alloc_nonempty_bytes(len: usize) -> *mut u8 {
    // SAFETY: caller guarantees `1 <= len <= isize::MAX as usize`.
    let layout = unsafe { Layout::from_size_align_unchecked(len, 1) };

    // SAFETY: `len >= 1` ensures non-zero size layout.
    let ptr = unsafe { alloc(layout) };

    if ptr.is_null() {
        oom(layout);
    }

    ptr
}
