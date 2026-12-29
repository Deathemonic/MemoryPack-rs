use std::marker::PhantomData;
use std::slice;

use super::helpers::{call_cold_with_slice, err_eof, skip_vt_tail};
use super::strings::{
    read_nullable_str_from_cursor,
    read_nullable_string_from_cursor,
    read_str_from_cursor,
    read_string_from_cursor
};
use crate::error::MemoryPackError;
use crate::state::MemoryPackReaderOptionalState;

pub struct MemoryPackReader<'a> {
    ptr: *const u8,
    end: *const u8,
    start: *const u8,
    pub optional_state: Option<MemoryPackReaderOptionalState>,
    _marker: PhantomData<&'a [u8]>
}

impl<'a> MemoryPackReader<'a> {
    #[inline(always)]
    pub const fn new(data: &'a [u8]) -> Self {
        let start = data.as_ptr();
        // SAFETY: `start..start + data.len()` stays within `data`'s allocation.
        let end = unsafe { start.add(data.len()) };

        Self {
            ptr: start,
            end,
            start,
            optional_state: None,
            _marker: PhantomData
        }
    }

    /// # Safety
    /// `start <= ptr <= end` must bound a single live, readable byte slice
    /// valid for `'a`.
    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn from_raw_parts(ptr: *const u8, end: *const u8, start: *const u8) -> Self {
        Self {
            ptr,
            end,
            start,
            optional_state: None,
            _marker: PhantomData
        }
    }

