use std::{mem, ptr};

use simd_utf16_len::utf16_len;

use super::ascii::{copy_and_check_ascii, utf16_len_cold};
use super::helpers::{ser_fixed_size, ser_supports_direct_utf8};
use super::unmanaged::MemoryPackUnmanaged;
use crate::error::MemoryPackError;
use crate::options::{MemoryPackSerializerOptions, StringEncoding};
use crate::serialization::format::{
    NULL_COLLECTION_LENGTH,
    OBJECT_REFERENCE_HEADER,
    UTF8_STRING_HEADER_SIZE
};
use crate::state::MemoryPackWriterOptionalState;
use crate::traits::MemoryPackSerialize;
use crate::varint;

macro_rules! write_signed_ints {
    ($($name:ident: $ty:ty => $unsigned:ident: $uty:ty),+ $(,)?) => {
        $(
            #[inline(always)]
            pub fn $name(&mut self, value: $ty) -> Result<(), MemoryPackError> {
                self.$unsigned(value as $uty)
            }
        )+
    };
}

macro_rules! write_le_ints {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        $(
            #[inline(always)]
            pub fn $name(&mut self, value: $ty) -> Result<(), MemoryPackError> {
                let dst = self.reserve_uninit(size_of::<$ty>());
                // SAFETY: `size_of::<$ty>()` bytes are reserved at `dst`.
                unsafe {
                    dst.cast::<$ty>().write_unaligned(value.to_le());
                    self.advance_len(size_of::<$ty>());
                }
                Ok(())
            }
        )+
    };
}

#[derive(Default)]
pub struct MemoryPackWriter {
    pub buffer: Vec<u8>,
    pub optional_state: Option<MemoryPackWriterOptionalState>,
    options: MemoryPackSerializerOptions
}

impl MemoryPackWriter {
    write_signed_ints!(
        write_i8: i8 => write_u8: u8,
        write_i16: i16 => write_u16: u16,
        write_i32: i32 => write_u32: u32,
        write_i64: i64 => write_u64: u64,
        write_i128: i128 => write_u128: u128
    );

    write_le_ints!(write_u16: u16, write_u32: u32, write_u64: u64, write_u128: u128);

    pub const fn new() -> Self {
        Self {
            buffer: Vec::new(),
            optional_state: None,
            options: MemoryPackSerializerOptions::UTF8
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buffer: Vec::with_capacity(capacity),
            optional_state: None,
            options: MemoryPackSerializerOptions::UTF8
        }
    }

    pub fn with_capacity_and_options(
        capacity: usize,
        options: MemoryPackSerializerOptions
    ) -> Self {
        Self {
            buffer: Vec::with_capacity(capacity),
            optional_state: None,
            options
        }
    }

    pub fn new_with_state() -> Self {
        Self {
            buffer: Vec::new(),
            optional_state: Some(MemoryPackWriterOptionalState::new()),
            options: MemoryPackSerializerOptions::UTF8
        }
    }

