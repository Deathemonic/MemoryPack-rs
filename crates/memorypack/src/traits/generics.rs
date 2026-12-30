use crate::error::MemoryPackError;
use crate::io::helpers::TrustedFastPath;
use crate::traits::MemoryPackSerialize;
use crate::writer::MemoryPackWriter;

impl<T: MemoryPackSerialize> MemoryPackSerialize for &T {
    const FIXED_SIZE: Option<usize> = T::FIXED_SIZE;
    const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;
    const IS_UNMANAGED_LE: bool = false;
    const IS_UTF8_STRING: bool = T::IS_UTF8_STRING;
    const NULLABLE_FIXED_SIZE: Option<usize> = T::NULLABLE_FIXED_SIZE;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = T::NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = T::NULLABLE_USES_COLLECTION_HEADER;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = T::TRUSTED_FAST_PATH;

    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
        // SAFETY: caller upholds `T::write_fixed_unchecked` invariants.
        unsafe {
            T::write_fixed_unchecked(self, dst);
        }
    }

    #[inline(always)]
    unsafe fn write_nullable_fixed_unchecked(value: Option<&Self>, dst: *mut u8) {
        // SAFETY: caller upholds `T::write_nullable_fixed_unchecked`
        // invariants.
        unsafe {
            T::write_nullable_fixed_unchecked(value.copied(), dst);
        }
    }

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller upholds `T::write_to_ptr_utf8` invariants.
        unsafe { T::write_to_ptr_utf8(self, dst) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        T::serialize(self, writer)
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        T::serialize_nullable(value.copied(), writer)
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize { T::nullable_size_hint(value.copied()) }

    #[inline]
    fn serialized_size_hint(&self) -> usize { T::serialized_size_hint(self) }
}
