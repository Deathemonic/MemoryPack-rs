use std::alloc::{Layout, alloc};
use std::{mem, ptr, slice};

use super::helpers::{err_eof, err_invalid_bool, oom};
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
        if count == 0 {
            return Ok(Vec::new());
        }

        let elem_size = size_of::<T>();

        if elem_size == 0 {
            // SAFETY: `T` is zero-sized and unmanaged (accepts any bit
            // pattern).
            return Ok(vec![unsafe { mem::zeroed() }; count]);
        }

        let byte_count = count.checked_mul(elem_size).ok_or_else(err_eof)?;
        let src = self.read_ptr(byte_count)?;

        // SAFETY: `src` has `byte_count` readable bytes and `byte_count ==
        // count * size_of::<T>() > 0`.
        Ok(unsafe { copy_unmanaged_vec(src, count, byte_count) })
    }

    #[doc(hidden)]
    #[inline]
    pub fn read_bool_vec(&mut self, count: usize) -> Result<Vec<bool>, MemoryPackError> {
        let bytes = read_bool_bytes(self, count)?;

        // SAFETY: `read_bool_bytes` verified every byte is `0` or `1`.
        Ok(unsafe { copy_bool_vec(bytes) })
    }

    #[inline(always)]
    pub fn read_bool(&mut self) -> Result<bool, MemoryPackError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(err_invalid_bool(value))
        }
    }

    #[inline(always)]
    pub fn read_i8(&mut self) -> Result<i8, MemoryPackError> { Ok(self.read_u8()? as i8) }

    #[inline(always)]
    pub fn read_char(&mut self) -> Result<char, MemoryPackError> {
        let code_unit = self.read_u16()?;

        if !(0xd800..=0xdfff).contains(&code_unit) {
            return char::from_u32(u32::from(code_unit)).ok_or(MemoryPackError::InvalidCodePoint);
        }

        Err(MemoryPackError::SurrogateCodeUnit)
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

    // SAFETY: `avail <= reader.remaining()`.
    let bytes = unsafe { slice::from_raw_parts(reader.as_ptr(), avail) };

    if !are_valid_bools(bytes) {
        return fail_invalid_bool(reader, bytes);
    }

    // SAFETY: `avail <= reader.remaining()`.
    unsafe {
        reader.advance_unchecked(avail);
    }

    if avail != count {
        return Err(err_eof());
    }

    Ok(bytes)
}

/// # Safety
/// `src..src + byte_count` must be readable and `byte_count == count *
/// size_of::<T>() > 0`.
#[inline(always)]
unsafe fn copy_unmanaged_vec<T: MemoryPackUnmanaged>(
    src: *const u8,
    count: usize,
    byte_count: usize
) -> Vec<T> {
    // SAFETY: `byte_count` is a non-zero multiple of `size_of::<T>()` and `<=
    // isize::MAX as usize`.
    let layout = unsafe { Layout::from_size_align_unchecked(byte_count, align_of::<T>()) };

    // SAFETY: `layout.size() > 0`.
    let dst = unsafe { alloc(layout) };

    if dst.is_null() {
        oom(layout);
    }

    // SAFETY: unmanaged types have no padding and accept any bit pattern; `dst`
    // is validly aligned.
    unsafe {
        ptr::copy_nonoverlapping(src, dst, byte_count);
        Vec::from_raw_parts(dst.cast::<T>(), count, count)
    }
}

/// # Safety
/// Every byte in `bytes` must be `0` or `1`.
#[inline(always)]
unsafe fn copy_bool_vec(bytes: &[u8]) -> Vec<bool> {
    let count = bytes.len();
    let mut out = Vec::<bool>::with_capacity(count);

    // SAFETY: every byte in `bytes` was verified to be 0 or 1, matching
    // `bool`'s representation.
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out.as_mut_ptr().cast::<u8>(), count);
        out.set_len(count);
    }

    out
}

#[cold]
#[inline(never)]
fn fail_invalid_bool<'a>(
    reader: &mut MemoryPackReader<'a>,
    bytes: &[u8]
) -> Result<&'a [u8], MemoryPackError> {
    if let Some(index) = bytes.iter().position(|&byte| byte > 1) {
        // SAFETY: `index + 1 <= bytes.len() <= reader.remaining()`.
        unsafe {
            reader.advance_unchecked(index + 1);
        }

        return Err(err_invalid_bool(bytes[index]));
    }

    Err(err_eof())
}
