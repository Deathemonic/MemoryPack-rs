use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "ahash")]
use ahash::AHashMap;
#[cfg(feature = "hashbrown")]
use hashbrown::HashMap as HashbrownHashMap;
#[cfg(feature = "fxhash")]
use rustc_hash::FxHashMap;

use crate::error::MemoryPackError;
use crate::io::helpers::TrustedFastPath;
use crate::io::{collection, helpers};
use crate::reader::MemoryPackReader;
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! map_serialize_items {
    ($key_type:ty) => {
        const HAS_FAST_SIZE_HINT: bool = helpers::ser_fixed_size::<$key_type>().is_some()
            && helpers::ser_fixed_size::<V>().is_some();
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_USES_COLLECTION_HEADER: bool = true;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = helpers::ser_supports_direct_utf8::<$key_type>()
            && helpers::ser_supports_direct_utf8::<V>();
        const TRUSTED_FAST_PATH: Option<TrustedFastPath> = helpers::combine_trusted(
            <$key_type as MemoryPackSerialize>::TRUSTED_FAST_PATH,
            V::TRUSTED_FAST_PATH
        );

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
            unsafe { write_with_header_utf8(self.len(), self.iter(), dst) }
        }

        #[inline(always)]
        fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
            serialize_entries(self.len(), self.iter(), writer)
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
        fn serialized_size_hint(&self) -> usize { size_hint(self.len(), self.iter()) }
    };
}

macro_rules! map_deserialize_items {
    ($key:ty, $create:expr) => {
        const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
        const USES_OPTIONAL_STATE: bool = <$key>::USES_OPTIONAL_STATE || V::USES_OPTIONAL_STATE;

        #[inline(always)]
        fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
            deserialize_into(reader, $create, |map, key, value| {
                map.insert(key, value);
            })
        }

        #[inline]
        fn deserialize_nullable(
            reader: &mut MemoryPackReader<'de>
        ) -> Result<Option<Self>, MemoryPackError> {
            collection::deserialize_nullable_collection(reader)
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

/// # Safety
/// `dst` must be writable for `4 + payload` bytes matching `iter`.
#[inline(always)]
unsafe fn write_with_header_utf8<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved `4 + payload` bytes at `dst`.
    unsafe {
        dst.cast::<[u8; 4]>().write((len as i32).to_le_bytes());
        write_entries_ptr(iter, dst.add(4))
    }
}

/// # Safety
/// `cur` must be writable for all serialized entries in `iter`.
#[inline(always)]
unsafe fn write_entries_ptr<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    mut cur: *mut u8
) -> *mut u8 {
    if let (Some(ks), Some(vs)) = (helpers::ser_fixed_size::<K>(), helpers::ser_fixed_size::<V>()) {
        // SAFETY: caller reserved `len * (ks + vs)` bytes at `cur`.
        return unsafe { write_entries_fixed(iter, cur, (ks, vs)) };
    }

    for (key, value) in iter {
        // SAFETY: caller reserved `serialized_size_hint()` bytes.
        cur = unsafe { value.write_to_ptr_utf8(key.write_to_ptr_utf8(cur)) };
    }

    cur
}

/// # Safety
/// `cur` must be writable for `iter.len() * (ks + vs)` bytes.
#[inline(always)]
unsafe fn write_entries_fixed<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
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

#[cold]
#[inline(never)]
fn grow_utf8(buffer: &mut Vec<u8>, cur_len: usize, need: usize) -> (*mut u8, *mut u8, *mut u8) {
    // SAFETY: caller initialized `0..cur_len` bytes in `buffer`.
    unsafe {
        buffer.set_len(cur_len);
    }
    buffer.reserve(need);
    let base = buffer.as_mut_ptr();

    // SAFETY: `base..base + capacity` stays within `buffer`'s allocation.
    unsafe { (base, base.add(cur_len), base.add(buffer.capacity())) }
}

#[inline]
fn serialize_entries_utf8<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    collection::write_length(writer, len)?;
    let (start_len, mut base) = (writer.buffer.len(), writer.buffer.as_mut_ptr());

    // SAFETY: `start_len <= capacity` within `writer.buffer`'s allocation.
    let (mut cur, mut end_cap) =
        unsafe { (base.add(start_len), base.add(writer.buffer.capacity())) };

    for (key, value) in iter {
        let need = key.serialized_size_hint() + value.serialized_size_hint();

        // SAFETY: `base <= cur <= end_cap` within `writer.buffer`'s allocation.
        if unsafe { end_cap.offset_from_unsigned(cur) } < need {
            let cur_len = unsafe { cur.offset_from_unsigned(base) };
            (base, cur, end_cap) = grow_utf8(&mut writer.buffer, cur_len, need);
        }

        // SAFETY: `end_cap - cur >= need` covers both `key` and `value`.
        cur = unsafe { value.write_to_ptr_utf8(key.write_to_ptr_utf8(cur)) };
    }

    // SAFETY: `0..cur - base` bytes are initialized and `cur <= end_cap`.
    unsafe {
        writer.buffer.set_len(cur.offset_from_unsigned(base));
    }

    Ok(())
}

#[inline(always)]
fn serialize_entries<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    if helpers::ser_fixed_size::<K>().is_some() && helpers::ser_fixed_size::<V>().is_some() {
        serialize_entries_fixed(len, iter, writer);
        return Ok(());
    }

    if writer.is_utf8()
        && helpers::ser_supports_direct_utf8::<K>()
        && helpers::ser_supports_direct_utf8::<V>()
    {
        return serialize_entries_utf8(len, iter, writer);
    }

    serialize_entries_fallback(len, iter, writer)
}

