use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque};
use std::hash::Hash;
use std::{mem, ptr};

#[cfg(feature = "ahash")]
use ahash::{AHashMap, AHashSet};
#[cfg(feature = "hashbrown")]
use hashbrown::HashMap as HashbrownHashMap;
#[cfg(feature = "hashbrown")]
use hashbrown::HashSet as HashbrownHashSet;
#[cfg(feature = "fxhash")]
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MemoryPackError;
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

#[cold]
#[inline(never)]
fn grow_buffer_for_entry(
    buffer: &mut Vec<u8>,
    cur_len: usize,
    need: usize
) -> (*mut u8, *mut u8, *mut u8) {
    // SAFETY: caller ensures `0..cur_len` bytes are initialized in `buffer`.
    unsafe { buffer.set_len(cur_len); }
    buffer.reserve(need);
    let base = buffer.as_mut_ptr();
    // SAFETY: `base..base + capacity` is within `buffer`'s allocation.
    unsafe { (base, base.add(cur_len), base.add(buffer.capacity())) }
}

#[inline(always)]
unsafe fn write_slice_elements_utf8<T: MemoryPackSerialize>(values: &[T], dst: *mut u8) -> *mut u8 {
    if T::IS_UNMANAGED_LE {
        let byte_length = mem::size_of_val(values);
        // SAFETY: caller reserved `byte_length` bytes and unmanaged LE types have identical wire layout.
        unsafe {
            ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), dst, byte_length);
            return dst.add(byte_length);
        }
    }
    if let Some(elem_size) = T::FIXED_SIZE {
        let mut cur = dst;
        for value in values {
            // SAFETY: caller reserved `values.len() * elem_size` bytes.
            unsafe {
                value.write_fixed_unchecked(cur);
                cur = cur.add(elem_size);
            }
        }
        return cur;
    }
    let mut cur = dst;
    for value in values {
        // SAFETY: caller reserved `serialized_size_hint()` bytes.
        cur = unsafe { value.write_to_ptr_utf8(cur) };
    }
    cur
}

#[inline(always)]
unsafe fn write_slice_with_header_utf8<T: MemoryPackSerialize>(
    values: &[T],
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved at least 4 + payload bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((values.len() as i32).to_le());
        write_slice_elements_utf8(values, dst.add(4))
    }
}

#[inline(always)]
unsafe fn write_iter_with_header_utf8<'a, T: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = &'a T>,
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved at least 4 + payload bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((len as i32).to_le());
        let mut cur = dst.add(4);
        if let Some(elem_size) = T::FIXED_SIZE {
            for item in iter {
                item.write_fixed_unchecked(cur);
                cur = cur.add(elem_size);
            }
        } else {
            for item in iter {
                cur = item.write_to_ptr_utf8(cur);
            }
        }
        cur
    }
}

#[inline(always)]
unsafe fn write_map_with_header_utf8<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved at least 4 + payload bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((len as i32).to_le());
        let mut cur = dst.add(4);
        if let (Some(ks), Some(vs)) = (K::FIXED_SIZE, V::FIXED_SIZE) {
            let stride = ks + vs;
            for (key, value) in iter {
                key.write_fixed_unchecked(cur);
                value.write_fixed_unchecked(cur.add(ks));
                cur = cur.add(stride);
            }
        } else {
            for (key, value) in iter {
                cur = key.write_to_ptr_utf8(cur);
                cur = value.write_to_ptr_utf8(cur);
            }
        }
        cur
    }
}

