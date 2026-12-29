use crate::error::MemoryPackError;
use crate::reader::MemoryPackReader;
use crate::writer::MemoryPackWriter;

const MAX_SINGLE_VALUE: i8 = 127;
const MIN_SINGLE_VALUE: i8 = -120;
const BYTE: i8 = -121;
const SBYTE: i8 = -122;
const UINT16: i8 = -123;
const INT16: i8 = -124;
const UINT32: i8 = -125;
const INT32: i8 = -126;
const UINT64: i8 = -127;
const INT64: i8 = -128;

#[inline]
pub fn write_varint(writer: &mut MemoryPackWriter, value: i64) -> Result<(), MemoryPackError> {
    if (i64::from(MIN_SINGLE_VALUE)..=i64::from(MAX_SINGLE_VALUE)).contains(&value) {
        return writer.write_i8(value as i8);
    }

    write_varint_multi(writer, value)
}

#[inline]
pub fn read_varint(reader: &mut MemoryPackReader) -> Result<i64, MemoryPackError> {
    let type_code = reader.read_i8()?;

    if type_code >= MIN_SINGLE_VALUE {
        return Ok(i64::from(type_code));
    }

    read_varint_multi(reader, type_code)
}

#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn write_vt_lengths_cold(
    writer: &mut MemoryPackWriter,
    lengths_pos: usize,
    field_lengths: &[usize]
) -> Result<(), MemoryPackError> {
    let mut length_writer = MemoryPackWriter::with_capacity(field_lengths.len() * 2);

    for &length in field_lengths {
        write_varint(&mut length_writer, length as i64)?;
    }

    writer.buffer.splice(lengths_pos..lengths_pos + field_lengths.len(), length_writer.buffer);

    Ok(())
}

#[doc(hidden)]
#[inline(always)]
pub const fn encoded_len(value: usize) -> usize {
    if value <= MAX_SINGLE_VALUE as usize {
        1
    } else if value <= i16::MAX as usize {
        3
    } else if value <= i32::MAX as usize {
        5
    } else {
        9
    }
}

/// # Safety
/// `dst` must be writable for `encoded_len(value)` bytes.
#[doc(hidden)]
#[cold]
#[inline(never)]
pub const unsafe fn write_varint_nonneg_to_ptr(dst: *mut u8, value: usize) -> *mut u8 {
    // SAFETY: caller reserved `encoded_len(value)` bytes at `dst`.
    unsafe {
        if value <= MAX_SINGLE_VALUE as usize {
            *dst = value as u8;
            dst.add(1)
        } else if value <= i16::MAX as usize {
            write_tagged_le(dst, INT16, (value as i16).to_le())
        } else if value <= i32::MAX as usize {
            write_tagged_le(dst, INT32, (value as i32).to_le())
        } else {
            write_tagged_le(dst, INT64, (value as i64).to_le())
        }
    }
}

/// # Safety
/// `dst` must be writable for `1 + size_of::<T>()` bytes.
#[inline(always)]
const unsafe fn write_tagged_le<T: Copy>(dst: *mut u8, tag: i8, value: T) -> *mut u8 {
    // SAFETY: caller reserved `1 + size_of::<T>()` bytes at `dst`.
    unsafe {
        *dst = tag as u8;
        dst.add(1).cast::<T>().write_unaligned(value);
        dst.add(1 + size_of::<T>())
    }
}

#[cold]
#[inline(never)]
fn write_varint_multi(writer: &mut MemoryPackWriter, value: i64) -> Result<(), MemoryPackError> {
    if value < 0 && value >= i64::from(i8::MIN) {
        writer.write_i8(SBYTE)?;
        writer.write_i8(value as i8)
    } else if let Ok(n) = i16::try_from(value) {
        writer.write_i8(INT16)?;
        writer.write_i16(n)
    } else if let Ok(n) = i32::try_from(value) {
        writer.write_i8(INT32)?;
        writer.write_i32(n)
    } else {
        writer.write_i8(INT64)?;
        writer.write_i64(value)
    }
}

#[cold]
#[inline(never)]
fn read_varint_multi(reader: &mut MemoryPackReader, type_code: i8) -> Result<i64, MemoryPackError> {
    match type_code {
        BYTE => Ok(i64::from(reader.read_u8()?)),
        SBYTE => Ok(i64::from(reader.read_i8()?)),
        UINT16 => Ok(i64::from(reader.read_u16()?)),
        INT16 => Ok(i64::from(reader.read_i16()?)),
        UINT32 => Ok(i64::from(reader.read_u32()?)),
        INT32 => Ok(i64::from(reader.read_i32()?)),
        UINT64 => Ok(reader.read_u64()? as i64),
        INT64 => reader.read_i64(),
        _ => Ok(i64::from(type_code))
    }
}
