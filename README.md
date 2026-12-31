# MemoryPack.rs

A binary wire compatible Rust implementation of [Cysharp/MemoryPack](https://github.com/Cysharp/MemoryPack).

## Install

```shell
cargo add memorypack
```

## Quick Start

Derive `MemoryPackable` on your type, then use `MemoryPackSerializer` to serialize and deserialize it.

```rust
use memorypack::{MemoryPackable, MemoryPackError, MemoryPackSerializer};

#[derive(MemoryPackable, Debug, PartialEq)]
struct Person {
    age: i32,
    name: String,
}

fn main() -> Result<(), MemoryPackError> {
    let person = Person {
        age: 40,
        name: "John".to_owned(),
    };

    let bytes = MemoryPackSerializer::serialize(&person)?;
    let decoded: Person = MemoryPackSerializer::deserialize(&bytes)?;

    assert_eq!(person, decoded);
    Ok(())
}
```

## Built-in Supported Types

Primitives, strings, arrays, tuples, options, and standard collections work out of the box. 

Enable `extended_types` for UUIDs, decimals, half floats, big integers, Jiff dates, Glam types, complex numbers, and URLs.

## Binary Wire Compatible

Bytes serialized in Rust can be deserialized in C#, and vice versa. Declare the fields in the same order on both sides.

```rust
#[derive(MemoryPackable)]
struct Person {
    age: i32,
    name: String,
}
```

```csharp
[MemoryPackable]
public partial class Person
{
    public int Age { get; set; }
    public string Name { get; set; }
}
```

## Union

Use `#[memorypack(union)]` on an enum whose variants each wrap one serializable type. 

Tags default to declaration order, use `#[tag(n)]` to keep them stable when reordering variants.

```rust
use memorypack::MemoryPackable;

#[derive(MemoryPackable)]
#[memorypack(union)]
enum Shape {
    #[tag(0)]
    Circle(Circle),
    #[tag(1)]
    Rectangle(Rectangle),
}

#[derive(MemoryPackable)]
struct Circle {
    radius: f32,
}

#[derive(MemoryPackable)]
struct Rectangle {
    width: f32,
    height: f32,
}
```

## Version Tolerant

Use `#[memorypack(version_tolerant)]` and give every field a stable `order`.

```rust
use memorypack::MemoryPackable;

#[derive(MemoryPackable)]
#[memorypack(version_tolerant)]
struct Player {
    #[memorypack(order = 0)]
    id: i32,
    #[memorypack(order = 1)]
    name: String,
}
```

## Zero Copy

Use `&str` and `&[u8]` fields to borrow from the input instead of allocating. Borrowed strings need UTF-8 encoded data.

```rust
use memorypack::{MemoryPackable, MemoryPackError, MemoryPackSerializer};

#[derive(MemoryPackable)]
struct Message<'a> {
    id: i32,
    text: &'a str,
}

fn read(bytes: &[u8]) -> Result<Message<'_>, MemoryPackError> {
    MemoryPackSerializer::deserialize(bytes)
}
```

## Arena Allocation

Enable `bumpalo` and use `#[memorypack(arena)]` to allocate strings and slices in a `Bump` arena. The result can outlive the input buffer, and `reset` frees everything at once.

```rust
use bumpalo::Bump;
use memorypack::{MemoryPackable, MemoryPackError, MemoryPackSerializer};

#[derive(MemoryPackable)]
#[memorypack(arena)]
struct Message<'arena> {
    id: i32,
    text: &'arena str,
    numbers: &'arena [i32],
}

fn read<'arena>(bytes: &[u8], arena: &'arena Bump) -> Result<Message<'arena>, MemoryPackError> {
    MemoryPackSerializer::deserialize_in(bytes, arena)
}
```

## Custom Formatter

Implement `MemoryPackFormatter<T>`, then attach it to a field with `#[memorypack(formatter = ...)]`.

```rust
use std::net::Ipv4Addr;

use memorypack::{
    MemoryPackError, MemoryPackFormatter, MemoryPackReader, MemoryPackWriter, MemoryPackable,
};

#[derive(MemoryPackable)]
struct Endpoint {
    #[memorypack(formatter = Ipv4Formatter)]
    address: Option<Ipv4Addr>,
    port: u16,
}

struct Ipv4Formatter;

impl MemoryPackFormatter<Option<Ipv4Addr>> for Ipv4Formatter {
    fn serialize(
        value: &Option<Ipv4Addr>,
        writer: &mut MemoryPackWriter,
    ) -> Result<(), MemoryPackError> {
        let address = value.ok_or_else(|| {
            MemoryPackError::SerializationError("IPv4 address cannot be null".into())
        })?;
        for octet in address.octets() {
            writer.write_u8(octet)?;
        }
        Ok(())
    }

    fn deserialize(reader: &mut MemoryPackReader<'_>) -> Result<Option<Ipv4Addr>, MemoryPackError> {
        Ok(Some(Ipv4Addr::new(
            reader.read_u8()?,
            reader.read_u8()?,
            reader.read_u8()?,
            reader.read_u8()?,
        )))
    }

    fn serialized_size_hint(_: &Option<Ipv4Addr>) -> usize {
        4
    }
}
```

See the [API documentation](https://docs.rs/memorypack) and [cross-language tests](tests/rust-tests/tests/cross_language.rs) for more examples.

## Benchmarks

Mean time per operation against C# MemoryPack on an AMD EPYC 7B12.

| Benchmark | C# | Rust | Result |
| :--- | ---: | ---: | :--- |
| Serialize simple | 57.63 ns | 26.20 ns | Rust 2.20x faster |
| Deserialize simple | 43.07 ns | 24.56 ns | Rust 1.75x faster |
| Serialize complex | 1.97 µs | 409.60 ns | Rust 4.81x faster |
| Deserialize complex | 3.02 µs | 4.12 µs | C# 1.36x faster |
| Serialize complex `Dict` | 1.91 µs | 271.20 ns | Rust 7.03x faster |
| Deserialize complex `Dict` | 3.05 µs | 2.82 µs | Rust 1.08x faster |
| Serialize simple, no strings | 21.96 ns | 15.70 ns | Rust 1.40x faster |
| Deserialize simple, no strings | 19.89 ns | 2.89 ns | Rust 6.88x faster |
| Serialize complex, no strings | 315.99 ns | 82.01 ns | Rust 3.85x faster |
| Deserialize complex, no strings | 588.10 ns | 630.10 ns | C# 1.07x faster |
| Serialize complex `Dict`, no strings | 315.62 ns | 41.42 ns | Rust 7.62x faster |
| Deserialize complex `Dict`, no strings | 550.52 ns | 167.30 ns | Rust 3.29x faster |
| Serialize version tolerant | 72.05 ns | 21.29 ns | Rust 3.38x faster |
| Deserialize version tolerant | 62.39 ns | 27.17 ns | Rust 2.30x faster |
| Serialize enum | 6.45 ns | 15.17 ns | C# 2.35x faster |
| Deserialize enum | 0.01 ns | 1.42 ns | C# faster |
| Serialize union | 55.01 ns | 20.44 ns | Rust 2.69x faster |
| Deserialize union | 19.26 ns | 2.95 ns | Rust 6.53x faster |
