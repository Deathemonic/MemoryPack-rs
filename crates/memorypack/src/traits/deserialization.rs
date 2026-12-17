use std::mem::ManuallyDrop;

use crate::error::MemoryPackError;
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::NULL_OBJECT_HEADER;

struct SetLenOnDrop<'a, T> {
    vec: &'a mut Vec<T>,
    len: usize
}

impl<T> Drop for SetLenOnDrop<'_, T> {
    fn drop(&mut self) {
        // SAFETY: elements `0..self.len` have been initialized.
        unsafe { self.vec.set_len(self.len); }
    }
}

pub trait MemoryPackDeserialize<'de>: Sized {
    #[doc(hidden)]
    const FIXED_SIZE: Option<usize> = None;

    #[doc(hidden)]
    const REGULAR_FIXED_BODY_SIZE: Option<usize> = None;

    #[doc(hidden)]
    const NULLABLE_FIXED_SIZE: Option<usize> = None;

    #[doc(hidden)]
    const MIN_WIRE_SIZE: usize = 0;

    #[doc(hidden)]
    const USES_OPTIONAL_STATE: bool = true;

    #[doc(hidden)]
    const IS_UTF8_STRING_DESER: bool = false;

    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError>;

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn read_string_cursor(
        _ptr: &mut *const u8,
        _end: *const u8
    ) -> Result<Self, MemoryPackError> {
        debug_assert!(false, "read_string_cursor called when IS_UTF8_STRING_DESER is false");
        Err(err_eof())
    }

    #[doc(hidden)]
    #[inline(always)]
    fn deserialize_vt_slot(
        reader: &mut MemoryPackReader<'de>,
        expected_len: usize
    ) -> Result<Self, MemoryPackError> {
        let start = reader.as_ptr();
        let value = Self::deserialize(reader)?;
        let consumed = (reader.as_ptr() as usize).wrapping_sub(start as usize);
        if consumed != expected_len {
            reader.finish_version_tolerant_field(expected_len, consumed)?;
        }
        Ok(value)
    }

    #[doc(hidden)]
    #[inline(always)]
    fn deserialize_slice(data: &'de [u8]) -> Result<Self, MemoryPackError> {
        if let Some(size) = Self::FIXED_SIZE {
            if data.len() < size {
                return Err(err_eof());
            }
            // SAFETY: `data.len() >= size`.
            return unsafe { Self::read_fixed_unchecked(data.as_ptr()) };
        }

        if Self::USES_OPTIONAL_STATE {
            let mut reader = MemoryPackReader::new(data);
            Self::deserialize(&mut reader)
        } else {
            let mut reader = ManuallyDrop::new(MemoryPackReader::new(data));
            Self::deserialize(&mut reader)
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn read_fixed_unchecked(_src: *const u8) -> Result<Self, MemoryPackError> {
        debug_assert!(false, "read_fixed_unchecked called when FIXED_SIZE is None");
        Err(err_eof())
    }

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn read_nullable_fixed_unchecked(
        _src: *const u8
    ) -> Result<Option<Self>, MemoryPackError> {
        debug_assert!(
            false,
            "read_nullable_fixed_unchecked called when NULLABLE_FIXED_SIZE is None"
        );
        Err(err_eof())
    }

    #[doc(hidden)]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        let marker = reader.read_u8()?;

        if marker == NULL_OBJECT_HEADER {
            Ok(None)
        } else {
            reader.rewind(1)?;
            Ok(Some(Self::deserialize(reader)?))
        }
    }

    #[doc(hidden)]
    #[inline]
    fn deserialize_many(
        reader: &mut MemoryPackReader<'de>,
        count: usize
    ) -> Result<Vec<Self>, MemoryPackError> {
        if let Some(elem_size) = Self::FIXED_SIZE {
            let byte_count = count.checked_mul(elem_size).ok_or_else(err_eof)?;
            let mut src = reader.read_ptr(byte_count)?;
            let mut values = Vec::<Self>::with_capacity(count);
            let mut guard = SetLenOnDrop {
                vec: &mut values,
                len: 0
            };
            let dst = guard.vec.as_mut_ptr();

            for i in 0..count {
                // SAFETY: `src` has `elem_size` readable bytes and `dst.add(i)` is within capacity.
                let item = unsafe { Self::read_fixed_unchecked(src)? };
                // SAFETY: `i < count` within allocated capacity.
                unsafe { dst.add(i).write(item); }
                guard.len = i + 1;
                // SAFETY: `src` advances inside `byte_count`.
                src = unsafe { src.add(elem_size) };
            }

            drop(guard);
            return Ok(values);
        }

        if Self::MIN_WIRE_SIZE > 0 {
            let min_bytes = count
                .checked_mul(Self::MIN_WIRE_SIZE)
                .ok_or_else(err_eof)?;
            if reader.remaining() < min_bytes {
                return Err(err_eof());
            }
        }

        let mut values = Vec::<Self>::with_capacity(count);
        let mut guard = SetLenOnDrop {
            vec: &mut values,
            len: 0
        };
        let dst = guard.vec.as_mut_ptr();

        for i in 0..count {
            let item = Self::deserialize(reader)?;
            // SAFETY: `i < count` within allocated capacity.
            unsafe { dst.add(i).write(item); }
            guard.len = i + 1;
        }

        drop(guard);
        Ok(values)
    }
}

pub trait MemoryPackDeserializeOwned: for<'de> MemoryPackDeserialize<'de> {}

impl<T> MemoryPackDeserializeOwned for T where T: for<'de> MemoryPackDeserialize<'de> {}
