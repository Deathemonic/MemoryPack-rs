#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque};

use memorypack::{
    MemoryPackArena,
    MemoryPackDeserialize,
    MemoryPackError,
    MemoryPackReader,
    MemoryPackSerialize,
    MemoryPackSerializer,
    MemoryPackSerializerOptions,
    MemoryPackWriter,
    MemoryPackable
};

struct TestArena;

impl MemoryPackArena for TestArena {
    fn allocate<T>(&self, value: T) -> &T { Box::leak(Box::new(value)) }

    fn allocate_str(&self, value: &str) -> &str { Box::leak(value.to_owned().into_boxed_str()) }

    fn try_allocate_string(
        &self,
        capacity: usize,
        characters: impl IntoIterator<Item = Result<char, MemoryPackError>>
    ) -> Result<&str, MemoryPackError> {
        let mut out = String::with_capacity(capacity);
        for ch in characters {
            out.push(ch?);
        }
        Ok(Box::leak(out.into_boxed_str()))
    }

    fn try_allocate_slice<'arena, T: 'arena>(
        &'arena self,
        capacity: usize,
        elements: impl IntoIterator<Item = Result<T, MemoryPackError>>
    ) -> Result<&'arena [T], MemoryPackError> {
        let mut out = Vec::with_capacity(capacity);
        for item in elements {
            out.push(item?);
        }
        Ok(Box::leak(out.into_boxed_slice()))
    }
}

#[derive(MemoryPackable, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
enum SampleEnum {
    #[default]
    Alpha = 0,
    Beta = 1,
    Gamma = 2
}

#[derive(MemoryPackable, Debug, Clone, PartialEq)]
#[memorypack(union)]
enum SampleUnion {
    ShortA(FixedStruct),
    ShortB(MixedStruct),
    #[tag(300)]
    Extended(FixedStruct)
}

#[derive(MemoryPackable, Debug, Clone, PartialEq, Default)]
struct FixedStruct {
    id: i32,
    ratio: f64,
    flag: bool
}

#[derive(MemoryPackable, Debug, Clone, PartialEq, Default)]
struct MixedStruct {
    id: i32,
    label: String,
    ratio: f64,
    active: bool,
    tag: SampleEnum
}

#[derive(MemoryPackable, Debug, Clone, PartialEq, Eq, Default)]
#[repr(C)]
struct UnmanagedStruct {
    a: i32,
    b: u8,
    c: i64
}

#[derive(MemoryPackable, Debug, Clone, PartialEq)]
#[memorypack(version_tolerant)]
struct VtReordered {
    #[memorypack(order = 3)]
    tail: i64,
    #[memorypack(order = 1)]
    mid: String,
    #[memorypack(order = 0)]
    head: i32
}

#[derive(MemoryPackable, Debug, Clone, PartialEq)]
#[memorypack(version_tolerant)]
struct VtOlder {
    #[memorypack(order = 0)]
    head: i32
}

#[derive(MemoryPackable, Debug, Clone, PartialEq)]
#[memorypack(version_tolerant)]
struct VtNewer {
    #[memorypack(order = 0)]
    head: i32,
    #[memorypack(order = 1)]
    mid: String,
    #[memorypack(order = 3)]
    tail: i64,
    #[memorypack(order = 4)]
    extra: Vec<i32>
}

#[derive(MemoryPackable, Debug, PartialEq)]
#[memorypack(arena)]
struct ArenaMixed<'arena> {
    id: i32,
    name: &'arena str,
    numbers: &'arena [i32],
    flags: &'arena [bool],
    active: bool
}

struct ReentrantTrigger;

impl MemoryPackSerialize for ReentrantTrigger {
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        let nested = MixedStruct {
            id: 77,
            label: "nested-reentrant".to_owned(),
            ratio: 2.5,
            active: true,
            tag: SampleEnum::Beta
        };
        let bytes = MemoryPackSerializer::serialize(&nested)?;
        writer.write_i32(bytes.len() as i32)?;
        for b in bytes {
            writer.write_u8(b)?;
        }
        Ok(())
    }

    fn serialized_size_hint(&self) -> usize { 0 }
}

