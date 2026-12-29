#![cfg(test)]

use std::collections::HashMap;

use memorypack::{
    MemoryPackDeserialize,
    MemoryPackError,
    MemoryPackReader,
    MemoryPackSerializer,
    MemoryPackSerializerOptions,
    MemoryPackable
};

fn utf8_wire(bytes: &[u8]) -> Vec<u8> {
    let mut wire = (!(bytes.len() as i32)).to_le_bytes().to_vec();

    wire.extend_from_slice(&1_i32.to_le_bytes());
    wire.extend_from_slice(bytes);

    wire
}

#[test]
fn short_utf8_headers_count_code_units() -> Result<(), MemoryPackError> {
    for length in 4..=17 {
        let value = format!("{}🚀", "x".repeat(length - 4));
        let bytes = MemoryPackSerializer::serialize(&value)?;
        let units = value.encode_utf16().count() as i32;

        assert_eq!(bytes[..4], (!(length as i32)).to_le_bytes());
        assert_eq!(bytes[4..8], units.to_le_bytes());
        assert_eq!(bytes[8..], *value.as_bytes());
    }
    Ok(())
}

#[test]
fn utf8_rejects_invalid_bytes_at_every_offset() {
    for length in (1..=72).chain([127, 128, 129, 255, 256, 257]) {
        let mut wire = utf8_wire(&vec![b'a'; length]);
        for offset in 8..wire.len() {
            wire[offset] = 0xff;
            assert!(matches!(
                MemoryPackReader::new(&wire).read_str(),
                Err(MemoryPackError::InvalidUtf8)
            ));
            wire[offset] = b'a';
        }
    }
}

#[test]
fn nullable_strings_distinguish_null_empty_and_utf8() -> Result<(), MemoryPackError> {
    let mut wire = (-1_i32).to_le_bytes().to_vec();
    wire.extend_from_slice(&0_i32.to_le_bytes());
    wire.extend(utf8_wire("東京".as_bytes()));
    let mut owned = MemoryPackReader::new(&wire);
    let mut borrowed = MemoryPackReader::new(&wire);
    for expected in [None, Some(""), Some("東京")] {
        assert_eq!(Option::<String>::deserialize(&mut owned)?.as_deref(), expected);
        assert_eq!(Option::<&str>::deserialize(&mut borrowed)?, expected);
    }
    Ok(())
}

fn utf16_wire(units: &[u16]) -> Vec<u8> {
    let mut wire = (units.len() as i32).to_le_bytes().to_vec();

    for unit in units {
        wire.extend_from_slice(&unit.to_le_bytes());
    }

    wire
}

#[test]
fn owned_strings_preserve_all_characters_and_encoding_boundaries() -> Result<(), MemoryPackError> {
    let values = [
        String::new(),
        "a".to_owned(),
        "Test Data".to_owned(),
        "\0embedded\0".to_owned(),
        "éλ你好👋".to_owned(),
        "a".repeat(63),
        "a".repeat(64),
        "a".repeat(65),
        "a".repeat(4096),
        "你好👋λ".repeat(256)
    ];

    for value in values {
        for options in [MemoryPackSerializerOptions::UTF8, MemoryPackSerializerOptions::UTF16] {
            let bytes = MemoryPackSerializer::serialize_with_options(&value, &options)?;
            let mut reader = MemoryPackReader::new(&bytes);

            assert_eq!(reader.read_string()?, value);
            assert_eq!(reader.position() as usize, bytes.len());

            for end in 0..bytes.len() {
                assert!(
                    matches!(
                        MemoryPackReader::new(&bytes[..end]).read_string(),
                        Err(MemoryPackError::UnexpectedEndOfBuffer)
                    ),
                    "truncated input end={end}, len={}",
                    bytes.len()
                );
            }
        }
    }

    Ok(())
}

