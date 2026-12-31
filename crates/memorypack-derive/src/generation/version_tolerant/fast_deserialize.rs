use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DataStruct, Lifetime};

use super::layout::{FieldLayout, construct_value, field_layout, member_count};
use crate::generation::helpers::{
    DeserializationMode,
    field_has_formatter,
    generate_field_deserialize_value
};

pub fn generate_version_tolerant_deserialize_items(
    data: &Data,
    lifetime: &Lifetime
) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { const MIN_WIRE_SIZE: usize = 1; };
    };

    let fields = field_layout(structure);
    let uses_opt = uses_optional_state_const(&fields, lifetime);
    let fast_path = generate_fast_vt_deserialize(structure, &fields, lifetime);
    let slice_fn = deserialize_slice_method(lifetime, &fast_path);

    quote! {
        const MIN_WIRE_SIZE: usize = 1;
        #uses_opt
        #slice_fn
    }
}

pub fn generate_fast_vt_deserialize(
    structure: &DataStruct,
    fields: &[FieldLayout],
    lifetime: &Lifetime
) -> TokenStream {
    let expected = member_count(fields);
    let (skipped, construct) = (skipped_inits(fields), construct_value(structure, fields));

    if expected == 0 {
        return quote! {
            if reader.peek_u8() == Some(0) {
                unsafe { reader.advance_unchecked(1); }
                #(#skipped)* return Ok(#construct);
            }
        };
    }

    let slot_reads = fast_slot_reads(fields, expected, lifetime);
    fast_body_block(expected, (&skipped, &slot_reads, &construct))
}

fn uses_optional_state_const(fields: &[FieldLayout], lifetime: &Lifetime) -> TokenStream {
    let has_formatter = fields.iter().any(|f| !f.skipped && field_has_formatter(f.field));
    if has_formatter {
        return quote! { const USES_OPTIONAL_STATE: bool = true; };
    }

    let tys = fields.iter().filter(|f| !f.skipped).map(|f| &f.field.ty);
    quote! {
        const USES_OPTIONAL_STATE: bool =
            false #(|| <#tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
    }
}

fn deserialize_slice_method(lifetime: &Lifetime, fast_path: &TokenStream) -> TokenStream {
    quote! {
        #[inline(always)]
        fn deserialize_slice(data: &#lifetime [u8]) -> Result<Self, memorypack::MemoryPackError> {
            if Self::USES_OPTIONAL_STATE {
                let mut __mp_reader = memorypack::MemoryPackReader::new(data);
                let reader = &mut __mp_reader;
                #fast_path
            } else {
                let mut __mp_reader = ::core::mem::ManuallyDrop::new(memorypack::MemoryPackReader::new(data));
                let reader = &mut *__mp_reader;
                #fast_path
            }
            memorypack::reader::deserialize_slice_cold::<Self>(data)
        }
    }
}

fn fast_body_block(
    expected: usize,
    parts: (&[TokenStream], &[TokenStream], &TokenStream)
) -> TokenStream {
    let expected_u8 = expected as u8;
    let inner = fast_body_inner(expected, parts);
    quote! {
        if reader.remaining_len() > #expected && reader.peek_u8() == Some(#expected_u8) {
            let len_bytes = unsafe { reader.as_ptr().add(1).cast::<[u8; #expected]>().read_unaligned() };
            if len_bytes.iter().fold(0_u8, |acc, &b| acc | b) < 128 { #inner }
        }
    }
}

fn fast_body_inner(
    expected: usize,
    parts: (&[TokenStream], &[TokenStream], &TokenStream)
) -> TokenStream {
    let (skipped, slot_reads, construct) = parts;
    let indices: Vec<usize> = (0..expected).collect();
    quote! {
        let __body_len = 0_usize #(+ usize::from(len_bytes[#indices]))*;
        if reader.remaining_len() <= #expected + __body_len {
            return Err(memorypack::reader::err_eof());
        }
        unsafe { reader.advance_unchecked(#expected + 1); }
        #(#skipped)* #(#slot_reads)*
        return Ok(#construct);
    }
}

fn skipped_inits(fields: &[FieldLayout]) -> Vec<TokenStream> {
    fields
        .iter()
        .filter(|f| f.skipped)
        .map(|f| {
            let binding = &f.binding;
            quote! { let #binding = Default::default(); }
        })
        .collect()
}

fn fast_slot_reads(
    fields: &[FieldLayout],
    expected: usize,
    lifetime: &Lifetime
) -> Vec<TokenStream> {
    (0..expected)
        .map(|order| {
            fields.iter().find(|f| !f.skipped && f.order == order).map_or_else(
                || gap_slot_read(order),
                |field| fast_slot_read(field, order, lifetime)
            )
        })
        .collect()
}

fn gap_slot_read(len_idx: usize) -> TokenStream {
    quote! {
        let gap_len = usize::from(len_bytes[#len_idx]);
        if gap_len > 0 { reader.skip(gap_len)?; }
    }
}

fn fast_slot_read(field: &FieldLayout, len_idx: usize, lifetime: &Lifetime) -> TokenStream {
    if field_has_formatter(field.field) {
        return formatter_slot_read(field, len_idx);
    }

    let (binding, dispatch) = (&field.binding, fixed_slot_dispatch(&field.field.ty, lifetime));

    quote! {
        let #binding = {
            let expected_len = usize::from(len_bytes[#len_idx]);
            if expected_len == 0 { Default::default() } else { #dispatch }
        };
    }
}

fn fixed_slot_dispatch(ty: &syn::Type, lifetime: &Lifetime) -> TokenStream {
    quote! {
        if memorypack::reader::de_fixed_size::<#ty>() == Some(expected_len) {
            let src = unsafe { reader.read_ptr_unchecked(expected_len) };
            unsafe { <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(src)? }
        } else if memorypack::reader::de_fixed_size::<#ty>().is_some() {
            memorypack::reader::deserialize_vt_slot_slow::<#ty>(reader, expected_len)?
        } else {
            <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::deserialize_vt_slot(reader, expected_len)?
        }
    }
}

fn formatter_slot_read(field: &FieldLayout, len_idx: usize) -> TokenStream {
    let binding = &field.binding;
    let deserialize = generate_field_deserialize_value(field.field, DeserializationMode::Input);
    quote! {
        let #binding = {
            let expected_len = usize::from(len_bytes[#len_idx]);
            if expected_len == 0 {
                Default::default()
            } else {
                let start = reader.as_ptr();
                let value = #deserialize;
                let consumed = (reader.as_ptr() as usize).wrapping_sub(start as usize);
                if consumed != expected_len {
                    reader.finish_version_tolerant_field(expected_len, consumed)?;
                }
                value
            }
        };
    }
}
