use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "ahash")]
use ahash::AHashMap;
#[cfg(feature = "hashbrown")]
use hashbrown::HashMap as HashbrownHashMap;
#[cfg(feature = "fxhash")]
use rustc_hash::FxHashMap;

use crate::error::MemoryPackError;
use crate::io::collection::{
    check_collection_bytes,
    deserialize_nullable_collection,
    validate_collection_length,
    write_length
};
use crate::io::helpers::{
    TrustedFastPath,
    combine_trusted,
    de_fixed_size,
    de_is_utf8_string,
    ser_fixed_size,
    ser_supports_direct_utf8
};
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! map_serialize_items {
    ($key_type:ty) => {
        const HAS_FAST_SIZE_HINT: bool =
            ser_fixed_size::<$key_type>().is_some() && ser_fixed_size::<V>().is_some();
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_USES_COLLECTION_HEADER: bool = true;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            ser_supports_direct_utf8::<$key_type>() && ser_supports_direct_utf8::<V>();
        const TRUSTED_FAST_PATH: Option<TrustedFastPath> = combine_trusted(
            <$key_type as MemoryPackSerialize>::TRUSTED_FAST_PATH,
            V::TRUSTED_FAST_PATH
        );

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

macro_rules! map_deserialize_items {
    ($key:ty, $create:expr) => {
        const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
        const USES_OPTIONAL_STATE: bool = <$key>::USES_OPTIONAL_STATE || V::USES_OPTIONAL_STATE;

        #[inline(always)]
        fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
            deserialize_map_into(reader, $create, |map, key, value| {
                map.insert(key, value);
            })
        }

        #[inline]
        fn deserialize_nullable(
            reader: &mut MemoryPackReader<'de>
        ) -> Result<Option<Self>, MemoryPackError> {
            deserialize_nullable_collection(reader)
        }
    };
}

macro_rules! impl_map {
    ($map:ident, $create:expr, $key_type:ty $(, $key_lifetime:lifetime)?) => {
        impl<'de $(: $key_lifetime, $key_lifetime)?, V: MemoryPackDeserialize<'de> + Default>
            MemoryPackDeserialize<'de> for $map<$key_type, V>
        {
            map_deserialize_items!($key_type, $create);
        }

        impl<$($key_lifetime,)? V: MemoryPackSerialize> MemoryPackSerialize for $map<$key_type, V> {
            map_serialize_items!($key_type);
        }
    };
}

macro_rules! impl_maps {
    ($($key:ty),+) => {
        $(
            impl_map!(HashMap, Self::with_capacity, $key);
            impl_map!(BTreeMap, |_| Self::new(), $key);
            #[cfg(feature = "hashbrown")]
            impl_map!(HashbrownHashMap, Self::with_capacity, $key);
            #[cfg(feature = "ahash")]
            impl_map!(AHashMap, Self::with_capacity, $key);
            #[cfg(feature = "fxhash")]
            impl_map!(
                FxHashMap,
                |n| Self::with_capacity_and_hasher(n, rustc_hash::FxBuildHasher),
                $key
            );
        )+
    };
}

impl_maps!(String, i8, u8, i16, u16, i32, u32, i64, u64, i128, u128, char);
impl_map!(HashMap, Self::with_capacity, &'key str, 'key);

#[cold]
#[inline(never)]
fn grow_buffer_for_entry(
    buffer: &mut Vec<u8>,
    cur_len: usize,
    need: usize
) -> (*mut u8, *mut u8, *mut u8) {
    // SAFETY: caller ensures `0..cur_len` bytes are initialized in `buffer`.
    unsafe {
        buffer.set_len(cur_len);
    }
    buffer.reserve(need);

    let base = buffer.as_mut_ptr();

    // SAFETY: `base..base + capacity` is within `buffer`'s allocation.
    unsafe { (base, base.add(cur_len), base.add(buffer.capacity())) }
}

#[inline(always)]
unsafe fn write_map_with_header_utf8<
    'a,
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved 4 + payload bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((len as i32).to_le());
        write_map_entries_ptr_utf8(iter, dst.add(4))
    }
}

#[inline(always)]
unsafe fn write_map_entries_ptr_utf8<
    'a,
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
>(
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    mut cur: *mut u8
) -> *mut u8 {
    if let (Some(ks), Some(vs)) = (ser_fixed_size::<K>(), ser_fixed_size::<V>()) {
        // SAFETY: caller reserved `len * (ks + vs)` bytes at `cur`.
        return unsafe { write_map_entries_fixed_ptr(iter, cur, (ks, vs)) };
    }

    for (key, value) in iter {
        // SAFETY: caller reserved `serialized_size_hint()` bytes.
        unsafe {
            cur = value.write_to_ptr_utf8(key.write_to_ptr_utf8(cur));
        }
    }

    cur
}

#[inline(always)]
unsafe fn write_map_entries_fixed_ptr<
    'a,
    K: MemoryPackSerialize + 'a,
    V: MemoryPackSerialize + 'a