#[inline]
fn serialize_map_entries_utf8<'a, K, V>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError>
where
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
{
    write_collection_header(writer, len)?;
    let start_len = writer.buffer.len();
    let cap = writer.buffer.capacity();
    let mut base = writer.buffer.as_mut_ptr();
    // SAFETY: `start_len <= cap` within `writer.buffer`'s allocation.
    let mut cur = unsafe { base.add(start_len) };
    let mut end_cap = unsafe { base.add(cap) };

    for (key, value) in iter {
        let need = key.serialized_size_hint() + value.serialized_size_hint();
        // SAFETY: `cur <= end_cap` within `writer.buffer`'s allocation.
        if unsafe { end_cap.offset_from_unsigned(cur) } < need {
            // SAFETY: `base <= cur`.
            let cur_len = unsafe { cur.offset_from_unsigned(base) };
            (base, cur, end_cap) = grow_buffer_for_entry(&mut writer.buffer, cur_len, need);
        }
        // SAFETY: `end_cap - cur >= need` leaves enough space for `key` and `value`.
        unsafe {
            cur = key.write_to_ptr_utf8(cur);
            cur = value.write_to_ptr_utf8(cur);
        }
    }

    // SAFETY: `0..cur - base` bytes are initialized and `cur <= end_cap`.
    unsafe {
        let final_len = cur.offset_from_unsigned(base);
        writer.buffer.set_len(final_len);
    }
    Ok(())
}

#[inline(always)]
fn serialize_map_entries<'a, K, V>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError>
where
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
{
    if let (Some(ks), Some(vs)) = (K::FIXED_SIZE, V::FIXED_SIZE) {
        let stride = ks + vs;
        let total = 4 + len * stride;
        let dst = writer.reserve_uninit(total);
        // SAFETY: `total` bytes reserved at `dst`.
        unsafe {
            dst.cast::<i32>().write_unaligned((len as i32).to_le());
            let mut cur = dst.add(4);
            for (key, value) in iter {
                key.write_fixed_unchecked(cur);
                value.write_fixed_unchecked(cur.add(ks));
                cur = cur.add(stride);
            }
            writer.advance_len(total);
        }
        return Ok(());
    }

    if writer.is_utf8() && K::SUPPORTS_DIRECT_UTF8_WRITE && V::SUPPORTS_DIRECT_UTF8_WRITE {
        return serialize_map_entries_utf8(len, iter, writer);
    }

    write_collection_header(writer, len)?;
    for (key, value) in iter {
        key.serialize(writer)?;
        value.serialize(writer)?;
    }
    Ok(())
}

#[inline]
fn size_hint_map<'a, K, V>(len: usize, iter: impl Iterator<Item = (&'a K, &'a V)>) -> usize
where
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
{
    if let (Some(ks), Some(vs)) = (K::FIXED_SIZE, V::FIXED_SIZE) {
        return 4 + len * (ks + vs);
    }
    if let Some(ks) = K::FIXED_SIZE {
        return 4 + len * ks + iter.map(|(_, v)| v.serialized_size_hint()).sum::<usize>();
    }
    if let Some(vs) = V::FIXED_SIZE {
        return 4 + len * vs + iter.map(|(k, _)| k.serialized_size_hint()).sum::<usize>();
    }
    4 + iter
        .map(|(key, value)| key.serialized_size_hint() + value.serialized_size_hint())
        .sum::<usize>()
}

