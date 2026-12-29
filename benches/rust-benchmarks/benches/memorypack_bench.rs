use std::collections::HashMap;

use bumpalo::Bump;
use divan::{Bencher, black_box};
use memorypack::prelude::*;

const LARGE_TEXT: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.";

const SAMPLE_DOUBLE: f64 = 314_159.0 / 100_000.0;

const SAMPLE_SECOND_DOUBLE: f64 = 271_828.0 / 100_000.0;

const ARENA_NUMBER_COUNT: i32 = 100;

const ARENA_FIXTURE_VALID: &str =
    "arena benchmark fixture must serialize and deserialize successfully";

#[cfg(not(feature = "mimalloc"))]
#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();

#[derive(MemoryPackable, Clone, Copy)]
#[repr(i32)]
enum Color {
    Red = 0,
    Green = 1,
    Blue = 2
}

#[derive(MemoryPackable, Clone)]
#[memorypack(union)]
enum UnionSample {
    Foo(FooClass),
    Bar(BarClass)
}

#[derive(MemoryPackable, Clone, Default)]
struct SimpleData {
    id: i32,
    name: String,
    value: f64,
    is_active: bool
}

#[derive(MemoryPackable, Clone)]
struct ComplexData {
    id: i32,
    name: String,
    numbers: Vec<i32>,
    properties: HashMap<String, String>,
    nested: Option<SimpleData>
}

#[derive(MemoryPackable, Clone, Default)]
struct SimpleDataNoString {
    id: i32,
    value: f64,
    is_active: bool
}

#[derive(MemoryPackable, Clone)]
struct ComplexDataNoString {
    id: i32,
    numbers: Vec<i32>,
    properties: HashMap<i32, i32>,
    nested: Option<SimpleDataNoString>
}

#[derive(MemoryPackable, Clone)]
struct ComplexDataDict {
    id: i32,
    name: String,
    numbers: Vec<i32>,
    properties: Dictionary<String, String>,
    nested: Option<SimpleData>
}

#[derive(MemoryPackable, Clone)]
struct ComplexDataNoStringDict {
    id: i32,
    numbers: Vec<i32>,
    properties: Dictionary<i32, i32>,
    nested: Option<SimpleDataNoString>
}

#[derive(MemoryPackable, Clone)]
#[memorypack(version_tolerant)]
struct VersionTolerantData {
    #[memorypack(order = 0)]
    property1: i32,
    #[memorypack(order = 1)]
    property2: String,
    #[memorypack(order = 2)]
    property3: f64
}

#[derive(MemoryPackable, Clone)]
struct FooClass {
    xyz: i32
}

#[derive(MemoryPackable, Clone)]
struct BarClass {
    opq: String
}

#[derive(MemoryPackable, Clone)]
struct ZeroCopyData<'a> {
    id: i32,
    name: &'a str,
    value: f64,
    is_active: bool
}

#[derive(MemoryPackable, Clone)]
struct ZeroCopyDataLarge<'a> {
    id: i32,
    name: &'a str,
    description: &'a str,
    value: f64,
    is_active: bool
}

#[derive(MemoryPackable)]
#[memorypack(arena)]
struct ArenaData<'arena> {
    id: i32,
    name: &'arena str,
    numbers: &'arena [i32],
    value: f64,
    is_active: bool
}

fn main() { divan::main(); }

fn create_simple_data() -> SimpleData {
    SimpleData {
        id: 42,
        name: "Test Data".to_string(),
        value: SAMPLE_DOUBLE,
        is_active: true
    }
}

fn create_complex_data() -> ComplexData {
    ComplexData {
        id: 100,
        name: "Complex Test".to_string(),
        numbers: (1..=100).collect(),
        properties: (1..=50).map(|i| (format!("key{i}"), format!("value{i}"))).collect(),
        nested: Some(SimpleData {
            id: 1,
            name: "Nested".to_string(),
            value: 1.23,
            is_active: false
        })
    }
}

const fn create_simple_data_no_string() -> SimpleDataNoString {
    SimpleDataNoString {
        id: 42,
        value: SAMPLE_DOUBLE,
        is_active: true
    }
}

fn create_complex_data_no_string() -> ComplexDataNoString {
    ComplexDataNoString {
        id: 100,
        numbers: (1..=100).collect(),
        properties: (1..=50).map(|i| (i, i * 10)).collect(),
        nested: Some(SimpleDataNoString {
            id: 1,
            value: 1.23,
            is_active: false
        })
    }
}

fn create_complex_data_dict() -> ComplexDataDict {
    ComplexDataDict {
        id: 100,
        name: "Complex Test".to_string(),
        numbers: (1..=100).collect(),
        properties: (1..=50).map(|i| (format!("key{i}"), format!("value{i}"))).collect(),
        nested: Some(SimpleData {
            id: 1,
            name: "Nested".to_string(),
            value: 1.23,
            is_active: false
        })
    }
}

fn create_complex_data_no_string_dict() -> ComplexDataNoStringDict {
    ComplexDataNoStringDict {
        id: 100,
        numbers: (1..=100).collect(),
        properties: (1..=50).map(|i| (i, i * 10)).collect(),
        nested: Some(SimpleDataNoString {
            id: 1,
            value: 1.23,
            is_active: false
        })
    }
}

fn create_version_tolerant_data() -> VersionTolerantData {
    VersionTolerantData {
        property1: 1000,
        property2: "Version Tolerant".to_string(),
        property3: 99.99
    }
}

