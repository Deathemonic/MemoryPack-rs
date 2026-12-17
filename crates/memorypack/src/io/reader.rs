use std::alloc::{Layout, alloc, handle_alloc_error};
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::{mem, ptr, slice, str};

use simdutf8::basic;

use crate::error::MemoryPackError;
use crate::io::ascii::{copy_and_check_ascii, validate_utf8_fast_nonempty};
use crate::serialization::format::NULL_COLLECTION_LENGTH;
use crate::state::MemoryPackReaderOptionalState;
use crate::traits::{MemoryPackDeserialize, MemoryPackUnmanaged};

pub struct MemoryPackReader<'a> {
    ptr: *const u8,
    end: *const u8,
    start: *const u8,
    pub optional_state: Option<MemoryPackReaderOptionalState>,
    _marker: PhantomData<&'a [u8]>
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
const fn err_invalid_utf8() -> MemoryPackError { MemoryPackError::InvalidUtf8 }

#[cold]
#[inline(never)]
const fn err_utf16_zero_copy() -> MemoryPackError { MemoryPackError::Utf16NotSupportedForZeroCopy }

impl<'a> MemoryPackReader<'a> {
    #[inline(always)]
    pub const fn new(data: &'a [u8]) -> Self {
        let start = data.as_ptr();
        // SAFETY: `start..start + data.len()` stays within `data`'s allocation.
        let end = unsafe { start.add(data.len()) };

        Self {
            ptr: start,
            end,
            start,
            optional_state: None,
            _marker: PhantomData
        }
    }

    pub fn new_with_state(data: &'a [u8]) -> Self {
        let start = data.as_ptr();
        // SAFETY: `start..start + data.len()` stays within `data`'s allocation.
        let end = unsafe { start.add(data.len()) };

        Self {
            ptr: start,
            end,
            start,
            optional_state: Some(MemoryPackReaderOptionalState::new()),
            _marker: PhantomData
        }
    }

    #[inline(always)]
    pub(crate) const fn remaining(&self) -> usize {
        // SAFETY: invariant `self.ptr <= self.end` within the input slice.
        unsafe { self.end.offset_from_unsigned(self.ptr) }
    }

    #[inline(always)]
    const fn pos_usize(&self) -> usize {
        // SAFETY: invariant `self.start <= self.ptr` within the input slice.
        unsafe { self.ptr.offset_from_unsigned(self.start) }
    }

    #[inline(always)]
    pub(crate) const fn end_ptr(&self) -> *const u8 { self.end }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn remaining_len(&self) -> usize { self.remaining() }

    #[inline(always)]
    pub(crate) const unsafe fn set_ptr(&mut self, ptr: *const u8) { self.ptr = ptr; }

