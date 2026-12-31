use std::alloc::dealloc;
use std::borrow::Borrow;
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr::{self, NonNull};
use std::{mem, slice};

use super::hasher::FastBuildHasher;
use super::table::{
    Entry,
    IndexWidth,
    MAX_CAP,
    alloc_table_unzeroed,
    alloc_table_zeroed,
    bucket_count,
    release,
    table_idx_offset,
    table_layout
};

pub struct Dictionary<K, V, S = FastBuildHasher> {
    ptr: NonNull<u8>,
    len: u32,
    cap: u32,
    bcap: u32,
    hasher: S,
    _marker: PhantomData<(K, V)>
}

impl<K, V> Dictionary<K, V, FastBuildHasher> {
    #[inline(always)]
    #[must_use]
    pub const fn new() -> Self { Self::with_hasher(FastBuildHasher) }

    #[inline]
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_and_hasher(capacity, FastBuildHasher)
    }
}

impl<K, V, S> Dictionary<K, V, S> {
    #[inline(always)]
    #[must_use]
    pub const fn with_hasher(hash_builder: S) -> Self {
        Self {
            ptr: NonNull::dangling(),
            len: 0,
            cap: 0,
            bcap: 0,
            hasher: hash_builder,
            _marker: PhantomData
        }
    }

    #[inline]
    #[must_use]
    pub fn with_capacity_and_hasher(capacity: usize, hash_builder: S) -> Self {
        if capacity == 0 {
            return Self::with_hasher(hash_builder);
        }

        assert!(capacity <= MAX_CAP, "dictionary capacity overflow");
        let cap = capacity as u32;
        let bcap = bucket_count(capacity) as u32;
        Self {
            ptr: alloc_table_zeroed::<K, V>(cap, bcap),
            len: 0,
            cap,
            bcap,
            hasher: hash_builder,
            _marker: PhantomData
        }
    }

    #[inline(always)]
    #[must_use]
    pub const fn len(&self) -> usize { self.len as usize }

    #[inline(always)]
    #[must_use]
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    #[inline(always)]
    #[must_use]
    pub const fn capacity(&self) -> usize { self.cap as usize }

    #[inline(always)]
    #[must_use]
    pub const fn hasher(&self) -> &S { &self.hasher }

    pub fn clear(&mut self) {
        if self.len == 0 {
            return;
        }

        let count = self.len as usize;
        self.len = 0;
        let idx_bytes = (self.bcap as usize) * IndexWidth::for_cap(self.cap).elem_size();

        // SAFETY: `self.cap > 0` because `count > 0`; zeroing buckets before
        // dropping keeps the table consistent even if a destructor panics.
        unsafe {
            ptr::write_bytes(self.buckets_mut_ptr(), 0, idx_bytes);

            if mem::needs_drop::<Entry<K, V>>() {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.entries_mut_ptr(), count));
            }
        }
    }

    #[inline(always)]
    const fn entries_ptr(&self) -> *const Entry<K, V> { self.ptr.as_ptr().cast::<Entry<K, V>>() }

    #[inline(always)]
    const fn entries_mut_ptr(&self) -> *mut Entry<K, V> { self.ptr.as_ptr().cast::<Entry<K, V>>() }

    /// # Safety
    /// Caller must ensure `self.cap > 0`.
    #[inline(always)]
    const unsafe fn buckets_mut_ptr(&self) -> *mut u8 {
        // SAFETY: caller ensures `self.cap > 0`.
        unsafe { self.ptr.as_ptr().add(table_idx_offset::<K, V>(self.cap)) }
    }
}

impl<K: Clone, V: Clone, S> Dictionary<K, V, S> {
    /// # Safety
    /// Caller must ensure `self.len == 0` and `self.cap >= src.len()`.
    unsafe fn clone_entries_from(&mut self, src: &[Entry<K, V>]) {
        let dst = self.entries_mut_ptr();

        for entry in src {
            let idx = self.len as usize;

            // SAFETY: `idx < self.cap`; incrementing `self.len` preserves drop
            // tracking.
            unsafe {
                dst.add(idx).write(entry.clone());
            }
            self.len += 1;
        }
    }
}

