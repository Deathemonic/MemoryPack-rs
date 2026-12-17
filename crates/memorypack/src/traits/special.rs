use crate::error::MemoryPackError;
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lazy<T>(pub T);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stack<T>(pub Vec<T>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tuple<T>(pub T);

#[doc(hidden)]
pub trait TupleElements: Sized {
    const COUNT: u8;
    const HAS_FAST_SIZE_HINT: bool = true;
    const USES_OPTIONAL_STATE: bool = true;
    fn serialize_elements(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError>;
    fn deserialize_elements(reader: &mut MemoryPackReader) -> Result<Self, MemoryPackError>;
    fn elements_size_hint(&self) -> usize { 0 }
}

macro_rules! impl_tuple_elements {
    ($count:literal; $($T:ident : $index:tt),+) => {
        impl<$($T),+> TupleElements for ($($T,)+)
        where
            $($T: MemoryPackSerialize + for<'de> MemoryPackDeserialize<'de>,)+
        {
            const COUNT: u8 = $count;
            const HAS_FAST_SIZE_HINT: bool = $($T::HAS_FAST_SIZE_HINT)&&+;
            const USES_OPTIONAL_STATE: bool = $($T::USES_OPTIONAL_STATE)||+;

            #[inline]
            fn serialize_elements(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
                $(self.$index.serialize(writer)?;)+
                Ok(())
            }

            #[inline]
            fn deserialize_elements(reader: &mut MemoryPackReader) -> Result<Self, MemoryPackError> {
                Ok(($($T::deserialize(reader)?,)+))
            }

            #[inline]
            fn elements_size_hint(&self) -> usize {
                0 $(+ self.$index.serialized_size_hint())+
            }
        }
    };
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for Lazy<T> {
    const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;

    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_u8(1)?;
        self.0.serialize(writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { 1 + self.0.serialized_size_hint() }
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for Lazy<T> {
    const MIN_WIRE_SIZE: usize = if T::MIN_WIRE_SIZE > 0 { 1 + T::MIN_WIRE_SIZE } else { 1 };
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let count = reader.read_u8()?;

        if count != 1 {
            return Err(MemoryPackError::InvalidLazyFieldCount { got: count });
        }

        Ok(Self(T::deserialize(reader)?))
    }
}

impl<T: MemoryPackSerialize> MemoryPackSerialize for Stack<T> {
    const HAS_FAST_SIZE_HINT: bool = T::FIXED_SIZE.is_some();

    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_i32(self.0.len() as i32)?;

        for value in self.0.iter().rev() {
            value.serialize(writer)?;
        }

        Ok(())
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize {
        if let Some(elem_size) = T::FIXED_SIZE {
            return 4 + self.0.len() * elem_size;
        }
        4 + self
            .0
            .iter()
            .map(MemoryPackSerialize::serialized_size_hint)
            .sum::<usize>()
    }
}

impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for Stack<T> {
    const MIN_WIRE_SIZE: usize = 4;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let count = reader.read_i32()?;

        if count < 0 {
            return Err(MemoryPackError::InvalidLength(count));
        }

        let mut values = T::deserialize_many(reader, count as usize)?;

        values.reverse();

        Ok(Self(values))
    }
}

impl<T: TupleElements> MemoryPackSerialize for Tuple<T> {
    const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;

    #[inline]
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        writer.write_u8(T::COUNT)?;
        self.0.serialize_elements(writer)
    }

    #[inline]
    fn serialized_size_hint(&self) -> usize { 1 + self.0.elements_size_hint() }
}

impl<'de, T: TupleElements> MemoryPackDeserialize<'de> for Tuple<T> {
    const MIN_WIRE_SIZE: usize = 1;
    const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

    #[inline]
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let count = reader.read_u8()?;

        if count != T::COUNT {
            return Err(MemoryPackError::InvalidTupleFieldCount {
                expected: T::COUNT,
                got: count
            });
        }

        Ok(Self(T::deserialize_elements(reader)?))
    }
}

impl_tuple_elements!(1; T1: 0);

impl_tuple_elements!(2; T1: 0, T2: 1);

impl_tuple_elements!(3; T1: 0, T2: 1, T3: 2);

impl_tuple_elements!(4; T1: 0, T2: 1, T3: 2, T4: 3);

impl_tuple_elements!(5; T1: 0, T2: 1, T3: 2, T4: 3, T5: 4);

impl_tuple_elements!(6; T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5);

impl_tuple_elements!(7; T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6);

impl_tuple_elements!(8; T1: 0, T2: 1, T3: 2, T4: 3, T5: 4, T6: 5, T7: 6, T8: 7);
