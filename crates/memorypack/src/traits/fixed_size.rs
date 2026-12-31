use std::ptr;

use crate::io::helpers;
use crate::{
    MemoryPackDeserialize,
    MemoryPackError,
    MemoryPackReader,
    MemoryPackSerialize,
    MemoryPackWriter
};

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
        if helpers::ser_fixed_size::<Self>().is_some() {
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
        let bytes = reader.read_bytes(Self::NULLABLE_SIZE)?;

        match bytes[0] {
            0 => Ok(None),
            1 => deserialize_nullable_some::<Self>(
                &bytes[Self::ALIGNMENT..Self::ALIGNMENT + Self::SIZE]
            ),
            value => Err(helpers::err_invalid_bool(value))
        }
    }
}

pub trait MemoryPackNonNullableValue: MemoryPackFixedSize {}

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

impl_fixed_size!(bool, i8, u8, i16, u16, i32, u32, i64, u64, i128, u128, f32, f64);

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
    writer.buffer.reserve(T::NULLABLE_SIZE);
    writer.buffer.push(u8::from(value.is_some()));
    writer.buffer.resize(writer.buffer.len() + T::ALIGNMENT - 1, 0);

    let tail = match value {
        Some(inner) => {
            inner.serialize(writer)?;
            T::NULLABLE_SIZE - T::ALIGNMENT - T::SIZE
        }
        None => T::NULLABLE_SIZE - T::ALIGNMENT
    };

    writer.buffer.resize(writer.buffer.len() + tail, 0);

    Ok(())
}

#[inline(always)]
fn deserialize_nullable_some<'de, T: MemoryPackFixedSize + MemoryPackDeserialize<'de>>(
    bytes: &'de [u8]
) -> Result<Option<T>, MemoryPackError> {
    if helpers::de_fixed_size::<T>().is_some() {
        // SAFETY: caller provides `T::SIZE` readable bytes in `bytes`.
        return unsafe { T::read_fixed_unchecked(bytes.as_ptr()) }.map(Some);
    }

    T::deserialize(&mut MemoryPackReader::new(bytes)).map(Some)
}