const fn create_union_data() -> UnionSample { UnionSample::Foo(FooClass { xyz: 999 }) }

const fn create_zero_copy_data() -> ZeroCopyData<'static> {
    ZeroCopyData {
        id: 42,
        name: "Test Data",
        value: SAMPLE_DOUBLE,
        is_active: true
    }
}

const fn create_zero_copy_data_large() -> ZeroCopyDataLarge<'static> {
    ZeroCopyDataLarge {
        id: 100,
        name: "Large Test Data With A Longer Name Field",
        description: LARGE_TEXT,
        value: SAMPLE_SECOND_DOUBLE,
        is_active: true
    }
}

const fn create_arena_data(numbers: &[i32]) -> ArenaData<'_> {
    let data = create_zero_copy_data();

    ArenaData {
        id: data.id,
        name: data.name,
        numbers,
        value: data.value,
        is_active: data.is_active
    }
}

#[divan::bench]
fn serialize_simple(bencher: Bencher) {
    let data = create_simple_data();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_to_simple(bencher: Bencher) {
    let data = create_simple_data();
    let mut writer = MemoryPackWriter::with_capacity(data.serialized_size_hint());

    bencher.bench_local(|| {
        writer.reset();
        MemoryPackSerializer::serialize_to(black_box(&data), &mut writer)
            .expect("benchmark fixture must serialize and deserialize successfully");
        black_box(writer.as_bytes());
    });
}

#[divan::bench]
fn deserialize_simple(bencher: Bencher) {
    let data = create_simple_data();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<SimpleData>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_complex(bencher: Bencher) {
    let data = create_complex_data();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_to_complex(bencher: Bencher) {
    let data = create_complex_data();
    let mut writer = MemoryPackWriter::with_capacity(data.serialized_size_hint());

    bencher.bench_local(|| {
        writer.reset();
        MemoryPackSerializer::serialize_to(black_box(&data), &mut writer)
            .expect("benchmark fixture must serialize and deserialize successfully");
        black_box(writer.as_bytes());
    });
}

#[divan::bench]
fn deserialize_complex(bencher: Bencher) {
    let data = create_complex_data();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ComplexData>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_simple_no_string(bencher: Bencher) {
    let data = create_simple_data_no_string();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_simple_no_string(bencher: Bencher) {
    let data = create_simple_data_no_string();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<SimpleDataNoString>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_complex_no_string(bencher: Bencher) {
    let data = create_complex_data_no_string();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_to_complex_no_string(bencher: Bencher) {
    let data = create_complex_data_no_string();
    let mut writer = MemoryPackWriter::with_capacity(data.serialized_size_hint());

    bencher.bench_local(|| {
        writer.reset();
        MemoryPackSerializer::serialize_to(black_box(&data), &mut writer)
            .expect("benchmark fixture must serialize and deserialize successfully");
        black_box(writer.as_bytes());
    });
}

#[divan::bench]
fn deserialize_complex_no_string(bencher: Bencher) {
    let data = create_complex_data_no_string();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ComplexDataNoString>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_version_tolerant(bencher: Bencher) {
    let data = create_version_tolerant_data();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_version_tolerant(bencher: Bencher) {
    let data = create_version_tolerant_data();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<VersionTolerantData>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_enum(bencher: Bencher) {
    let data = Color::Green;

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_enum(bencher: Bencher) {
    let data = Color::Green;
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<Color>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_union(bencher: Bencher) {
    let data = create_union_data();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_union(bencher: Bencher) {
    let data = create_union_data();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<UnionSample>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_zero_copy(bencher: Bencher) {
    let data = create_zero_copy_data();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_zero_copy(bencher: Bencher) {
    let data = create_zero_copy_data();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ZeroCopyData>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_zero_copy_large(bencher: Bencher) {
    let data = create_zero_copy_data_large();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_zero_copy_large(bencher: Bencher) {
    let data = create_zero_copy_data_large();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ZeroCopyDataLarge>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_arena(bencher: Bencher) {
    let numbers: Vec<_> = (1..=ARENA_NUMBER_COUNT).collect();
    let bytes =
        MemoryPackSerializer::serialize(&create_arena_data(&numbers)).expect(ARENA_FIXTURE_VALID);
    let mut arena = Bump::with_capacity(bytes.len());

    bencher.bench_local(|| {
        arena.reset();

        let value =
            MemoryPackSerializer::deserialize_in::<ArenaData<'_>, _>(black_box(&bytes), &arena)
                .expect(ARENA_FIXTURE_VALID);

        black_box(value);
    });
}

#[divan::bench]
fn serialize_complex_dict(bencher: Bencher) {
    let data = create_complex_data_dict();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_complex_dict(bencher: Bencher) {
    let data = create_complex_data_dict();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ComplexDataDict>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn serialize_complex_no_string_dict(bencher: Bencher) {
    let data = create_complex_data_no_string_dict();

    bencher.bench_local(|| {
        MemoryPackSerializer::serialize(black_box(&data))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}

#[divan::bench]
fn deserialize_complex_no_string_dict(bencher: Bencher) {
    let data = create_complex_data_no_string_dict();
    let bytes = MemoryPackSerializer::serialize(&data)
        .expect("benchmark fixture must serialize and deserialize successfully");

    bencher.bench_local(|| {
        MemoryPackSerializer::deserialize::<ComplexDataNoStringDict>(black_box(&bytes))
            .expect("benchmark fixture must serialize and deserialize successfully")
    });
}