    pub fn new_with_state(data: &'a [u8]) -> Self {
        Self {
            optional_state: Some(MemoryPackReaderOptionalState::new()),
            ..Self::new(data)
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn remaining(&self) -> usize {
        // SAFETY: invariant `self.ptr <= self.end` within the input slice.
        unsafe { self.end.offset_from_unsigned(self.ptr) }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn end_ptr(&self) -> *const u8 { self.end }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn remaining_len(&self) -> usize { self.remaining() }

    /// # Safety
    /// `ptr` must stay within `self.start..=self.end`.
    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn set_ptr(&mut self, ptr: *const u8) { self.ptr = ptr; }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn raw_parts(&self) -> (*const u8, *const u8, *const u8) {
        (self.ptr, self.end, self.start)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn call_cold_cursor<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, MemoryPackError>
    ) -> Result<T, MemoryPackError> {
        // SAFETY: `self.start <= self.ptr <= self.end` bounds a live slice for
        // `'a`.
        unsafe { call_cold_with_slice((&mut self.ptr, &mut self.end, &mut self.start), f) }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn peek_u8(&self) -> Option<u8> {
        if self.remaining() == 0 {
            None
        } else {
            // SAFETY: `remaining() > 0` guarantees `self.ptr` is readable.
            Some(unsafe { *self.ptr })
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn peek_i32_le(&self) -> Option<i32> {
        if self.remaining() < 4 {
            None
        } else {
            // SAFETY: `remaining() >= 4` guarantees 4 readable bytes at
            // `self.ptr`.
            Some(i32::from_le(unsafe { self.ptr.cast::<i32>().read_unaligned() }))
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn read_ptr(&mut self, length: usize) -> Result<*const u8, MemoryPackError> {
        if length > self.remaining() {
            return Err(err_eof());
        }

        let ptr = self.ptr;
        // SAFETY: `length <= self.remaining()` ensures `ptr..ptr + length` is
        // in bounds.
        self.ptr = unsafe { ptr.add(length) };

        Ok(ptr)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn as_ptr(&self) -> *const u8 { self.ptr }

    /// # Safety
    /// `n` must not exceed `self.remaining()`.
    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn advance_unchecked(&mut self, n: usize) {
        // SAFETY: caller guarantees `n <= self.remaining()`.
        self.ptr = unsafe { self.ptr.add(n) };
    }

    /// # Safety
    /// `length` must not exceed `self.remaining()`.
    #[doc(hidden)]
    #[inline(always)]
    pub const unsafe fn read_ptr_unchecked(&mut self, length: usize) -> *const u8 {
        let ptr = self.ptr;
        // SAFETY: caller guarantees `length <= self.remaining()`.
        self.ptr = unsafe { ptr.add(length) };

        ptr
    }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn cursor_pos(&self) -> usize { self.pos_usize() }

    #[doc(hidden)]
    #[inline(always)]
    pub const fn finish_version_tolerant_field(
        &mut self,
        expected_len: usize,
        consumed: usize
    ) -> Result<(), MemoryPackError> {
        // SAFETY: invariant `self.ptr <= self.end` holds within the input
        // slice.
        unsafe { skip_vt_tail(&mut self.ptr, self.end, expected_len.checked_sub(consumed)) }
    }

    #[inline(always)]
    pub fn read_string(&mut self) -> Result<String, MemoryPackError> {
        // SAFETY: `self.ptr <= self.end` is maintained by `MemoryPackReader`.
        unsafe { read_string_from_cursor(&mut self.ptr, self.end) }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn read_nullable_string(&mut self) -> Result<Option<String>, MemoryPackError> {
        // SAFETY: `self.ptr <= self.end` is maintained by `MemoryPackReader`.
        unsafe { read_nullable_string_from_cursor(&mut self.ptr, self.end) }
    }

    #[inline(always)]
    pub fn read_str(&mut self) -> Result<&'a str, MemoryPackError> {
        // SAFETY: `self.ptr..self.end` is a valid readable slice for `'a`.
        unsafe { read_str_from_cursor(&mut self.ptr, self.end) }
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn read_nullable_str(&mut self) -> Result<Option<&'a str>, MemoryPackError> {
        // SAFETY: `self.ptr..self.end` is a valid readable slice for `'a`.
        unsafe { read_nullable_str_from_cursor(&mut self.ptr, self.end) }
    }

    #[inline(always)]
    pub fn read_bytes(&mut self, length: usize) -> Result<&'a [u8], MemoryPackError> {
        let ptr = self.read_ptr(length)?;
        // SAFETY: `read_ptr` verified `length <= remaining()` within `'a`.
        Ok(unsafe { slice::from_raw_parts(ptr, length) })
    }

    #[inline]
    pub fn read_bytes_vec(&mut self, length: usize) -> Result<Vec<u8>, MemoryPackError> {
        Ok(self.read_bytes(length)?.to_vec())
    }

    #[inline(always)]
    pub const fn read_fixed_bytes<const N: usize>(&mut self) -> Result<[u8; N], MemoryPackError> {
        if self.remaining() < N {
            return Err(err_eof());
        }

        // SAFETY: `remaining() >= N`.
        let buffer = unsafe { self.ptr.cast::<[u8; N]>().read_unaligned() };
        // SAFETY: `N <= remaining()`.
        self.ptr = unsafe { self.ptr.add(N) };

        Ok(buffer)
    }

    #[inline(always)]
    pub const fn read_u8(&mut self) -> Result<u8, MemoryPackError> {
        if self.remaining() == 0 {
            return Err(err_eof());
        }

        // SAFETY: `remaining() > 0`.
        let value = unsafe { *self.ptr };
        // SAFETY: `remaining() > 0`.
        self.ptr = unsafe { self.ptr.add(1) };

        Ok(value)
    }

    #[inline(always)]
    pub const fn skip(&mut self, n: usize) -> Result<(), MemoryPackError> {
        if n > self.remaining() {
            return Err(err_eof());
        }

        // SAFETY: `n <= remaining()`.
        self.ptr = unsafe { self.ptr.add(n) };

        Ok(())
    }

    #[inline]
    pub const fn rewind(&mut self, n: usize) -> Result<(), MemoryPackError> {
        if n > self.pos_usize() {
            return Err(err_eof());
        }

        // SAFETY: `n <= self.pos_usize()`, so `self.ptr - n >= self.start`.
        self.ptr = unsafe { self.ptr.sub(n) };

        Ok(())
    }

    #[inline]
    pub const fn position(&self) -> u64 { self.pos_usize() as u64 }

    #[inline(always)]
    const fn pos_usize(&self) -> usize {
        // SAFETY: invariant `self.start <= self.ptr` within the input slice.
        unsafe { self.ptr.offset_from_unsigned(self.start) }
    }
}
