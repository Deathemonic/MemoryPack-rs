use std::hash::{BuildHasher, Hash};
use std::{mem, ptr};

use super::map::{
    Dictionary,
    bcap,
    buckets_mut_ptr,
    entries_mut_ptr,
    entries_ptr,
    insert_preallocated,
    set_len
};
use super::table::{Entry, IndexWidth, MAX_CAP, entry_layout_packed};
use crate::error::MemoryPackError;
use crate::io::helpers::{de_fixed_size, de_is_unmanaged_le, de_is_utf8_string};
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::MemoryPackDeserialize;

trait BucketSlot: Copy {
    fn from_usize(value: usize) -> Self;
    fn to_usize(self) -> usize;
}

impl<K, V, S> Dictionary<K, V, S>
where
    K: Eq + Hash,
    S: BuildHasher + Default
{
    #[inline(always)]
    fn deserialize_bulk_unmanaged(
        reader: &mut MemoryPackReader<'_>,
        count: usize
    ) -> Result<Self, MemoryPackError> {
        let total = count.checked_mul(mem::size_of::<Entry<K, V>>()).ok_or_else(err_eof)?;
        let src = reader.read_ptr(total)?;
        let mut dict = Self::with_capacity_and_hasher(count, S::default());

        // SAFETY: `Entry<K, V>` matches LE wire layout and `dict` has `count`
        // entry slots.
        unsafe {
            if total > 0 {
                ptr::copy_nonoverlapping(src, entries_mut_ptr(&dict).cast::<u8>(), total);
            }

            set_len(&mut dict, count as u32);
            dict.index_bulk_entries(count);
        }

        Ok(dict)
    }

    /// # Safety
    /// `0..count` entries must be initialized, buckets zeroed, and `bcap >=
    /// count * 2`.
    #[inline(always)]
    unsafe fn index_bulk_entries(&mut self, count: usize) {
        // SAFETY: caller guarantees initialized entries and zeroed buckets.
        unsafe {
            match IndexWidth::for_cap(self.capacity() as u32) {
                IndexWidth::U8 => self.index_bulk_typed::<u8>(count),
                IndexWidth::U16 => self.index_bulk_typed::<u16>(count),
                IndexWidth::U32 => self.index_bulk_typed::<u32>(count)
            }
        }
    }

    /// # Safety
    /// `B` must match `IndexWidth::for_cap(self.capacity() as u32)` with
    /// `0..count` live.
    #[inline(always)]
    unsafe fn index_bulk_typed<B: BucketSlot>(&mut self, count: usize) {
        let mask = bcap(self) - 1;
        // SAFETY: `self.capacity() >= count` and bucket pointer is aligned for
        // `B`.

        unsafe {
            let (eptr, bptr) = (entries_ptr(self), buckets_mut_ptr(self).cast::<B>());

            for idx in 0..count {
                let key = &(*eptr.add(idx)).key;
                let mut slot = (self.hasher().hash_one(key) as usize) & mask;

                while let Some(existing) = (*bptr.add(slot)).to_usize().checked_sub(1) {
                    if (*eptr.add(existing)).key == *key {
                        return self.compact_bulk_duplicates(idx, existing, count);
                    }

                    slot = (slot + 1) & mask;
                }

                *bptr.add(slot) = B::from_usize(idx + 1);
            }
        }
    }

    /// # Safety
    /// `Entry<K, V>` must have `!needs_drop()` and `0..total_count` must be
    /// initialized.
    #[cold]
    #[inline(never)]
    unsafe fn compact_bulk_duplicates(&mut self, first: usize, existing: usize, total: usize) {
        // SAFETY: `Entry<K, V>` is `!needs_drop()` and `0..total` were
        // bulk-copied.
        unsafe {
            let eptr = entries_mut_ptr(self);
            let dup_val = ptr::read(&raw const (*eptr.add(first)).value);

            ptr::write(&raw mut (*eptr.add(existing)).value, dup_val);

            let mut write_pos = first;

            for read_pos in (first + 1)..total {
                if self.place_bulk_entry(eptr.add(read_pos).read(), write_pos) {
                    write_pos += 1;
                }
            }

            set_len(self, write_pos as u32);
        }
    }

    /// # Safety
    /// `write_pos < self.capacity()` and `self.capacity() > 0`.
    #[inline(always)]
    unsafe fn place_bulk_entry(&mut self, entry: Entry<K, V>, write_pos: usize) -> bool {
        let mask = bcap(self) - 1;
        let width = IndexWidth::for_cap(self.capacity() as u32);
        let mut slot = (self.hasher().hash_one(&entry.key) as usize) & mask;

        // SAFETY: `self.capacity() > 0` and all bucket indices `< write_pos`.
        unsafe {
            let (bptr, eptr) = (buckets_mut_ptr(self), entries_mut_ptr(self));

            while let Some(idx) = width.read_bucket(bptr, slot).checked_sub(1) {
                let existing = &mut *eptr.add(idx);

                if existing.key == entry.key {
                    existing.value = entry.value;
                    return false;
                }

                slot = (slot + 1) & mask;
            }

            eptr.add(write_pos).write(entry);
            width.write_bucket(bptr, slot, write_pos + 1);

            true
        }
    }
}