#[inline(always)]
fn serialize_entries_fixed<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) {
    let stride = K::FIXED_SIZE.unwrap_or(0) + V::FIXED_SIZE.unwrap_or(0);
    let total = COLLECTION_HEADER_SIZE + len * stride;
    let dst = writer.reserve_uninit(total);

    // SAFETY: `total` bytes reserved at `dst`.
    unsafe {
        write_with_header_utf8(len, iter, dst);
        writer.advance_len(total);
    }
}

#[inline(always)]
fn serialize_entries_fallback<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    collection::write_length(writer, len)?;

    for (key, value) in iter {
        key.serialize(writer)?;
        value.serialize(writer)?;
    }

    Ok(())
}

#[inline]
fn size_hint<'a, K: MemoryPackSerialize + 'a, V: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = (&'a K, &'a V)>
) -> usize {
    let body = match (helpers::ser_fixed_size::<K>(), helpers::ser_fixed_size::<V>()) {
        (Some(ks), Some(vs)) => len * (ks + vs),
        (Some(ks), None) => len * ks + iter.map(|(_, v)| v.serialized_size_hint()).sum::<usize>(),
        (None, Some(vs)) => len * vs + iter.map(|(k, _)| k.serialized_size_hint()).sum::<usize>(),
        (None, None) => iter.map(|(k, v)| k.serialized_size_hint() + v.serialized_size_hint()).sum()
    };

    COLLECTION_HEADER_SIZE + body
}

#[inline(always)]
fn deserialize_into<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    with_capacity: impl FnOnce(usize) -> M,
    insert: impl FnMut(&mut M, K, V)
) -> Result<M, MemoryPackError> {
    let Some(capacity) = collection::validate_collection_length(reader.read_i32()?)? else {
        return Ok(with_capacity(0));
    };

    if helpers::de_fixed_size::<K>().is_some() && helpers::de_fixed_size::<V>().is_some() {
        return deserialize_fixed(reader, capacity, (with_capacity, insert));
    }

    if helpers::de_is_utf8_string::<K>() && helpers::de_is_utf8_string::<V>() {
        return deserialize_strings(reader, capacity, (with_capacity, insert));
    }

    deserialize_dynamic(reader, capacity, (with_capacity, insert))
}

#[inline(always)]
fn deserialize_fixed<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> M, impl FnMut(&mut M, K, V))
) -> Result<M, MemoryPackError> {
    let key_size = K::FIXED_SIZE.unwrap_or(0);
    let stride = key_size + V::FIXED_SIZE.unwrap_or(0);
    let total = capacity.checked_mul(stride).ok_or_else(helpers::err_eof)?;
    let bytes = reader.read_bytes(total)?;
    let mut map = with_capacity(if stride == 0 { 0 } else { capacity });

    read_fixed_entries(bytes, (key_size, stride, capacity), (&mut map, &mut insert))?;

    Ok(map)
}

#[inline(always)]
fn read_fixed_entries<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    bytes: &[u8],
    (key_size, stride, capacity): (usize, usize, usize),
    (map, insert): (&mut M, &mut impl FnMut(&mut M, K, V))
) -> Result<(), MemoryPackError> {
    if stride == 0 {
        for _ in 0..capacity {
            // SAFETY: zero-sized fixed types read 0 bytes.
            let pair = unsafe {
                (K::read_fixed_unchecked(bytes.as_ptr())?, V::read_fixed_unchecked(bytes.as_ptr())?)
            };
            insert(map, pair.0, pair.1);
        }

        return Ok(());
    }

    for chunk in bytes.chunks_exact(stride) {
        // SAFETY: `chunk.len() == stride == key_size + V::FIXED_SIZE`.
        let pair = unsafe {
            (
                K::read_fixed_unchecked(chunk.as_ptr())?,
                V::read_fixed_unchecked(chunk.as_ptr().add(key_size))?
            )
        };
        insert(map, pair.0, pair.1);
    }

    Ok(())
}

#[inline(always)]
fn deserialize_strings<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> M, impl FnMut(&mut M, K, V))
) -> Result<M, MemoryPackError> {
    collection::check_collection_bytes(reader, capacity, 8)?;
    let mut map = with_capacity(capacity);
    let (mut ptr, end) = (reader.as_ptr(), reader.end_ptr());

    for _ in 0..capacity {
        // SAFETY: `K` and `V` are UTF-8 strings and `ptr <= end`.
        let pair = unsafe {
            (K::read_string_cursor(&mut ptr, end)?, V::read_string_cursor(&mut ptr, end)?)
        };
        insert(&mut map, pair.0, pair.1);
    }

    // SAFETY: `ptr` stayed within `[reader.as_ptr(), end]`.
    unsafe {
        reader.set_ptr(ptr);
    }

    Ok(map)
}

#[inline(always)]
fn deserialize_dynamic<'de, K: MemoryPackDeserialize<'de>, V: MemoryPackDeserialize<'de>, M>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> M, impl FnMut(&mut M, K, V))
) -> Result<M, MemoryPackError> {
    let min_entry = K::MIN_WIRE_SIZE + V::MIN_WIRE_SIZE;
    collection::check_collection_bytes(reader, capacity, min_entry)?;
    let mut map = with_capacity(if min_entry == 0 { 0 } else { capacity });

    for _ in 0..capacity {
        insert(&mut map, K::deserialize(reader)?, V::deserialize(reader)?);
    }

    Ok(map)
}
