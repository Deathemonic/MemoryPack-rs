use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DataStruct, Lifetime};

use super::fast_deserialize::generate_fast_vt_deserialize;
use super::layout::{FieldLayout, MAX_MEMBER_COUNT, construct_value, field_layout};
use crate::generation::helpers::{DeserializationMode, generate_field_deserialize_value};

const REFERENCE_HEADER: u8 = 250;

pub fn generate_version_tolerant_deserialize(data: &Data, lifetime: &Lifetime) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    let fields = field_layout(structure);
    let fast_path = generate_fast_vt_deserialize(structure, &fields, lifetime);
    let cold_body = vt_cold_body(structure, &fields);

    quote! {
        #fast_path
        if Self::USES_OPTIONAL_STATE {
            memorypack::reader::call_cold(|| { #cold_body })
        } else {
            reader.call_cold_cursor(|reader| { #cold_body })
        }
    }
}

pub fn generate_graph_deserialize(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    deserialize_members(structure, &field_layout(structure), false)
}

pub fn generate_deserialize(data: &Data, circular: bool) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    let reference_header = deserialize_reference(circular);
    let fields = field_layout(structure);
    let lengths = read_lengths();
    let members = deserialize_members(structure, &fields, circular);

    quote! {
        let header = reader.read_u8()?;
        #reference_header
        #lengths
        #members
    }
}

fn vt_cold_body(structure: &DataStruct, fields: &[FieldLayout]) -> TokenStream {
    let lengths = read_lengths();
    let members = deserialize_members(structure, fields, false);
    quote! {
        let header = reader.read_u8()?;
        #lengths
        #members
    }
}

fn read_lengths() -> TokenStream {
    quote! {
        let count = usize::from(header);
        if count > #MAX_MEMBER_COUNT {
            return Err(memorypack::MemoryPackError::invalid_length(i32::from(header)));
        }
        let mut extended = [0_usize; #MAX_MEMBER_COUNT];
        let lengths = &mut extended[..count];
        for length in lengths.iter_mut() {
            *length = usize::try_from(memorypack::varint::read_varint(reader)?)
                .map_err(|_| memorypack::MemoryPackError::UnexpectedEndOfBuffer)?;
        }
    }
}

fn deserialize_field(field: &FieldLayout) -> TokenStream {
    let FieldLayout { binding, order, .. } = field;
    let deserialize = generate_field_deserialize_value(field.field, DeserializationMode::Input);

    quote! {
        #order if length > 0 => {
            #binding = #deserialize;
        }
    }
}

fn deserialize_reference(circular: bool) -> TokenStream {
    if !circular {
        return quote! {};
    }

    quote! {
        if header == #REFERENCE_HEADER {
            let reference_id = memorypack::varint::read_varint(reader)? as u32;
            return reader.optional_state
                .get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
                .get_object_reference(reference_id);
        }
    }
}

fn deserialize_members(
    structure: &DataStruct,
    fields: &[FieldLayout],
    circular: bool
) -> TokenStream {
    let bindings = fields.iter().map(|field| &field.binding);
    let defaults = quote! { #(let mut #bindings = Default::default();)* };
    let construct = construct_value(structure, fields);
    let register = circular.then(|| register_reference(&construct, &defaults));
    let update = circular.then(update_reference);
    let reads = read_members(fields);
    quote! {
        #defaults
        #register
        #reads
        let result = #construct;
        #update
        Ok(result)
    }
}

fn register_reference(construct: &TokenStream, defaults: &TokenStream) -> TokenStream {
    quote! {
        let reference_id = memorypack::varint::read_varint(reader)? as u32;
        let placeholder = #construct;
        reader.optional_state.get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
            .add_object_reference(reference_id, placeholder)?;
        #defaults
    }
}

fn update_reference() -> TokenStream {
    quote! {
        reader.optional_state.get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
            .update_object_reference(reference_id, result.clone())?;
    }
}

fn read_members(fields: &[FieldLayout]) -> TokenStream {
    let reads = fields.iter().filter(|field| !field.skipped).map(deserialize_field);
    quote! {
        for (order, &length) in lengths.iter().enumerate() {
            let start = reader.cursor_pos();
            match order { #(#reads)* _ => {} }
            let consumed = reader.cursor_pos().checked_sub(start).ok_or(memorypack::MemoryPackError::UnexpectedEndOfBuffer)?;
            if consumed != length {
                reader.finish_version_tolerant_field(length, consumed)?;
            }
        }
    }
}
