use crate::MemoryPackError;

pub trait MemoryPackArena {
    fn allocate<T>(&self, value: T) -> &T;

    fn allocate_str(&self, value: &str) -> &str;

    fn try_allocate_string(
        &self,
        capacity: usize,
        characters: impl IntoIterator<Item = Result<char, MemoryPackError>>
    ) -> Result<&str, MemoryPackError>;

    fn try_allocate_slice<'arena, T: 'arena>(
        &'arena self,
        capacity: usize,
        elements: impl IntoIterator<Item = Result<T, MemoryPackError>>
    ) -> Result<&'arena [T], MemoryPackError>;

    /// # Safety
    ///
    /// Callers must ensure `bytes.len() == count * size_of::<T>()` and that `T` has no padding
    /// and accepts the bit pattern of every element in `bytes`.
    #[doc(hidden)]
    #[inline]
    unsafe fn try_allocate_slice_from_bytes<'arena, T: Copy + 'arena>(
        &'arena self,
        count: usize,
        bytes: &[u8]
    ) -> Result<&'arena [T], MemoryPackError> {
        let elem_size = size_of::<T>();
        self.try_allocate_slice(
            count,
            (0..count).map(|index| {
                // SAFETY: caller guarantees `bytes` contains `count` initialized `T` values.
                Ok(unsafe {
                    bytes
                        .as_ptr()
                        .add(index * elem_size)
                        .cast::<T>()
                        .read_unaligned()
                })
            })
        )
    }
}