impl<K, V, S> Dictionary<K, V, S>
where
    K: Eq + Hash,
    S: BuildHasher
{
    #[inline]
    #[must_use]
    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>
    {
        let (_, idx) = self.find_slot_and_index(key)?;

        // SAFETY: `idx < self.len`.
        Some(unsafe { &(*self.entries_ptr().add(idx)).value })
    }

    #[inline]
    #[must_use]
    pub fn get_mut<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>
    {
        let (_, idx) = self.find_slot_and_index(key)?;

        // SAFETY: `idx < self.len`.
        Some(unsafe { &mut (*self.entries_mut_ptr().add(idx)).value })
    }

    #[inline]
    #[must_use]
    pub fn get_key_value<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>
    {
        let (_, idx) = self.find_slot_and_index(key)?;

        // SAFETY: `idx < self.len`.
        let entry = unsafe { &*self.entries_ptr().add(idx) };
        Some((&entry.key, &entry.value))
    }

    #[inline]
    #[must_use]
    pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>
    {
        self.find_slot_and_index(key).is_some()
    }

    pub fn reserve(&mut self, additional: usize) {
        let required =
            (self.len as usize).checked_add(additional).expect("dictionary capacity overflow");

        if required <= self.cap as usize {
            return;
        }

        let target = required.max((self.cap as usize).saturating_mul(2)).max(4);
        self.reallocate(target);
    }

    #[inline]
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if self.len == self.cap {
            self.grow();
        }

        self.insert_preallocated(key, value)
    }

    #[inline]
    pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>
    {
        self.remove_entry(key).map(|(_, value)| value)
    }

    pub fn remove_entry<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>
    {
        let (hole, removed_idx) = self.find_slot_and_index(key)?;
        // SAFETY: `removed_idx < self.len`, `hole < self.bcap`, and `self.cap >
        // 0`.
        unsafe {
            self.backward_shift(hole);

            let removed = self.entries_mut_ptr().add(removed_idx).read();
            self.len -= 1;

            let last_idx = self.len as usize;
            if removed_idx != last_idx {
                self.relocate_last(removed_idx, last_idx);
            }

            Some((removed.key, removed.value))
        }
    }

    #[inline(always)]
    fn find_slot_and_index<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<(usize, usize)>
    where
        K: Borrow<Q>
    {
        if self.len == 0 {
            return None;
        }

        // SAFETY: `self.cap > 0` because `self.len > 0`.
        unsafe { self.probe_nonempty(key) }
    }

    /// # Safety
    /// Caller must ensure `self.cap > 0`.
    #[inline(always)]
    unsafe fn probe_nonempty<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<(usize, usize)>
    where
        K: Borrow<Q>
    {
        let (mask, width) = ((self.bcap as usize) - 1, IndexWidth::for_cap(self.cap));
        let mut slot = (self.hasher.hash_one(key) as usize) & mask;

        // SAFETY: `self.cap > 0` and every non-zero bucket index is `<=
        // self.len`.
        unsafe {
            let (bptr, eptr) = (self.buckets_mut_ptr(), self.entries_ptr());

            while let Some(idx) = width.read_bucket(bptr, slot).checked_sub(1) {
                if (*eptr.add(idx)).key.borrow() == key {
                    return Some((slot, idx));
                }

                slot = (slot + 1) & mask;
            }
        }

        None
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let target = if self.cap == 0 {
            4
        } else {
            (self.cap as usize).checked_mul(2).expect("dictionary capacity overflow")
        };

        self.reallocate(target);
    }

    fn reallocate(&mut self, capacity: usize) {
        assert!(capacity <= MAX_CAP, "dictionary capacity overflow");

        let (new_cap, new_bcap) = (capacity as u32, bucket_count(capacity) as u32);
        let new_ptr = alloc_table_zeroed::<K, V>(new_cap, new_bcap);
        let len = self.len as usize;

        // SAFETY: `new_ptr` fits `len` entries; `self.ptr` is valid when
        // `self.cap > 0`.
        unsafe {
            if len > 0 {
                ptr::copy_nonoverlapping(self.entries_ptr(), new_ptr.as_ptr().cast(), len);
            }

            if self.cap > 0 {
                dealloc(self.ptr.as_ptr(), table_layout::<K, V>(self.cap, self.bcap).0);
            }
        }

        (self.ptr, self.cap, self.bcap) = (new_ptr, new_cap, new_bcap);

        if len > 0 {
            self.reindex();
        }
    }

    fn reindex(&mut self) {
        let mask = (self.bcap as usize) - 1;
        let width = IndexWidth::for_cap(self.cap);

        // SAFETY: `self.cap > 0`, buckets are zeroed, and `0..self.len` entries
        // are live.
        unsafe {
            let (bptr, eptr) = (self.buckets_mut_ptr(), self.entries_ptr());

            for entry_idx in 0..(self.len as usize) {
                let mut slot = (self.hasher.hash_one(&(*eptr.add(entry_idx)).key) as usize) & mask;

                while width.read_bucket(bptr, slot) != 0 {
                    slot = (slot + 1) & mask;
                }

                width.write_bucket(bptr, slot, entry_idx + 1);
            }
        }
    }

    #[inline(always)]
    fn insert_preallocated(&mut self, key: K, value: V) -> Option<V> {
        let (mask, width) = ((self.bcap as usize) - 1, IndexWidth::for_cap(self.cap));
        let mut slot = (self.hasher.hash_one(&key) as usize) & mask;
        // SAFETY: caller ensured `self.cap > 0` and room for a new entry.

        unsafe {
            let (bptr, eptr) = (self.buckets_mut_ptr(), self.entries_mut_ptr());

            while let Some(idx) = width.read_bucket(bptr, slot).checked_sub(1) {
                let entry = &mut *eptr.add(idx);

                if entry.key == key {
                    return Some(mem::replace(&mut entry.value, value));
                }

                slot = (slot + 1) & mask;
            }

            let entry_idx = self.len as usize;

            eptr.add(entry_idx).write(Entry { key, value });
            self.len += 1;
            width.write_bucket(bptr, slot, entry_idx + 1);

            None
        }
    }

    /// # Safety
    /// Caller must ensure `self.cap > 0` and `hole < self.bcap`.
    #[inline(always)]
    unsafe fn backward_shift(&mut self, mut hole: usize) {
        let (mask, width) = ((self.bcap as usize) - 1, IndexWidth::for_cap(self.cap));
        let mut next = (hole + 1) & mask;

        // SAFETY: `self.cap > 0` and all non-zero buckets index `< self.len`.
        unsafe {
            let (bptr, eptr) = (self.buckets_mut_ptr(), self.entries_ptr());

            while let Some(idx) = width.read_bucket(bptr, next).checked_sub(1) {
                let home = (self.hasher.hash_one(&(*eptr.add(idx)).key) as usize) & mask;

                if (hole.wrapping_sub(home) & mask) < (next.wrapping_sub(home) & mask) {
                    width.write_bucket(bptr, hole, idx + 1);
                    hole = next;
                }

                next = (next + 1) & mask;
            }

            width.write_bucket(bptr, hole, 0);
        }
    }

    /// # Safety
    /// Caller must ensure `removed_idx < last_idx == self.len` and `self.cap >
    /// 0`.
    #[inline(always)]
    unsafe fn relocate_last(&mut self, removed_idx: usize, last_idx: usize) {
        let (mask, width) = ((self.bcap as usize) - 1, IndexWidth::for_cap(self.cap));

        // SAFETY: `last_idx` and `removed_idx` are distinct slots within
        // `0..self.cap`.
        unsafe {
            let (bptr, eptr) = (self.buckets_mut_ptr(), self.entries_mut_ptr());

            ptr::copy_nonoverlapping(eptr.add(last_idx), eptr.add(removed_idx), 1);

            let mut slot = (self.hasher.hash_one(&(*eptr.add(removed_idx)).key) as usize) & mask;
            let target = last_idx + 1;

            while width.read_bucket(bptr, slot) != target {
                slot = (slot + 1) & mask;
            }

            width.write_bucket(bptr, slot, removed_idx + 1);
        }
    }
}

