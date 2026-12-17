use std::{ptr, slice};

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
        if Self::FIXED_SIZE.is_some() {
            let dst = writer.reserve_uninit(Self::NULLABLE_SIZE);
            // SAFETY: `Self::NULLABLE_SIZE` bytes reserved at `dst`.
            unsafe {
                ptr::write_bytes(dst, 0, Self::NULLABLE_SIZE);
                if let Some(inner) = value {
                    *dst = 1;
                    inner.write_fixed_unchecked(dst.add(Self::ALIGNMENT));
                }
                writer.advance_len(Self::NULLABLE_SIZE);
            }
            return Ok(());
        }

        let dst = writer.reserve_uninit(Self::NULLABLE_SIZE);
        // SAFETY: `Self::NULLABLE_SIZE` bytes reserved at `dst`.
        unsafe {
            ptr::write_bytes(dst, 0, Self::NULLABLE_SIZE);
            *dst = u8::from(value.is_some());
            writer.advance_len(Self::ALIGNMENT);
        }

        if let Some(inner) = value {
            inner.serialize(writer)?;
        } else {
            // SAFETY: `Self::SIZE` bytes already zeroed and reserved.
            unsafe { writer.advance_len(Self::SIZE); }
        }

        let trailing = Self::NULLABLE_SIZE - Self::ALIGNMENT - Self::SIZE;
        if trailing > 0 {
            // SAFETY: trailing bytes already zeroed and reserved.
            unsafe { writer.advance_len(trailing); }
        }

        Ok(())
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
        let flag = unsafe { *src };

        match flag {
            0 => Ok(None),
            1 => {
                if Self::FIXED_SIZE.is_some() {
                    // SAFETY: `Self::ALIGNMENT + Self::SIZE <= Self::NULLABLE_SIZE`.
                    return unsafe { Self::read_fixed_unchecked(src.add(Self::ALIGNMENT)) }
                        .map(Some);
                }
                // SAFETY: `Self::ALIGNMENT + Self::SIZE <= Self::NULLABLE_SIZE`.
                let bytes = unsafe { slice::from_raw_parts(src.add(Self::ALIGNMENT), Self::SIZE) };
                let mut sub = MemoryPackReader::new(bytes);
                Self::deserialize(&mut sub).map(Some)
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
