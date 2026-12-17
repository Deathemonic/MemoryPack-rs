#![cfg(test)]

use std::collections::VecDeque;

use memorypack::{MemoryPackDeserialize, MemoryPackError, MemoryPackReader};

#[test]
fn bool_batches_preserve_order_and_stop_at_first_error() -> Result<(), MemoryPackError> {
    let mut wire = 513_i32.to_le_bytes().to_vec();
    wire.extend((0..513).map(|i| (i % 2) as u8));
    wire.push(42);
    let mut reader = MemoryPackReader::new(&wire);
    let flags = Vec::<bool>::deserialize(&mut reader)?;
    assert!(flags.into_iter().eq((0..513).map(|i| i % 2 != 0)));
    assert_eq!(reader.read_u8()?, 42);

    wire[4 + 256] = 2;
    wire[4 + 257] = 3;
    let mut reader = MemoryPackReader::new(&wire[..262]);
    assert!(matches!(
        Vec::<bool>::deserialize(&mut reader),
        Err(MemoryPackError::InvalidBoolean(2))
    ));
    assert_eq!(reader.read_u8()?, 3);

    let mut reader = MemoryPackReader::new(&wire[..260]);
    assert!(matches!(
        Vec::<bool>::deserialize(&mut reader),
        Err(MemoryPackError::UnexpectedEndOfBuffer)
    ));
    assert_eq!(reader.position(), 260);
    Ok(())
}

#[test]
fn deque_reads_little_endian_values_and_leaves_trailing_data() -> Result<(), MemoryPackError> {
    let mut reader = MemoryPackReader::new(&[2, 0, 0, 0, 1, 2, 3, 4, 5]);
    let values = VecDeque::<u16>::deserialize(&mut reader)?;
    assert_eq!(values, [0x0201, 0x0403]);
    assert_eq!(reader.read_u8()?, 5);
    Ok(())
}