// SAFETY: `Dictionary<K, V, S>` owns its `K`, `V`, and `S` values exclusively.
unsafe impl<K: Send, V: Send, S: Send> Send for Dictionary<K, V, S> {}
// SAFETY: Shared references only allow shared access to `K`, `V`, and `S`.
unsafe impl<K: Sync, V: Sync, S: Sync> Sync for Dictionary<K, V, S> {}

impl<K, V, S> Drop for Dictionary<K, V, S> {
    fn drop(&mut self) {
        // SAFETY: we own the table and only `0..self.len` remains initialized.
        unsafe {
            release::<K, V>(self.ptr, (self.cap, self.bcap), 0..self.len);
        }
    }
}

impl<K: Clone, V: Clone, S: Clone> Clone for Dictionary<K, V, S> {
    fn clone(&self) -> Self {
        if self.len == 0 {
            return Self::with_hasher(self.hasher.clone());
        }

        let (ptr, idx_offset) = alloc_table_unzeroed::<K, V>(self.cap, self.bcap);
        let mut cloned = Self {
            ptr,
            len: 0,
            cap: self.cap,
            bcap: self.bcap,
            hasher: self.hasher.clone(),
            _marker: PhantomData
        };
        let idx_bytes = (self.bcap as usize) * IndexWidth::for_cap(self.cap).elem_size();

        // SAFETY: copying initialized buckets and cloning entries keeps
        // `cloned.len` accurate.
        unsafe {
            ptr::copy_nonoverlapping(
                self.buckets_mut_ptr(),
                ptr.as_ptr().add(idx_offset),
                idx_bytes
            );
            cloned.clone_entries_from(entries(self));
        }
        cloned
    }
}