    pub fn new_with_options(options: MemoryPackSerializerOptions) -> Self {
        Self::with_capacity_and_options(0, options)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn reserve_uninit(&mut self, additional: usize) -> *mut u8 {
        self.ensure_capacity(additional);
        // SAFETY: `len <= capacity`.
        unsafe { self.buffer.as_mut_ptr().add(self.buffer.len()) }
    }

    /// # Safety
    /// The next `n` bytes of spare capacity must be initialized.
    #[doc(hidden)]
    #[inline(always)]
    pub unsafe fn advance_len(&mut self, n: usize) {
        // SAFETY: caller guarantees `n` bytes past `len` were initialized and
        // fit in capacity.
        unsafe {
            self.buffer.set_len(self.buffer.len() + n);
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn is_utf8(&self) -> bool {
        matches!(self.options.string_encoding, StringEncoding::Utf8)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn write_union_variant_short<T: MemoryPackSerialize>(
        &mut self,
        tag: u8,
        inner: &T
    ) -> Result<(), MemoryPackError> {
        if let Some(size) = ser_fixed_size::<T>() {
            self.write_union_fixed(tag, inner, size);
            return Ok(());
        }

        if ser_supports_direct_utf8::<T>() && T::HAS_FAST_SIZE_HINT && self.is_utf8() {
            self.write_union_direct_utf8(tag, inner);
            return Ok(());
        }

        self.write_u8(tag)?;

        inner.serialize(self)
    }

    /// # Safety
    /// `dst` must be writable for 4 bytes when `value` is empty, or
    /// `8 + value.len()` non-overlapping bytes otherwise.
    #[doc(hidden)]
    #[inline(always)]
    pub unsafe fn write_utf8_string_unchecked(dst: *mut u8, value: &str) -> *mut u8 {
        let len = value.len();

        if len == 0 {
            // SAFETY: caller reserved at least 4 bytes for empty string.
            return unsafe { write_empty_utf8(dst) };
        }
        // SAFETY: `len >= 1` and caller reserved at least `8 + len`
        // non-overlapping bytes.
        unsafe {
            match len {
                1..=3 => write_utf8_len_1_to_3(dst, value),
                4..=7 => write_utf8_len_4_to_7(dst, value),
                8..=16 => write_utf8_len_8_to_16(dst, value),
                _ => write_utf8_len_long(dst, value)
            }
        }
    }

    #[doc(hidden)]
    #[inline]
    pub fn write_unmanaged_slice<T: MemoryPackUnmanaged>(&mut self, values: &[T]) {
        let byte_length = mem::size_of_val(values);
        let dst = self.reserve_uninit(byte_length);
        // SAFETY: unmanaged types contain initialized bytes without padding.
        unsafe {
            ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), dst, byte_length);
            self.advance_len(byte_length);
        }
    }

    #[doc(hidden)]
    #[inline]
    pub fn write_unmanaged_slice_with_header<T: MemoryPackUnmanaged>(&mut self, values: &[T]) {
        let byte_length = mem::size_of_val(values);
        let total = 4 + byte_length;
        let dst = self.reserve_uninit(total);
        // SAFETY: `dst` has `total` bytes reserved; unmanaged types have no
        // padding.
        unsafe {
            dst.cast::<i32>().write_unaligned((values.len() as i32).to_le());
            ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), dst.add(4), byte_length);
            self.advance_len(total);
        }
    }

    pub const fn options(&self) -> MemoryPackSerializerOptions { self.options }

    #[inline]
    pub const fn len(&self) -> usize { self.buffer.len() }

    #[inline]
    pub const fn is_empty(&self) -> bool { self.buffer.is_empty() }

    #[inline(always)]
    pub fn write_string(&mut self, value: &str) -> Result<(), MemoryPackError> {
        if !self.is_utf8() {
            return self.write_utf16_string(value);
        }
        if value.is_empty() {
            return self.write_i32(0);
        }

        let needed = UTF8_STRING_HEADER_SIZE + value.len();
        let dst = self.reserve_uninit(needed);
        // SAFETY: `needed == 8 + value.len()` bytes are reserved at `dst`.
        unsafe {
            Self::write_utf8_string_unchecked(dst, value);
            self.advance_len(needed);
        }

        Ok(())
    }

    #[inline]
    pub fn write_string_option(&mut self, value: Option<&str>) -> Result<(), MemoryPackError> {
        match value {
            Some(s) => self.write_string(s),
            None => self.write_i32(NULL_COLLECTION_LENGTH)
        }
    }

    #[inline(always)]
    pub fn write_u8(&mut self, value: u8) -> Result<(), MemoryPackError> {
        let dst = self.reserve_uninit(1);
        // SAFETY: 1 byte reserved at `dst`.
        unsafe {
            *dst = value;
            self.advance_len(1);
        }

        Ok(())
    }

    #[inline(always)]
    pub fn write_bool(&mut self, value: bool) -> Result<(), MemoryPackError> {
        self.write_u8(u8::from(value))
    }

    #[inline(always)]
    pub fn write_f32(&mut self, value: f32) -> Result<(), MemoryPackError> {
        self.write_u32(value.to_bits())
    }

    #[inline(always)]
    pub fn write_f64(&mut self, value: f64) -> Result<(), MemoryPackError> {
        self.write_u64(value.to_bits())
    }