const STRING_LENGTH_TIERS: &[usize] = &[
    0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 24, 31, 32, 33, 63, 64, 65, 127, 128, 255, 256, 1024,
    4096
];

fn assert_all_truncations_err<'de, T: MemoryPackDeserialize<'de>>(wire: &'de [u8]) {
    for cut in 0..wire.len() {
        assert!(
            MemoryPackSerializer::deserialize::<T>(&wire[..cut]).is_err(),
            "expected truncation error at {cut}/{}",
            wire.len()
        );
    }
}

#[test]
fn string_length_tiers_round_trip_and_validate_utf8() -> Result<(), MemoryPackError> {
    let bump = TestArena;

    for &len in STRING_LENGTH_TIERS {
        let ascii: String = (0..len)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        let multibyte = if len == 0 {
            String::new()
        } else {
            let mut s = ascii.clone();
            if len >= 4 {
                s.replace_range(len - 1..len, "🚀");
            } else {
                s.replace_range(0..1, "é");
            }
            s
        };

        for sample in [ascii, multibyte] {
            for options in [
                MemoryPackSerializerOptions::UTF8,
                MemoryPackSerializerOptions::UTF16
            ] {
                let bytes = MemoryPackSerializer::serialize_with_options(&sample, &options)?;
                assert_eq!(MemoryPackSerializer::deserialize::<String>(&bytes)?, sample);

                if options == MemoryPackSerializerOptions::UTF8 || sample.is_empty() {
                    assert_eq!(
                        MemoryPackSerializer::deserialize::<&str>(&bytes)?,
                        sample.as_str()
                    );
                    assert_eq!(
                        MemoryPackSerializer::deserialize_in::<&str, _>(&bytes, &bump)?,
                        sample.as_str()
                    );
                }

                let opt = Some(sample.clone());
                let opt_bytes = MemoryPackSerializer::serialize_with_options(&opt, &options)?;
                assert_eq!(
                    MemoryPackSerializer::deserialize::<Option<String>>(&opt_bytes)?,
                    opt
                );
            }

            if sample.len() >= 8 {
                let mut invalid = MemoryPackSerializer::serialize(&sample)?;
                let mid = 8 + sample.len() / 2;
                invalid[mid] = 0xFF;
                assert!(matches!(
                    MemoryPackSerializer::deserialize::<String>(&invalid),
                    Err(MemoryPackError::InvalidUtf8)
                ));
                assert!(matches!(
                    MemoryPackSerializer::deserialize::<&str>(&invalid),
                    Err(MemoryPackError::InvalidUtf8)
                ));
                assert!(matches!(
                    MemoryPackSerializer::deserialize_in::<&str, _>(&invalid, &bump),
                    Err(MemoryPackError::InvalidUtf8)
                ));

                let mut invalid_end = MemoryPackSerializer::serialize(&sample)?;
                if let Some(last) = invalid_end.last_mut() {
                    *last = 0xFF;
                }
                assert!(matches!(
                    MemoryPackSerializer::deserialize::<String>(&invalid_end),
                    Err(MemoryPackError::InvalidUtf8)
                ));
            }
        }
    }

    Ok(())
}

