use std::{ptr, slice};

use crate::io::helpers::{de_fixed_size, ser_fixed_size};
use crate::reader::err_invalid_bool;
use crate::{
    MemoryPackDeserialize,
    MemoryPackError,
    MemoryPackReader,
    MemoryPackSerialize,
    MemoryPackWriter
};

pub trait MemoryPackFixedSize: Sized {
    const SIZE: usize;
    const ALIGNMENT: usize;
    const NULLABLE_SIZE: usize = (Self::ALIGNMENT + Self::SIZE).next_multiple_of(Self::ALIGNMENT);

    #[inline]
    fn serialize_nullable_value(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError>
    where
        Self: MemoryPackSerialize
    {
        if ser_fixed_size::<Self>().is_some() {
            serialize_nullable_fixed(value, writer);
            return Ok(());
        }
        serialize_nullable_dynamic(value, writer)
    }

    #[inline]
    fn deserialize_nullable_value<'de>(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError>
    where
        Self: MemoryPackDeserialize<'de>
    {
        let src = reader.read_ptr(Self::NULLABLE_SIZE)?;
        // SAFETY: `Self::NULLABLE_SIZE` bytes readable at `src`.
        match unsafe { *src } {
            0 => Ok(None),
            1 => {
                // SAFETY: `Self::ALIGNMENT + Self::SIZE <=
                // Self::NULLABLE_SIZE`.
                unsafe { deserialize_nullable_some::<Self>(src.add(Self::ALIGNMENT)) }
            }
            value => Err(err_invalid_bool(value))
        }
    }
}

pub trait MemoryPackNonNullableValue: MemoryPackFixedSize {}

macro_rules! impl_fixed_size {
    ($($value_type:ty),+ $(,)?) => {
        $(
            impl MemoryPackFixedSize for $value_type {
                const SIZE: usize = size_of::<Self>();
                const ALIGNMENT: usize = align_of::<Self>();
            }

            impl MemoryPackNonNullableValue for $value_type {}
        )+
    };
}

impl_fixed_size!(bool, i8, u8, i16, u16, i32, u32, i64, u64, i128, u128, f32, f64);

#[cfg(feature = "glam")]
impl MemoryPackFixedSize for glam::Vec2 {
    const ALIGNMENT: usize = 4;
    const SIZE: usize = 8;
}

impl MemoryPackFixedSize for char {
    const ALIGNMENT: usize = align_of::<u16>();
    const SIZE: usize = size_of::<u16>();
}

impl MemoryPackNonNullableValue for char {}

impl<T: MemoryPackNonNullableValue> MemoryPackFixedSize for Option<T> {
    const ALIGNMENT: usize = T::ALIGNMENT;
    const SIZE: usize = T::NULLABLE_SIZE;
}

#[inline(always)]
fn serialize_nullable_fixed<T: MemoryPackFixedSize + MemoryPackSerialize>(
    value: Option<&T>,
    writer: &mut MemoryPackWriter
) {
    let dst = writer.reserve_uninit(T::NULLABLE_SIZE);

    // SAFETY: `T::NULLABLE_SIZE` bytes reserved at `dst`.
    unsafe {
        ptr::write_bytes(dst, 0, T::NULLABLE_SIZE);

        if let Some(inner) = value {
            *dst = 1;
            inner.write_fixed_unchecked(dst.add(T::ALIGNMENT));
        }

        writer.advance_len(T::NULLABLE_SIZE);
    }
}

#[inline(always)]
fn serialize_nullable_dynamic<T: MemoryPackFixedSize + MemoryPackSerialize>(
    value: Option<&T>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    write_nullable_zeroed_header::<T>(writer, value.is_some());

    let advance = match value {
        Some(inner) => {
            inner.serialize(writer)?;
            T::NULLABLE_SIZE - T::ALIGNMENT - T::SIZE
        }
        None => T::NULLABLE_SIZE - T::ALIGNMENT
    };

    // SAFETY: zeroed payload/trailing bytes were already reserved.
    unsafe {
        writer.advance_len(advance);
    }

    Ok(())
}

#[inline(always)]
fn write_nullable_zeroed_header<T: MemoryPackFixedSize>(
    writer: &mut MemoryPackWriter,
    is_some: bool
) {
    let dst = writer.reserve_uninit(T::NULLABLE_SIZE);

    // SAFETY: `T::NULLABLE_SIZE` bytes reserved at `dst`.
    unsafe {
        ptr::write_bytes(dst, 0, T::NULLABLE_SIZE);
        *dst = u8::from(is_some);
        writer.advance_len(T::ALIGNMENT);
    }
}

#[inline(always)]
unsafe fn deserialize_nullable_some<'de, T: MemoryPackFixedSize + MemoryPackDeserialize<'de>>(
    src: *const u8
) -> Result<Option<T>, MemoryPackError> {
    if de_fixed_size::<T>().is_some() {
        // SAFETY: caller provides `T::SIZE` readable bytes at `src`.
        return unsafe { T::read_fixed_unchecked(src) }.map(Some);
    }

    // SAFETY: caller provides `T::SIZE` readable bytes at `src`.
    let bytes = unsafe { slice::from_raw_parts(src, T::SIZE) };
    let mut sub = MemoryPackReader::new(bytes);

    T::deserialize(&mut sub).map(Some)
}