    #[inline(always)]
    pub fn write_char(&mut self, value: char) -> Result<(), MemoryPackError> {
        let code_unit =
            u16::try_from(u32::from(value)).map_err(|_| MemoryPackError::InvalidCodePoint)?;

        self.write_u16(code_unit)
    }

    #[inline]
    pub fn into_bytes(self) -> Vec<u8> { self.buffer }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] { &self.buffer }

    #[inline]
    pub fn reset(&mut self) {
        self.buffer.clear();

        if let Some(state) = &mut self.optional_state {
            state.reset();
        }
    }

    pub fn write_object_reference_id(&mut self, reference_id: u32) -> Result<(), MemoryPackError> {
        self.write_u8(OBJECT_REFERENCE_HEADER)?;
        varint::write_varint(self, i64::from(reference_id))?;
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn grow_cold(&mut self, additional: usize) { self.buffer.reserve(additional); }

    #[inline(always)]
    fn ensure_capacity(&mut self, additional: usize) {
        if self.buffer.capacity() - self.buffer.len() < additional {
            self.grow_cold(additional);
        }
    }

    #[inline(always)]
    fn write_union_fixed<T: MemoryPackSerialize>(&mut self, tag: u8, inner: &T, size: usize) {
        let dst = self.reserve_uninit(1 + size);
        // SAFETY: `1 + size` bytes reserved at `dst`.
        unsafe {
            *dst = tag;
            inner.write_fixed_unchecked(dst.add(1));
            self.advance_len(1 + size);
        }
    }

    #[inline(always)]
    fn write_union_direct_utf8<T: MemoryPackSerialize>(&mut self, tag: u8, inner: &T) {
        let total = 1 + inner.serialized_size_hint();
        let dst = self.reserve_uninit(total);
        // SAFETY: `total` bytes reserved at `dst`.
        unsafe {
            *dst = tag;
            inner.write_to_ptr_utf8(dst.add(1));
            self.advance_len(total);
        }
    }

    #[cold]
    #[inline(never)]
    fn write_utf16_string(&mut self, value: &str) -> Result<(), MemoryPackError> {
        if value.is_empty() {
            return self.write_i32(0);
        }

        let start = self.buffer.len();
        let dst = self.reserve_uninit(4 + value.len() * 2);
        // SAFETY: `4 + value.len() * 2` bytes are reserved at `dst`.
        let units = unsafe { write_utf16_units(dst.add(4), value) };
        // SAFETY: `dst` has `4 + units * 2` initialized bytes starting at
        // `start`.
        unsafe {
            dst.cast::<i32>().write_unaligned((units as i32).to_le());
            self.buffer.set_len(start + 4 + units * 2);
        }

        Ok(())
    }
}

/// # Safety
/// `dst` must be writable for at least 4 bytes.
#[inline(always)]
const unsafe fn write_empty_utf8(dst: *mut u8) -> *mut u8 {
    // SAFETY: caller reserved at least 4 bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned(0_i32.to_le());
        dst.add(4)
    }
}

/// # Safety
/// `1 <= value.len() <= 3` and `dst` must be writable for `8 + value.len()`
/// non-overlapping bytes.
#[inline(always)]
unsafe fn write_utf8_len_1_to_3(dst: *mut u8, value: &str) -> *mut u8 {
    let (src, len) = (value.as_ptr(), value.len());
    // SAFETY: `len` is 1..=3 and caller reserved at least `8 + len` bytes.
    unsafe {
        let (b0, b1, b2) = (*src, *src.add(len >> 1), *src.add(len - 1));

        if (b0 | b1 | b2) >= 0x80 {
            return write_non_ascii_utf8_unchecked(dst, value);
        }

        write_utf8_header(dst, len, len);
        let payload = dst.add(8);
        *payload = b0;
        *payload.add(len >> 1) = b1;
        *payload.add(len - 1) = b2;

        payload.add(len)
    }
}

