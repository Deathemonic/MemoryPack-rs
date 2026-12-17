use std::ptr;

use crate::error::MemoryPackError;
use crate::reader::{MemoryPackReader, err_invalid_bool};
use crate::traits::{MemoryPackDeserialize, MemoryPackFixedSize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! unmanaged_serialize_many {
    () => {
        #[cfg(target_endian = "little")]
        #[inline]
        fn serialize_many(
            values: &[Self],
            writer: &mut MemoryPackWriter
        ) -> Result<(), MemoryPackError> {
            writer.write_unmanaged_slice(values);
            Ok(())
        }

        #[cfg(target_endian = "little")]
        #[inline]
        fn serialize_slice_with_header(
            values: &[Self],
            writer: &mut MemoryPackWriter
        ) -> Result<(), MemoryPackError> {
            writer.write_unmanaged_slice_with_header(values);
            Ok(())
        }
    };
}

macro_rules! unmanaged_deserialize_many {
    () => {
        #[cfg(target_endian = "little")]
        #[inline]
        fn deserialize_many(
            reader: &mut MemoryPackReader<'de>,
            count: usize
        ) -> Result<Vec<Self>, MemoryPackError> {
            reader.read_unmanaged_vec(count)
        }
    };
}

macro_rules! nullable_value_serialize {
    ($align:literal, $size:literal, $nullable_size:literal) => {
        #[inline(always)]
        fn serialize_nullable(
            value: Option<&Self>,
            writer: &mut MemoryPackWriter
        ) -> Result<(), MemoryPackError> {
            Self::serialize_nullable_value(value, writer)
        }

        #[inline(always)]
        fn nullable_size_hint(_: Option<&Self>) -> usize { Self::NULLABLE_SIZE }

        #[inline(always)]
        unsafe fn write_nullable_fixed_unchecked(value: Option<&Self>, dst: *mut u8) {
            // SAFETY: caller reserved `NULLABLE_SIZE` bytes at `dst`.
            unsafe {
                ptr::write_bytes(dst, 0, $nullable_size);
                if let Some(inner) = value {
                    *dst = 1;
                    inner.write_fixed_unchecked(dst.add($align));
                }
            }
        }
    };
}

macro_rules! nullable_value_deserialize {
    ($align:literal) => {
        #[inline(always)]
        fn deserialize_nullable(
            reader: &mut MemoryPackReader<'de>
        ) -> Result<Option<Self>, MemoryPackError> {
            Self::deserialize_nullable_value(reader)
        }

        #[inline(always)]
        unsafe fn read_nullable_fixed_unchecked(
            src: *const u8
        ) -> Result<Option<Self>, MemoryPackError> {
            // SAFETY: caller provides `NULLABLE_SIZE` readable bytes at `src`.
            match unsafe { *src } {
                0 => Ok(None),
                1 => unsafe { Self::read_fixed_unchecked(src.add($align)) }.map(Some),
                value => Err(err_invalid_bool(value))
            }
        }
    };
}

macro_rules! impl_primitive_int_or_float {
    ($ty:ty, $size:literal, $nullable:literal, $write_fn:ident, $read_fn:ident, $from_le_or_bits:expr, $to_le_or_bits:expr) => {
        impl MemoryPackSerialize for $ty {
            const FIXED_SIZE: Option<usize> = Some($size);
            const NULLABLE_FIXED_SIZE: Option<usize> = Some($nullable);
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const IS_UNMANAGED_LE: bool = cfg!(target_endian = "little");

            unmanaged_serialize_many!();
            nullable_value_serialize!($size, $size, $nullable);

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
                ($to_le_or_bits)(*self, dst);
            }

            #[inline(always)]
            unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
                // SAFETY: caller reserved `$size` bytes at `dst`.
                unsafe {
                    self.write_fixed_unchecked(dst);
                    dst.add($size)
                }
            }

            #[inline(always)]
            fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
                writer.$write_fn(*self)
            }

            #[inline(always)]
            fn serialized_size_hint(&self) -> usize { $size }
        }

        impl<'de> MemoryPackDeserialize<'de> for $ty {
            const FIXED_SIZE: Option<usize> = Some($size);
            const NULLABLE_FIXED_SIZE: Option<usize> = Some($nullable);
            const MIN_WIRE_SIZE: usize = $size;
            const USES_OPTIONAL_STATE: bool = false;

            unmanaged_deserialize_many!();
            nullable_value_deserialize!($size);

            #[inline(always)]
            unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
                Ok(($from_le_or_bits)(src))
            }

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                reader.$read_fn()
            }
        }
    };
}

impl MemoryPackSerialize for bool {
    const FIXED_SIZE: Option<usize> = Some(1);
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(2);
    #[allow(clippy::use_self)]
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    #[allow(clippy::use_self)]
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
    #[allow(clippy::use_self)]
    const IS_UNMANAGED_LE: bool = true;

    nullable_value_serialize!(1, 1, 2);

    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
        // SAFETY: caller reserved 1 byte at `dst`.
        unsafe { *dst = u8::from(*self); }
    }

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved 1 byte at `dst`.
        unsafe {
            *dst = u8::from(*self);
            dst.add(1)
        }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_bool(*self)
    }

    #[inline(always)]
    fn serialized_size_hint(&self) -> usize { 1 }
}

