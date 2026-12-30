use std::ptr;

use super::helpers;
use super::reader::MemoryPackReader;
use super::unmanaged::MemoryPackUnmanaged;
use crate::error::MemoryPackError;

macro_rules! read_numbers {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        $(
            #[inline(always)]
            pub fn $name(&mut self) -> Result<$ty, MemoryPackError> {
                Ok(<$ty>::from_le_bytes(self.read_fixed_bytes()?))
            }
        )+
    };
}

impl MemoryPackReader<'_> {
    read_numbers!(
        read_i16: i16,
        read_u16: u16,
        read_i32: i32,
        read_u32: u32,
        read_i64: i64,
        read_u64: u64,
        read_f32: f32,
        read_f64: f64,
        read_i128: i128,
        read_u128: u128
    );

    #[doc(hidden)]
    #[inline(always)]
    pub fn read_unmanaged_vec<T: MemoryPackUnmanaged>(
        &mut self,
        count: usize
    ) -> Result<Vec<T>, MemoryPackError> {
        let byte_count = count.checked_mul(size_of::<T>()).ok_or_else(helpers::err_eof)?;
        let src = self.read_bytes(byte_count)?;
        let mut out = Vec::<T>::with_capacity(count);

        // SAFETY: unmanaged types have no padding and accept any bit pattern;
        // `src` has `byte_count == count * size_of::<T>()` readable bytes.
        unsafe {
            ptr::copy_nonoverlapping(src.as_ptr(), out.as_mut_ptr().cast::<u8>(), byte_count);
            out.set_len(count);
        }

        Ok(out)
    }

    #[doc(hidden)]
    #[inline]
    pub fn read_bool_vec(&mut self, count: usize) -> Result<Vec<bool>, MemoryPackError> {
        let bytes = read_bool_bytes(self, count)?;
        let mut out = Vec::<bool>::with_capacity(bytes.len());

        // SAFETY: `read_bool_bytes` verified every byte is `0` or `1`, matching
        // `bool`'s representation.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out.as_mut_ptr().cast::<u8>(), bytes.len());
            out.set_len(bytes.len());
        }

        Ok(out)
    }

    #[inline(always)]
    pub fn read_bool(&mut self) -> Result<bool, MemoryPackError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(helpers::err_invalid_bool(value))
        }
    }

    #[inline(always)]
    pub fn read_i8(&mut self) -> Result<i8, MemoryPackError> { Ok(self.read_u8()? as i8) }

    #[inline(always)]
    pub fn read_char(&mut self) -> Result<char, MemoryPackError> {
        char::from_u32(u32::from(self.read_u16()?)).ok_or(MemoryPackError::SurrogateCodeUnit)
    }
}

#[inline(always)]
pub fn are_valid_bools(bytes: &[u8]) -> bool {
    let (blocks, tail) = bytes.as_chunks::<256>();
    !blocks.iter().any(|block| block.iter().fold(0, |bits, &b| bits | b) > 1)
        && tail.iter().fold(0, |bits, &b| bits | b) <= 1
}

#[inline(always)]
pub fn read_bool_bytes<'a>(
    reader: &mut MemoryPackReader<'a>,
    count: usize
) -> Result<&'a [u8], MemoryPackError> {
    let avail = count.min(reader.remaining());
    let bytes = &reader.as_slice()[..avail];

    if !are_valid_bools(bytes) {
        return fail_invalid_bool(reader, bytes);
    }

    reader.skip(avail)?;

    if avail != count {
        return Err(helpers::err_eof());
    }

    Ok(bytes)
}

#[cold]
#[inline(never)]
fn fail_invalid_bool<'a>(
    reader: &mut MemoryPackReader<'a>,
    bytes: &[u8]
) -> Result<&'a [u8], MemoryPackError> {
    if let Some(index) = bytes.iter().position(|&byte| byte > 1) {
        let _ = reader.skip(index + 1);
        return Err(helpers::err_invalid_bool(bytes[index]));
    }

    Err(helpers::err_eof())
}
