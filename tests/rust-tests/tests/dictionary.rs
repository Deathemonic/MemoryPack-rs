#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use memorypack::prelude::*;

    #[derive(Clone, Copy, Default)]
    struct CollidingBuildHasher;

    struct CollidingHasher;

    impl BuildHasher for CollidingBuildHasher {
        type Hasher = CollidingHasher;

        fn build_hasher(&self) -> Self::Hasher { CollidingHasher }
    }

    impl Hasher for CollidingHasher {
        fn finish(&self) -> u64 { 0 }

        fn write(&mut self, _bytes: &[u8]) {}
    }

    #[derive(MemoryPackable, Debug, PartialEq)]
    struct Holder {
        id: i32,
        map: Dictionary<i32, i32>,
        opt: Option<Dictionary<String, String>>
    }

    #[derive(MemoryPackable, Debug, PartialEq)]
    struct BorrowedDict<'a> {
        map: Dictionary<&'a str, &'a str>
    }

    #[test]
    fn basic_operations_and_borrowing() {
        let mut dict: Dictionary<String, i32> = Dictionary::new();
        assert!(dict.is_empty());
        assert_eq!(dict.len(), 0);
        assert_eq!(dict.get("missing"), None);

        assert_eq!(dict.insert("alpha".to_string(), 1), None);
        assert_eq!(dict.insert("beta".to_string(), 2), None);
        assert_eq!(dict.insert("alpha".to_string(), 10), Some(1));

        assert_eq!(dict.len(), 2);
        assert_eq!(dict.get("alpha"), Some(&10));
        assert_eq!(dict.get("beta"), Some(&2));
        assert!(dict.contains_key("beta"));
        assert_eq!(dict["alpha"], 10);

        if let Some(val) = dict.get_mut("beta") {
            *val = 20;
        }
        assert_eq!(dict.get_key_value("beta"), Some((&"beta".to_string(), &20)));

        assert_eq!(dict.remove("alpha"), Some(10));
        assert_eq!(dict.get("alpha"), None);
        assert_eq!(dict.len(), 1);
        assert_eq!(dict.remove_entry("beta"), Some(("beta".to_string(), 20)));
        assert!(dict.is_empty());

        let cloned = dict.clone();
        assert_eq!(dict, cloned);
    }

    #[test]
    fn heavy_collisions_backward_shift_and_grow() {
        let mut dict: Dictionary<i32, i32, CollidingBuildHasher> =
            Dictionary::with_hasher(CollidingBuildHasher);

        for idx in 0..40 {
            assert_eq!(dict.insert(idx, idx * 3), None);
        }
        assert_eq!(dict.len(), 40);

        for idx in (0..40).step_by(2) {
            assert_eq!(dict.remove(&idx), Some(idx * 3));
        }
        assert_eq!(dict.len(), 20);

        for idx in 0..40 {
            if idx % 2 == 0 {
                assert_eq!(dict.get(&idx), None);
            } else {
                assert_eq!(dict.get(&idx), Some(&(idx * 3)));
            }
        }

        for idx in (0..40).step_by(2) {
            assert_eq!(dict.insert(idx, idx * 7), None);
        }
        assert_eq!(dict.len(), 40);
        for idx in 0..40 {
            let expected = if idx % 2 == 0 { idx * 7 } else { idx * 3 };
            assert_eq!(dict.get(&idx), Some(&expected));
        }
    }

    #[test]
    fn width_upgrade_u8_to_u16_and_random_state() {
        let mut dict: Dictionary<i32, i32> = (0..400).map(|i| (i, i * 11)).collect();
        assert_eq!(dict.len(), 400);
        for i in 0..400 {
            assert_eq!(dict.get(&i), Some(&(i * 11)));
        }
        for i in 100..250 {
            assert_eq!(dict.remove(&i), Some(i * 11));
        }
        assert_eq!(dict.len(), 250);
        for i in 0..400 {
            let expected = if (100..250).contains(&i) { None } else { Some(&(i * 11)) };
            assert_eq!(dict.get(&i), expected);
        }

        let secure: Dictionary<i32, i32, RandomState> = (1..=64).map(|i| (i, i + 1)).collect();
        let wire = MemoryPackSerializer::serialize(&secure).expect("serialize RandomState dict");
        let decoded: Dictionary<i32, i32, RandomState> =
            MemoryPackSerializer::deserialize(&wire).expect("deserialize RandomState dict");
        assert_eq!(decoded, secure);
    }

    #[test]
    fn wire_compatibility_with_std_hashmap() {
        let std_int: HashMap<i32, i32> = (1..=300).map(|i| (i, i * 10)).collect();
        let bytes_from_std =
            MemoryPackSerializer::serialize(&std_int).expect("serialize std int map");
        let dict_int: Dictionary<i32, i32> = MemoryPackSerializer::deserialize(&bytes_from_std)
            .expect("deserialize into Dictionary");
        assert_eq!(dict_int.len(), 300);
        for i in 1..=300 {
            assert_eq!(dict_int.get(&i), Some(&(i * 10)));
        }
        let bytes_from_dict =
            MemoryPackSerializer::serialize(&dict_int).expect("serialize Dictionary");
        let roundtrip_std: HashMap<i32, i32> = MemoryPackSerializer::deserialize(&bytes_from_dict)
            .expect("deserialize back to HashMap");
        assert_eq!(roundtrip_std, std_int);

        let std_str: HashMap<String, String> =
            (1..=60).map(|i| (format!("key{i}"), format!("value{i}"))).collect();
        let bytes_str = MemoryPackSerializer::serialize(&std_str).expect("serialize std str map");
        let dict_str: Dictionary<String, String> =
            MemoryPackSerializer::deserialize(&bytes_str).expect("deserialize str Dictionary");
        assert_eq!(dict_str.len(), 60);
        for i in 1..=60 {
            assert_eq!(
                dict_str.get(format!("key{i}").as_str()).map(String::as_str),
                Some(format!("value{i}").as_str())
            );
        }
        let bytes_str_back =
            MemoryPackSerializer::serialize(&dict_str).expect("serialize str dict");
        let roundtrip_str: HashMap<String, String> =
            MemoryPackSerializer::deserialize(&bytes_str_back)
                .expect("deserialize back to HashMap");
        assert_eq!(roundtrip_str, std_str);
    }

    #[test]
    fn duplicate_keys_last_wins_bulk_and_string() {
        // Wire: count = 4, pairs = (1, 10), (2, 20), (1, 99), (3, 30)
        let mut wire = Vec::new();
        wire.extend_from_slice(&4_i32.to_le_bytes());
        for (k, v) in [(1_i32, 10_i32), (2, 20), (1, 99), (3, 30)] {
            wire.extend_from_slice(&k.to_le_bytes());
            wire.extend_from_slice(&v.to_le_bytes());
        }
        let dict: Dictionary<i32, i32> =
            MemoryPackSerializer::deserialize(&wire).expect("deserialize duplicate bulk keys");
        assert_eq!(dict.len(), 3);
        assert_eq!(dict.get(&1), Some(&99));
        assert_eq!(dict.get(&2), Some(&20));
        assert_eq!(dict.get(&3), Some(&30));
        assert_eq!(dict.iter().count(), 3);

        // Nullable + nested struct roundtrip
        let holder = Holder {
            id: 7,
            map: dict,
            opt: None
        };
        let h_bytes = MemoryPackSerializer::serialize(&holder).expect("serialize holder");
        let h_dec: Holder =
            MemoryPackSerializer::deserialize(&h_bytes).expect("deserialize holder");
        assert_eq!(h_dec, holder);

        // Zero-copy borrowed string dictionary
        let mut b_map: Dictionary<&str, &str> = Dictionary::new();
        b_map.insert("a", "one");
        b_map.insert("b", "two");
        let borrowed = BorrowedDict { map: b_map };
        let b_bytes = MemoryPackSerializer::serialize(&borrowed).expect("serialize borrowed");
        let b_dec: BorrowedDict<'_> =
            MemoryPackSerializer::deserialize(&b_bytes).expect("deserialize borrowed");
        assert_eq!(b_dec, borrowed);
    }

    #[test]
    fn truncation_zst_and_drop_accounting() {
        // Truncated wire streams must return Err without panicking.
        let valid: Dictionary<i32, i32> = (1..=10).map(|i| (i, i * 2)).collect();
        let bytes = MemoryPackSerializer::serialize(&valid).expect("serialize valid");
        for cut in 0..bytes.len() {
            assert!(
                MemoryPackSerializer::deserialize::<Dictionary<i32, i32>>(&bytes[..cut]).is_err()
            );
        }

        // ZST values
        let mut zst: Dictionary<i32, ()> = Dictionary::new();
        zst.insert(1, ());
        zst.insert(2, ());
        assert_eq!(zst.len(), 2);
        assert_eq!(zst.remove(&1), Some(()));
        assert_eq!(zst.len(), 1);

        // Drop count verification (normal drop, clear, overwrite, remove,
        // IntoIter partial drop)
        struct Tracked(Arc<AtomicUsize>);
        impl Drop for Tracked {
            fn drop(&mut self) { self.0.fetch_add(1, Ordering::Relaxed); }
        }

        let drops = Arc::new(AtomicUsize::new(0));
        {
            let mut tracked: Dictionary<i32, Tracked> = Dictionary::new();
            for i in 0..10 {
                tracked.insert(i, Tracked(Arc::clone(&drops)));
            }
            tracked.insert(0, Tracked(Arc::clone(&drops))); // overwrites old 0 -> 1 drop
            assert_eq!(drops.load(Ordering::Relaxed), 1);
            let _ = tracked.remove(&5); // drops removed value -> 2 drops
            assert_eq!(drops.load(Ordering::Relaxed), 2);
            let mut into_it = tracked.into_iter();
            let _first = into_it.next();
            drop(_first); // 3 drops
            drop(into_it); // remaining 8 entries dropped -> 11 total
        }
        assert_eq!(drops.load(Ordering::Relaxed), 11);
    }
}