#[test]
fn rejects_invalid_utf8_and_surrogates() {
    for invalid in [
        &[0x80][..],
        &[0xc0, 0xaf],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
        &[b'a', 0xff],
        &[0xe2, 0x82]
    ] {
        let mut bytes = utf8_wire(invalid);

        assert!(matches!(
            MemoryPackReader::new(&bytes).read_string(),
            Err(MemoryPackError::InvalidUtf8)
        ));
        bytes[4..8].copy_from_slice(&(invalid.len() as i32).to_le_bytes());
        assert!(matches!(
            MemoryPackReader::new(&bytes).read_string(),
            Err(MemoryPackError::InvalidUtf8)
        ));
    }

    for length in [63, 64, 65, 4096] {
        let mut invalid = vec![b'a'; length];

        invalid[length - 1] = 0xff;
        let bytes = utf8_wire(&invalid);

        assert!(matches!(
            MemoryPackReader::new(&bytes).read_string(),
            Err(MemoryPackError::InvalidUtf8)
        ));
    }

    for units in [&[0xd800][..], &[0xdc00], &[0xd800, 0x0061], &[0x0061, 0xdc00]] {
        let bytes = utf16_wire(units);

        assert!(matches!(
            MemoryPackReader::new(&bytes).read_string(),
            Err(MemoryPackError::InvalidUtf8)
        ));
    }
}

#[test]
fn utf8_strings_ignore_the_declared_utf16_length() -> Result<(), MemoryPackError> {
    for value in ["ascii", "prefix!é🦀𐀀"] {
        let actual = value.encode_utf16().count();
        let mut bytes = utf8_wire(value.as_bytes());
        bytes[4..8].copy_from_slice(&(actual as i32).to_le_bytes());

        assert_eq!(MemoryPackSerializer::serialize(&value)?, bytes);
        assert_eq!(MemoryPackReader::new(&bytes).read_str()?, value);

        for hint in [-1, 0, actual as i32 + 1] {
            bytes[4..8].copy_from_slice(&hint.to_le_bytes());
            assert_eq!(MemoryPackReader::new(&bytes).read_string()?, value);
            assert_eq!(MemoryPackReader::new(&bytes).read_str()?, value);
        }
    }

    Ok(())
}

#[test]
fn hashmap_string_keys_borrow_from_the_input() -> Result<(), MemoryPackError> {
    #[derive(MemoryPackable)]
    struct Catalog<'a> {
        entries: HashMap<&'a str, i32>
    }

    let owned = HashMap::from([("鍵🦀".to_owned(), 42)]);
    let original = Catalog {
        entries: HashMap::from([("鍵🦀", 42)])
    };
    let bytes = MemoryPackSerializer::serialize(&original)?;
    let decoded: Catalog<'_> = MemoryPackSerializer::deserialize(&bytes)?;
    let (key, value) = decoded.entries.iter().next().expect("one catalog entry");

    assert_eq!((*key, *value), ("鍵🦀", 42));
    assert_eq!(key.as_ptr(), bytes[13..].as_ptr());
    assert_eq!(bytes[1..], MemoryPackSerializer::serialize(&owned)?);

    let utf16 = MemoryPackSerializer::serialize_with_options(
        &original,
        &MemoryPackSerializerOptions::UTF16
    )?;
    assert!(matches!(
        MemoryPackSerializer::deserialize::<Catalog<'_>>(&utf16),
        Err(MemoryPackError::Utf16NotSupportedForZeroCopy)
    ));

    Ok(())
}

#[test]
fn null_empty_and_valid_surrogate_pairs() -> Result<(), MemoryPackError> {
    for marker in [-1_i32, 0] {
        let bytes = marker.to_le_bytes();
        let mut reader = MemoryPackReader::new(&bytes);

        assert_eq!(reader.read_string()?, "");
        assert_eq!(reader.position(), 4);
    }

    let bytes = utf16_wire(&[0x0061, 0xd83d, 0xdc4b, 0x0062]);

    assert_eq!(MemoryPackReader::new(&bytes).read_string()?, "a👋b");

    Ok(())
}

#[test]
fn owned_result_survives_input_mutation_and_drop() -> Result<(), MemoryPackError> {
    let original = "你好👋owned".to_owned();
    let mut bytes = MemoryPackSerializer::serialize(&original)?;
    let value = MemoryPackSerializer::deserialize::<String>(&bytes)?;

    bytes.fill(0);
    drop(bytes);
    assert_eq!(value, original);

    Ok(())
}
