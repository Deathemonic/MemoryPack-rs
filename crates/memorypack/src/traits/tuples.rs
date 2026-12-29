use crate::arena::{MemoryPackArena, MemoryPackDeserializeIn};
use crate::error::MemoryPackError;
use crate::io::helpers::{
    TrustedFastPath,
    all_trusted,
    de_fixed_size,
    ser_fixed_size,
    ser_supports_direct_utf8
};
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! impl_tuple {
    ($($T:ident : $index:tt),+) => {
        impl<$($T),+> MemoryPackSerialize for ($($T,)+)
        where
            $($T: MemoryPackSerialize,)+
        {
            const FIXED_SIZE: Option<usize> = sum_fixed_sizes(&[$(ser_fixed_size::<$T>()),+]);
            const HAS_FAST_SIZE_HINT: bool = $($T::HAS_FAST_SIZE_HINT)&&+;
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = $(ser_supports_direct_utf8::<$T>())&&+;
            const TRUSTED_FAST_PATH: Option<TrustedFastPath> =
                all_trusted(&[$($T::TRUSTED_FAST_PATH),+]);

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, mut dst: *mut u8) {
                $(
                    if let Some(size) = $T::FIXED_SIZE {
                        // SAFETY: caller reserved `Self::FIXED_SIZE` bytes at `dst`.
                        unsafe {
                            self.$index.write_fixed_unchecked(dst);
                            dst = dst.add(size);
                        }
                    }
                )+
                let _ = dst;
            }

            #[inline(always)]
            unsafe fn write_to_ptr_utf8(&self, mut dst: *mut u8) -> *mut u8 {
                $(
                    // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
                    dst = unsafe { self.$index.write_to_ptr_utf8(dst) };
                )+
                dst
            }

            #[inline]
            fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
                if let Some(total) = Self::FIXED_SIZE {
                    let dst = writer.reserve_uninit(total);
                    // SAFETY: `total` bytes reserved at `dst`.
                    unsafe {
                        self.write_fixed_unchecked(dst);
                        writer.advance_len(total);
                    }
                    return Ok(());
                }

                if Self::SUPPORTS_DIRECT_UTF8_WRITE && writer.is_utf8() {
                    let total = self.serialized_size_hint();
                    let dst = writer.reserve_uninit(total);
                    // SAFETY: `total` bytes reserved at `dst`.
                    unsafe {
                        self.write_to_ptr_utf8(dst);
                        writer.advance_len(total);
                    }
                    return Ok(());
                }

                $(self.$index.serialize(writer)?;)+
                Ok(())
            }

            #[inline]
            fn serialized_size_hint(&self) -> usize {
                0 $(+ self.$index.serialized_size_hint())+
            }
        }

        impl<'de, $($T),+> MemoryPackDeserialize<'de> for ($($T,)+)
        where
            $($T: MemoryPackDeserialize<'de>,)+
        {
            const FIXED_SIZE: Option<usize> = sum_fixed_sizes(&[$(de_fixed_size::<$T>()),+]);
            const MIN_WIRE_SIZE: usize = sum_min_sizes(&[$($T::MIN_WIRE_SIZE),+]);
            const TRUSTED_FAST_PATH: Option<TrustedFastPath> =
                all_trusted(&[$($T::TRUSTED_FAST_PATH),+]);
            const USES_OPTIONAL_STATE: bool = $($T::USES_OPTIONAL_STATE)||+;

            #[inline(always)]
            unsafe fn read_fixed_unchecked(mut src: *const u8) -> Result<Self, MemoryPackError> {
                let result = ($({
                    // SAFETY: caller provides `Self::FIXED_SIZE` readable bytes at `src`.
                    let value = unsafe { $T::read_fixed_unchecked(src)? };

                    if let Some(size) = $T::FIXED_SIZE {
                        // SAFETY: advances within `Self::FIXED_SIZE`.
                        src = unsafe { src.add(size) };
                    }
                    value
                },)+);

                let _ = src;
                Ok(result)
            }

            #[inline]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                if let Some(total) = Self::FIXED_SIZE {
                    let src = reader.read_ptr(total)?;
                    // SAFETY: `total` bytes readable at `src`.
                    return unsafe { Self::read_fixed_unchecked(src) };
                }

                Ok(($($T::deserialize(reader)?,)+))
            }
        }

        impl<'arena, Arena, $($T),+> MemoryPackDeserializeIn<'arena, Arena> for ($($T,)+)
        where
            Arena: MemoryPackArena + ?Sized,
            $($T: MemoryPackDeserializeIn<'arena, Arena>,)+
        {
            fn deserialize_in(
                reader: &mut MemoryPackReader<'_>,
                arena: &'arena Arena
            ) -> Result<Self, MemoryPackError> {
                Ok(($($T::deserialize_in(reader, arena)?,)+))
            }
        }
    };
}

impl_tuple!(T1: 0);
impl_tuple!(T1: 0, T2: 1);
impl_tuple!(T1: 0, T2: 1, T3: 2);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7, T9: 8);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7, T9: 8, T10: 9);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7, T9: 8, T10: 9, T11: 10);
impl_tuple!(T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7, T9: 8, T10: 9, T11: 10, T12: 11);

#[inline(always)]
const fn sum_fixed_sizes(sizes: &[Option<usize>]) -> Option<usize> {
    let mut total = 0_usize;
    let mut index = 0_usize;

    while index < sizes.len() {
        let Some(size) = sizes[index] else {
            return None;
        };

        total += size;
        index += 1;
    }

    Some(total)
}

#[inline(always)]
const fn sum_min_sizes(sizes: &[usize]) -> usize {
    let mut total = 0_usize;
    let mut index = 0_usize;

    while index < sizes.len() {
        total += sizes[index];
        index += 1;
    }

    total
}
