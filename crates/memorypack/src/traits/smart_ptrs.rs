use std::rc::Rc;
use std::sync::Arc;

use crate::error::MemoryPackError;
use crate::reader::MemoryPackReader;
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

macro_rules! impl_smart_ptr {
    ($($ptr:ident),+ $(,)?) => {
        $(
            impl<T: MemoryPackSerialize> MemoryPackSerialize for $ptr<T> {
                const HAS_FAST_SIZE_HINT: bool = T::HAS_FAST_SIZE_HINT;

                #[inline]
                fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
                    (**self).serialize(writer)
                }

                #[inline]
                fn serialized_size_hint(&self) -> usize { (**self).serialized_size_hint() }
            }

            impl<'de, T: MemoryPackDeserialize<'de>> MemoryPackDeserialize<'de> for $ptr<T> {
                const MIN_WIRE_SIZE: usize = T::MIN_WIRE_SIZE;
                const USES_OPTIONAL_STATE: bool = T::USES_OPTIONAL_STATE;

                #[inline]
                fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
                    Ok(Self::new(T::deserialize(reader)?))
                }
            }
        )+
    };
}

impl_smart_ptr!(Box, Rc, Arc);