impl<'de, K, V, S> Dictionary<K, V, S>
where
    K: MemoryPackDeserialize<'de> + Eq + Hash,
    V: MemoryPackDeserialize<'de>,
    S: BuildHasher + Default
{
    #[inline(always)]
    fn deserialize_with_count(
        reader: &mut MemoryPackReader<'de>,
        count: i32
    ) -> Result<Self, MemoryPackError> {
        let Some(capacity) = validate_size(count)? else {
            return Ok(Self::default());
        };

        if entry_is_deser_wire_compat::<K, V>() && mem::size_of::<Entry<K, V>>() > 0 {
            return Self::deserialize_bulk_unmanaged(reader, capacity);
        }

        if let (Some(key_size), Some(val_size)) = (de_fixed_size::<K>(), de_fixed_size::<V>()) {
            return Self::deserialize_fixed(reader, capacity, (key_size, val_size));
        }

        if de_is_utf8_string::<K>() && de_is_utf8_string::<V>() {
            return Self::deserialize_utf8_strings(reader, capacity);
        }

        Self::deserialize_generic(reader, capacity)
    }

    #[inline(always)]
    fn deserialize_fixed(
        reader: &mut MemoryPackReader<'de>,
        capacity: usize,
        (key_size, val_size): (usize, usize)
    ) -> Result<Self, MemoryPackError> {
        let stride = key_size + val_size;
        let total = capacity.checked_mul(stride).ok_or_else(err_eof)?;
        let src = reader.read_ptr(total)?;
        let mut dict = Self::with_capacity_and_hasher(capacity, S::default());

        // SAFETY: `src` points to `total == capacity * stride` readable bytes.
        unsafe {
            if stride > 0 {
                dict.read_fixed_range(src, src.add(total), (key_size, stride))?;
            } else {
                dict.read_zst_entries(src, capacity)?;
            }
        }

        Ok(dict)
    }

    /// # Safety
    /// `src..end` must be readable and its byte length must be a multiple of
    /// `stride > 0`.
    #[inline(always)]
    unsafe fn read_fixed_range(
        &mut self,
        mut src: *const u8,
        end: *const u8,
        (key_size, stride): (usize, usize)
    ) -> Result<(), MemoryPackError> {
        while src != end {
            // SAFETY: `src < end` and `end - src` is a positive multiple of
            // `stride`.

            let (key, value) = unsafe {
                (K::read_fixed_unchecked(src)?, V::read_fixed_unchecked(src.add(key_size))?)
            };

            insert_preallocated(self, key, value);

            // SAFETY: advancing within `src..end`.
            src = unsafe { src.add(stride) };
        }

        Ok(())
    }

    /// # Safety
    /// `K` and `V` must be zero-sized fixed types and `self` must have capacity
    /// for `capacity`.
    #[inline(always)]
    unsafe fn read_zst_entries(
        &mut self,
        src: *const u8,
        capacity: usize
    ) -> Result<(), MemoryPackError> {
        for _ in 0..capacity {
            // SAFETY: zero-sized fixed types read zero bytes from `src`.
            let (key, value) =
                unsafe { (K::read_fixed_unchecked(src)?, V::read_fixed_unchecked(src)?) };
            insert_preallocated(self, key, value);
        }

        Ok(())
    }

    #[inline(always)]
    fn deserialize_utf8_strings(
        reader: &mut MemoryPackReader<'de>,
        capacity: usize
    ) -> Result<Self, MemoryPackError> {
        let min_bytes = capacity.checked_mul(8).ok_or_else(err_eof)?;

        if reader.remaining_len() < min_bytes {
            return Err(err_eof());
        }

        let mut dict = Self::with_capacity_and_hasher(capacity, S::default());
        dict.read_utf8_string_entries(reader, capacity)?;

        Ok(dict)
    }

    #[inline(always)]
    fn read_utf8_string_entries(
        &mut self,
        reader: &mut MemoryPackReader<'de>,
        capacity: usize
    ) -> Result<(), MemoryPackError> {
        let start = reader.as_ptr();
        let mut cursor = start;

        // SAFETY: `start..end` bounds remaining input; `K` and `V` are UTF-8
        // string types.
        unsafe {
            let end = start.add(reader.remaining_len());

            for _ in 0..capacity {
                let key = K::read_string_cursor(&mut cursor, end)?;
                let value = V::read_string_cursor(&mut cursor, end)?;
                insert_preallocated(self, key, value);
            }

            reader.advance_unchecked(cursor.offset_from_unsigned(start));
        }

        Ok(())
    }

    #[inline(always)]
    fn deserialize_generic(
        reader: &mut MemoryPackReader<'de>,
        capacity: usize
    ) -> Result<Self, MemoryPackError> {
        let min_entry = K::MIN_WIRE_SIZE + V::MIN_WIRE_SIZE;
        let min_bytes = capacity.checked_mul(min_entry).ok_or_else(err_eof)?;

        if reader.remaining_len() < min_bytes {
            return Err(err_eof());
        }

        let mut dict = Self::with_capacity_and_hasher(capacity, S::default());

        for _ in 0..capacity {
            let key = K::deserialize(reader)?;
            let value = V::deserialize(reader)?;
            insert_preallocated(&mut dict, key, value);
        }

        Ok(dict)
    }
}