#[inline(always)]
fn deserialize_map_into<'de, K, V, M>(
    reader: &mut MemoryPackReader<'de>,
    empty: fn() -> M,
    with_capacity: impl FnOnce(usize) -> M,
    mut insert: impl FnMut(&mut M, K, V)
) -> Result<M, MemoryPackError>
where
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>
{
    let count = reader.read_i32()?;
    let Some(capacity) = validate_size(count)? else {
        return Ok(empty());
    };

    if let (Some(ks), Some(vs)) = (K::FIXED_SIZE, V::FIXED_SIZE) {
        let stride = ks + vs;
        let total = capacity.checked_mul(stride).ok_or_else(err_eof)?;
        let mut src = reader.read_ptr(total)?;
        let mut map = with_capacity(capacity);
        for _ in 0..capacity {
            // SAFETY: `total == capacity * stride` readable bytes starting at `src`.
            let (key, value) = unsafe {
                (
                    K::read_fixed_unchecked(src)?,
                    V::read_fixed_unchecked(src.add(ks))?
                )
            };
            insert(&mut map, key, value);
            // SAFETY: advancing within `total`.
            src = unsafe { src.add(stride) };
        }
        return Ok(map);
    }

    if K::IS_UTF8_STRING_DESER && V::IS_UTF8_STRING_DESER {
        let min_bytes = capacity.checked_mul(8).ok_or_else(err_eof)?;
        if reader.remaining() < min_bytes {
            return Err(err_eof());
        }
        let mut map = with_capacity(capacity);
        let mut ptr = reader.as_ptr();
        let end = reader.end_ptr();
        for _ in 0..capacity {
            // SAFETY: `K::IS_UTF8_STRING_DESER && V::IS_UTF8_STRING_DESER` and `ptr <= end`.
            let key = unsafe { K::read_string_cursor(&mut ptr, end)? };
            // SAFETY: `ptr <= end` after reading `key`.
            let value = unsafe { V::read_string_cursor(&mut ptr, end)? };
            insert(&mut map, key, value);
        }
        // SAFETY: `ptr` stayed within `[reader.as_ptr(), end]`.
        unsafe { reader.set_ptr(ptr); }
        return Ok(map);
    }

    let min_entry = K::MIN_WIRE_SIZE + V::MIN_WIRE_SIZE;
    if min_entry > 0 {
        let min_bytes = capacity.checked_mul(min_entry).ok_or_else(err_eof)?;
        if reader.remaining() < min_bytes {
            return Err(err_eof());
        }
    }

    let mut map = with_capacity(capacity);
    for _ in 0..capacity {
        insert(&mut map, K::deserialize(reader)?, V::deserialize(reader)?);
    }
    Ok(map)
}

#[inline]
fn serialize_iter_with_header<'a, T: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = &'a T>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    if let Some(elem_size) = T::FIXED_SIZE {
        let total = 4 + len * elem_size;
        let dst = writer.reserve_uninit(total);
        // SAFETY: `total` bytes reserved at `dst`.
        unsafe {
            dst.cast::<i32>().write_unaligned((len as i32).to_le());
            let mut cur = dst.add(4);
            for item in iter {
                item.write_fixed_unchecked(cur);
                cur = cur.add(elem_size);
            }
            writer.advance_len(total);
        }
        return Ok(());
    }

    write_collection_header(writer, len)?;
    for item in iter {
        item.serialize(writer)?;
    }
    Ok(())
}

#[inline]
fn size_hint_iter<'a, T: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = &'a T>
) -> usize {
    if let Some(elem_size) = T::FIXED_SIZE {
        return 4 + len * elem_size;
    }
    4 + iter.map(MemoryPackSerialize::serialized_size_hint).sum::<usize>()
}

#[inline]
fn deserialize_nullable_collection<'de, C: MemoryPackDeserialize<'de>>(
    reader: &mut MemoryPackReader<'de>
) -> Result<Option<C>, MemoryPackError> {
    if reader.peek_i32_le() == Some(NULL_COLLECTION_LENGTH) {
        // SAFETY: `peek_i32_le` verified at least 4 bytes remain.
        unsafe { reader.advance_unchecked(COLLECTION_HEADER_SIZE); }
        return Ok(None);
    }
    C::deserialize(reader).map(Some)
}

#[inline]
fn deserialize_seq_into<'de, T: MemoryPackDeserialize<'de>, C>(
    reader: &mut MemoryPackReader<'de>,
    empty: fn() -> C,
    with_capacity: impl FnOnce(usize) -> C,
    mut insert: impl FnMut(&mut C, T)
) -> Result<C, MemoryPackError> {
    let size = reader.read_i32()?;
    let Some(capacity) = validate_size(size)? else {
        return Ok(empty());
    };

    if let Some(elem_size) = T::FIXED_SIZE {
        let total = capacity.checked_mul(elem_size).ok_or_else(err_eof)?;
        let mut src = reader.read_ptr(total)?;
        let mut out = with_capacity(capacity);
        for _ in 0..capacity {
            // SAFETY: `total == capacity * elem_size` readable bytes starting at `src`.
            let item = unsafe { T::read_fixed_unchecked(src)? };
            insert(&mut out, item);
            // SAFETY: advancing within `total`.
            src = unsafe { src.add(elem_size) };
        }
        return Ok(out);
    }

    if T::MIN_WIRE_SIZE > 0 {
        let min_bytes = capacity
            .checked_mul(T::MIN_WIRE_SIZE)
            .ok_or_else(err_eof)?;
        if reader.remaining() < min_bytes {
            return Err(err_eof());
        }
    }

    let mut out = with_capacity(capacity);
    for _ in 0..capacity {
        insert(&mut out, T::deserialize(reader)?);
    }
    Ok(out)
}

