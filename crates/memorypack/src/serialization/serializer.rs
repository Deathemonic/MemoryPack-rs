use std::cell::RefCell;
use std::mem;

use crate::arena::{MemoryPackArena, MemoryPackDeserializeIn};
use crate::error::MemoryPackError;
use crate::io::helpers::{ser_fixed_size, ser_supports_direct_utf8};
use crate::options::{MemoryPackSerializerOptions, StringEncoding};
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

const DEFAULT_BUFFER_CAPACITY: usize = 64;
const MAX_TLS_SCRATCH_CAPACITY: usize = 64 * 1024;

thread_local! {
    static TLS_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub struct MemoryPackSerializer;

struct ScratchWriterGuard<'a> {
    slot: &'a RefCell<Vec<u8>>,
    writer: MemoryPackWriter
}

impl MemoryPackSerializer {
    #[inline]
    pub fn serialize<T: MemoryPackSerialize>(value: &T) -> Result<Vec<u8>, MemoryPackError> {
        Self::serialize_with_options(value, &MemoryPackSerializerOptions::UTF8)
    }

    #[inline]
    pub fn serialize_with_options<T: MemoryPackSerialize>(
        value: &T,
        options: &MemoryPackSerializerOptions
    ) -> Result<Vec<u8>, MemoryPackError> {
        if let Some(size) = ser_fixed_size::<T>() {
            return Ok(Self::serialize_fixed(value, size));
        }

        if ser_supports_direct_utf8::<T>()
            && T::HAS_FAST_SIZE_HINT
            && options.string_encoding == StringEncoding::Utf8
        {
            return Ok(Self::serialize_direct_utf8(value));
        }

        if !T::HAS_FAST_SIZE_HINT && options.string_encoding == StringEncoding::Utf8 {
            return Self::serialize_with_scratch(value, options);
        }

        Self::serialize_allocating(value, options)
    }

    #[inline]
    pub fn serialize_to<T: MemoryPackSerialize>(
        value: &T,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        value.serialize(writer)
    }

    #[inline]
    pub fn deserialize<'de, T: MemoryPackDeserialize<'de>>(
        data: &'de [u8]
    ) -> Result<T, MemoryPackError> {
        T::deserialize_slice(data)
    }

    #[inline]
    pub fn deserialize_from<'de, T: MemoryPackDeserialize<'de>>(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<T, MemoryPackError> {
        T::deserialize(reader)
    }

    #[inline]
    pub fn deserialize_in<
        'arena,
        T: MemoryPackDeserializeIn<'arena, Arena>,
        Arena: MemoryPackArena + ?Sized
    >(
        data: &[u8],
        arena: &'arena Arena
    ) -> Result<T, MemoryPackError> {
        T::deserialize_in_slice(data, arena)
    }

    #[inline(always)]
    fn serialize_fixed<T: MemoryPackSerialize>(value: &T, size: usize) -> Vec<u8> {
        let mut buffer = Vec::with_capacity(size);

        // SAFETY: `buffer` has capacity `size` and `write_fixed_unchecked`
        // initializes all `size` bytes.
        unsafe {
            value.write_fixed_unchecked(buffer.as_mut_ptr());
            buffer.set_len(size);
        }

        buffer
    }

    #[inline(always)]
    fn serialize_direct_utf8<T: MemoryPackSerialize>(value: &T) -> Vec<u8> {
        let size = value.serialized_size_hint();
        let mut buffer = Vec::with_capacity(size);
        // SAFETY: `buffer` has capacity `size` and `write_to_ptr_utf8`
        // initializes all `size` bytes.
        unsafe {
            value.write_to_ptr_utf8(buffer.as_mut_ptr());
            buffer.set_len(size);
        }

        buffer
    }

    #[inline(always)]
    fn serialize_with_scratch<T: MemoryPackSerialize>(
        value: &T,
        options: &MemoryPackSerializerOptions
    ) -> Result<Vec<u8>, MemoryPackError> {
        TLS_SCRATCH.with(|slot| {
            let Some(mut guard) = ScratchWriterGuard::acquire(slot, *options) else {
                return Self::serialize_allocating(value, options);
            };

            value.serialize(&mut guard.writer)?;

            Ok(guard.writer.as_bytes().to_vec())
        })
    }

    #[cold]
    #[inline(never)]
    fn serialize_allocating<T: MemoryPackSerialize>(
        value: &T,
        options: &MemoryPackSerializerOptions
    ) -> Result<Vec<u8>, MemoryPackError> {
        let hint = value.serialized_size_hint();
        let capacity = if hint == 0 {
            DEFAULT_BUFFER_CAPACITY
        } else if options.string_encoding == StringEncoding::Utf16 {
            hint.max(DEFAULT_BUFFER_CAPACITY)
        } else {
            hint
        };

        let mut writer = MemoryPackWriter::with_capacity_and_options(capacity, *options);

        value.serialize(&mut writer)?;

        Ok(writer.into_bytes())
    }
}

impl<'a> ScratchWriterGuard<'a> {
    #[inline]
    fn acquire(slot: &'a RefCell<Vec<u8>>, options: MemoryPackSerializerOptions) -> Option<Self> {
        let mut buf = mem::take(&mut *slot.try_borrow_mut().ok()?);
        buf.clear();
        let mut writer = MemoryPackWriter::with_capacity_and_options(0, options);
        writer.buffer = buf;

        Some(Self { slot, writer })
    }
}

impl Drop for ScratchWriterGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        let mut buf = mem::take(&mut self.writer.buffer);

        if buf.capacity() > MAX_TLS_SCRATCH_CAPACITY {
            return;
        }

        buf.clear();

        if let Ok(mut cell) = self.slot.try_borrow_mut() {
            *cell = buf;
        }
    }
}
