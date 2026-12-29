use crate::error::MemoryPackError;
use crate::io::helpers::{TrustedFastPath, ser_fixed_size, ser_nullable_fixed_size};
use crate::serialization::format::NULL_OBJECT_HEADER;
use crate::writer::MemoryPackWriter;

pub trait MemoryPackSerialize {
    #[doc(hidden)]
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> = None;

    #[doc(hidden)]
    const FIXED_SIZE: Option<usize> = None;

    #[doc(hidden)]
    const NULLABLE_FIXED_SIZE: Option<usize> = None;

    #[doc(hidden)]
    const HAS_FAST_SIZE_HINT: bool = true;

    #[doc(hidden)]
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = false;

    #[doc(hidden)]
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = false;

    #[doc(hidden)]
    const IS_UTF8_STRING: bool = false;

    #[doc(hidden)]
    const IS_UNMANAGED_LE: bool = false;

    #[doc(hidden)]
    const NULLABLE_USES_COLLECTION_HEADER: bool = false;

    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError>;

    /// # Safety
    /// Caller must ensure `FIXED_SIZE` is `Some(n)` and `dst` has `n` writable
    /// bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, _dst: *mut u8) {
        debug_assert!(false, "write_fixed_unchecked called when FIXED_SIZE is None");
    }

    /// # Safety
    /// Caller must ensure `NULLABLE_FIXED_SIZE` is `Some(n)` and `dst` has `n`
    /// writable bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_nullable_fixed_unchecked(_value: Option<&Self>, _dst: *mut u8) {
        debug_assert!(
            false,
            "write_nullable_fixed_unchecked called when NULLABLE_FIXED_SIZE is None"
        );
    }

    /// # Safety
    /// Caller must ensure `SUPPORTS_DIRECT_UTF8_WRITE` is true and `dst` has
    /// `serialized_size_hint()` writable bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        debug_assert!(false, "write_to_ptr_utf8 called when SUPPORTS_DIRECT_UTF8_WRITE is false");
        dst
    }

    /// # Safety
    /// Caller must ensure `NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE` is true and
    /// `dst` has `nullable_size_hint(value)` writable bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_nullable_to_ptr_utf8(value: Option<&Self>, dst: *mut u8) -> *mut u8
    where
        Self: Sized
    {
        if let Some(size) = ser_nullable_fixed_size::<Self>() {
            // SAFETY: caller reserved at least `size` bytes at `dst`.
            unsafe {
                Self::write_nullable_fixed_unchecked(value, dst);
                return dst.add(size);
            }
        }
        // SAFETY: caller reserved `nullable_size_hint(value)` bytes at `dst`.
        unsafe { write_nullable_var_utf8(value, dst) }
    }

    #[doc(hidden)]
    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError>
    where
        Self: Sized
    {
        match value {
            Some(value) => value.serialize(writer),
            None => writer.write_u8(NULL_OBJECT_HEADER)
        }
    }

    #[doc(hidden)]
    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize
    where
        Self: Sized
    {
        value.map_or(1, Self::serialized_size_hint)
    }

    #[doc(hidden)]
    #[inline]
    fn serialize_many(values: &[Self], writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError>
    where
        Self: Sized
    {
        if let Some(elem_size) = ser_fixed_size::<Self>() {
            serialize_fixed_slice(values, elem_size, writer);
            return Ok(());
        }

        for value in values {
            value.serialize(writer)?;
        }

        Ok(())
    }

    #[doc(hidden)]
    #[inline]
    fn serialize_slice_with_header(
        values: &[Self],
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError>
    where
        Self: Sized
    {
        if let Some(elem_size) = ser_fixed_size::<Self>() {
            serialize_fixed_slice_with_header(values, elem_size, writer);
            return Ok(());
        }

        writer.write_i32(values.len() as i32)?;
        Self::serialize_many(values, writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { 0 }
}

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

#[inline(always)]
unsafe fn write_nullable_var_utf8<T: MemoryPackSerialize>(
    value: Option<&T>,
    dst: *mut u8
) -> *mut u8 {
    if let Some(inner) = value {
        // SAFETY: caller reserved `inner.serialized_size_hint()` bytes at
        // `dst`.
        return unsafe { inner.write_to_ptr_utf8(dst) };
    }

    // SAFETY: caller reserved at least 1 byte (or 4 for string/collection).
    unsafe {
        if T::IS_UTF8_STRING || T::NULLABLE_USES_COLLECTION_HEADER {
            dst.cast::<i32>().write_unaligned((-1_i32).to_le());
            return dst.add(4);
        }

        *dst = NULL_OBJECT_HEADER;

        dst.add(1)
    }
}

#[inline(always)]
fn serialize_fixed_slice<T: MemoryPackSerialize>(
    values: &[T],
    elem_size: usize,
    writer: &mut MemoryPackWriter
) {
    let total = values.len() * elem_size;
    let mut cur = writer.reserve_uninit(total);

    for value in values {
        // SAFETY: `total` bytes reserved; `cur` advances `elem_size` per
        // element.
        unsafe {
            value.write_fixed_unchecked(cur);
            cur = cur.add(elem_size);
        }
    }

    // SAFETY: `total` bytes initialized.
    unsafe {
        writer.advance_len(total);
    }
}

#[inline(always)]
fn serialize_fixed_slice_with_header<T: MemoryPackSerialize>(
    values: &[T],
    elem_size: usize,
    writer: &mut MemoryPackWriter
) {
    let total = 4 + values.len() * elem_size;
    let dst = writer.reserve_uninit(total);

    // SAFETY: `total` bytes reserved at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((values.len() as i32).to_le());
        let mut cur = dst.add(4);
        for value in values {
            value.write_fixed_unchecked(cur);
            cur = cur.add(elem_size);
        }

        writer.advance_len(total);
    }
}
