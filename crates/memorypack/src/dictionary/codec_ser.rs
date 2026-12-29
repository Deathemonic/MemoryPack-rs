use std::{mem, ptr};

use super::map::{Dictionary, entries, entries_ptr};
use super::table::{Entry, entry_layout_packed};
use crate::error::MemoryPackError;
use crate::io::helpers::{
    TrustedFastPath,
    combine_trusted,
    ser_fixed_size,
    ser_is_unmanaged_le,
    ser_supports_direct_utf8
};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::MemoryPackSerialize;
use crate::writer::MemoryPackWriter;

impl<K, V, S> MemoryPackSerialize for Dictionary<K, V, S>
where
    K: MemoryPackSerialize,
    V: MemoryPackSerialize
{
    const HAS_FAST_SIZE_HINT: bool =
        ser_fixed_size::<K>().is_some() && ser_fixed_size::<V>().is_some();
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = true;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool =
        ser_supports_direct_utf8::<K>() && ser_supports_direct_utf8::<V>();
    const TRUSTED_FAST_PATH: Option<TrustedFastPath> =
        combine_trusted(K::TRUSTED_FAST_PATH, V::TRUSTED_FAST_PATH);

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        let count = self.len();

        // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
        unsafe {
            dst.cast::<i32>().write_unaligned((count as i32).to_le());
            let cur = dst.add(COLLECTION_HEADER_SIZE);

            if count == 0 {
                return cur;
            }

            let items = entries(self);

            if entry_is_ser_wire_compat::<K, V>() {
                let bytes = mem::size_of_val(items);
                ptr::copy_nonoverlapping(items.as_ptr().cast::<u8>(), cur, bytes);
                return cur.add(bytes);
            }

            write_non_compat_utf8(items, cur)
        }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        if entry_is_ser_wire_compat::<K, V>() {
            serialize_wire_compat(self, writer);
            return Ok(());
        }

        if let (Some(key_size), Some(val_size)) = (ser_fixed_size::<K>(), ser_fixed_size::<V>()) {
            serialize_fixed(self, writer, (key_size, val_size));
            return Ok(());
        }

        writer.write_i32(self.len() as i32)?;
        if writer.is_utf8() && Self::SUPPORTS_DIRECT_UTF8_WRITE {
            serialize_utf8_entries(self, writer);
            return Ok(());
        }

        for entry in entries(self) {
            entry.key.serialize(writer)?;
            entry.value.serialize(writer)?;
        }

        Ok(())
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        match value {
            Some(dict) => dict.serialize(writer),
            None => writer.write_i32(NULL_COLLECTION_LENGTH)
        }
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize {
        if let (Some(key_size), Some(val_size)) = (ser_fixed_size::<K>(), ser_fixed_size::<V>()) {
            return COLLECTION_HEADER_SIZE + self.len() * (key_size + val_size);
        }

        COLLECTION_HEADER_SIZE + entries_size_hint(entries(self))
    }
}

#[inline(always)]
const fn entry_is_ser_wire_compat<K: MemoryPackSerialize, V: MemoryPackSerialize>() -> bool {
    ser_is_unmanaged_le::<K>() && ser_is_unmanaged_le::<V>() && entry_layout_packed::<K, V>()
}

#[inline(always)]
fn serialize_wire_compat<K, V, S>(dict: &Dictionary<K, V, S>, writer: &mut MemoryPackWriter) {
    let count = dict.len();
    let payload = count * mem::size_of::<Entry<K, V>>();
    let total = COLLECTION_HEADER_SIZE + payload;
    let dst = writer.reserve_uninit(total);

    // SAFETY: `total` bytes reserved at `dst`; `Entry<K, V>` matches LE wire
    // layout.
    unsafe {
        dst.cast::<i32>().write_unaligned((count as i32).to_le());

        if payload > 0 {
            ptr::copy_nonoverlapping(
                entries_ptr(dict).cast::<u8>(),
                dst.add(COLLECTION_HEADER_SIZE),
                payload
            );
        }

        writer.advance_len(total);
    }
}

#[inline(always)]
fn serialize_fixed<K: MemoryPackSerialize, V: MemoryPackSerialize, S>(
    dict: &Dictionary<K, V, S>,
    writer: &mut MemoryPackWriter,
    (key_size, val_size): (usize, usize)
) {
    let count = dict.len();
    let total = COLLECTION_HEADER_SIZE + count * (key_size + val_size);
    let dst = writer.reserve_uninit(total);

    // SAFETY: `total` bytes reserved at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((count as i32).to_le());
        write_fixed_entries(entries(dict), dst.add(COLLECTION_HEADER_SIZE), (key_size, val_size));
        writer.advance_len(total);
    }
}

