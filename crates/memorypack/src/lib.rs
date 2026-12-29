pub mod arena;
pub mod dictionary;
pub mod error;
pub mod traits;
pub mod prelude {
    #[cfg(feature = "derive")]
    pub use memorypack_derive::MemoryPackable;

    pub use crate::arena::{MemoryPackArena, MemoryPackDeserializeIn};
    pub use crate::dictionary::Dictionary;
    pub use crate::error::MemoryPackError;
    pub use crate::reader::MemoryPackReader;
    pub use crate::serializer::MemoryPackSerializer;
    pub use crate::traits::{
        MemoryPackDeserialize,
        MemoryPackDeserializeOwned,
        MemoryPackFixedSize,
        MemoryPackFormatter,
        MemoryPackNonNullableValue,
        MemoryPackSerialize
    };
    pub use crate::writer::MemoryPackWriter;
}

#[doc(hidden)]
pub mod reader {
    pub use crate::io::ascii::validate_utf8_fast_nonempty;
    pub use crate::io::helpers::{
        TrustedFastPath,
        call_cold,
        de_fixed_size,
        de_is_unmanaged_le,
        de_is_utf8_string,
        de_nullable_fixed_size,
        de_regular_fixed_body_size,
        deserialize_slice_after_tag,
        deserialize_slice_cold,
        deserialize_slice_non_fixed,
        deserialize_vt_slot_slow,
        err_eof,
        err_invalid_bool,
        ser_fixed_size,
        ser_is_unmanaged_le,
        ser_nullable_fixed_size,
        ser_nullable_supports_direct_utf8,
        ser_supports_direct_utf8
    };
    pub use crate::io::primitives::are_valid_bools;
    pub use crate::io::reader::MemoryPackReader;
    pub use crate::io::strings::{read_string_from_cursor, read_utf8_owned_unchecked};
    pub use crate::io::unmanaged::MemoryPackUnmanaged;
}

pub mod state {
    pub use crate::serialization::state::{
        MemoryPackReaderOptionalState,
        MemoryPackWriterOptionalState
    };
}

mod graph;
mod io;
mod serialization;

use io::writer;
#[cfg(feature = "derive")]
pub use memorypack_derive::MemoryPackable;

pub use crate::arena::{MemoryPackArena, MemoryPackDeserializeIn};
pub use crate::dictionary::{Dictionary, FastBuildHasher, FastHasher};
pub use crate::error::MemoryPackError;
pub use crate::graph::{MemoryPackCircular, MemoryPackGraph, MemoryPackReference};
pub use crate::options::{MemoryPackSerializerOptions, StringEncoding};
pub use crate::reader::MemoryPackReader;
pub use crate::serialization::{options, options as serializer_options, serializer, varint};
pub use crate::serializer::MemoryPackSerializer;
pub use crate::state::{MemoryPackReaderOptionalState, MemoryPackWriterOptionalState};
pub use crate::traits::{
    Lazy,
    MemoryPackDeserialize,
    MemoryPackDeserializeOwned,
    MemoryPackFixedSize,
    MemoryPackFormatter,
    MemoryPackNonNullableValue,
    MemoryPackSerialize,
    MultiDimArray,
    Stack,
    Tuple
};
pub use crate::writer::MemoryPackWriter;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
