use std::collections::{BTreeSet, HashSet, LinkedList, VecDeque};
use std::hash::Hash;
use std::{mem, ptr};

#[cfg(feature = "ahash")]
use ahash::AHashSet;
#[cfg(feature = "hashbrown")]
use hashbrown::HashSet as HashbrownHashSet;
#[cfg(feature = "fxhash")]
use rustc_hash::FxHashSet;

use crate::error::MemoryPackError;
use crate::io::collection::{
    check_collection_bytes,
    deserialize_nullable_collection,
    validate_collection_length,
    write_length
};
use crate::io::helpers::{
    TrustedFastPath,
    de_fixed_size,
    ser_fixed_size,
    ser_is_unmanaged_le,
    ser_supports_direct_utf8
};
use crate::reader::{MemoryPackReader, err_eof};
use crate::serialization::format::{COLLECTION_HEADER_SIZE, NULL_COLLECTION_LENGTH};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! seq_serialize_items {
    () => {
        seq_serialize_items!(common);

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
            unsafe { write_iter_with_header_utf8(self.len(), self.iter(), dst) }
        }

        #[inline(always)]
        fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
            serialize_iter_with_header(self.len(), self.iter(), writer)
        }
    };
    (slice) => {
        seq_serialize_items!(common);

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
            unsafe { write_slice_with_header_utf8(self, dst) }
        }

        #[inline(always)]
        fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
            T::serialize_slice_with_header(self, writer)
        }
    };
    (common) => {
        const HAS_FAST_SIZE_HINT: bool = ser_fixed_size::<T>().is_some();
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const NULLABLE_USES_COLLECTION_HEADER: bool = true;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = ser_supports_direct_utf8::<T>();
        const TRUSTED_FAST_PATH: Option<TrustedFastPath> = T::TRUSTED_FAST_PATH;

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

macro_rules! impl_set {
    ($set:ident, $create:expr, $($bound:ident),+) => {
        impl<T: MemoryPackSerialize $(+ $bound)+> MemoryPackSerialize for $set<T> {
            seq_serialize_items!();
        }

        impl<'de, T: MemoryPackDeserialize<'de> $(+ $bound)+> MemoryPackDeserialize<'de> for $set<T> {
            const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
            const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

            #[inline(always)]
            fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                deserialize_seq_into(reader, $create, |set, item| {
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
    };
}

impl_set!(HashSet, Self::with_capacity, Eq, Hash);
impl_set!(BTreeSet, |_| Self::new(), Ord);
#[cfg(feature = "hashbrown")]
impl_set!(HashbrownHashSet, Self::with_capacity, Eq, Hash);
#[cfg(feature = "ahash")]
impl_set!(AHashSet, Self::with_capacity, Eq, Hash);
#[cfg(feature = "fxhash")]
impl_set!(FxHashSet, |n| Self::with_capacity_and_hasher(n, rustc_hash::FxBuildHasher), Eq, Hash);

impl<T: MemoryPackSerialize> MemoryPackSerialize for Vec<T> {
    seq_serialize_items!(slice);
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for Vec<T> {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let size = reader.read_i32()?;
        validate_collection_length(size)?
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
        validate_collection_length(size)?.map_or_else(
            || Ok(Some(Self::new())),
            |capacity| T::deserialize_many(reader, capacity).map(Some)
        )
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for VecDeque<T> {
    seq_serialize_items!(common);

    #[inline(always)]
    unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
        let (front, back) = self.as_slices();
        // SAFETY: caller reserved `serialized_size_hint()` bytes at `dst`.
        unsafe {
            dst.cast::<i32>().write_unaligned((self.len() as i32).to_le());
            let after_front = write_slice_elements_utf8(front, dst.add(4));
            write_slice_elements_utf8(back, after_front)
        }
    }

    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        serialize_iter_with_header(self.len(), self.iter(), writer)
    }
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
        deserialize_seq_into(reader, |_| Self::new(), Self::push_back)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for &[T] {
    seq_serialize_items!(slice);
}

impl<'de: 'value, 'value> MemoryPackDeserialize<'de> for &'value [u8] {
    const MIN_WIRE_SIZE: usize = COLLECTION_HEADER_SIZE;
    const USES_OPTIONAL_STATE: bool = false;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let length = reader.read_i32()?;
        let count = validate_collection_length(length)?.unwrap_or_default();
        reader.read_bytes(count)
    }

    #[inline]
    fn deserialize_nullable(
        reader: &mut MemoryPackReader<'de>
    ) -> Result<Option<Self>, MemoryPackError> {
        deserialize_nullable_collection(reader)
    }
}

#[inline(always)]
unsafe fn write_slice_elements_utf8<T: MemoryPackSerialize>(values: &[T], dst: *mut u8) -> *mut u8 {
    if ser_is_unmanaged_le::<T>() {
        let byte_length = mem::size_of_val(values);
        // SAFETY: caller reserved `byte_length` bytes; unmanaged LE types match
        // wire layout.
        unsafe {
            ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), dst, byte_length);
            return dst.add(byte_length);
        }
    }
    // SAFETY: caller reserved enough bytes for `values`.
    unsafe { write_iter_elements_utf8(values.iter(), dst) }
}