macro_rules! map_serialize_items {
    ($key_type:ty) => {
        const HAS_FAST_SIZE_HINT: bool =
            <$key_type as MemoryPackSerialize>::FIXED_SIZE.is_some() && V::FIXED_SIZE.is_some();
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            <$key_type as MemoryPackSerialize>::SUPPORTS_DIRECT_UTF8_WRITE
                && V::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_USES_COLLECTION_HEADER: bool = true;

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
            unsafe { write_map_with_header_utf8(self.len(), self.iter(), dst) }
        }

        #[inline(always)]
        fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
            serialize_map_entries(self.len(), self.iter(), writer)
        }

        #[inline]
        fn serialize_nullable(
            value: Option<&Self>,
            writer: &mut MemoryPackWriter
        ) -> Result<(), MemoryPackError> {
            match value {
                Some(value) => value.serialize(writer),
                None => writer.write_i32(NULL_COLLECTION_LENGTH)
            }
        }

        #[inline]
        fn nullable_size_hint(value: Option<&Self>) -> usize {
            value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
        }

        #[inline]
        fn serialized_size_hint(&self) -> usize { size_hint_map(self.len(), self.iter()) }
    };
}

macro_rules! seq_serialize_items {
    () => {
        const HAS_FAST_SIZE_HINT: bool = T::FIXED_SIZE.is_some();
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_USES_COLLECTION_HEADER: bool = true;

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
            unsafe { write_iter_with_header_utf8(self.len(), self.iter(), dst) }
        }

        #[inline(always)]
        fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
            serialize_iter_with_header(self.len(), self.iter(), writer)
        }

        #[inline]
        fn serialize_nullable(
            value: Option<&Self>,
            writer: &mut MemoryPackWriter
        ) -> Result<(), MemoryPackError> {
            match value {
                Some(value) => value.serialize(writer),
                None => writer.write_i32(NULL_COLLECTION_LENGTH)
            }
        }

        #[inline]
        fn nullable_size_hint(value: Option<&Self>) -> usize {
            value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
        }

        #[inline]
        fn serialized_size_hint(&self) -> usize { size_hint_iter(self.len(), self.iter()) }
    };
}

