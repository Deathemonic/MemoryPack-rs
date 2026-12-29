use crate::error::MemoryPackError;
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::MemoryPackDeserialize;
use crate::writer::MemoryPackWriter;

#[inline(always)]
pub fn deserialize_nullable_collection<'de, C: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>
) -> Result<Option<C>, MemoryPackError> {
    if reader.peek_i32_le() == Some(NULL_COLLECTION_LENGTH) {
        // SAFETY: `peek_i32_le` verified at least 4 bytes remain.
        unsafe {
            reader.advance_unchecked(COLLECTION_HEADER_SIZE);
        }
        return Ok(None);
    }

    C::deserialize(reader).map(Some)
}

#[inline(always)]
pub const fn validate_collection_length(size: i32) -> Result<Option<usize>, MemoryPackError> {
    match size {
        NULL_COLLECTION_LENGTH | 0 => Ok(None),
        s if s < 0 => Err(MemoryPackError::InvalidLength(s)),
        s => Ok(Some(s as usize))
    }
}

#[inline(always)]
pub fn check_collection_bytes(
    reader: &MemoryPackReader<'_>,
    count: usize,
    min_size: usize
) -> Result<(), MemoryPackError> {
    let required = count.checked_mul(min_size).ok_or_else(err_eof)?;
    if reader.remaining_len() < required {
        return Err(err_eof());
    }

    Ok(())
}

#[inline]
pub fn write_length(writer: &mut MemoryPackWriter, length: usize) -> Result<(), MemoryPackError> {
    writer.write_i32(i32::try_from(length).map_err(|_| MemoryPackError::BufferTooSmall)?)
}