#[test]
fn truncation_matrix_returns_err_without_panicking() -> Result<(), MemoryPackError> {
    let fixed = FixedStruct {
        id: 42,
        ratio: 3.5,
        flag: true
    };
    let fixed_bytes = MemoryPackSerializer::serialize(&fixed)?;
    assert_eq!(MemoryPackSerializer::deserialize::<FixedStruct>(&fixed_bytes)?, fixed);
    assert_all_truncations_err::<FixedStruct>(&fixed_bytes);

    let mixed = MixedStruct {
        id: 11,
        label: "hello-contiguous-runs".to_owned(),
        ratio: 9.25,
        active: true,
        tag: SampleEnum::Gamma
    };
    let mixed_bytes = MemoryPackSerializer::serialize(&mixed)?;
    assert_eq!(MemoryPackSerializer::deserialize::<MixedStruct>(&mixed_bytes)?, mixed);
    assert_all_truncations_err::<MixedStruct>(&mixed_bytes);

    let opt_mixed = Some(mixed);
    let opt_bytes = MemoryPackSerializer::serialize(&opt_mixed)?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<MixedStruct>>(&opt_bytes)?,
        opt_mixed
    );
    assert_all_truncations_err::<Option<MixedStruct>>(&opt_bytes);

    let unmanaged = UnmanagedStruct {
        a: -9,
        b: 200,
        c: 1_234_567_890
    };
    let unmanaged_bytes = MemoryPackSerializer::serialize(&unmanaged)?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<UnmanagedStruct>(&unmanaged_bytes)?,
        unmanaged
    );
    assert_all_truncations_err::<UnmanagedStruct>(&unmanaged_bytes);

    for u in [
        SampleUnion::ShortA(fixed.clone()),
        SampleUnion::ShortB(MixedStruct {
            id: 2,
            label: "u".to_owned(),
            ratio: 1.5,
            active: false,
            tag: SampleEnum::Beta
        }),
        SampleUnion::Extended(fixed)
    ] {
        let u_bytes = MemoryPackSerializer::serialize(&u)?;
        assert_eq!(MemoryPackSerializer::deserialize::<SampleUnion>(&u_bytes)?, u);
        assert_all_truncations_err::<SampleUnion>(&u_bytes);
    }

    for marker in 251_u8..=255 {
        assert!(matches!(
            MemoryPackSerializer::deserialize::<SampleUnion>(&[marker, 1, 0, 0, 0]),
            Err(MemoryPackError::UnknownUnionTag { .. })
        ));
    }

    let vec_i32 = vec![1_i32, -2, 300, 4000];
    let vec_i32_bytes = MemoryPackSerializer::serialize(&vec_i32)?;
    assert_all_truncations_err::<Vec<i32>>(&vec_i32_bytes);

    let vec_bool = vec![true, false, true, true, false];
    let vec_bool_bytes = MemoryPackSerializer::serialize(&vec_bool)?;
    assert_all_truncations_err::<Vec<bool>>(&vec_bool_bytes);

    let map_i32: HashMap<i32, i32> = [(1, 10), (2, 20), (3, 30)].into_iter().collect();
    let map_i32_bytes = MemoryPackSerializer::serialize(&map_i32)?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<HashMap<i32, i32>>(&map_i32_bytes)?,
        map_i32
    );
    assert_all_truncations_err::<HashMap<i32, i32>>(&map_i32_bytes);

    let map_str: HashMap<String, String> = (0..12)
        .map(|i| (format!("k{i}"), format!("value-string-{i}")))
        .collect();
    let map_str_bytes = MemoryPackSerializer::serialize(&map_str)?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<HashMap<String, String>>(&map_str_bytes)?,
        map_str
    );
    assert_all_truncations_err::<HashMap<String, String>>(&map_str_bytes);

    Ok(())
}

