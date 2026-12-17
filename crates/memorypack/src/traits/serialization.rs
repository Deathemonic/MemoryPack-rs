use crate::error::MemoryPackError;
use crate::serialization::format::NULL_OBJECT_HEADER;
use crate::writer::MemoryPackWriter;

pub trait MemoryPackSerialize {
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

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, _dst: *mut u8) {
        debug_assert!(false, "write_fixed_unchecked called when FIXED_SIZE is None");
    }

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_nullable_fixed_unchecked(_value: Option<&Self>, _dst: *mut u8) {
        debug_assert!(
            false,
            "write_nullable_fixed_unchecked called when NULLABLE_FIXED_SIZE is None"
        );
    }

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        debug_assert!(
            false,
            "write_to_ptr_utf8 called when SUPPORTS_DIRECT_UTF8_WRITE is false"
        );
        dst
    }

    #[doc(hidden)]
    #[inline(always)]
    unsafe fn write_nullable_to_ptr_utf8(value: Option<&Self>, dst: *mut u8) -> *mut u8
    where
        Self: Sized
    {
        if let Some(size) = Self::NULLABLE_FIXED_SIZE {
            // SAFETY: caller reserved at least `size` bytes at `dst`.
            unsafe {
                Self::write_nullable_fixed_unchecked(value, dst);
                return dst.add(size);
            }
        }

        match value {
            // SAFETY: caller reserved enough bytes for `value`.
            Some(inner) => unsafe { inner.write_to_ptr_utf8(dst) },
            None => {
                // SAFETY: caller reserved at least 1 byte (or 4 for string).
                unsafe {
                    if Self::IS_UTF8_STRING || Self::NULLABLE_USES_COLLECTION_HEADER {
                        dst.cast::<i32>().write_unaligned((-1_i32).to_le());
                        dst.add(4)
                    } else {
                        *dst = NULL_OBJECT_HEADER;
                        dst.add(1)
                    }
                }
            }
        }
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
        if let Some(elem_size) = Self::FIXED_SIZE {
            let total = values.len() * elem_size;
            let mut cur = writer.reserve_uninit(total);
            for value in values {
                // SAFETY: `total` bytes reserved; `cur` advances `elem_size` per element.
                unsafe {
                    value.write_fixed_unchecked(cur);
                    cur = cur.add(elem_size);
                }
            }
            // SAFETY: `total` bytes initialized.
            unsafe { writer.advance_len(total); }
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
        if let Some(elem_size) = Self::FIXED_SIZE {
            let total = 4 + values.len() * elem_size;
            let dst = writer.reserve_uninit(total);
            // SAFETY: `total` bytes reserved at `dst`.
            unsafe {
                dst.cast::<i32>()
                    .write_unaligned((values.len() as i32).to_le());
                let mut cur = dst.add(4);
                for value in values {
                    value.write_fixed_unchecked(cur);
                    cur = cur.add(elem_size);
                }
                writer.advance_len(total);
            }
            return Ok(());
        }

        writer.write_i32(values.len() as i32)?;
        Self::serialize_many(values, writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { 0 }
}