/// # Safety
/// `4 <= value.len() <= 7` and `dst` must be writable for `8 + value.len()`
/// non-overlapping bytes.
#[inline(always)]
unsafe fn write_utf8_len_4_to_7(dst: *mut u8, value: &str) -> *mut u8 {
    let (src, len) = (value.as_ptr(), value.len());
    // SAFETY: `len` is 4..=7 and caller reserved at least `8 + len` bytes.
    unsafe {
        let first = src.cast::<u32>().read_unaligned();
        let last = src.add(len - 4).cast::<u32>().read_unaligned();

        if ((first | last) & 0x8080_8080) != 0 {
            return write_non_ascii_utf8_unchecked(dst, value);
        }

        write_utf8_header(dst, len, len);
        let payload = dst.add(8);
        payload.cast::<u32>().write_unaligned(first);
        payload.add(len - 4).cast::<u32>().write_unaligned(last);

        payload.add(len)
    }
}

/// # Safety
/// `8 <= value.len() <= 16` and `dst` must be writable for `8 + value.len()`
/// non-overlapping bytes.
#[inline(always)]
unsafe fn write_utf8_len_8_to_16(dst: *mut u8, value: &str) -> *mut u8 {
    let (src, len) = (value.as_ptr(), value.len());
    // SAFETY: `len` is 8..=16 and caller reserved at least `8 + len` bytes.
    unsafe {
        let first = src.cast::<u64>().read_unaligned();
        let last = src.add(len - 8).cast::<u64>().read_unaligned();

        if ((first | last) & 0x8080_8080_8080_8080) != 0 {
            return write_non_ascii_utf8_unchecked(dst, value);
        }

        write_utf8_header(dst, len, len);
        let payload = dst.add(8);
        payload.cast::<u64>().write_unaligned(first);
        payload.add(len - 8).cast::<u64>().write_unaligned(last);

        payload.add(len)
    }
}

/// # Safety
/// `value.len() > 16` and `dst` must be writable for `8 + value.len()`
/// non-overlapping bytes.
#[inline(always)]
unsafe fn write_utf8_len_long(dst: *mut u8, value: &str) -> *mut u8 {
    let len = value.len();
    // SAFETY: caller reserved at least `8 + len` non-overlapping bytes at
    // `dst`.
    unsafe {
        let payload = dst.add(8);

        let utf16_length = if copy_and_check_ascii(value.as_ptr(), payload, len) {
            len
        } else {
            utf16_len_cold(value, 0)
        };
        write_utf8_header(dst, len, utf16_length);

        payload.add(len)
    }
}

/// # Safety
/// `dst` must be writable for at least 8 bytes.
#[inline(always)]
const unsafe fn write_utf8_header(dst: *mut u8, byte_len: usize, utf16_len: usize) {
    #[cfg(target_endian = "little")]
    // SAFETY: caller reserved at least 8 bytes at `dst`.
    unsafe {
        let negated = !(byte_len as u32);
        let packed = ((utf16_len as u64) << 32) | negated as u64;
        dst.cast::<u64>().write_unaligned(packed);
    }

    #[cfg(not(target_endian = "little"))]
    // SAFETY: caller reserved at least 8 bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((!(byte_len as i32)).to_le());
        dst.add(4).cast::<i32>().write_unaligned((utf16_len as i32).to_le());
    }
}

/// # Safety
/// `dst` must be writable for `8 + value.len()` non-overlapping bytes.
#[cold]
#[inline(never)]
unsafe fn write_non_ascii_utf8_unchecked(dst: *mut u8, value: &str) -> *mut u8 {
    let len = value.len();
    let utf16_length = utf16_len(value);
    // SAFETY: caller reserved `8 + len` bytes at `dst`.
    unsafe {
        write_utf8_header(dst, len, utf16_length);
        let payload = dst.add(8);
        ptr::copy_nonoverlapping(value.as_ptr(), payload, len);

        payload.add(len)
    }
}

/// # Safety
/// `dst` must be writable for `value.len() * 2` bytes.
#[inline(always)]
unsafe fn write_utf16_units(dst: *mut u8, value: &str) -> usize {
    let mut units = 0_usize;

    for unit in value.encode_utf16() {
        // SAFETY: every UTF-8 byte produces at most one UTF-16 code unit.
        unsafe {
            dst.add(units * 2).cast::<u16>().write_unaligned(unit.to_le());
        }
        units += 1;
    }

    units
}
