use std::mem::ManuallyDrop;

use crate::error::MemoryPackError;
use crate::io::helpers::{TrustedFastPath, de_fixed_size};
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::NULL_OBJECT_HEADER;

struct SetLenOnDrop<'a, T> {
    vec: &'a mut Vec<T>,
    len: usize
}

pub trait MemoryPackDeserialize<'de>: Sized {
    #[doc(hidden)]
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = None;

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

    #[doc(hidden)]
    const IS_UNMANAGED_LE: bool = false;

    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError>;

    /// # Safety
    /// Caller must ensure `IS_UTF8_STRING_DESER` is true and `*ptr <= end`.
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
        if let Some(size) = de_fixed_size::<Self>() {
            if data.len() < size {
                return Err(err_eof());
            }
            // SAFETY: `data.len() >= size`.
            return unsafe { Self::read_fixed_unchecked(data.as_ptr()) };
        }

        if Self::USES_OPTIONAL_STATE {
            Self::deserialize(&mut MemoryPackReader::new(data))
        } else {
            let mut reader = ManuallyDrop::new(MemoryPackReader::new(data));
            Self::deserialize(&mut reader)
        }
    }

    /// # Safety
    /// Caller must ensure `FIXED_SIZE` is `Some(n)` and `src` has `n` readable
    /// bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn read_fixed_unchecked(_src: *const u8) -> Result<Self, MemoryPackError> {
        debug_assert!(false, "read_fixed_unchecked called when FIXED_SIZE is None");
        Err(err_eof())
    }

    /// # Safety
    /// Caller must ensure `NULLABLE_FIXED_SIZE` is `Some(n)` and `src` has `n`
    /// readable bytes.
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
        if let Some(elem_size) = de_fixed_size::<Self>() {
            return deserialize_many_fixed(reader, count, elem_size);
        }
        deserialize_many_dynamic(reader, count)
    }
}

pub trait MemoryPackDeserializeOwned: for<'de> MemoryPackDeserialize<'de> {}

impl<T> Drop for SetLenOnDrop<'_, T> {
    fn drop(&mut self) {
        // SAFETY: elements `0..self.len` have been initialized.
        unsafe {
            self.vec.set_len(self.len);
        }
    }
}

impl<T> MemoryPackDeserializeOwned for T where T: for<'de> MemoryPackDeserialize<'de> {}

#[inline(always)]
fn deserialize_many_fixed<'de, T: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>,
    count: usize,
    elem_size: usize
) -> Result<Vec<T>, MemoryPackError> {
    if elem_size == 0 {
        return deserialize_many_zst_fixed(reader.as_ptr(), count);
    }

    let byte_count = count.checked_mul(elem_size).ok_or_else(err_eof)?;
    let src = reader.read_ptr(byte_count)?;
    // SAFETY: `src` has `count * elem_size` readable bytes.
    unsafe { read_fixed_vec(src, count, elem_size) }
}

#[inline(always)]
unsafe fn read_fixed_vec<'de, T: MemoryPackDeserialize<'de>>(
    mut src: *const u8,
    count: usize,
    elem_size: usize
) -> Result<Vec<T>, MemoryPackError> {
    let mut values = Vec::<T>::with_capacity(count);
    let mut guard = SetLenOnDrop { vec: &mut values, len: 0 };
    let dst = guard.vec.as_mut_ptr();

    for index in 0..count {
        // SAFETY: `src` has `elem_size` bytes; `index < count` within capacity.
        unsafe {
            dst.add(index).write(T::read_fixed_unchecked(src)?);
            src = src.add(elem_size);
        }

        guard.len = index + 1;
    }

    drop(guard);

    Ok(values)
}

#[inline(always)]
fn deserialize_many_zst_fixed<'de, T: MemoryPackDeserialize<'de>>(
    src: *const u8,
    count: usize
) -> Result<Vec<T>, MemoryPackError> {
    let mut values = Vec::new();

    for _ in 0..count {
        // SAFETY: zero-sized fixed type reads 0 bytes.
        values.push(unsafe { T::read_fixed_unchecked(src)? });
    }

    Ok(values)
}

#[inline(always)]
fn deserialize_many_dynamic<'de, T: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>,
    count: usize
) -> Result<Vec<T>, MemoryPackError> {
    if T::MIN_WIRE_SIZE == 0 {
        return deserialize_many_zst(reader, count);
    }

    let min_bytes = count.checked_mul(T::MIN_WIRE_SIZE).ok_or_else(err_eof)?;

    if reader.remaining() < min_bytes {
        return Err(err_eof());
    }

    read_dynamic_vec(reader, count)
}

#[inline(always)]
fn read_dynamic_vec<'de, T: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>,
    count: usize
) -> Result<Vec<T>, MemoryPackError> {
    let mut values = Vec::<T>::with_capacity(count);
    let mut guard = SetLenOnDrop { vec: &mut values, len: 0 };
    let dst = guard.vec.as_mut_ptr();

    for index in 0..count {
        let item = T::deserialize(reader)?;

        // SAFETY: `index < count` within allocated capacity.
        unsafe {
            dst.add(index).write(item);
        }
        guard.len = index + 1;
    }

    drop(guard);

    Ok(values)
}

#[inline(always)]
fn deserialize_many_zst<'de, T: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>,
    count: usize
) -> Result<Vec<T>, MemoryPackError> {
    let mut values = Vec::new();

    for _ in 0..count {
        values.push(T::deserialize(reader)?);
    }

    Ok(values)
}
