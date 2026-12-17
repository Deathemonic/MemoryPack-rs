use std::slice;

use super::{MemoryPackArena, MemoryPackDeserializeIn};
use crate::io::ascii::validate_utf8_fast_nonempty;
use crate::reader::err_eof;
use crate::serialization::format::NULL_COLLECTION_LENGTH;
use crate::{MemoryPackError, MemoryPackReader};

const MAX_UTF8_BYTES_PER_UTF16_UNIT: usize = 3;

impl<'arena: 'value, 'value, Arena: MemoryPackArena + ?Sized> MemoryPackDeserializeIn<'arena, Arena>
    for &'value str
{
    #[inline(always)]
    fn deserialize_in(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena
    ) -> Result<Self, MemoryPackError> {
        let rem = reader.remaining_len();
        if rem >= 8 {
            // SAFETY: `rem >= 8`.
            let marker = i32::from_le(unsafe { reader.as_ptr().cast::<i32>().read_unaligned() });
            if marker < -1 {
                let byte_len = (!marker) as usize;
                if rem - 8 >= byte_len {
                    // SAFETY: `8 + byte_len <= rem`.
                    let src = unsafe { reader.read_ptr_unchecked(8 + byte_len).add(8) };
                    // SAFETY: `src..src + byte_len` is readable.
                    let bytes = unsafe { slice::from_raw_parts(src, byte_len) };
                    let value = validate_utf8_fast_nonempty(bytes)?;
                    return Ok(arena.allocate_str(value));
                }
                return Err(err_eof());
            }
        }

        reader.call_cold_cursor(|reader| read_str_in_slow(reader, arena))
    }

    #[inline(always)]
    fn deserialize_nullable_in(
        reader: &mut MemoryPackReader<'_>,
        arena: &'arena Arena
    ) -> Result<Option<Self>, MemoryPackError> {
        let rem = reader.remaining_len();
        if rem >= 8 {
            // SAFETY: `rem >= 8`.
            let marker = i32::from_le(unsafe { reader.as_ptr().cast::<i32>().read_unaligned() });
            if marker < -1 {
                let byte_len = (!marker) as usize;
                if rem - 8 >= byte_len {
                    // SAFETY: `8 + byte_len <= rem`.
                    let src = unsafe { reader.read_ptr_unchecked(8 + byte_len).add(8) };
                    // SAFETY: `src..src + byte_len` is readable.
                    let bytes = unsafe { slice::from_raw_parts(src, byte_len) };
                    let value = validate_utf8_fast_nonempty(bytes)?;
                    return Ok(Some(arena.allocate_str(value)));
                }
                return Err(err_eof());
            }
        }

        reader.call_cold_cursor(|reader| read_nullable_str_in_slow(reader, arena))
    }
}

#[cold]
#[inline(never)]
fn read_str_in_slow<'arena, Arena: MemoryPackArena + ?Sized>(
    reader: &mut MemoryPackReader<'_>,
    arena: &'arena Arena
) -> Result<&'arena str, MemoryPackError> {
    let marker = reader.read_i32()?;
    if marker < -1 {
        return Err(err_eof());
    }
    if marker <= 0 {
        return Ok("");
    }
    read_utf16_in(reader, marker, arena)
}

#[cold]
#[inline(never)]
fn read_nullable_str_in_slow<'arena, Arena: MemoryPackArena + ?Sized>(
    reader: &mut MemoryPackReader<'_>,
    arena: &'arena Arena
) -> Result<Option<&'arena str>, MemoryPackError> {
    let marker = reader.read_i32()?;
    if marker < -1 {
        return Err(err_eof());
    }
    if marker == NULL_COLLECTION_LENGTH {
        return Ok(None);
    }
    if marker <= 0 {
        return Ok(Some(""));
    }
    read_utf16_in(reader, marker, arena).map(Some)
}

#[cold]
#[inline(never)]
fn read_utf16_in<'arena, Arena: MemoryPackArena + ?Sized>(
    reader: &mut MemoryPackReader<'_>,
    character_count: i32,
    arena: &'arena Arena
) -> Result<&'arena str, MemoryPackError> {
    let count = character_count as usize;
    let byte_count = count
        .checked_mul(size_of::<u16>())
        .ok_or_else(|| MemoryPackError::invalid_length(character_count))?;
    let bytes = reader.read_bytes(byte_count)?;
    let (units, _) = bytes.as_chunks::<{ size_of::<u16>() }>();

    if units
        .iter()
        .all(|&[lo, hi]| hi == 0 && lo.is_ascii())
    {
        return arena.try_allocate_string(count, units.iter().map(|&[lo, _]| Ok(char::from(lo))));
    }

    let capacity = count
        .checked_mul(MAX_UTF8_BYTES_PER_UTF16_UNIT)
        .ok_or_else(|| MemoryPackError::invalid_length(character_count))?;
    let characters = char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
        .map(|character| character.map_err(|_| MemoryPackError::InvalidUtf8));

    arena.try_allocate_string(capacity, characters)
}
