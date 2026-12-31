use std::ptr;

use crate::error::MemoryPackError;
use crate::io::helpers::{TRUSTED_FAST_PATH, TrustedFastPath};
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
    ($align:literal) => {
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
            // SAFETY: caller reserved `NULLABLE_SIZE` (`2 * $align`) bytes at
            // `dst`.
            unsafe {
                ptr::write_bytes(dst, 0, const { $align * 2 });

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
                1 => {
                    // SAFETY: `align + size <= NULLABLE_SIZE`.
                    unsafe { Self::read_fixed_unchecked(src.add($align)) }.map(Some)
                }
                value => Err(err_invalid_bool(value))
            }
        }
    };
}

macro_rules! impl_primitive_num {
    ($ty:ty, $size:literal, $write_fn:ident, $read_fn:ident) => {
        impl MemoryPackSerialize for $ty {
            const FIXED_SIZE: Option<usize> = Some($size);
            const IS_UNMANAGED_LE: bool = cfg!(target_endian = "little");
            const NULLABLE_FIXED_SIZE: Option<usize> = Some($size * 2);
            const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;

            unmanaged_serialize_many!();

            nullable_value_serialize!($size);

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
                // SAFETY: caller reserved `$size` bytes at `dst`.
                unsafe {
                    dst.cast::<[u8; $size]>().write(self.to_le_bytes());
                }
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
            const IS_UNMANAGED_LE: bool = cfg!(target_endian = "little");
            const MIN_WIRE_SIZE: usize = $size;
            const NULLABLE_FIXED_SIZE: Option<usize> = Some($size * 2);
            const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;
            const USES_OPTIONAL_STATE: bool = false;

            unmanaged_deserialize_many!();

            nullable_value_deserialize!($size);

            #[inline(always)]
            unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
                // SAFETY: caller provides `$size` readable bytes at `src`.
                Ok(Self::from_le_bytes(unsafe { src.cast::<[u8; $size]>().read() }))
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
    const IS_UNMANAGED_LE: Self = true;
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(2);
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: Self = true;
    const SUPPORTS_DIRECT_UTF8_WRITE: Self = true;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;

    nullable_value_serialize!(1);

    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
        // SAFETY: caller reserved 1 byte at `dst`.
        unsafe {
            *dst = u8::from(*self);
        }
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
    const MIN_WIRE_SIZE: usize = 1;
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(2);
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;
    const USES_OPTIONAL_STATE: Self = false;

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
    const MIN_WIRE_SIZE: usize = 2;
    const NULLABLE_FIXED_SIZE: Option<usize> = Some(4);
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = TRUSTED_FAST_PATH;
    const USES_OPTIONAL_STATE: bool = false;

    nullable_value_deserialize!(2);

    #[inline(always)]
    unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
        // SAFETY: caller provides 2 readable bytes at `src`.
        let code_unit = u16::from_le_bytes(unsafe { src.cast::<[u8; 2]>().read() });

        Self::from_u32(u32::from(code_unit)).ok_or(MemoryPackError::SurrogateCodeUnit)
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        reader.read_char()
    }
}

impl_primitive_num!(i8, 1, write_i8, read_i8);
impl_primitive_num!(u8, 1, write_u8, read_u8);
impl_primitive_num!(i16, 2, write_i16, read_i16);
impl_primitive_num!(u16, 2, write_u16, read_u16);
impl_primitive_num!(i32, 4, write_i32, read_i32);
impl_primitive_num!(u32, 4, write_u32, read_u32);
impl_primitive_num!(i64, 8, write_i64, read_i64);
impl_primitive_num!(u64, 8, write_u64, read_u64);
impl_primitive_num!(f32, 4, write_f32, read_f32);
impl_primitive_num!(f64, 8, write_f64, read_f64);
impl_primitive_num!(i128, 16, write_i128, read_i128);
impl_primitive_num!(u128, 16, write_u128, read_u128);