>(
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    mut cur: *mut u8,
    (ks, vs): (usize, usize)
) -> *mut u8 {
    let stride = ks + vs;
    for (key, value) in iter {
        // SAFETY: caller reserved `len * stride` bytes at `cur`.
        unsafe {
            key.write_fixed_unchecked(cur);
            value.write_fixed_unchecked(cur.add(ks));
            cur = cur.add(stride);
        }
    }

    cur
}

#[inline]
fn serialize_map_entries_utf8<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    write_length(writer, len)?;
    let (start_len, base) = (writer.buffer.len(), writer.buffer.as_mut_ptr());

    // SAFETY: `start_len <= capacity` within `writer.buffer`'s allocation.
    let mut state = unsafe { (base, base.add(start_len), base.add(writer.buffer.capacity())) };

    for entry in iter {
        state = write_map_entry_utf8(&mut writer.buffer, state, entry);
    }

    // SAFETY: `0..cur - base` bytes are initialized and `cur <= end_cap`.
    let final_len = unsafe { state.1.offset_from_unsigned(state.0) };

    // SAFETY: `final_len <= capacity` and all bytes are initialized.
    unsafe {
        writer.buffer.set_len(final_len);
    }

    Ok(())
}

#[inline(always)]
fn write_map_entry_utf8<K: MemoryPackSerialize, V: MemoryPackSerialize>(
    buffer: &mut Vec<u8>,
    (mut base, mut cur, mut end_cap): (*mut u8, *mut u8, *mut u8),
    (key, value): (&K, &V)
) -> (*mut u8, *mut u8, *mut u8) {
    let need = key.serialized_size_hint() + value.serialized_size_hint();

    // SAFETY: `base <= cur <= end_cap` within `buffer`'s allocation.
    if unsafe { end_cap.offset_from_unsigned(cur) } < need {
        // SAFETY: `base <= cur`.
        let cur_len = unsafe { cur.offset_from_unsigned(base) };
        (base, cur, end_cap) = grow_buffer_for_entry(buffer, cur_len, need);
    }

    // SAFETY: `end_cap - cur >= need` covers both `key` and `value`.
    unsafe {
        cur = value.write_to_ptr_utf8(key.write_to_ptr_utf8(cur));
    }

    (base, cur, end_cap)
}

#[inline(always)]
fn serialize_map_entries<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    if let (Some(ks), Some(vs)) = (ser_fixed_size::<K>(), ser_fixed_size::<V>()) {
        let total = COLLECTION_HEADER_SIZE + len * (ks + vs);
        let dst = writer.reserve_uninit(total);

        // SAFETY: `total` bytes reserved at `dst`.
        unsafe {
            write_map_with_header_utf8(len, iter, dst);
            writer.advance_len(total);
        }

        return Ok(());
    }

    if writer.is_utf8() && ser_supports_direct_utf8::<K>() && ser_supports_direct_utf8::<V>() {
        return serialize_map_entries_utf8(len, iter, writer);
    }

    serialize_map_entries_fallback(len, iter, writer)
}

#[inline(always)]
fn serialize_map_entries_fallback<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    write_length(writer, len)?;

    for (key, value) in iter {
        key.serialize(writer)?;
        value.serialize(writer)?;
    }

    Ok(())
}

#[inline]
fn size_hint_map<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>
) -> usize {
    let body = match (ser_fixed_size::<K>(), ser_fixed_size::<V>()) {
        (Some(ks), Some(vs)) => len * (ks + vs),
        (Some(ks), None) => len * ks + sum_hints(iter, |(_, v)| v.serialized_size_hint()),
        (None, Some(vs)) => len * vs + sum_hints(iter, |(k, _)| k.serialized_size_hint()),
        (None, None) => {
            sum_hints(iter, |(k, v)| k.serialized_size_hint() + v.serialized_size_hint())
        }
    };
    COLLECTION_HEADER_SIZE + body
}

#[inline(always)]
fn sum_hints<T>(iter: impl Iterator<Item = T>, f: impl Fn(T) -> usize) -> usize {
    iter.map(f).sum()
}

#[inline(always)]
fn deserialize_map_into<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    with_capacity: impl FnOnce(usize) -> M,
    insert: impl FnMut(&mut M, K, V)
) -> Result<M, MemoryPackError> {
    let Some(capacity) = validate_collection_length(reader.read_i32()?)? else {
        return Ok(with_capacity(0));
    };

    if de_fixed_size::<K>().is_some() && de_fixed_size::<V>().is_some() {
        return deserialize_map_fixed(reader, capacity, (with_capacity, insert));
    }

    if de_is_utf8_string::<K>() && de_is_utf8_string::<V>() {
        return deserialize_map_strings(reader, capacity, (with_capacity, insert));
    }

    deserialize_map_dynamic(reader, capacity, (with_capacity, insert))
}

