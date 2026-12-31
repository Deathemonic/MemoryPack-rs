use std::borrow::Cow;
use std::slice;

#[cfg(feature = "jiff")]
use jiff::civil::{Date, DateTime, Time};

use super::{MemoryPackArena, MemoryPackDeserializeIn};
use crate::reader::{are_valid_bools, err_eof, err_invalid_bool};
use crate::{MemoryPackDeserialize, MemoryPackError, MemoryPackReader};

macro_rules! deserialize_owned_in {
    ($($value_type:ty),+ $(,)?) => {
        $(
            impl<'arena, Arena: MemoryPackArena + ?Sized> MemoryPackDeserializeIn<'arena, Arena>
                for $value_type
            {
                #[inline]
                fn deserialize_in(
                    reader: &mut MemoryPackReader<'_>,
                    _arena: &'arena Arena
                ) -> Result<Self, MemoryPackError> {
                    <Self as MemoryPackDeserialize<'_>>::deserialize(reader)
                }

                #[inline]
                fn deserialize_nullable_in(
                    reader: &mut MemoryPackReader<'_>,
                    _arena: &'arena Arena
                ) -> Result<Option<Self>, MemoryPackError> {
                    <Self as MemoryPackDeserialize<'_>>::deserialize_nullable(reader)
                }
            }
        )+
    };
}

macro_rules! deserialize_unmanaged_in {
    ($($value_type:ty),+ $(,)?) => {
        $(
            impl<'arena, Arena: MemoryPackArena + ?Sized> MemoryPackDeserializeIn<'arena, Arena>
                for $value_type
            {
                const FIXED_SIZE: Option<usize> = <Self as MemoryPackDeserialize<'_>>::FIXED_SIZE;

                #[inline(always)]
                unsafe fn read_fixed_unchecked_in(src: *const u8) -> Result<Self, MemoryPackError> {
                    // SAFETY: caller provides `Self::FIXED_SIZE` readable bytes at `src`.
                    unsafe { <Self as MemoryPackDeserialize<'_>>::read_fixed_unchecked(src) }
                }

                #[inline(always)]
                fn deserialize_in(
                    reader: &mut MemoryPackReader<'_>,
                    _arena: &'arena Arena
                ) -> Result<Self, MemoryPackError> {
                    <Self as MemoryPackDeserialize<'_>>::deserialize(reader)
                }

                #[inline(always)]
                fn deserialize_nullable_in(
                    reader: &mut MemoryPackReader<'_>,
                    _arena: &'arena Arena
                ) -> Result<Option<Self>, MemoryPackError> {
                    <Self as MemoryPackDeserialize<'_>>::deserialize_nullable(reader)
                }

                #[cfg(target_endian = "little")]
                #[inline(always)]
                fn deserialize_slice_in<'value>(
                    reader: &mut MemoryPackReader<'_>,
                    arena: &'arena Arena,
                    count: usize
                ) -> Result<&'value [Self], MemoryPackError>
                where
                    'arena: 'value
                {
                    if count == 0 {
                        return Ok(&[]);
                    }
                    let byte_count = count.checked_mul(size_of::<Self>()).ok_or_else(err_eof)?;
                    let bytes = reader.read_bytes(byte_count)?;
                    // SAFETY: `bytes.len() == count * size_of::<Self>()` and numeric primitives accept all bit patterns.
                    unsafe { arena.try_allocate_slice_from_bytes(count, bytes) }
                }

                #[cfg(target_endian = "little")]
                #[inline]
                fn deserialize_vec_in(
                    reader: &mut MemoryPackReader<'_>,
                    _arena: &'arena Arena,
                    count: usize
                ) -> Result<Vec<Self>, MemoryPackError> {
                    reader.read_unmanaged_vec(count)
                }
            }
        )+
    };
}

impl<'arena, Arena: MemoryPackArena + ?Sized> MemoryPackDeserializeIn<'arena, Arena> for bool {
    const FIXED_SIZE: Option<usize> = Some(1);

    #[inline(always)]
    unsafe fn read_fixed_unchecked_in(src: *const u8) -> Result<Self, MemoryPackError> {
        // SAFETY: caller provides 1 readable byte at `src`.
        unsafe { <Self as MemoryPackDeserialize<'_>>::read_fixed_unchecked(src) }
    }

    #[inline(always)]
    fn deserialize_in(
        reader: &mut MemoryPackReader<'_>,
        _arena: &'arena Arena
    ) -> Result<Self, MemoryPackError> {
        reader.read_bool()
    }

    #[inline(always)]
    fn deserialize_nullable_in(
        reader: &mut MemoryPackReader<'_>,
        _arena: &'arena Arena
    ) -> Result<Option<Self>, MemoryPackError> {
        <Self as MemoryPackDeserialize<'_>>::deserialize_nullable(reader)
    }

    #[inline]
    fn deserialize_slice_in<'value>(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena,
        count: usize
    ) -> Result<&'value [Self], MemoryPackError>
    where
        'arena: 'value
    {
        if count == 0 {
            return Ok(&[]);
        }

        let avail = count.min(reader.remaining());
        let src = reader.read_ptr(avail)?;

        // SAFETY: `read_ptr(avail)` succeeded so `src..src + avail` is
        // readable.
        let bytes = unsafe { slice::from_raw_parts(src, avail) };

        if !are_valid_bools(bytes) {
            return Err(fail_invalid_bool_in(reader, bytes));
        }

        if avail != count {
            return Err(err_eof());
        }

        // SAFETY: every byte in `bytes` was verified to be 0 or 1, matching
        // `bool`'s representation.
        unsafe { arena.try_allocate_slice_from_bytes(count, bytes) }
    }

    #[inline]
    fn deserialize_vec_in(
        reader: &mut MemoryPackReader<'_>,
        _arena: &'arena Arena,
        count: usize
    ) -> Result<Vec<Self>, MemoryPackError> {
        reader.read_bool_vec(count)
    }
}

deserialize_unmanaged_in!(i8, u8, i16, u16, i32, u32, i64, u64, i128, u128, f32, f64);
deserialize_owned_in!(char, String, Cow<'_, str>);

#[cfg(feature = "uuid")]
deserialize_owned_in!(uuid::Uuid);

#[cfg(feature = "rust_decimal")]
deserialize_owned_in!(rust_decimal::Decimal);

#[cfg(feature = "half")]
deserialize_owned_in!(half::f16);

#[cfg(feature = "num-bigint")]
deserialize_owned_in!(num_bigint::BigInt, num_bigint::BigUint);

#[cfg(feature = "url")]
deserialize_owned_in!(url::Url);

#[cfg(feature = "jiff")]
deserialize_owned_in!(jiff::SignedDuration, jiff::Timestamp, jiff::Zoned, DateTime, Date, Time);

#[cfg(feature = "num-complex")]
deserialize_owned_in!(num_complex::Complex<f64>);

#[cfg(feature = "glam")]
deserialize_owned_in!(glam::Vec2, glam::Vec3, glam::Vec4, glam::Quat, glam::Mat3A, glam::Mat4);

#[cold]
#[inline(never)]
fn fail_invalid_bool_in(reader: &mut MemoryPackReader<'_>, bytes: &[u8]) -> MemoryPackError {
    if let Some(index) = bytes.iter().position(|&byte| byte > 1) {
        let _ = reader.rewind(bytes.len() - index - 1);
        return err_invalid_bool(bytes[index]);
    }

    err_eof()
}