#[inline]
pub fn into_raw_parts<K, V, S>(map: Dictionary<K, V, S>) -> (NonNull<u8>, u32, (u32, u32)) {
    let mut dict = ManuallyDrop::new(map);
    let parts = (dict.ptr, dict.len, (dict.cap, dict.bcap));
    // SAFETY: caller takes ownership of the allocation; `ManuallyDrop`
    // suppresses `Drop`.
    unsafe {
        ptr::drop_in_place(&raw mut dict.hasher);
    }

    parts
}

#[inline(always)]
pub const fn entries<K, V, S>(map: &Dictionary<K, V, S>) -> &[Entry<K, V>] {
    if map.len == 0 {
        return &[];
    }
    // SAFETY: `0..map.len` entries are initialized.
    unsafe { slice::from_raw_parts(map.entries_ptr(), map.len as usize) }
}

#[inline(always)]
pub const fn entries_mut<K, V, S>(map: &mut Dictionary<K, V, S>) -> &mut [Entry<K, V>] {
    if map.len == 0 {
        return &mut [];
    }
    // SAFETY: `0..map.len` entries are initialized.
    unsafe { slice::from_raw_parts_mut(map.entries_mut_ptr(), map.len as usize) }
}

#[inline(always)]
pub const fn entries_ptr<K, V, S>(map: &Dictionary<K, V, S>) -> *const Entry<K, V> {
    map.entries_ptr()
}

#[inline(always)]
pub const fn entries_mut_ptr<K, V, S>(map: &Dictionary<K, V, S>) -> *mut Entry<K, V> {
    map.entries_mut_ptr()
}

/// # Safety
/// Caller must ensure `map.capacity() > 0`.
#[inline(always)]
pub const unsafe fn buckets_mut_ptr<K, V, S>(map: &Dictionary<K, V, S>) -> *mut u8 {
    // SAFETY: caller ensures `map.capacity() > 0`.
    unsafe { map.buckets_mut_ptr() }
}

#[inline(always)]
pub const fn bcap<K, V, S>(map: &Dictionary<K, V, S>) -> usize { map.bcap as usize }

/// # Safety
/// Caller must ensure `0..len` entries are initialized and `len <= cap`.
#[inline(always)]
pub const unsafe fn set_len<K, V, S>(map: &mut Dictionary<K, V, S>, len: u32) { map.len = len; }

#[inline(always)]
pub fn insert_preallocated<K: Eq + Hash, V, S: BuildHasher>(
    map: &mut Dictionary<K, V, S>,
    key: K,
    value: V
) -> Option<V> {
    map.insert_preallocated(key, value)
}
