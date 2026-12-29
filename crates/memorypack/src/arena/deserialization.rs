use std::mem::ManuallyDrop;

use super::MemoryPackArena;
use crate::reader::err_eof;
use crate::serialization::format::{
    COLLECTION_HEADER_SIZE,
    NULL_COLLECTION_LENGTH,
    NULL_OBJECT_HEADER
};
use crate::{MemoryPackError, MemoryPackReader};

pub trait MemoryPackDeserializeIn<'arena, Arena: MemoryPackArena + ?Sized>: Sized {
    #[doc(hidden)]
    const FIXED_SIZE: Option<usize> = None;

    fn deserialize_in(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena
    ) -> Result<Self, MemoryPackError>;

    /// # Safety
    /// Caller must ensure `FIXED_SIZE` is `Some(n)` and `src` has `n` readable
    /// bytes.
    #[doc(hidden)]
    #[inline(always)]
    unsafe fn read_fixed_unchecked_in(_src: *const u8) -> Result<Self, MemoryPackError> {
        debug_assert!(false, "read_fixed_unchecked_in called when FIXED_SIZE is None");
        Err(err_eof())
    }

    #[doc(hidden)]
    #[inline(always)]
    fn deserialize_in_slice(data: &[u8], arena: &'arena Arena) -> Result<Self, MemoryPackError> {
        if let Some(size) = Self::FIXED_SIZE {
            if data.len() < size {
                return Err(err_eof());
            }
            // SAFETY: `data.len() >= size`.
            return unsafe { Self::read_fixed_unchecked_in(data.as_ptr()) };
        }

        let mut reader = ManuallyDrop::new(MemoryPackReader::new(data));
        Self::deserialize_in(&mut reader, arena)
    }

    #[inline]
    fn deserialize_nullable_in(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena
    ) -> Result<Option<Self>, MemoryPackError> {
        let marker = reader.read_u8()?;

        if marker == NULL_OBJECT_HEADER {
            return Ok(None);
        }

        reader.rewind(size_of::<u8>())?;
        Self::deserialize_in(reader, arena).map(Some)
    }

    #[doc(hidden)]
    #[inline]
    fn deserialize_slice_in<'value>(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena,
        count: usize
    ) -> Result<&'value [Self], MemoryPackError>
    where
        'arena: 'value,
        Self: 'value
    {
        if count == 0 {
            return Ok(&[]);
        }
        let slice_arena: &'value Arena = arena;
        slice_arena
            .try_allocate_slice(count, (0..count).map(|_| Self::deserialize_in(reader, arena)))
    }

    #[doc(hidden)]
    #[inline]
    fn deserialize_vec_in(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena,
        count: usize
    ) -> Result<Vec<Self>, MemoryPackError> {
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(Self::deserialize_in(reader, arena)?);
        }
        Ok(values)
    }
}

#[inline]
pub fn deserialize_nullable_collection_in<
    'arena,
    Arena: MemoryPackArena + ?Sized,
    T: MemoryPackDeserializeIn<'arena, Arena>
>(
    reader: &mut MemoryPackReader<'_>,
    arena: &'arena Arena
) -> Result<Option<T>, MemoryPackError> {
    let marker = reader.read_i32()?;

    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }

    reader.rewind(COLLECTION_HEADER_SIZE)?;

    T::deserialize_in(reader, arena).map(Some)
}

#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn deserialize_in_slice_cold<
    'arena,
    Arena: MemoryPackArena + ?Sized,
    T: MemoryPackDeserializeIn<'arena, Arena>
>(
    data: &[u8],
    arena: &'arena Arena
) -> Result<T, MemoryPackError> {
    let mut reader = MemoryPackReader::new(data);
    T::deserialize_in(&mut reader, arena)
}
