use std::borrow::Cow;
use std::slice;

use crate::error::MemoryPackError;
use crate::io::ascii::validate_utf8_fast_nonempty;
use crate::io::helpers::{TRUSTED_FAST_PATH, TrustedFastPath};
use crate::reader::{
    MemoryPackReader,
    deserialize_vt_slot_slow,
    read_string_from_cursor,
    read_utf8_owned_unchecked
};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, UTF8_STRING_HEADER_SIZE};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

impl MemoryPackSerialize for String {
    const IS_UTF8_STRING: bool = true;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved `self.serialized_size_hint()` bytes at `dst`.
        unsafe { MemoryPackWriter::write_utf8_string_unchecked(dst, self) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_string(self)
    }

    #[inline(always)]
    fn serialized_size_hint(&self) -> usize {
        if self.is_empty() { COLLECTION_HEADER_SIZE } else { UTF8_STRING_HEADER_SIZE + self.len() }
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        writer.write_string_option(value.map(Self::as_str))
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }
}

impl<'de> MemoryPackDeserialize<'de> for String {
    const IS_UTF8_STRING_DESER: bool = true;
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;
    const USES_OPTIONAL_STATE: bool = false;

    #[inline(always)]
    unsafe fn read_string_cursor(
        ptr: &mut *const u8,
        end: *const u8
    ) -> Result<Self, MemoryPackError> {
        // SAFETY: caller upholds `*ptr <= end`.
        unsafe { read_string_from_cursor(ptr, end) }
    }

    #[inline(always)]
    fn deserialize_vt_slot(
        reader: &mut MemoryPackReader<'de>,
        expected_len: usize
    ) -> Result<Self, MemoryPackError> {
        if expected_len >= 9 && reader.remaining_len() >= expected_len {
            let byte_len = expected_len - 8;
            // SAFETY: `reader.remaining_len() >= expected_len >= 9`.
            let marker = i32::from_le(unsafe { reader.as_ptr().cast::<i32>().read_unaligned() });

            if marker == !(byte_len as i32) {
                // SAFETY: `reader.remaining_len() >= expected_len == 8 +
                // byte_len`.
                let src = unsafe { reader.read_ptr_unchecked(expected_len).add(8) };

                // SAFETY: `1 <= byte_len` and `src..src + byte_len` is
                // readable.
                return unsafe { read_utf8_owned_unchecked(src, byte_len) };
            }
        }
        deserialize_vt_slot_slow::<Self>(reader, expected_len)
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        reader.read_string()
    }

    #[inline(always)]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        reader.read_nullable_string()
    }
}

impl MemoryPackSerialize for &str {
    const IS_UTF8_STRING: bool = true;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved `self.serialized_size_hint()` bytes at `dst`.
        unsafe { MemoryPackWriter::write_utf8_string_unchecked(dst, self) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_string(self)
    }

    #[inline(always)]
    fn serialized_size_hint(&self) -> usize {
        if self.is_empty() { COLLECTION_HEADER_SIZE } else { UTF8_STRING_HEADER_SIZE + self.len() }
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        writer.write_string_option(value.copied())
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }
}

impl<'de: 'value, 'value> MemoryPackDeserialize<'de> for &'value str {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = false;

    #[inline(always)]
    fn deserialize_vt_slot(
        reader: &mut MemoryPackReader<'de>,
        expected_len: usize
    ) -> Result<Self, MemoryPackError> {
        if expected_len >= 9 && reader.remaining_len() >= expected_len {
            let byte_len = expected_len - 8;
            // SAFETY: `reader.remaining_len() >= expected_len >= 9`.
            let marker = i32::from_le(unsafe { reader.as_ptr().cast::<i32>().read_unaligned() });

            if marker == !(byte_len as i32) {
                // SAFETY: `reader.remaining_len() >= expected_len == 8 +
                // byte_len`.
                let src = unsafe { reader.read_ptr_unchecked(expected_len).add(8) };

                // SAFETY: `src..src + byte_len` stays within `'de` (`'de:
                // 'value`).
                return validate_utf8_fast_nonempty(unsafe {
                    slice::from_raw_parts(src, byte_len)
                });
            }
        }
        deserialize_vt_slot_slow::<Self>(reader, expected_len)
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        reader.read_str()
    }

    #[inline(always)]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        reader.read_nullable_str()
    }
}

impl MemoryPackSerialize for Cow<'_, str> {
    const IS_UTF8_STRING: bool = true;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved `self.serialized_size_hint()` bytes at `dst`.
        unsafe { MemoryPackWriter::write_utf8_string_unchecked(dst, self) }
    }

    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_string(self)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { self.as_ref().serialized_size_hint() }
}

impl<'de> MemoryPackDeserialize<'de> for Cow<'_, str> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = false;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        Ok(Cow::Owned(reader.read_string()?))
    }
}
