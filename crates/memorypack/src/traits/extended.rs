use crate::error::MemoryPackError;
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

#[cfg(feature = "uuid")]
impl MemoryPackSerialize for uuid::Uuid {
    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.buffer.extend_from_slice(self.as_bytes());
        Ok(())
    }
}

#[cfg(feature = "uuid")]
impl<'de> MemoryPackDeserialize<'de> for uuid::Uuid {
    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        Ok(Self::from_bytes(reader.read_fixed_bytes::<16>()?))
    }
}

#[cfg(feature = "rust_decimal")]
impl MemoryPackSerialize for rust_decimal::Decimal {
    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        let unpacked = self.unpack();

        let flags: u32 = ((unpacked.negative as u32) << 31) | (unpacked.scale << 16);
        let lo64: u64 = (unpacked.lo as u64) | ((unpacked.mid as u64) << 32);

        writer.write_u32(flags)?;
        writer.write_u32(unpacked.hi)?;

        writer.write_u64(lo64)
    }
}

#[cfg(feature = "rust_decimal")]
impl<'de> MemoryPackDeserialize<'de> for rust_decimal::Decimal {
    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let flags = reader.read_u32()?;
        let hi = i128::from(reader.read_u32()?);
        let magnitude = (hi << 64) | i128::from(reader.read_u64()?);
        let mantissa = if flags & 0x8000_0000 == 0 { magnitude } else { -magnitude };
        let scale = (flags >> 16) & 0xff;

        Self::try_from_i128_with_scale(mantissa, scale)
            .map_err(|_| MemoryPackError::DeserializationError("Invalid decimal scale".into()))
    }
}

#[cfg(feature = "half")]
impl MemoryPackSerialize for half::f16 {
    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_u16(self.to_bits())
    }
}

#[cfg(feature = "half")]
impl<'de> MemoryPackDeserialize<'de> for half::f16 {
    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        Ok(Self::from_bits(reader.read_u16()?))
    }
}

#[cfg(feature = "num-bigint")]
impl MemoryPackSerialize for num_bigint::BigInt {
    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        let bytes = self.to_signed_bytes_le();

        writer.write_i32(bytes.len() as i32)?;
        writer.buffer.extend_from_slice(&bytes);

        Ok(())
    }
}

#[cfg(feature = "num-bigint")]
impl<'de> MemoryPackDeserialize<'de> for num_bigint::BigInt {
    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let len = reader.read_i32()?;

        if len < 0 {
            return Err(MemoryPackError::NegativeBigIntegerLength);
        }

        Ok(Self::from_signed_bytes_le(reader.read_bytes(len as usize)?))
    }
}

#[cfg(feature = "num-bigint")]
impl MemoryPackSerialize for num_bigint::BigUint {
    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        let bytes = self.to_bytes_le();

        writer.write_i32(bytes.len() as i32)?;
        writer.buffer.extend_from_slice(&bytes);

        Ok(())
    }
}

#[cfg(feature = "num-bigint")]
impl<'de> MemoryPackDeserialize<'de> for num_bigint::BigUint {
    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let len = reader.read_i32()?;

        if len < 0 {
            return Err(MemoryPackError::NegativeBigUintLength);
        }

        Ok(Self::from_bytes_le(&reader.read_bytes_vec(len as usize)?))
    }
}

#[cfg(feature = "url")]
impl MemoryPackSerialize for url::Url {
    #[inline(always)]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        self.as_str().serialize(writer)
    }
}

#[cfg(feature = "url")]
impl<'de> MemoryPackDeserialize<'de> for url::Url {
    #[inline(always)]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let s = String::deserialize(reader)?;

        Self::parse(&s).map_err(MemoryPackError::from)
    }
}
