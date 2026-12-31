use std::marker::PhantomData;
use std::ptr::NonNull;
use std::slice;

use super::map::{Dictionary, entries, entries_mut, into_raw_parts};
use super::table::{Entry, release};

pub struct Iter<'a, K, V> {
    inner: slice::Iter<'a, Entry<K, V>>
}

pub struct IterMut<'a, K, V> {
    inner: slice::IterMut<'a, Entry<K, V>>
}

pub struct Keys<'a, K, V> {
    inner: slice::Iter<'a, Entry<K, V>>
}

pub struct Values<'a, K, V> {
    inner: slice::Iter<'a, Entry<K, V>>
}

pub struct ValuesMut<'a, K, V> {
    inner: slice::IterMut<'a, Entry<K, V>>
}

pub struct IntoIter<K, V> {
    ptr: NonNull<u8>,
    pos: u32,
    len: u32,
    cap: u32,
    bcap: u32,
    _marker: PhantomData<(K, V)>
}

impl<K, V, S> Dictionary<K, V, S> {
    #[inline]
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter {
            inner: entries(self).iter()
        }
    }

    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut {
            inner: entries_mut(self).iter_mut()
        }
    }

    #[inline]
    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys {
            inner: entries(self).iter()
        }
    }

    #[inline]
    pub fn values(&self) -> Values<'_, K, V> {
        Values {
            inner: entries(self).iter()
        }
    }

    #[inline]
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut {
            inner: entries_mut(self).iter_mut()
        }
    }
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|entry| (&entry.key, &entry.value))
    }

    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<K, V> ExactSizeIterator for Iter<'_, K, V> {
    #[inline(always)]
    fn len(&self) -> usize { self.inner.len() }
}

impl<'a, K, V> Iterator for IterMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|entry| (&entry.key, &mut entry.value))
    }

    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<K, V> ExactSizeIterator for IterMut<'_, K, V> {
    #[inline(always)]
    fn len(&self) -> usize { self.inner.len() }
}

impl<'a, K, V> Iterator for Keys<'a, K, V> {
    type Item = &'a K;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> { self.inner.next().map(|entry| &entry.key) }

    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<K, V> ExactSizeIterator for Keys<'_, K, V> {
    #[inline(always)]
    fn len(&self) -> usize { self.inner.len() }
}

impl<'a, K, V> Iterator for Values<'a, K, V> {
    type Item = &'a V;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> { self.inner.next().map(|entry| &entry.value) }

    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<K, V> ExactSizeIterator for Values<'_, K, V> {
    #[inline(always)]
    fn len(&self) -> usize { self.inner.len() }
}

impl<'a, K, V> Iterator for ValuesMut<'a, K, V> {
    type Item = &'a mut V;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> { self.inner.next().map(|entry| &mut entry.value) }

    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<K, V> ExactSizeIterator for ValuesMut<'_, K, V> {
    #[inline(always)]
    fn len(&self) -> usize { self.inner.len() }
}

impl<K, V> Iterator for IntoIter<K, V> {
    type Item = (K, V);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.pos == self.len {
            return None;
        }
        let idx = self.pos as usize;
        self.pos += 1;
        // SAFETY: `idx < self.len` and each slot is read at most once.
        let entry = unsafe { self.ptr.as_ptr().cast::<Entry<K, V>>().add(idx).read() };
        Some((entry.key, entry.value))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = (self.len - self.pos) as usize;
        (rem, Some(rem))
    }
}

impl<K, V> ExactSizeIterator for IntoIter<K, V> {
    #[inline]
    fn len(&self) -> usize { (self.len - self.pos) as usize }
}

impl<K, V> Drop for IntoIter<K, V> {
    fn drop(&mut self) {
        // SAFETY: we own the table and only `self.pos..self.len` remains
        // initialized.
        unsafe {
            release::<K, V>(self.ptr, (self.cap, self.bcap), self.pos..self.len);
        }
    }
}

impl<K, V, S> IntoIterator for Dictionary<K, V, S> {
    type IntoIter = IntoIter<K, V>;
    type Item = (K, V);

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        let (ptr, len, (cap, bcap)) = into_raw_parts(self);
        IntoIter {
            ptr,
            pos: 0,
            len,
            cap,
            bcap,
            _marker: PhantomData
        }
    }
}

impl<'a, K, V, S> IntoIterator for &'a Dictionary<K, V, S> {
    type IntoIter = Iter<'a, K, V>;
    type Item = (&'a K, &'a V);

    #[inline]
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

impl<'a, K, V, S> IntoIterator for &'a mut Dictionary<K, V, S> {
    type IntoIter = IterMut<'a, K, V>;
    type Item = (&'a K, &'a mut V);

    #[inline]
    fn into_iter(self) -> Self::IntoIter { self.iter_mut() }
}