#[test]
fn nullable_collections_and_regular_error_precedence() -> Result<(), MemoryPackError> {
    assert!(matches!(
        MemoryPackSerializer::deserialize::<FixedStruct>(&[99]),
        Err(MemoryPackError::InvalidObjectMemberCount {
            expected: 3,
            actual: 99,
            ..
        })
    ));

    let opt_none_vec: Option<Vec<i32>> = None;
    let opt_some_vec: Option<Vec<i32>> = Some(vec![7, 8, 9]);
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<Vec<i32>>>(&MemoryPackSerializer::serialize(
            &opt_none_vec
        )?)?,
        opt_none_vec
    );
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<Vec<i32>>>(&MemoryPackSerializer::serialize(
            &opt_some_vec
        )?)?,
        opt_some_vec
    );

    let opt_none_map: Option<HashMap<i32, i32>> = None;
    let opt_none_map_bytes = MemoryPackSerializer::serialize(&opt_none_map)?;
    let mut reader = MemoryPackReader::new(&opt_none_map_bytes);
    assert_eq!(HashMap::<i32, i32>::deserialize_nullable(&mut reader)?, None);
    assert_eq!(reader.remaining_len(), 0);
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<HashMap<i32, i32>>>(&opt_none_map_bytes)?,
        None
    );

    let btree: Option<BTreeMap<i32, i32>> = Some(BTreeMap::from([(5, 50)]));
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<BTreeMap<i32, i32>>>(
            &MemoryPackSerializer::serialize(&btree)?
        )?,
        btree
    );

    let set_none: Option<HashSet<i32>> = None;
    let set_none_bytes = MemoryPackSerializer::serialize(&set_none)?;
    let mut set_reader = MemoryPackReader::new(&set_none_bytes);
    assert_eq!(HashSet::<i32>::deserialize_nullable(&mut set_reader)?, None);
    assert_eq!(set_reader.remaining_len(), 0);
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<HashSet<i32>>>(&set_none_bytes)?,
        None
    );

    let btree_set: Option<BTreeSet<i32>> = Some([1, 2, 3].into_iter().collect());
    assert_eq!(
        MemoryPackSerializer::deserialize::<Option<BTreeSet<i32>>>(
            &MemoryPackSerializer::serialize(&btree_set)?
        )?,
        btree_set
    );

    let mut deque = VecDeque::from([10, 20, 30, 40]);
    deque.pop_front();
    deque.push_back(50);
    let deque_bytes = MemoryPackSerializer::serialize(&deque)?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<VecDeque<i32>>(&deque_bytes)?,
        deque
    );

    let list: LinkedList<i32> = [4, 5, 6].into_iter().collect();
    assert_eq!(
        MemoryPackSerializer::deserialize::<LinkedList<i32>>(&MemoryPackSerializer::serialize(
            &list
        )?)?,
        list
    );

    Ok(())
}

#[test]
fn version_tolerant_reordered_varint_and_arena_edges() -> Result<(), MemoryPackError> {
    let small = VtReordered {
        tail: 99,
        mid: "abc".to_owned(),
        head: 12
    };
    let small_bytes = MemoryPackSerializer::serialize(&small)?;
    assert_eq!(small_bytes[0], 4);
    assert_eq!(small_bytes[1..5], [4, 11, 0, 8]);
    assert_eq!(
        MemoryPackSerializer::deserialize::<VtReordered>(&small_bytes)?,
        small
    );
    assert_all_truncations_err::<VtReordered>(&small_bytes);

    let varint_vt = VtReordered {
        tail: -42,
        mid: "x".repeat(300),
        head: 7
    };
    let varint_bytes = MemoryPackSerializer::serialize(&varint_vt)?;
    assert_eq!(varint_vt.serialized_size_hint(), varint_bytes.len());
    assert_eq!(
        MemoryPackSerializer::deserialize::<VtReordered>(&varint_bytes)?,
        varint_vt
    );
    assert_all_truncations_err::<VtReordered>(&varint_bytes);

    assert_eq!(
        MemoryPackSerializer::deserialize::<VtOlder>(&varint_bytes)?,
        VtOlder { head: 7 }
    );

    let older_bytes = MemoryPackSerializer::serialize(&VtOlder { head: 55 })?;
    assert_eq!(
        MemoryPackSerializer::deserialize::<VtNewer>(&older_bytes)?,
        VtNewer {
            head: 55,
            mid: String::new(),
            tail: 0,
            extra: Vec::new()
        }
    );

    let bump = TestArena;
    let arena_src = ArenaMixed {
        id: 88,
        name: "arena-hello-0123456789abcdef",
        numbers: &[10, 20, 30, 40, 50],
        flags: &[true, false, true, false],
        active: true
    };
    let arena_bytes = MemoryPackSerializer::serialize(&arena_src)?;
    let arena_dst = MemoryPackSerializer::deserialize_in::<ArenaMixed<'_>, _>(&arena_bytes, &bump)?;
    assert_eq!(arena_dst, arena_src);
    for cut in 0..arena_bytes.len() {
        assert!(
            MemoryPackSerializer::deserialize_in::<ArenaMixed<'_>, _>(&arena_bytes[..cut], &bump)
                .is_err()
        );
    }

    let reentrant = MemoryPackSerializer::serialize(&ReentrantTrigger)?;
    assert!(!reentrant.is_empty());

    Ok(())
}