    #[doc(hidden)]
    #[inline(always)]
    pub fn call_cold_cursor<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, MemoryPackError>
    ) -> Result<T, MemoryPackError> {
        call_cold_with_slice(&mut self.ptr, self.end, f)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn peek_u8(&self) -> Option<u8> {
        if self.remaining() == 0 {
            None
        } else {
            // SAFETY: `remaining() > 0` guarantees `self.ptr` is readable.
            Some(unsafe { *self.ptr })
        }
    }

    #[inline(always)]
    pub(crate) const fn peek_i32_le(&self) -> Option<i32> {
        if self.remaining() < 4 {
            None
        } else {
            // SAFETY: `remaining() >= 4` guarantees 4 readable bytes at `self.ptr`.
            Some(i32::from_le(unsafe {
                self.ptr.cast::<i32>().read_unaligned()
            }))
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn read_ptr(&mut self, length: usize) -> Result<*const u8, MemoryPackError> {
        if length > self.remaining() {
            return Err(err_eof());
        }

        let ptr = self.ptr;
        // SAFETY: `length <= self.remaining()` ensures `ptr..ptr + length` is in bounds.
        self.ptr = unsafe { ptr.add(length) };
        Ok(ptr)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn as_ptr(&self) -> *const u8 { self.ptr }

    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn advance_unchecked(&mut self, n: usize) {
        // SAFETY: caller guarantees `n <= self.remaining()`.
        self.ptr = unsafe { self.ptr.add(n) };
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn read_ptr_unchecked(&mut self, length: usize) -> *const u8 {
        let ptr = self.ptr;
        // SAFETY: caller guarantees `length <= self.remaining()`.
        self.ptr = unsafe { ptr.add(length) };
        ptr
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn cursor_pos(&self) -> usize { self.pos_usize() }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn finish_version_tolerant_field(
        &mut self,
        expected_len: usize,
        consumed: usize
    ) -> Result<(), MemoryPackError> {
        skip_vt_tail(&mut self.ptr, self.end, expected_len, consumed)
    }

    #[inline(always)]
    pub(crate) fn read_unmanaged_vec<T: MemoryPackUnmanaged>(
        &mut self,
        count: usize
    ) -> Result<Vec<T>, MemoryPackError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let elem_size = mem::size_of::<T>();
        if elem_size == 0 {
            // SAFETY: `T` is zero-sized and unmanaged (accepts any bit pattern).
            return Ok(vec![unsafe { mem::zeroed() }; count]);
        }
        let byte_count = count.checked_mul(elem_size).ok_or_else(err_eof)?;
        let src = self.read_ptr(byte_count)?;
        // SAFETY: `byte_count` is a non-zero multiple of `size_of::<T>()` (and `align_of::<T>()`)
        // and `byte_count <= self.remaining() <= isize::MAX as usize`.
        let layout = unsafe { Layout::from_size_align_unchecked(byte_count, mem::align_of::<T>()) };
        // SAFETY: `layout.size() > 0`.
        let dst = unsafe { alloc(layout) };
        if dst.is_null() {
            oom(layout);
        }
        // SAFETY: unmanaged types have no padding and accept any bit pattern; `src` has
        // `byte_count` readable bytes and `dst` is validly aligned for `count` items of `T`.
        unsafe {
            ptr::copy_nonoverlapping(src, dst, byte_count);
            Ok(Vec::from_raw_parts(dst.cast::<T>(), count, count))
        }
    }

    #[inline(always)]
    pub fn read_string(&mut self) -> Result<String, MemoryPackError> {
        // SAFETY: `self.ptr <= self.end` is maintained by `MemoryPackReader`.
        unsafe { read_string_from_cursor(&mut self.ptr, self.end) }
    }

    #[inline(always)]
    pub(crate) fn read_nullable_string(&mut self) -> Result<Option<String>, MemoryPackError> {
        let rem = self.remaining();
        if rem >= 8 {
            // SAFETY: `rem >= 8`.
            let marker = i32::from_le(unsafe { self.ptr.cast::<i32>().read_unaligned() });
            if marker < -1 {
                let byte_len = (!marker) as usize;
                if rem - 8 >= byte_len {
                    // SAFETY: `8 + byte_len <= rem`.
                    let src = unsafe { self.ptr.add(8) };
                    // SAFETY: `src + byte_len <= self.end`.
                    self.ptr = unsafe { src.add(byte_len) };
                    // SAFETY: `src..src + byte_len` is readable and `byte_len >= 1`.
                    return unsafe { read_utf8_owned_unchecked(src, byte_len) }.map(Some);
                }
                return Err(err_eof());
            }
        }

        read_nullable_string_slow_cursor(&mut self.ptr, self.end)
    }

    #[inline(always)]
    pub fn read_str(&mut self) -> Result<&'a str, MemoryPackError> {
        let rem = self.remaining();
        if rem >= 8 {
            // SAFETY: `rem >= 8`.
            let marker = i32::from_le(unsafe { self.ptr.cast::<i32>().read_unaligned() });
            if marker < -1 {
                let byte_len = (!marker) as usize;
                if rem - 8 >= byte_len {
                    // SAFETY: `8 + byte_len <= rem`.
                    let slice = unsafe { slice::from_raw_parts(self.ptr.add(8), byte_len) };
                    // SAFETY: `8 + byte_len <= rem`.
                    self.ptr = unsafe { self.ptr.add(8 + byte_len) };
                    return validate_utf8_fast_nonempty(slice);
                }
                return Err(err_eof());
            }
        }

        read_str_slow_cursor(&mut self.ptr, self.end)
    }

    #[inline(always)]
    pub(crate) fn read_nullable_str(&mut self) -> Result<Option<&'a str>, MemoryPackError> {
        let rem = self.remaining();
        if rem >= 8 {
            // SAFETY: `rem >= 8`.
            let marker = i32::from_le(unsafe { self.ptr.cast::<i32>().read_unaligned() });
            if marker < -1 {
                let byte_len = (!marker) as usize;
                if rem - 8 >= byte_len {
                    // SAFETY: `8 + byte_len <= rem`.
                    let slice = unsafe { slice::from_raw_parts(self.ptr.add(8), byte_len) };
                    // SAFETY: `8 + byte_len <= rem`.
                    self.ptr = unsafe { self.ptr.add(8 + byte_len) };
                    return validate_utf8_fast_nonempty(slice).map(Some);
                }
                return Err(err_eof());
            }
        }

        read_nullable_str_slow_cursor(&mut self.ptr, self.end)
    }

    #[inline(always)]
    pub fn read_bytes(&mut self, length: usize) -> Result<&'a [u8], MemoryPackError> {
        let ptr = self.read_ptr(length)?;
        // SAFETY: `read_ptr` verified `length <= remaining()` within `'a`.
        Ok(unsafe { slice::from_raw_parts(ptr, length) })
    }

    #[inline]
    pub fn read_bytes_vec(&mut self, length: usize) -> Result<Vec<u8>, MemoryPackError> {
        Ok(self.read_bytes(length)?.to_vec())
    }

    #[inline(always)]
    pub const fn read_fixed_bytes<const N: usize>(&mut self) -> Result<[u8; N], MemoryPackError> {
        if self.remaining() < N {
            return Err(err_eof());
        }

        // SAFETY: `remaining() >= N`.
        let buffer = unsafe { self.ptr.cast::<[u8; N]>().read_unaligned() };
        // SAFETY: `N <= remaining()`.
        self.ptr = unsafe { self.ptr.add(N) };
        Ok(buffer)
    }

    #[inline(always)]
    pub fn read_bool(&mut self) -> Result<bool, MemoryPackError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(err_invalid_bool(value))
        }
    }

    #[inline]
    pub(crate) fn read_bool_vec(&mut self, count: usize) -> Result<Vec<bool>, MemoryPackError> {
        let avail = count.min(self.remaining());
        // SAFETY: `avail <= self.remaining()`.
        let bytes = unsafe { slice::from_raw_parts(self.ptr, avail) };

        if !are_valid_bools(bytes) {
            return fail_invalid_bool(&mut self.ptr, bytes);
        }

        // SAFETY: `avail <= self.remaining()`.
        self.ptr = unsafe { self.ptr.add(avail) };
        if avail != count {
            return Err(err_eof());
        }

        let mut out = Vec::<bool>::with_capacity(count);
        // SAFETY: every byte in `bytes` was verified to be 0 or 1, matching `bool`'s representation.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out.as_mut_ptr().cast::<u8>(), count);
            out.set_len(count);
        }
        Ok(out)
    }

    #[inline(always)]
    pub fn read_i8(&mut self) -> Result<i8, MemoryPackError> { Ok(self.read_u8()? as i8) }

    #[inline(always)]
    pub const fn read_u8(&mut self) -> Result<u8, MemoryPackError> {
        if self.remaining() == 0 {
            return Err(err_eof());
        }

        // SAFETY: `remaining() > 0`.
        let value = unsafe { *self.ptr };
        // SAFETY: `remaining() > 0`.
        self.ptr = unsafe { self.ptr.add(1) };

        Ok(value)
    }

    #[inline(always)]
    pub fn read_i16(&mut self) -> Result<i16, MemoryPackError> {
        Ok(i16::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_u16(&mut self) -> Result<u16, MemoryPackError> {
        Ok(u16::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_i32(&mut self) -> Result<i32, MemoryPackError> {
        Ok(i32::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_u32(&mut self) -> Result<u32, MemoryPackError> {
        Ok(u32::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_i64(&mut self) -> Result<i64, MemoryPackError> {
        Ok(i64::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_u64(&mut self) -> Result<u64, MemoryPackError> {
        Ok(u64::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_f32(&mut self) -> Result<f32, MemoryPackError> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    #[inline(always)]
    pub fn read_f64(&mut self) -> Result<f64, MemoryPackError> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    #[inline(always)]
    pub fn read_i128(&mut self) -> Result<i128, MemoryPackError> {
        Ok(i128::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_u128(&mut self) -> Result<u128, MemoryPackError> {
        Ok(u128::from_le_bytes(self.read_fixed_bytes()?))
    }

    #[inline(always)]
    pub fn read_char(&mut self) -> Result<char, MemoryPackError> {
        let code_unit = self.read_u16()?;

        if !(0xD800..=0xDFFF).contains(&code_unit) {
            return char::from_u32(u32::from(code_unit)).ok_or(MemoryPackError::InvalidCodePoint);
        }

        Err(MemoryPackError::SurrogateCodeUnit)
    }

    #[inline(always)]
    pub const fn skip(&mut self, n: usize) -> Result<(), MemoryPackError> {
        if n > self.remaining() {
            return Err(err_eof());
        }

        // SAFETY: `n <= remaining()`.
        self.ptr = unsafe { self.ptr.add(n) };
        Ok(())
    }

    #[inline]
    pub const fn rewind(&mut self, n: usize) -> Result<(), MemoryPackError> {
        if n > self.pos_usize() {
            return Err(err_eof());
        }

        // SAFETY: `n <= self.pos_usize()`, so `self.ptr - n >= self.start`.
        self.ptr = unsafe { self.ptr.sub(n) };
        Ok(())
    }

    #[inline]
    pub const fn position(&self) -> u64 { self.pos_usize() as u64 }

    #[cold]
    #[inline(never)]
    fn read_utf16_string(&mut self, character_count: usize) -> Result<String, MemoryPackError> {
        let byte_count = character_count
            .checked_mul(size_of::<u16>())
            .ok_or_else(err_eof)?;
        let bytes = self.read_bytes(byte_count)?;
        let (units, _) = bytes.as_chunks::<{ size_of::<u16>() }>();

        if units
            .iter()
            .all(|&[lo, hi]| hi == 0 && lo.is_ascii())
        {
            let value = units.iter().map(|unit| unit[0]).collect();
            // SAFETY: every unit has `hi == 0` and `lo < 0x80`.
            return Ok(unsafe { String::from_utf8_unchecked(value) });
        }

        let capacity = character_count
            .saturating_mul(3)
            .min(isize::MAX as usize);
        char::decode_utf16(units.iter().copied().map(u16::from_le_bytes)).try_fold(
            String::with_capacity(capacity),
            |mut value, character| {
                value.push(character.map_err(|_| err_invalid_utf8())?);
                Ok(value)
            }
        )
    }
}

#[cold]
#[inline(never)]
fn call_cold_with_slice<'a, T>(
    ptr: &mut *const u8,
    end: *const u8,
    f: impl FnOnce(&mut MemoryPackReader<'a>) -> Result<T, MemoryPackError>
) -> Result<T, MemoryPackError> {
    let mut tmp = ManuallyDrop::new(MemoryPackReader {
        ptr: *ptr,
        end,
        start: *ptr,
        optional_state: None,
        _marker: PhantomData
    });
    let res = f(&mut tmp);
    *ptr = tmp.ptr;
    res
}

#[cold]
#[inline(never)]
const fn skip_vt_tail(
    ptr: &mut *const u8,
    end: *const u8,
    expected_len: usize,
    consumed: usize
) -> Result<(), MemoryPackError> {
    let Some(delta) = expected_len.checked_sub(consumed) else {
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
fn fail_invalid_bool(ptr: &mut *const u8, bytes: &[u8]) -> Result<Vec<bool>, MemoryPackError> {
    if let Some(index) = bytes.iter().position(|&byte| byte > 1) {
        // SAFETY: `index + 1 <= bytes.len()`.
        *ptr = unsafe { ptr.add(index + 1) };
        return Err(err_invalid_bool(bytes[index]));
    }
    Err(err_eof())
}

#[cold]
#[inline(never)]
fn oom(layout: Layout) -> ! { handle_alloc_error(layout) }

#[inline(always)]
unsafe fn alloc_nonempty_bytes(len: usize) -> *mut u8 {
    // SAFETY: caller guarantees `1 <= len <= isize::MAX as usize`.
    let layout = unsafe { Layout::from_size_align_unchecked(len, 1) };
    // SAFETY: `len >= 1` ensures non-zero size layout.
    let ptr = unsafe { alloc(layout) };
    if ptr.is_null() {
        oom(layout);
    }
    ptr
}

#[doc(hidden)]
#[inline(always)]
pub unsafe fn read_string_from_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<String, MemoryPackError> {
    // SAFETY: caller maintains `*ptr <= end`.
    let rem = unsafe { end.offset_from_unsigned(*ptr) };
    if rem >= 8 {
        // SAFETY: `rem >= 8`.
        let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
        if marker < -1 {
            let byte_len = (!marker) as usize;
            if rem - 8 >= byte_len {
                // SAFETY: `8 + byte_len <= rem`.
                let src = unsafe { ptr.add(8) };
                // SAFETY: `src + byte_len <= end`.
                *ptr = unsafe { src.add(byte_len) };
                // SAFETY: `src..src + byte_len` is readable and `byte_len >= 1`.
                return unsafe { read_utf8_owned_unchecked(src, byte_len) };
            }
            return Err(err_eof());
        }
    }

    read_string_slow_cursor(ptr, end)
}

#[cold]
#[inline(never)]
fn read_utf16_cursor(
    ptr: &mut *const u8,
    end: *const u8,
    character_count: usize
) -> Result<String, MemoryPackError> {
    let mut tmp = ManuallyDrop::new(MemoryPackReader {
        ptr: *ptr,
        end,
        start: *ptr,
        optional_state: None,
        _marker: PhantomData
    });
    let res = tmp.read_utf16_string(character_count);
    *ptr = tmp.ptr;
    res
}

#[cold]
#[inline(never)]
fn read_string_slow_cursor(ptr: &mut *const u8, end: *const u8) -> Result<String, MemoryPackError> {
    // SAFETY: invariant `*ptr <= end`.
    if unsafe { end.offset_from_unsigned(*ptr) } < 4 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
    if marker < -1 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    *ptr = unsafe { ptr.add(4) };
    if marker <= 0 {
        return Ok(String::new());
    }
    read_utf16_cursor(ptr, end, marker as usize)
}

#[cold]
#[inline(never)]
fn read_nullable_string_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<String>, MemoryPackError> {
    // SAFETY: invariant `*ptr <= end`.
    if unsafe { end.offset_from_unsigned(*ptr) } < 4 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
    if marker < -1 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    *ptr = unsafe { ptr.add(4) };
    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }
    if marker <= 0 {
        return Ok(Some(String::new()));
    }
    read_utf16_cursor(ptr, end, marker as usize).map(Some)
}

#[cold]
#[inline(never)]
const fn read_str_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<&'static str, MemoryPackError> {
    // SAFETY: invariant `*ptr <= end`.
    if unsafe { end.offset_from_unsigned(*ptr) } < 4 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
    if marker < -1 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    *ptr = unsafe { ptr.add(4) };
    read_non_utf8_str(marker)
}

#[cold]
#[inline(never)]
fn read_nullable_str_slow_cursor(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<Option<&'static str>, MemoryPackError> {
    // SAFETY: invariant `*ptr <= end`.
    if unsafe { end.offset_from_unsigned(*ptr) } < 4 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    let marker = i32::from_le(unsafe { (*ptr).cast::<i32>().read_unaligned() });
    if marker < -1 {
        return Err(err_eof());
    }
    // SAFETY: at least 4 bytes remain.
    *ptr = unsafe { ptr.add(4) };
    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }
    read_non_utf8_str(marker).map(Some)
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
    let consumed = (reader.as_ptr() as usize).wrapping_sub(start as usize);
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

#[cold]
#[inline(never)]
const fn read_non_utf8_str(marker: i32) -> Result<&'static str, MemoryPackError> {
    if marker == NULL_COLLECTION_LENGTH || marker == 0 {
        return Ok("");
    }

    Err(err_utf16_zero_copy())
}

#[inline(always)]
pub fn are_valid_bools(bytes: &[u8]) -> bool {
    let (blocks, tail) = bytes.as_chunks::<256>();
    !blocks
        .iter()
        .any(|block| block.iter().fold(0, |bits, &b| bits | b) > 1)
        && tail.iter().fold(0, |bits, &b| bits | b) <= 1
}

#[inline(always)]
unsafe fn read_utf8_owned_short(src: *const u8, byte_len: usize) -> Result<String, MemoryPackError> {
    let (w0, w1, ascii_ok) = if byte_len >= 8 {
        // SAFETY: `8 <= byte_len <= 16` and `src..src + byte_len` is readable.
        let (first, last) = unsafe {
            (
                src.cast::<u64>().read_unaligned(),
                src.add(byte_len - 8).cast::<u64>().read_unaligned()
            )
        };
        (first, last, ((first | last) & 0x8080_8080_8080_8080) == 0)
    } else if byte_len >= 4 {
        // SAFETY: `4 <= byte_len <= 7` and `src..src + byte_len` is readable.
        let (first, last) = unsafe {
            (
                u64::from(src.cast::<u32>().read_unaligned()),
                u64::from(src.add(byte_len - 4).cast::<u32>().read_unaligned())
            )
        };
        (first, last, ((first | last) & 0x8080_8080) == 0)
    } else {
        // SAFETY: `1 <= byte_len <= 3` and `src..src + byte_len` is readable.
        let (b0, b1, b2) = unsafe { (*src, *src.add(byte_len >> 1), *src.add(byte_len - 1)) };
        let packed = u64::from(b0) | (u64::from(b1) << 8) | (u64::from(b2) << 16);
        (packed, 0, (b0 | b1 | b2) < 0x80)
    };

    if !ascii_ok {
        return read_non_ascii_utf8_string(src, byte_len);
    }

    // SAFETY: `1 <= byte_len <= 16`.
    let dst = unsafe { alloc_nonempty_bytes(byte_len) };
    if byte_len >= 8 {
        // SAFETY: `dst` has `byte_len` writable bytes (8..=16).
        unsafe {
            dst.cast::<u64>().write_unaligned(w0);
            dst.add(byte_len - 8).cast::<u64>().write_unaligned(w1);
        }
    } else if byte_len >= 4 {
        // SAFETY: `dst` has `byte_len` writable bytes (4..=7).
        unsafe {
            dst.cast::<u32>().write_unaligned(w0 as u32);
            dst.add(byte_len - 4)
                .cast::<u32>()
                .write_unaligned(w1 as u32);
        }
    } else {
        // SAFETY: `dst` has `byte_len` writable bytes (1..=3).
        unsafe {
            *dst = w0 as u8;
            *dst.add(byte_len >> 1) = (w0 >> 8) as u8;
            *dst.add(byte_len - 1) = (w0 >> 16) as u8;
        }
    }

    // SAFETY: `dst` was allocated with align 1 and capacity `byte_len`, and all bytes are ASCII.
    Ok(unsafe { String::from_raw_parts(dst, byte_len, byte_len) })
}

#[inline(never)]
fn read_utf8_owned_long(src: *const u8, byte_len: usize) -> Result<String, MemoryPackError> {
    // SAFETY: caller guarantees `16 < byte_len <= isize::MAX as usize`.
    let dst = unsafe { alloc_nonempty_bytes(byte_len) };
    // SAFETY: `src..src + byte_len` and `dst..dst + byte_len` are valid non-overlapping ranges.
    let is_ascii = unsafe { copy_and_check_ascii(src, dst, byte_len) };
    // SAFETY: `dst` was allocated with align 1 and capacity `byte_len`, and all bytes are initialized.
    let buf = unsafe { Vec::from_raw_parts(dst, byte_len, byte_len) };
    if is_ascii {
        // SAFETY: `copy_and_check_ascii` returned `true` (all bytes < 0x80).
        return Ok(unsafe { String::from_utf8_unchecked(buf) });
    }
    finish_non_ascii_owned(buf)
}

#[inline(always)]
pub(crate) unsafe fn read_utf8_owned_unchecked(
    src: *const u8,
    byte_len: usize
) -> Result<String, MemoryPackError> {
    if byte_len <= 16 {
        // SAFETY: caller guarantees `1 <= byte_len <= 16` and `src..src + byte_len` is readable.
        unsafe { read_utf8_owned_short(src, byte_len) }
    } else {
        read_utf8_owned_long(src, byte_len)
    }
}

#[cold]
#[inline(never)]
fn finish_non_ascii_owned(buf: Vec<u8>) -> Result<String, MemoryPackError> {
    basic::from_utf8(&buf).map_err(|_| err_invalid_utf8())?;
    // SAFETY: `basic::from_utf8(&buf)` succeeded.
    Ok(unsafe { String::from_utf8_unchecked(buf) })
}

#[cold]
#[inline(never)]
fn read_non_ascii_utf8_string(src: *const u8, byte_len: usize) -> Result<String, MemoryPackError> {
    // SAFETY: caller verified `src..src + byte_len` is readable.
    let slice = unsafe { slice::from_raw_parts(src, byte_len) };
    basic::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| err_invalid_utf8())
}