#[inline(always)]
fn deserialize_map_fixed<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> M, impl FnMut(&mut M, K, V))
) -> Result<M, MemoryPackError> {
    let stride = K::FIXED_SIZE.unwrap_or(0) + V::FIXED_SIZE.unwrap_or(0);
    let total = capacity.checked_mul(stride).ok_or_else(err_eof)?;
    let src = reader.read_ptr(total)?;
    let mut map = with_capacity(if stride == 0 { 0 } else { capacity });

    // SAFETY: `src` has `total == capacity * stride` readable bytes.
    unsafe {
        read_map_fixed_items(src, (stride, capacity), (&mut map, &mut insert))?;
    }

    Ok(map)
}

#[inline(always)]
unsafe fn read_map_fixed_items<'de, K, V, M>(
    src: *const u8,
    (stride, capacity): (usize, usize),
    (map, insert): (&mut M, &mut impl FnMut(&mut M, K, V))
) -> Result<(), MemoryPackError>
where
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>
{
    if stride == 0 {
        // SAFETY: zero-sized fixed types read 0 bytes.
        return unsafe { read_map_fixed_zst(src, capacity, (map, insert)) };
    }

    // SAFETY: `capacity * stride` readable bytes at `src`.
    unsafe { read_map_fixed_range(src, src.add(capacity * stride), (map, insert)) }
}

#[inline(always)]
unsafe fn read_map_fixed_zst<
    'de,
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>,
    M
>(
    src: *const u8,
    capacity: usize,
    (map, insert): (&mut M, &mut impl FnMut(&mut M, K, V))
) -> Result<(), MemoryPackError> {
    for _ in 0..capacity {
        // SAFETY: zero-sized fixed types read 0 bytes.
        let (k, v) = unsafe { (K::read_fixed_unchecked(src)?, V::read_fixed_unchecked(src)?) };
        insert(map, k, v);
    }

    Ok(())
}

#[inline(always)]
unsafe fn read_map_fixed_range<'de, K, V, M>(
    mut src: *const u8,
    end: *const u8,
    (map, insert): (&mut M, &mut impl FnMut(&mut M, K, V))
) -> Result<(), MemoryPackError>
where
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>
{
    let (ks, stride) =
        (K::FIXED_SIZE.unwrap_or(0), K::FIXED_SIZE.unwrap_or(0) + V::FIXED_SIZE.unwrap_or(0));

    while src != end {
        // SAFETY: `src < end` with at least `stride` readable bytes.
        let (k, v) = unsafe { read_fixed_pair::<K, V>(src, ks)? };
        insert(map, k, v);
        // SAFETY: advancing within `[src, end]`.
        src = unsafe { src.add(stride) };
    }

    Ok(())
}

#[inline(always)]
unsafe fn read_fixed_pair<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>>(
    src: *const u8,
    ks: usize
) -> Result<(K, V), MemoryPackError> {
    // SAFETY: caller provides `ks + V::FIXED_SIZE` readable bytes at `src`.
    unsafe { Ok((K::read_fixed_unchecked(src)?, V::read_fixed_unchecked(src.add(ks))?)) }
}

#[inline(always)]
fn deserialize_map_strings<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> M, impl FnMut(&mut M, K, V))
) -> Result<M, MemoryPackError> {
    check_collection_bytes(reader, capacity, 8)?;
    let mut map = with_capacity(capacity);
    let (mut ptr, end) = (reader.as_ptr(), reader.end_ptr());

    for _ in 0..capacity {
        // SAFETY: `K` and `V` are UTF-8 strings and `ptr <= end`.
        let (k, v) = unsafe { read_string_pair::<K, V>(&mut ptr, end)? };
        insert(&mut map, k, v);
    }

    // SAFETY: `ptr` stayed within `[reader.as_ptr(), end]`.
    unsafe {
        reader.set_ptr(ptr);
    }

    Ok(map)
}

#[inline(always)]
unsafe fn read_string_pair<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>>(
    ptr: &mut *const u8,
    end: *const u8
) -> Result<(K, V), MemoryPackError> {
    // SAFETY: caller guarantees `K` and `V` are UTF-8 string types and `*ptr <=
    // end`.
    unsafe { Ok((K::read_string_cursor(ptr, end)?, V::read_string_cursor(ptr, end)?)) }
}

#[inline(always)]
fn deserialize_map_dynamic<'de, K, V, M, F, I>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (F, I)
) -> Result<M, MemoryPackError>
where
    K: MemoryPackDeserialize<'de>,
    V: MemoryPackDeserialize<'de>,
    F: FnOnce(usize) -> M,
    I: FnMut(&mut M, K, V)
{
    let min_entry = K::MIN_WIRE_SIZE + V::MIN_WIRE_SIZE;
    check_collection_bytes(reader, capacity, min_entry)?;
    let mut map = with_capacity(if min_entry == 0 { 0 } else { capacity });

    for _ in 0..capacity {
        insert(&mut map, K::deserialize(reader)?, V::deserialize(reader)?);
    }

    Ok(map)
}