#[inline(always)]
unsafe fn write_iter_elements_utf8<'a, T: MemoryPackSerialize + 'a>(
    iter: impl Iterator<Item = &'a T>,
    mut cur: *mut u8
) -> *mut u8 {
    if let Some(elem_size) = ser_fixed_size::<T>() {
        for item in iter {
            // SAFETY: caller reserved `len * elem_size` bytes.
            unsafe {
                item.write_fixed_unchecked(cur);
                cur = cur.add(elem_size);
            }
        }

        return cur;
    }

    for item in iter {
        // SAFETY: caller reserved `serialized_size_hint()` bytes.
        cur = unsafe { item.write_to_ptr_utf8(cur) };
    }

    cur
}

#[inline(always)]
unsafe fn write_slice_with_header_utf8<T: MemoryPackSerialize>(
    values: &[T],
    dst: *mut u8
) -> *mut u8 {
    // SAFETY: caller reserved 4 + payload bytes at `dst`.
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
    // SAFETY: caller reserved 4 + payload bytes at `dst`.
    unsafe {
        dst.cast::<i32>().write_unaligned((len as i32).to_le());
        write_iter_elements_utf8(iter, dst.add(4))
    }
}

#[inline]
fn serialize_iter_with_header<'a, T: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = &'a T>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    if let Some(elem_size) = ser_fixed_size::<T>() {
        let total = COLLECTION_HEADER_SIZE + len * elem_size;
        let dst = writer.reserve_uninit(total);
        // SAFETY: `total` bytes reserved at `dst`.
        unsafe {
            write_iter_with_header_utf8(len, iter, dst);
            writer.advance_len(total);
        }
        return Ok(());
    }

    serialize_iter_dynamic(len, iter, writer)
}

#[inline(always)]
fn serialize_iter_dynamic<'a, T: MemoryPackSerialize + 'a>(
    len: usize,
    iter: impl Iterator<Item = &'a T>,
    writer: &mut MemoryPackWriter
) -> Result<(), MemoryPackError> {
    write_length(writer, len)?;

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
    if let Some(elem_size) = ser_fixed_size::<T>() {
        return COLLECTION_HEADER_SIZE + len * elem_size;
    }

    COLLECTION_HEADER_SIZE + iter.map(MemoryPackSerialize::serialized_size_hint).sum::<usize>()
}

#[inline]
fn deserialize_seq_into<'de, T: MemoryPackDeserialize<'de>, C>(
    reader: &mut MemoryPackReader<'de>,
    with_capacity: impl FnOnce(usize) -> C,
    insert: impl FnMut(&mut C, T)
) -> Result<C, MemoryPackError> {
    let size = reader.read_i32()?;
    let Some(capacity) = validate_collection_length(size)? else {
        return Ok(with_capacity(0));
    };

    if de_fixed_size::<T>().is_some() {
        return deserialize_seq_fixed(reader, capacity, (with_capacity, insert));
    }

    deserialize_seq_dynamic(reader, capacity, (with_capacity, insert))
}

#[inline(always)]
fn deserialize_seq_fixed<'de, T: MemoryPackDeserialize<'de>, C>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (impl FnOnce(usize) -> C, impl FnMut(&mut C, T))
) -> Result<C, MemoryPackError> {
    let elem_size = T::FIXED_SIZE.unwrap_or(0);
    let total = capacity.checked_mul(elem_size).ok_or_else(err_eof)?;
    let src = reader.read_ptr(total)?;
    let mut out = with_capacity(if elem_size == 0 { 0 } else { capacity });
    // SAFETY: `src` has `total == capacity * elem_size` readable bytes.
    unsafe {
        read_seq_fixed_items(src, (elem_size, capacity), (&mut out, &mut insert))?;
    }

    Ok(out)
}

#[inline(always)]
unsafe fn read_seq_fixed_items<'de, T: MemoryPackDeserialize<'de>, C>(
    src: *const u8,
    (elem_size, capacity): (usize, usize),
    (out, insert): (&mut C, &mut impl FnMut(&mut C, T))
) -> Result<(), MemoryPackError> {
    if elem_size == 0 {
        for _ in 0..capacity {
            // SAFETY: zero-sized fixed type reads 0 bytes.
            insert(out, unsafe { T::read_fixed_unchecked(src)? });
        }

        return Ok(());
    }
    // SAFETY: `capacity * elem_size` readable bytes at `src`.
    unsafe { read_seq_fixed_range(src, src.add(capacity * elem_size), (out, insert)) }
}

#[inline(always)]
unsafe fn read_seq_fixed_range<'de, T: MemoryPackDeserialize<'de>, C>(
    mut src: *const u8,
    end: *const u8,
    (out, insert): (&mut C, &mut impl FnMut(&mut C, T))
) -> Result<(), MemoryPackError> {
    let elem_size = T::FIXED_SIZE.unwrap_or(1);
    while src != end {
        // SAFETY: `src < end` and `end - src` is a positive multiple of
        // `elem_size`.
        insert(out, unsafe { T::read_fixed_unchecked(src)? });
        // SAFETY: advancing within `[src, end]`.
        src = unsafe { src.add(elem_size) };
    }

    Ok(())
}

#[inline(always)]
fn deserialize_seq_dynamic<'de, T: MemoryPackDeserialize<'de>, C, F, I>(
    reader: &mut MemoryPackReader<'de>,
    capacity: usize,
    (with_capacity, mut insert): (F, I)
) -> Result<C, MemoryPackError>
where
    F: FnOnce(usize) -> C,
    I: FnMut(&mut C, T)
{
    check_collection_bytes(reader, capacity, T::MIN_WIRE_SIZE)?;
    let mut out = with_capacity(if T::MIN_WIRE_SIZE == 0 { 0 } else { capacity });

    for _ in 0..capacity {
        insert(&mut out, T::deserialize(reader)?);
    }

    Ok(out)
}
