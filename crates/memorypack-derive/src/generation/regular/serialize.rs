use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, Field, Fields};

use crate::generation::helpers::{
    empty_serialize_items,
    field_has_formatter,
    generate_field_serialize,
    prepare_ordered_fields,
    should_skip_field
};

pub fn generate_serialize(data: &Data) -> (TokenStream, TokenStream) {
    let Data::Struct(data) = data else {
        return (
            quote! { compile_error!("MemoryPackable serialize can only be derived for structs"); },
            quote! {}
        );
    };

    let (fields, accesses): (Vec<_>, Vec<_>) = match &data.fields {
        Fields::Named(named) => named_fields(named),
        Fields::Unnamed(unnamed) => unnamed_fields(unnamed),
        Fields::Unit => return (quote! { writer.write_u8(0)?; }, empty_serialize_items())
    };

    serialize_fields(&fields, &accesses)
}

fn named_fields(fields: &syn::FieldsNamed) -> (Vec<&Field>, Vec<TokenStream>) {
    let serialized: Vec<_> = fields.named.iter().filter(|f| !should_skip_field(f)).collect();
    prepare_ordered_fields(&serialized)
        .into_iter()
        .map(|item| {
            let name = item.ident;
            (item.field, quote! { #name })
        })
        .unzip()
}

fn unnamed_fields(fields: &syn::FieldsUnnamed) -> (Vec<&Field>, Vec<TokenStream>) {
    fields
        .unnamed
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let index = syn::Index::from(i);
            (field, quote! { #index })
        })
        .unzip()
}

fn serialize_fields(fields: &[&Field], accesses: &[TokenStream]) -> (TokenStream, TokenStream) {
    let field_count = fields.len() as u8;
    let writes = fields
        .iter()
        .zip(accesses)
        .map(|(field, access)| generate_field_serialize(field, &quote! { &self.#access }));
    let fast_paths = serialize_fast_paths();

    let body = quote! {
        #fast_paths
        writer.write_u8(#field_count)?;
        #(#writes)*
    };

    (body, regular_serialize_items(fields, accesses))
}

fn serialize_fast_paths() -> TokenStream {
    quote! {
        if let Some(total) = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE {
            let dst = writer.reserve_uninit(total);
            unsafe { self.write_fixed_unchecked(dst); writer.advance_len(total); }
            return Ok(());
        }
        if Self::SUPPORTS_DIRECT_UTF8_WRITE && Self::HAS_FAST_SIZE_HINT && writer.is_utf8() {
            let total = self.serialized_size_hint();
            let dst = writer.reserve_uninit(total);
            unsafe { self.write_to_ptr_utf8(dst); writer.advance_len(total); }
            return Ok(());
        }
    }
}

fn regular_serialize_items(fields: &[&Field], accesses: &[TokenStream]) -> TokenStream {
    if fields.iter().any(|f| field_has_formatter(f)) {
        return quote! {};
    }
    if fields.is_empty() {
        return empty_serialize_items();
    }

    let consts = regular_serialize_consts(fields);
    let methods = regular_write_methods(fields, accesses);
    quote! { #consts #methods }
}

fn regular_serialize_consts(fields: &[&Field]) -> TokenStream {
    let tys: Vec<_> = fields.iter().map(|f| &f.ty).collect();
    quote! {
        const FIXED_SIZE: Option<usize> = {
            let mut total = Some(1_usize);
            #(total = match (total, memorypack::reader::ser_fixed_size::<#tys>()) {
                (Some(sum), Some(size)) => sum.checked_add(size),
                _ => None
            };)*
            total
        };
        const HAS_FAST_SIZE_HINT: bool =
            true #(&& <#tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            true #(&& memorypack::reader::ser_supports_direct_utf8::<#tys>())*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
    }
}

fn regular_write_methods(fields: &[&Field], accesses: &[TokenStream]) -> TokenStream {
    let fixed = write_fixed_method(fields, accesses);
    let utf8 = write_utf8_method(fields.len() as u8, accesses);
    quote! { #fixed #utf8 }
}

fn write_fixed_method(fields: &[&Field], accesses: &[TokenStream]) -> TokenStream {
    let field_count = fields.len() as u8;
    let tys: Vec<_> = fields.iter().map(|f| &f.ty).collect();
    quote! {
        #[inline(always)]
        unsafe fn write_fixed_unchecked(&self, mut dst: *mut u8) {
            unsafe {
                *dst = #field_count;
                dst = dst.add(1);
                #(if let Some(size) = memorypack::reader::ser_fixed_size::<#tys>() {
                    memorypack::MemoryPackSerialize::write_fixed_unchecked(&self.#accesses, dst);
                    dst = dst.add(size);
                })*
            }
            let _ = dst;
        }
    }
}

fn write_utf8_method(field_count: u8, accesses: &[TokenStream]) -> TokenStream {
    quote! {
        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, mut dst: *mut u8) -> *mut u8 {
            unsafe {
                *dst = #field_count;
                dst = dst.add(1);
                #(dst = memorypack::MemoryPackSerialize::write_to_ptr_utf8(&self.#accesses, dst);)*
                dst
            }
        }
    }
}