impl BucketSlot for u8 {
    #[inline(always)]
    fn from_usize(value: usize) -> Self { value as Self }

    #[inline(always)]
    fn to_usize(self) -> usize { usize::from(self) }
}

impl BucketSlot for u16 {
    #[inline(always)]
    fn from_usize(value: usize) -> Self { value as Self }

    #[inline(always)]
    fn to_usize(self) -> usize { usize::from(self) }
}

impl BucketSlot for u32 {
    #[inline(always)]
    fn from_usize(value: usize) -> Self { value as Self }

    #[inline(always)]
    fn to_usize(self) -> usize { self as usize }
}

impl<'de, K, V, S> MemoryPackDeserialize<'de> for Dictionary<K, V, S>
where
    K: MemoryPackDeserialize<'de> + Eq + Hash,
    V: MemoryPackDeserialize<'de>,
    S: BuildHasher + Default
{
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = K::USES_OPTIONAL_STATE || V::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let count = reader.read_i32()?;
        Self::deserialize_with_count(reader, count)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        let count = reader.read_i32()?;
        if count == NULL_COLLECTION_LENGTH {
            return Ok(None);
        }
        Self::deserialize_with_count(reader, count).map(Some)
    }
}

#[inline(always)]
const fn validate_size(size: i32) -> Result<Option<usize>, MemoryPackError> {
    match size {
        NULL_COLLECTION_LENGTH | 0 => Ok(None),
        neg if neg < 0 => Err(MemoryPackError::InvalidLength(neg)),
        pos if (pos as usize) > MAX_CAP => Err(err_eof()),
        pos => Ok(Some(pos as usize))
    }
}

#[inline(always)]
const fn entry_is_deser_wire_compat<
    'de,
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>
>() -> bool {
    de_is_unmanaged_le::<K>()
        && de_is_unmanaged_le::<V>()
        && entry_layout_packed::<K, V>()
        && !mem::needs_drop::<Entry<K, V>>()
}
