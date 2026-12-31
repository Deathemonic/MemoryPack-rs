use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::Data;

use super::layout::{
    FieldLayout,
    MAX_MEMBER_COUNT,
    field_layout,
    has_formatter_fields,
    member_count,
    sorted_active_fields
};
use crate::generation::helpers::{
    empty_serialize_items,
    field_has_formatter,
    generate_field_serialize,
    generate_field_size_hint
};

const MAX_INLINE_LENGTH: usize = 127;

struct SlotLengths {
    bindings: Vec<TokenStream>,
    or_expr: TokenStream,
    slot_exprs: Vec<TokenStream>,
    body_expr: TokenStream
}

pub fn generate_version_tolerant_serialize(data: &Data) -> TokenStream {
    let fast_path = (!has_formatter_fields(data)).then(direct_utf8_fast_path);
    let body = generate_serialize(data, false);
    quote! { #fast_path #body }
}

pub fn generate_version_tolerant_serialize_items(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! {};
    };

    let fields = field_layout(structure);
    let count = member_count(&fields);
    serialize_items(&fields, count)
}

pub fn generate_size_hint(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { 0 };
    };

    let fields = field_layout(structure);
    let count = member_count(&fields);

    if count == 0 {
        return quote! { 1 };
    }

    let SlotLengths {
        bindings,
        or_expr,
        slot_exprs,
        body_expr
    } = compute_slot_lengths(&sorted_active_fields(&fields), count);

    quote! {
        #(#bindings)*
        let (__or, __body) = (#or_expr, #body_expr);
        if __or <= #MAX_INLINE_LENGTH { 1 + #count + __body }
        else { 1 + __body #(+ memorypack::varint::encoded_len(#slot_exprs))* }
    }
}

pub fn generate_serialize(data: &Data, circular: bool) -> TokenStream {
    serialize_members(data, circular, &serialize_reference(circular))
}

pub fn generate_graph_serialize(data: &Data) -> TokenStream {
    serialize_members(data, true, &quote! {})
}

fn direct_utf8_fast_path() -> TokenStream {
    quote! {
        if Self::SUPPORTS_DIRECT_UTF8_WRITE && Self::HAS_FAST_SIZE_HINT && writer.is_utf8() {
            let total = self.serialized_size_hint();
            let dst = writer.reserve_uninit(total);
            unsafe {
                self.write_to_ptr_utf8(dst);
                writer.advance_len(total);
            }
            return Ok(());
        }
    }
}

fn serialize_items(fields: &[FieldLayout], count: usize) -> TokenStream {
    let active = sorted_active_fields(fields);

    if count > MAX_MEMBER_COUNT || has_any_formatter(&active) {
        return quote! {};
    }
    if count == 0 {
        return empty_serialize_items();
    }

    let tys: Vec<_> = active.iter().map(|f| &f.field.ty).collect();
    let write_utf8 = write_to_ptr_utf8_method(&active, count);
    quote! {
        const HAS_FAST_SIZE_HINT: bool = true #(&& <#tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = true #(&& memorypack::reader::ser_supports_direct_utf8::<#tys>())*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
        #write_utf8
    }
}

fn has_any_formatter(active: &[&FieldLayout<'_>]) -> bool {
    active.iter().any(|f| field_has_formatter(f.field))
}

fn write_to_ptr_utf8_method(active: &[&FieldLayout<'_>], count: usize) -> TokenStream {
    let slots = compute_slot_lengths(active, count);
    let (bindings, or_expr) = (&slots.bindings, &slots.or_expr);
    let lengths = write_vt_lengths_ptr(&slots.slot_exprs, count);
    let members = active.iter().map(|f| &f.member);
    quote! {
        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, mut dst: *mut u8) -> *mut u8 {
            #(#bindings)*
            let __or = #or_expr;
            unsafe {
                *dst = #count as u8;
                dst = dst.add(1);
                #lengths
                #(dst = memorypack::MemoryPackSerialize::write_to_ptr_utf8(&self.#members, dst);)*
                dst
            }
        }
    }
}

fn write_vt_lengths_ptr(slot_exprs: &[TokenStream], count: usize) -> TokenStream {
    let indices: Vec<usize> = (0..count).collect();
    quote! {
        if __or <= #MAX_INLINE_LENGTH {
            #(*dst.add(#indices) = (#slot_exprs) as u8;)*
            dst = dst.add(#count);
        } else {
            #(dst = memorypack::varint::write_varint_nonneg_to_ptr(dst, #slot_exprs);)*
        }
    }
}

fn compute_slot_lengths(active: &[&FieldLayout<'_>], count: usize) -> SlotLengths {
    let (bindings, vars): (Vec<_>, Vec<_>) = active.iter().map(|f| slot_binding(f)).unzip();
    let slot_exprs = (0..count).map(|o| slot_len_expr(active, o)).collect();
    let or_expr = quote! { 0_usize #(| #vars)* };
    let body_expr = quote! { 0_usize #(+ #vars)* };
    SlotLengths {
        bindings,
        or_expr,
        slot_exprs,
        body_expr
    }
}

fn slot_binding(field: &FieldLayout<'_>) -> (TokenStream, syn::Ident) {
    let var = format_ident!("__vt_len_{}", field.order);
    let member = &field.member;
    let hint = generate_field_size_hint(field.field, &quote! { &self.#member });
    (quote! { let #var = #hint; }, var)
}

fn slot_len_expr(active: &[&FieldLayout<'_>], order: usize) -> TokenStream {
    active.iter().find(|f| f.order == order).map_or_else(
        || quote! { 0_usize },
        |f| {
            let var = format_ident!("__vt_len_{}", f.order);
            quote! { #var }
        }
    )
}

fn serialize_field(field: &FieldLayout) -> TokenStream {
    let FieldLayout { member, order, .. } = field;
    let serialize = generate_field_serialize(field.field, &quote! { &self.#member });

    quote! {
        let start = writer.len();
        #serialize
        let field_len = writer.len() - start;
        field_lengths[#order] = field_len;
        or_lengths |= field_len;
    }
}

fn serialize_reference(circular: bool) -> TokenStream {
    if !circular {
        return quote! {};
    }

    quote! {
        let (existing, reference_id) = writer.optional_state
            .get_or_insert_with(memorypack::MemoryPackWriterOptionalState::new)
            .get_or_add_reference(self);
        if existing {
            writer.write_object_reference_id(reference_id)?;
            return Ok(());
        }
    }
}

fn serialize_members(data: &Data, circular: bool, reference_header: &TokenStream) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    let fields = field_layout(structure);
    let count = member_count(&fields);

    if count > MAX_MEMBER_COUNT {
        return quote! { compile_error!("MemoryPack objects support at most 249 members"); };
    }

    let members = write_members(&fields, count, circular);
    quote! { #reference_header #members }
}

fn write_members(fields: &[FieldLayout], count: usize, circular: bool) -> TokenStream {
    let header_alloc = header_allocation(count, circular);
    let writes = sorted_active_fields(fields).into_iter().map(serialize_field);
    let reference_id = circular
        .then(|| quote! { memorypack::varint::write_varint(writer, i64::from(reference_id))?; });
    let lengths = write_lengths();
    quote! {
        #header_alloc
        #reference_id
        let mut field_lengths = [0_usize; #count];
        let mut or_lengths = 0_usize;
        #(#writes)*
        #lengths
    }
}

fn header_allocation(count: usize, circular: bool) -> TokenStream {
    if circular {
        return quote! {
            writer.write_u8(#count as u8)?;
            let lengths_position = writer.buffer.len();
            writer.buffer.resize(lengths_position + #count, 0);
        };
    }

    quote! {
        let header_pos = writer.len();
        let header_dst = writer.reserve_uninit(1 + #count);
        unsafe {
            *header_dst = #count as u8;
            ::core::ptr::write_bytes(header_dst.add(1), 0, #count);
            writer.advance_len(1 + #count);
        }
        let lengths_position = header_pos + 1;
    }
}

fn write_lengths() -> TokenStream {
    quote! {
        if or_lengths <= #MAX_INLINE_LENGTH {
            unsafe {
                let dst = writer.buffer.as_mut_ptr().add(lengths_position);
                for (index, length) in field_lengths.into_iter().enumerate() {
                    *dst.add(index) = length as u8;
                }
            }
        } else {
            memorypack::varint::write_vt_lengths_cold(writer, lengths_position, &field_lengths)?;
        }
    }
}