macro_rules! impl_std_hashmap {
    ($key_type:ty $(, $key_lifetime:lifetime)?) => {
        impl<'de $(: $key_lifetime, $key_lifetime)?, V: MemoryPackDeserialize<'de> + Default> MemoryPackDeserialize<'de>
            for HashMap<$key_type, V>
        {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool =
                <$key_type as MemoryPackDeserialize<'de>>::USES_OPTIONAL_STATE
                    || V::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_map_into(reader, Self::new, Self::with_capacity, |map, k, v| {
                    map.insert(k, v);
                })
            }

            #[inline]
            fn deserialize_nullable(
                reader: &mut MemoryPackReader<'de>
            ) -> Result<Option<Self>, MemoryPackError> {
                deserialize_nullable_collection(reader)
            }
        }

        impl<$($key_lifetime,)? V: MemoryPackSerialize> MemoryPackSerialize for HashMap<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

macro_rules! impl_btreemap {
    ($key_type:ty) => {
        impl<'de, V: MemoryPackDeserialize<'de> + Default> MemoryPackDeserialize<'de>
            for BTreeMap<$key_type, V>
        {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool =
                <$key_type as MemoryPackDeserialize<'de>>::USES_OPTIONAL_STATE
                    || V::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_map_into(
                    reader,
                    Self::new,
                    |_| Self::new(),
                    |map, k, v| {
                        map.insert(k, v);
                    }
                )
            }

            #[inline]
            fn deserialize_nullable(
                reader: &mut MemoryPackReader<'de>
            ) -> Result<Option<Self>, MemoryPackError> {
                deserialize_nullable_collection(reader)
            }
        }

        impl<V: MemoryPackSerialize> MemoryPackSerialize for BTreeMap<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

#[cfg(feature = "hashbrown")]
macro_rules! impl_hashbrown_hashmap {
    ($key_type:ty) => {
        impl<'de, V: MemoryPackDeserialize<'de> + Default> MemoryPackDeserialize<'de>
            for HashbrownHashMap<$key_type, V>
        {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool =
                <$key_type as MemoryPackDeserialize<'de>>::USES_OPTIONAL_STATE
                    || V::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_map_into(reader, Self::new, Self::with_capacity, |map, k, v| {
                    map.insert(k, v);
                })
            }

            #[inline]
            fn deserialize_nullable(
                reader: &mut MemoryPackReader<'de>
            ) -> Result<Option<Self>, MemoryPackError> {
                deserialize_nullable_collection(reader)
            }
        }

        impl<V: MemoryPackSerialize> MemoryPackSerialize for HashbrownHashMap<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

#[cfg(feature = "ahash")]
macro_rules! impl_ahash_hashmap {
    ($key_type:ty) => {
        impl<'de, V: MemoryPackDeserialize<'de> + Default> MemoryPackDeserialize<'de>
            for AHashMap<$key_type, V>
        {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool =
                <$key_type as MemoryPackDeserialize<'de>>::USES_OPTIONAL_STATE
                    || V::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_map_into(reader, Self::new, Self::with_capacity, |map, k, v| {
                    map.insert(k, v);
                })
            }

            #[inline]
            fn deserialize_nullable(
                reader: &mut MemoryPackReader<'de>
            ) -> Result<Option<Self>, MemoryPackError> {
                deserialize_nullable_collection(reader)
            }
        }

        impl<V: MemoryPackSerialize> MemoryPackSerialize for AHashMap<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

#[cfg(feature = "fxhash")]
macro_rules! impl_fxhash_hashmap {
    ($key_type:ty) => {
        impl<'de, V: MemoryPackDeserialize<'de> + Default> MemoryPackDeserialize<'de>
            for FxHashMap<$key_type, V>
        {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool =
                <$key_type as MemoryPackDeserialize<'de>>::USES_OPTIONAL_STATE
                    || V::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_map_into(
                    reader,
                    Self::default,
                    |capacity| Self::with_capacity_and_hasher(capacity, rustc_hash::FxBuildHasher),
                    |map, k, v| {
                        map.insert(k, v);
                    }
                )
            }

            #[inline]
            fn deserialize_nullable(
                reader: &mut MemoryPackReader<'de>
            ) -> Result<Option<Self>, MemoryPackError> {
                deserialize_nullable_collection(reader)
            }
        }

        impl<V: MemoryPackSerialize> MemoryPackSerialize for FxHashMap<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for Vec<T> {
    const HAS_FAST_SIZE_HINT: bool = T::FIXED_SIZE.is_some();
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = true;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
        unsafe { write_slice_with_header_utf8(self, dst) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        T::serialize_slice_with_header(self, writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { size_hint_iter(self.len(), self.iter()) }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        match value {
            Some(value) => value.serialize(writer),
            None => writer.write_i32(NULL_COLLECTION_LENGTH)
        }
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for Vec<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let size = reader.read_i32()?;

        validate_size(size)?
            .map_or_else(|| Ok(Self::new()), |capacity| T::deserialize_many(reader, capacity))
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        let size = reader.read_i32()?;

        if size == NULL_COLLECTION_LENGTH {
            return Ok(None);
        }

        if size == 0 {
            return Ok(Some(Self::new()));
        }

        if size < 0 {
            return Err(MemoryPackError::InvalidLength(size));
        }

        Ok(Some(T::deserialize_many(reader, size as usize)?))
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for VecDeque<T> {
    const HAS_FAST_SIZE_HINT: bool = T::FIXED_SIZE.is_some();
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = true;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        let (a, b) = self.as_slices();
        // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
        unsafe {
            dst.cast::<i32>().write_unaligned((self.len() as i32).to_le());
            let cur = write_slice_elements_utf8(a, dst.add(4));
            write_slice_elements_utf8(b, cur)
        }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        serialize_iter_with_header(self.len(), self.iter(), writer)
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        match value {
            Some(value) => value.serialize(writer),
            None => writer.write_i32(NULL_COLLECTION_LENGTH)
        }
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { size_hint_iter(self.len(), self.iter()) }
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for VecDeque<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        Vec::<T>::deserialize(reader).map(Self::from)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for LinkedList<T> {
    seq_serialize_items!();
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for LinkedList<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(reader, Self::new, |_| Self::new(), Self::push_back)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

impl<T: MemoryPackSerialize + Eq + Hash> MemoryPackSerialize for HashSet<T> {
    seq_serialize_items!();
}

impl<'de, T: MemoryPackDeserialize<'de> + Eq + Hash> MemoryPackDeserialize<'de> for HashSet<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(reader, Self::new, Self::with_capacity, |set, item| {
            set.insert(item);
        })
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

impl<T: MemoryPackSerialize + Ord> MemoryPackSerialize for BTreeSet<T> {
    seq_serialize_items!();
}

impl<'de, T: MemoryPackDeserialize<'de> + Ord> MemoryPackDeserialize<'de> for BTreeSet<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(reader, Self::new, |_| Self::new(), |set, item| {
            set.insert(item);
        })
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

#[cfg(feature = "hashbrown")]
impl<T: MemoryPackSerialize + Eq + Hash> MemoryPackSerialize for HashbrownHashSet<T> {
    seq_serialize_items!();
}

#[cfg(feature = "hashbrown")]
impl<'de, T: MemoryPackDeserialize<'de> + Eq + Hash> MemoryPackDeserialize<'de>
    for HashbrownHashSet<T>
{
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(reader, Self::new, Self::with_capacity, |set, item| {
            set.insert(item);
        })
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

#[cfg(feature = "ahash")]
impl<T: MemoryPackSerialize + Eq + Hash> MemoryPackSerialize for AHashSet<T> {
    seq_serialize_items!();
}

#[cfg(feature = "ahash")]
impl<'de, T: MemoryPackDeserialize<'de> + Eq + Hash> MemoryPackDeserialize<'de> for AHashSet<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(reader, Self::new, Self::with_capacity, |set, item| {
            set.insert(item);
        })
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

#[cfg(feature = "fxhash")]
impl<T: MemoryPackSerialize + Eq + Hash> MemoryPackSerialize for FxHashSet<T> {
    seq_serialize_items!();
}

#[cfg(feature = "fxhash")]
impl<'de, T: MemoryPackDeserialize<'de> + Eq + Hash> MemoryPackDeserialize<'de> for FxHashSet<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        deserialize_seq_into(
            reader,
            Self::default,
            |capacity| Self::with_capacity_and_hasher(capacity, rustc_hash::FxBuildHasher),
            |set, item| {
                set.insert(item);
            }
        )
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

impl_std_hashmap!(String);

impl_std_hashmap!(&'key str, 'key);

impl_std_hashmap!(i8);

impl_std_hashmap!(u8);

impl_std_hashmap!(i16);

impl_std_hashmap!(u16);

impl_std_hashmap!(i32);

impl_std_hashmap!(u32);

impl_std_hashmap!(i64);

impl_std_hashmap!(u64);

impl_std_hashmap!(i128);

impl_std_hashmap!(u128);

impl_std_hashmap!(char);

impl_btreemap!(String);

impl_btreemap!(i8);

impl_btreemap!(u8);

impl_btreemap!(i16);

impl_btreemap!(u16);

impl_btreemap!(i32);

impl_btreemap!(u32);

impl_btreemap!(i64);

impl_btreemap!(u64);

impl_btreemap!(i128);

impl_btreemap!(u128);

impl_btreemap!(char);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(String);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(i8);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(u8);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(i16);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(u16);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(i32);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(u32);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(i64);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(u64);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(i128);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(u128);

#[cfg(feature = "hashbrown")]
impl_hashbrown_hashmap!(char);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(String);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(i8);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(u8);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(i16);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(u16);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(i32);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(u32);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(i64);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(u64);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(i128);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(u128);

#[cfg(feature = "ahash")]
impl_ahash_hashmap!(char);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(String);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(i8);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(u8);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(i16);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(u16);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(i32);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(u32);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(i64);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(u64);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(i128);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(u128);

#[cfg(feature = "fxhash")]
impl_fxhash_hashmap!(char);

impl<T: MemoryPackSerialize> MemoryPackSerialize for &[T] {
    const HAS_FAST_SIZE_HINT: bool = T::FIXED_SIZE.is_some();
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = true;

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
        unsafe { write_slice_with_header_utf8(self, dst) }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        T::serialize_slice_with_header(self, writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { size_hint_iter(self.len(), self.iter()) }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        match value {
            Some(value) => value.serialize(writer),
            None => writer.write_i32(NULL_COLLECTION_LENGTH)
        }
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize {
        value.map_or(COLLECTION_HEADER_SIZE, Self::serialized_size_hint)
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for &T {
    const FIXED_SIZE: Option<usize> = T::FIXED_SIZE;
    const NULLABLE_FIXED_SIZE: Option<usize> = T::NULLABLE_FIXED_SIZE;
    const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;
    const SUPPORTS_DIRECT_UTF8_WRITE: bool = T::SUPPORTS_DIRECT_UTF8_WRITE;
    const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = T::NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE;
    const IS_UTF8_STRING: bool = T::IS_UTF8_STRING;
    const IS_UNMANAGED_LE: bool = T::IS_UNMANAGED_LE;
    const NULLABLE_USES_COLLECTION_HEADER: bool = T::NULLABLE_USES_COLLECTION_HEADER;

    #[inline(always)]
    unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
        // SAFETY: caller ensures `T::FIXED_SIZE` capacity.
        unsafe { T::write_fixed_unchecked(self, dst); }
    }

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        // SAFETY: caller ensures `T::SUPPORTS_DIRECT_UTF8_WRITE` and capacity.
        unsafe { T::write_to_ptr_utf8(self, dst) }
    }

    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        T::serialize(self, writer)
    }

    #[inline]
    fn serialize_nullable(
        value: Option<&Self>,
        writer: &mut MemoryPackWriter
    ) -> Result<(), MemoryPackError> {
        T::serialize_nullable(value.copied(), writer)
    }

    #[inline]
    fn nullable_size_hint(value: Option<&Self>) -> usize { T::nullable_size_hint(value.copied()) }

    #[inline]
    fn serialized_size_hint(&self) -> usize { T::serialized_size_hint(self) }
}

impl<'de: 'value, 'value> MemoryPackDeserialize<'de> for &'value [u8] {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = false;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let length = reader.read_i32()?;
        let count = validate_size(length)?.unwrap_or_default();

        reader.read_bytes(count)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        let length = reader.read_i32()?;

        if length == NULL_COLLECTION_LENGTH {
            return Ok(None);
        }

        reader.rewind(COLLECTION_HEADER_SIZE)?;

        Self::deserialize(reader).map(Some)
    }
}

#[inline(always)]
const fn validate_size(size: i32) -> Result<Option<usize>, MemoryPackError> {
    match size {
        NULL_COLLECTION_LENGTH | 0 => Ok(None),
        s if s < 0 => Err(MemoryPackError::InvalidLength(s)),
        s => Ok(Some(s as usize))
    }
}

#[inline(always)]
fn write_collection_header(
    writer: &mut MemoryPackWriter,
    len: usize
) -> Result<(), MemoryPackError> {
    writer.write_i32(len as i32)
}