impl<'de> MemoryPackDeserialize<'de> for bool {
    const FIXED_SIZE: Option<usize> = Some(1);
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(2);
    const MIN_WIRE_SIZE: usize = 1;
    #[allow(clippy::use_self)]
    const USES_OPTIONAL_STATE: bool = false;

    nullable_value_deserialize!(1);

    #[inline(always)]
    unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
        // SAFETY: caller provides 1 readable byte at `src`.
        match unsafe { *src } {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(err_invalid_bool(value))
        }
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        reader.read_bool()
    }

    #[inline]
    fn deserialize_many(
        reader: &mut MemoryPackReader<'de>,
        count: usize
    ) -> Result<Vec<Self>, MemoryPackError> {
        reader.read_bool_vec(count)
    }
}

impl_primitive_int_or_float!(
    i8,
    1,
    2,
    write_i8,
    read_i8,
    |src: *const u8| unsafe { *src as i8 },
    |v: i8, dst: *mut u8| unsafe { *dst = v as u8 }
);

impl_primitive_int_or_float!(
    u8,
    1,
    2,
    write_u8,
    read_u8,
    |src: *const u8| unsafe { *src },
    |v: u8, dst: *mut u8| unsafe { *dst = v }
);

impl_primitive_int_or_float!(
    i16,
    2,
    4,
    write_i16,
    read_i16,
    |src: *const u8| i16::from_le(unsafe { src.cast::<i16>().read_unaligned() }),
    |v: i16, dst: *mut u8| unsafe { dst.cast::<i16>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    u16,
    2,
    4,
    write_u16,
    read_u16,
    |src: *const u8| u16::from_le(unsafe { src.cast::<u16>().read_unaligned() }),
    |v: u16, dst: *mut u8| unsafe { dst.cast::<u16>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    i32,
    4,
    8,
    write_i32,
    read_i32,
    |src: *const u8| i32::from_le(unsafe { src.cast::<i32>().read_unaligned() }),
    |v: i32, dst: *mut u8| unsafe { dst.cast::<i32>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    u32,
    4,
    8,
    write_u32,
    read_u32,
    |src: *const u8| u32::from_le(unsafe { src.cast::<u32>().read_unaligned() }),
    |v: u32, dst: *mut u8| unsafe { dst.cast::<u32>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    i64,
    8,
    16,
    write_i64,
    read_i64,
    |src: *const u8| i64::from_le(unsafe { src.cast::<i64>().read_unaligned() }),
    |v: i64, dst: *mut u8| unsafe { dst.cast::<i64>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    u64,
    8,
    16,
    write_u64,
    read_u64,
    |src: *const u8| u64::from_le(unsafe { src.cast::<u64>().read_unaligned() }),
    |v: u64, dst: *mut u8| unsafe { dst.cast::<u64>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    f32,
    4,
    8,
    write_f32,
    read_f32,
    |src: *const u8| f32::from_bits(u32::from_le(unsafe { src.cast::<u32>().read_unaligned() })),
    |v: f32, dst: *mut u8| unsafe { dst.cast::<u32>().write_unaligned(v.to_bits().to_le()) }
);

impl_primitive_int_or_float!(
    f64,
    8,
    16,
    write_f64,
    read_f64,
    |src: *const u8| f64::from_bits(u64::from_le(unsafe { src.cast::<u64>().read_unaligned() })),
    |v: f64, dst: *mut u8| unsafe { dst.cast::<u64>().write_unaligned(v.to_bits().to_le()) }
);

impl_primitive_int_or_float!(
    i128,
    16,
    32,
    write_i128,
    read_i128,
    |src: *const u8| i128::from_le(unsafe { src.cast::<i128>().read_unaligned() }),
    |v: i128, dst: *mut u8| unsafe { dst.cast::<i128>().write_unaligned(v.to_le()) }
);

impl_primitive_int_or_float!(
    u128,
    16,
    32,
    write_u128,
    read_u128,
    |src: *const u8| u128::from_le(unsafe { src.cast::<u128>().read_unaligned() }),
    |v: u128, dst: *mut u8| unsafe { dst.cast::<u128>().write_unaligned(v.to_le()) }
);

impl MemoryPackSerialize for char {
    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        Self::serialize_nullable_value(value, writer)
    }

    #[inline]
    fn nullable_size_hint(_: Option<&Self>) -> usize { Self::NULLABLE_SIZE }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_char(*self)
    }

    #[inline(always)]
    fn serialized_size_hint(&self) -> usize { 2 }
}

impl<'de> MemoryPackDeserialize<'de> for char {
    const FIXED_SIZE: Option<usize> = Some(2);
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(4);
    const MIN_WIRE_SIZE: usize = 2;
    const USES_OPTIONAL_STATE: bool = false;

    nullable_value_deserialize!(2);

    #[inline(always)]
    unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
        // SAFETY: caller provides 2 readable bytes at `src`.
        let code_unit = u16::from_le(unsafe { src.cast::<u16>().read_unaligned() });
        if !(0xD800..=0xDFFF).contains(&code_unit) {
            return Self::from_u32(u32::from(code_unit)).ok_or(MemoryPackError::InvalidCodePoint);
        }
        Err(MemoryPackError::SurrogateCodeUnit)
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        reader.read_char()
    }
}
