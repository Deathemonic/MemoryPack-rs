use std::borrow::Borrow;
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::Index;

use super::map::Dictionary;

impl<K, V, S: Default> Default for Dictionary<K, V, S> {
    #[inline]
    fn default() -> Self { Self::with_hasher(S::default()) }
}

impl<K: fmt::Debug, V: fmt::Debug, S> fmt::Debug for Dictionary<K, V, S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

impl<K, V, S> PartialEq for Dictionary<K, V, S>
where
    K: Eq + Hash,
    V: PartialEq,
    S: BuildHasher
{
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        self.iter().all(|(key, value)| other.get(key).is_some_and(|other_val| other_val == value))
    }
}

impl<K, V, S> Eq for Dictionary<K, V, S>
where
    K: Eq + Hash,
    V: Eq,
    S: BuildHasher
{
}

impl<K, Q, V, S> Index<&Q> for Dictionary<K, V, S>
where
    K: Eq + Hash + Borrow<Q>,
    Q: Eq + Hash + ?Sized,
    S: BuildHasher
{
    type Output = V;

    #[inline]
    fn index(&self, key: &Q) -> &Self::Output { self.get(key).expect("no entry found for key") }
}

impl<K, V, S> FromIterator<(K, V)> for Dictionary<K, V, S>
where
    K: Eq + Hash,
    S: BuildHasher + Default
{
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();

        let mut dict = Self::with_capacity_and_hasher(lower, S::default());
        for (key, value) in iter {
            dict.insert(key, value);
        }
        dict
    }
}

impl<K, V, S> Extend<(K, V)> for Dictionary<K, V, S>
where
    K: Eq + Hash,
    S: BuildHasher
{
    fn extend<T: IntoIterator<Item = (K, V)>>(&mut self, iter: T) {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();

        self.reserve(lower);

        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}
