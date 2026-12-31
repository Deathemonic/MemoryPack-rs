use crate::error::MemoryPackError;
use crate::io::helpers::{
    TrustedFastPath,
    de_nullable_fixed_size,
    ser_nullable_fixed_size,
    ser_nullable_supports_direct_utf8
};
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

impl<T: MemoryPackSerialize> MemoryPackSerialize for Option<T> {
    const FIXED_SIZE: Option<usize> = ser_nullable_fixed_size::<T>();
    const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = ser_nullable_supports_direct_utf8::<T>();
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = T::TRUSTED_FAST_PATH;

    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
        // SAFETY: caller ensures `T::NULLABLE_FIXED_SIZE == Some(n)` and `dst`
        // has `n` bytes.
        unsafe {
            T::write_nullable_fixed_unchecked(self.as_ref(), dst);
        }
    }

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller ensures `T::NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE` and
        // capacity.
        unsafe { T::write_nullable_to_ptr_utf8(self.as_ref(), dst) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        T::serialize_nullable(self.as_ref(), writer)
    }

    #[inline(always)]
    fn serialized_size_hint(&self) -> usize { T::nullable_size_hint(self.as_ref()) }
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for Option<T> {
    const FIXED_SIZE: Option<usize> = de_nullable_fixed_size::<T>();
    const MIN_WIRE_SIZE: usize = if T::MIN_WIRE_SIZE > 0 { 1 } else { 0 };
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = T::TRUSTED_FAST_PATH;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, MemoryPackError> {
        // SAFETY: caller ensures `T::NULLABLE_FIXED_SIZE == Some(n)` and `src`
        // has `n` bytes.
        unsafe { T::read_nullable_fixed_unchecked(src) }
    }

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        T::deserialize_nullable(reader)
    }
}