/// # Safety
/// Caller must ensure `cur` has room for `items.len() * (key_size + val_size)`
/// bytes.
#[inline(always)]
unsafe fn write_fixed_entries<K: MemoryPackSerialize, V: MemoryPackSerialize>(
    items: &[Entry<K, V>],
    mut cur: *mut u8,
    (key_size, val_size): (usize, usize)
) -> *mut u8 {
    let stride = key_size + val_size;
    // SAFETY: caller reserved `items.len() * stride` bytes at `cur`.

    unsafe {
        for entry in items {
            entry.key.write_fixed_unchecked(cur);
            entry.value.write_fixed_unchecked(cur.add(key_size));
            cur = cur.add(stride);
        }
    }

    cur
}

/// # Safety
/// Caller must ensure `cur` has room for all entries' serialized bytes.
#[inline(always)]
unsafe fn write_non_compat_utf8<K: MemoryPackSerialize, V: MemoryPackSerialize>(
    items: &[Entry<K, V>],
    mut cur: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved enough bytes at `cur` for every entry.
    unsafe {
        if let (Some(key_size), Some(val_size)) = (K::FIXED_SIZE, V::FIXED_SIZE) {
            return write_fixed_entries(items, cur, (key_size, val_size));
        }

        for entry in items {
            cur = entry.key.write_to_ptr_utf8(cur);
            cur = entry.value.write_to_ptr_utf8(cur);
        }
    }

    cur
}

#[inline(always)]
fn serialize_utf8_entries<K: MemoryPackSerialize, V: MemoryPackSerialize, S>(
    dict: &Dictionary<K, V, S>,
    writer: &mut MemoryPackWriter
) {
    let (mut cur, mut end) = spare_bounds(writer);
    // SAFETY: `cur..end` stays within `writer.buffer` capacity and written
    // bytes are committed.

    unsafe {
        for entry in entries(dict) {
            let need = entry.key.serialized_size_hint() + entry.value.serialized_size_hint();

            if need > end.offset_from_unsigned(cur) {
                (cur, end) = grow_utf8_buffer(writer, cur, need);
            }

            cur = entry.key.write_to_ptr_utf8(cur);
            cur = entry.value.write_to_ptr_utf8(cur);
        }

        let len = cur.offset_from_unsigned(writer.buffer.as_ptr());
        writer.buffer.set_len(len);
    }
}

#[inline(always)]
const fn spare_bounds(writer: &mut MemoryPackWriter) -> (*mut u8, *mut u8) {
    let len = writer.buffer.len();
    let cap = writer.buffer.capacity();
    let base = writer.buffer.as_mut_ptr();

    // SAFETY: `len <= cap` for any valid `Vec`.
    unsafe { (base.add(len), base.add(cap)) }
}

/// # Safety
/// `cur` must lie within `writer.buffer`'s allocated range at or past its
/// initialized prefix.
#[cold]
#[inline(never)]
unsafe fn grow_utf8_buffer(
    writer: &mut MemoryPackWriter,
    cur: *mut u8,
    need: usize
) -> (*mut u8, *mut u8) {
    // SAFETY: caller ensures `cur` is at the end of initialized bytes in
    // `writer.buffer`.

    unsafe {
        let written = cur.offset_from_unsigned(writer.buffer.as_ptr());
        writer.buffer.set_len(written);
        writer.buffer.reserve(need);
        let base = writer.buffer.as_mut_ptr();
        (base.add(written), base.add(writer.buffer.capacity()))
    }
}

#[inline(always)]
fn entries_size_hint<K: MemoryPackSerialize, V: MemoryPackSerialize>(
    items: &[Entry<K, V>]
) -> usize {
    if let Some(key_size) = ser_fixed_size::<K>() {
        return items.len() * key_size + sum_entries(items, |e| e.value.serialized_size_hint());
    }
    if let Some(val_size) = ser_fixed_size::<V>() {
        return items.len() * val_size + sum_entries(items, |e| e.key.serialized_size_hint());
    }

    sum_entries(items, |e| e.key.serialized_size_hint() + e.value.serialized_size_hint())
}

#[inline(always)]
fn sum_entries<K, V>(items: &[Entry<K, V>], size_of: impl Fn(&Entry<K, V>) -> usize) -> usize {
    items.iter().map(size_of).sum()
}
