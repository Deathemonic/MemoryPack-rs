use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DataStruct, Field, Fields, Member};

use crate::generation::helpers::{field_has_formatter, get_field_order, should_skip_field};

pub const MAX_MEMBER_COUNT: usize = 249;

pub struct FieldLayout<'a> {
    pub field: &'a Field,
    pub member: Member,
    pub binding: syn::Ident,
    pub order: usize,
    pub skipped: bool
}

pub fn field_layout(structure: &DataStruct) -> Vec<FieldLayout<'_>> {
    structure
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| FieldLayout {
            field,
            member: field
                .ident
                .clone()
                .map_or_else(|| Member::Unnamed(index.into()), Member::Named),
            binding: format_ident!("field_{index}"),
            order: get_field_order(field).unwrap_or(index),
            skipped: should_skip_field(field)
        })
        .collect()
}

pub fn member_count(fields: &[FieldLayout]) -> usize {
    fields.iter().filter(|field| !field.skipped).map(|field| field.order + 1).max().unwrap_or(0)
}

pub fn sorted_active_fields<'a>(fields: &'a [FieldLayout<'a>]) -> Vec<&'a FieldLayout<'a>> {
    let mut active: Vec<_> = fields.iter().filter(|f| !f.skipped).collect();
    active.sort_by_key(|f| f.order);
    active
}

pub fn has_formatter_fields(data: &Data) -> bool {
    let Data::Struct(structure) = data else {
        return false;
    };

    structure.fields.iter().any(|f| !should_skip_field(f) && field_has_formatter(f))
}

pub fn construct_value(structure: &DataStruct, fields: &[FieldLayout]) -> TokenStream {
    let bindings = fields.iter().map(|field| &field.binding);

    match &structure.fields {
        Fields::Named(_) => {
            let members = fields.iter().map(|field| &field.member);
            quote! { Self { #(#members: #bindings),* } }
        }
        Fields::Unnamed(_) => quote! { Self(#(#bindings),*) },
        Fields::Unit => quote! { Self }
    }
}
