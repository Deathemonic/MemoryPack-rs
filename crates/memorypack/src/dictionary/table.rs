use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::mem;
use std::ops::Range;
use std::ptr::{self, NonNull};

pub const MAX_CAP: usize = 1 << 30;
const MIN_BUCKETS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IndexWidth {
    U8,
    U16,
    U32
}

#[repr(C)]
#[derive(Clone)]
pub struct Entry<K, V> {
    pub key: K,
    pub value: V
}

struct DeallocGuard {
    ptr: *mut u8,
    layout: Layout
}

impl IndexWidth {
    #[inline(always)]
    pub const fn for_cap(cap: u32) -> Self {
        if cap <= u8::MAX as u32 {
            Self::U8
        } else if cap <= u16::MAX as u32 {
            Self::U16
        } else {
            Self::U32
        }
    }

    #[inline(always)]
    pub const fn elem_size(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4
        }
    }

    /// # Safety
    /// Caller must ensure `slot < bcap` and `bptr` is aligned for `self`.
    #[inline(always)]
    pub unsafe fn read_bucket(self, bptr: *const u8, slot: usize) -> usize {
        // SAFETY: caller guarantees `slot < bcap` and `bptr` is aligned for
        // `self`.
        unsafe {
            match self {
                Self::U8 => usize::from(*bptr.add(slot)),
                Self::U16 => usize::from(*bptr.cast::<u16>().add(slot)),
                Self::U32 => *bptr.cast::<u32>().add(slot) as usize
            }
        }
    }

    /// # Safety
    /// Caller must ensure `slot < bcap`, `bptr` is aligned for `self`, and
    /// `value` fits.
    #[inline(always)]
    pub unsafe fn write_bucket(self, bptr: *mut u8, slot: usize, value: usize) {
        // SAFETY: caller guarantees `slot < bcap`, `bptr` is aligned for
        // `self`, and `value` fits.
        unsafe {
            match self {
                Self::U8 => *bptr.add(slot) = value as u8,
                Self::U16 => *bptr.cast::<u16>().add(slot) = value as u16,
                Self::U32 => *bptr.cast::<u32>().add(slot) = value as u32
            }
        }
    }
}

impl Drop for DeallocGuard {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was allocated with `self.layout` and
        // `layout.size() > 0`.
        unsafe {
            dealloc(self.ptr, self.layout);
        }
    }
}

#[inline(always)]
pub const fn entry_layout_packed<K, V>() -> bool {
    mem::size_of::<Entry<K, V>>() == mem::size_of::<K>() + mem::size_of::<V>()
        && mem::offset_of!(Entry<K, V>, value) == mem::size_of::<K>()
}

#[inline(always)]
pub const fn bucket_count(cap: usize) -> usize {
    let doubled = match cap.checked_mul(2) {
        Some(value) => value,
        None => usize::MAX
    };
    let pow2 = doubled.next_power_of_two();
    if pow2 < MIN_BUCKETS { MIN_BUCKETS } else { pow2 }
}

#[inline(always)]
pub const fn table_idx_offset<K, V>(cap: u32) -> usize {
    let idx_size = IndexWidth::for_cap(cap).elem_size();
    let entries_bytes = (cap as usize) * mem::size_of::<Entry<K, V>>();
    let align_mask = idx_size - 1;
    (entries_bytes + align_mask) & !align_mask
}

#[inline(always)]
pub fn table_layout<K, V>(cap: u32, bcap: u32) -> (Layout, usize) {
    let idx_size = IndexWidth::for_cap(cap).elem_size();
    let entries_bytes = (cap as usize)
        .checked_mul(mem::size_of::<Entry<K, V>>())
        .expect("dictionary capacity overflow");
    let align_mask = idx_size - 1;
    let idx_offset =
        entries_bytes.checked_add(align_mask).expect("dictionary capacity overflow") & !align_mask;
    let idx_bytes = (bcap as usize).checked_mul(idx_size).expect("dictionary capacity overflow");
    let total = idx_offset.checked_add(idx_bytes).expect("dictionary capacity overflow");
    let align = mem::align_of::<Entry<K, V>>().max(idx_size);
    let layout = Layout::from_size_align(total, align).expect("dictionary layout overflow");
    (layout, idx_offset)
}

#[inline(always)]
pub fn alloc_table_unzeroed<K, V>(cap: u32, bcap: u32) -> (NonNull<u8>, usize) {
    let (layout, idx_offset) = table_layout::<K, V>(cap, bcap);

    // SAFETY: `layout.size() > 0` because `bcap >= MIN_BUCKETS`.
    let raw = unsafe { alloc(layout) };
    let Some(ptr) = NonNull::new(raw) else {
        handle_alloc_error(layout);
    };

    (ptr, idx_offset)
}

#[inline(always)]
pub fn alloc_table_zeroed<K, V>(cap: u32, bcap: u32) -> NonNull<u8> {
    let (ptr, idx_offset) = alloc_table_unzeroed::<K, V>(cap, bcap);
    let idx_bytes = (bcap as usize) * IndexWidth::for_cap(cap).elem_size();

    // SAFETY: `idx_offset + idx_bytes == layout.size()`.
    unsafe {
        ptr::write_bytes(ptr.as_ptr().add(idx_offset), 0, idx_bytes);
    }

    ptr
}

/// # Safety
/// The caller must own `ptr` for `(cap, bcap)` and `live` must cover its
/// initialized entries.
pub unsafe fn release<K, V>(ptr: NonNull<u8>, (cap, bcap): (u32, u32), live: Range<u32>) {
    if cap == 0 {
        return;
    }

    let (layout, _) = table_layout::<K, V>(cap, bcap);
    let _guard = DeallocGuard { ptr: ptr.as_ptr(), layout };

    if mem::needs_drop::<Entry<K, V>>() && !live.is_empty() {
        // SAFETY: the caller owns this allocation and `live` covers its
        // initialized entries.
        unsafe {
            let start = ptr.cast::<Entry<K, V>>().as_ptr().add(live.start as usize);
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(start, live.len()));
        }
    }
}
