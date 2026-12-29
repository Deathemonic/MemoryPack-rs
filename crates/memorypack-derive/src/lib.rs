mod generation;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{Data, DeriveInput, parse_macro_input};

use crate::generation::attributes::{AttributeFlags, FieldAttributes};
use crate::generation::circular::{
    generate_circular_deserialize,
    generate_circular_serialize,
    generate_graph_impl
};
use crate::generation::enums::{
    generate_enum_deserialize_items,
    generate_enum_deserialize_safe,
    generate_enum_serialize,
    generate_enum_serialize_items,
    generate_flags_impls,
    generate_transparent_deserialize,
    generate_transparent_deserialize_items,
    generate_transparent_serialize,
    generate_transparent_serialize_items
};
use crate::generation::helpers::{
    DeserializationMode,
    generate_field_size_hint,
    has_explicit_discriminants,
    has_repr_c,
    inline_hint,
    is_single_field_i32,
    prepare_arena_type,
    prepare_input_lifetime,
    prepare_serialization_generics,
    should_skip_field
};
use crate::generation::regular::{
    generate_arena_deserialize,
    generate_deserialize,
    generate_serialize
};
use crate::generation::unions::{
    generate_union_deserialize,
    generate_union_deserialize_items,
    generate_union_serialize,
    generate_union_serialize_items,
    union_tags
};
use crate::generation::version_tolerant::{
    generate_size_hint as generate_vt_size_hint,
    generate_version_tolerant_deserialize,
    generate_version_tolerant_deserialize_items,
    generate_version_tolerant_serialize,
    generate_version_tolerant_serialize_items
};
use crate::generation::{fixed_size, unmanaged};

type Codec = (Tokens, Tokens, Tokens, Tokens);

#[proc_macro_derive(MemoryPackable, attributes(memorypack, tag))]
pub fn derive_memorypack(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    expand(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}

fn expand(input: &DeriveInput) -> syn::Result<Tokens> {
    let attrs = AttributeFlags::parse(&input.attrs);
    validate_formatter_attributes(input, &attrs)?;
    validate_arena_attributes(input, &attrs)?;
    validate_member_count(input, &attrs)?;
    let lifetime =
        prepare_input_lifetime(&input.generics, DeserializationMode::Input.lifetime_name());
    let (write, write_items, read, read_items) = generate_impls(input, &attrs, &lifetime)?;
    let fixed = is_value_type(input, &attrs);
    let nullable = fixed.then(|| nullable_read(&lifetime));
    let serialize = serialize_impl(input, &attrs, (write, write_items));
    let deserialize =
        DeserializationMode::Input.generate_impl(input, &read, &quote! { #nullable #read_items });
    let extra = extra_impls(input, &attrs);
    Ok(quote! { #serialize #deserialize #extra })
}

fn nullable_read(lifetime: &syn::Lifetime) -> Tokens {
    quote! {
        #[inline]
        fn deserialize_nullable(reader: &mut memorypack::MemoryPackReader<#lifetime>) -> Result<Option<Self>, memorypack::MemoryPackError> {
            <Self as memorypack::MemoryPackFixedSize>::deserialize_nullable_value(reader)
        }
    }
}

fn extra_impls(input: &DeriveInput, attrs: &AttributeFlags) -> Tokens {
    let arena = generate_arena_impl(input, attrs);
    let fixed = is_value_type(input, attrs).then(|| fixed_size::generate_impl(input));
    let graph = attrs.is_circular.then(|| generate_graph_impl(input));
    let flags =
        (attrs.is_flags && attrs.is_transparent).then(|| generate_flags_impls(&input.ident));
    quote! { #arena #flags #graph #fixed }
}

fn serialize_impl(
    input: &DeriveInput,
    attrs: &AttributeFlags,
    (body, items): (Tokens, Tokens)
) -> Tokens {
    let name = &input.ident;
    let (_, ty, _) = input.generics.split_for_impl();
    let generics = prepare_serialization_generics(input);
    let (params, _, bounds) = generics.split_for_impl();
    let methods = serialize_methods(input, attrs, &body);
    quote! {
        #[automatically_derived]
        impl #params memorypack::MemoryPackSerialize for #name #ty #bounds {
            #methods #items
        }
    }
}

fn serialize_methods(input: &DeriveInput, attrs: &AttributeFlags, body: &Tokens) -> Tokens {
    let inline = inline_hint(&input.data);
    let fixed = is_value_type(input, attrs);
    let nullable = fixed.then(fixed_size::generate_nullable_serialize);

    let size = if fixed {
        quote! { <Self as memorypack::MemoryPackFixedSize>::SIZE }
    } else {
        generate_size_hint(&input.data, attrs)
    };
    quote! {
        #inline
        fn serialize(&self, writer: &mut memorypack::MemoryPackWriter) -> Result<(), memorypack::MemoryPackError> {
            #body
            Ok(())
        }
        #[inline]
        fn serialized_size_hint(&self) -> usize { #size }
        #nullable
    }
}

fn generate_arena_impl(
    input: &DeriveInput,
    attributes: &AttributeFlags
) -> proc_macro2::TokenStream {
    if !attributes.is_arena {
        return quote! {};
    }

    let mode = DeserializationMode::Arena;
    let lifetime = prepare_input_lifetime(&input.generics, mode.lifetime_name());
    let arena_type = prepare_arena_type(&input.generics);
    let (body, extra) = generate_arena_deserialize(&input.data, &lifetime, &arena_type);

    mode.generate_impl(input, &body, &extra)
}

fn is_value_type(input: &DeriveInput, attributes: &AttributeFlags) -> bool {
    match &input.data {
        Data::Struct(data) => {
            has_repr_c(&input.attrs) || (attributes.is_transparent && is_single_field_i32(data))
        }
        Data::Enum(_) => !attributes.is_union,
        Data::Union(_) => false
    }
}

fn generate_impls(
    input: &DeriveInput,
    attrs: &AttributeFlags,
    lifetime: &syn::Lifetime
) -> syn::Result<Codec> {
    Ok(match &input.data {
        Data::Struct(data) if has_repr_c(&input.attrs) => unmanaged_codec(data, lifetime),
        Data::Struct(data) if attrs.is_transparent && is_single_field_i32(data) => {
            transparent_codec()
        }
        Data::Struct(_) => struct_codec(&input.data, attrs, lifetime),
        Data::Enum(data) if attrs.is_union => union_codec(&input.ident, data, lifetime)?,
        Data::Enum(data) => enum_codec(input, data, attrs)?,
        Data::Union(_) => {
            let message = "MemoryPackable cannot be derived for Rust unions";
            return Err(syn::Error::new_spanned(input, message));
        }
    })
}

fn unmanaged_codec(data_struct: &syn::DataStruct, lifetime: &syn::Lifetime) -> Codec {
    (
        unmanaged::serialize(data_struct),
        unmanaged::serialize_items(data_struct),
        unmanaged::deserialize(data_struct, lifetime),
        unmanaged::deserialize_items(data_struct, lifetime)
    )
}

fn transparent_codec() -> Codec {
    (
        generate_transparent_serialize(),
        generate_transparent_serialize_items(),
        generate_transparent_deserialize(),
        generate_transparent_deserialize_items()
    )
}

fn struct_codec(data: &Data, attrs: &AttributeFlags, lifetime: &syn::Lifetime) -> Codec {
    if attrs.is_circular {
        return (
            generate_circular_serialize(data),
            quote! {},
            generate_circular_deserialize(data),
            quote! { const MIN_WIRE_SIZE: usize = 1; }
        );
    }

    if attrs.is_version_tolerant {
        return versioned_codec(data, lifetime);
    }

    let (serialize, items) = generate_serialize(data);
    let (read, extra) = generate_deserialize(data, lifetime);

    (serialize, items, read, extra)
}

fn versioned_codec(data: &Data, lifetime: &syn::Lifetime) -> Codec {
    (
        generate_version_tolerant_serialize(data),
        generate_version_tolerant_serialize_items(data),
        generate_version_tolerant_deserialize(data, lifetime),
        generate_version_tolerant_deserialize_items(data, lifetime)
    )
}

fn union_codec(
    name: &syn::Ident,
    data_enum: &syn::DataEnum,
    lifetime: &syn::Lifetime
) -> syn::Result<Codec> {
    let tags = union_tags(data_enum)?;

    Ok((
        generate_union_serialize(data_enum, &tags),
        generate_union_serialize_items(data_enum, &tags),
        generate_union_deserialize(name, data_enum, &tags),
        generate_union_deserialize_items(name, data_enum, lifetime)
    ))
}

fn enum_codec(
    input: &DeriveInput,
    data_enum: &syn::DataEnum,
    attrs: &AttributeFlags
) -> syn::Result<Codec> {
    if !attrs.has_repr_i32 && !has_explicit_discriminants(data_enum) {
        return Err(syn::Error::new_spanned(
            input,
            "C-like enums for MemoryPack must have either #[repr(i32)] or explicit discriminants"
        ));
    }

    Ok((
        generate_enum_serialize(),
        generate_enum_serialize_items(),
        generate_enum_deserialize_safe(&input.ident, data_enum),
        generate_enum_deserialize_items(&input.ident, data_enum)
    ))
}

fn generate_size_hint(data: &Data, attrs: &AttributeFlags) -> Tokens {
    match data {
        _ if attrs.is_circular => quote! { 0 },
        _ if attrs.is_version_tolerant => generate_vt_size_hint(data),
        Data::Struct(structure) => {
            let hints = structure.fields.iter().enumerate().filter_map(field_hint);
            quote! { 1_usize #( + #hints )* }
        }
        Data::Enum(data) if attrs.is_union => union_hint(data),
        Data::Enum(_) => quote! { 4 },
        Data::Union(_) => quote! { 0 }
    }
}

fn field_hint((index, field): (usize, &syn::Field)) -> Option<Tokens> {
    let member = match &field.ident {
        Some(_) if should_skip_field(field) => return None,
        Some(name) => quote! { #name },
        None => {
            let index = syn::Index::from(index);
            quote! { #index }
        }
    };

    Some(generate_field_size_hint(field, &quote! { &self.#member }))
}

fn union_hint(data_enum: &syn::DataEnum) -> Tokens {
    let Ok(tags) = union_tags(data_enum) else {
        return quote! { 0 };
    };

    let variants = data_enum.variants.iter().zip(tags).map(|(variant, tag)| {
        let name = &variant.ident;
        let len = if tag < 250 { 1_usize } else { 3_usize };
        quote! { Self::#name(inner) => #len + memorypack::MemoryPackSerialize::serialized_size_hint(inner) }
    });
    quote! { match self { #(#variants),* } }
}

fn validate_member_count(input: &DeriveInput, attrs: &AttributeFlags) -> syn::Result<()> {
    if let Data::Struct(data) = &input.data
        && !is_value_type(input, attrs)
        && data.fields.iter().filter(|field| !should_skip_field(field)).count() >= 250
    {
        return Err(syn::Error::new_spanned(
            input,
            "MemoryPack objects support at most 249 members"
        ));
    }

    Ok(())
}

fn validate_arena_attributes(input: &DeriveInput, attributes: &AttributeFlags) -> syn::Result<()> {
    if !attributes.is_arena {
        return Ok(());
    }

    if !matches!(input.data, Data::Struct(_))
        || attributes.is_circular
        || attributes.is_version_tolerant
        || attributes.is_transparent
        || has_repr_c(&input.attrs)
    {
        return Err(syn::Error::new_spanned(
            input,
            "arena deserialization supports regular structs"
        ));
    }

    Ok(())
}

fn validate_formatter_attributes(input: &DeriveInput, attrs: &AttributeFlags) -> syn::Result<()> {
    reject_formatter(&input.attrs, input)?;

    if let Data::Enum(data) = &input.data {
        for variant in &data.variants {
            reject_formatter(&variant.attrs, variant)?;
        }
    }

    for field in generation::helpers::input_fields(input) {
        if FieldAttributes::parse(&field.attrs)?.formatter.is_some() {
            validate_formatter_field(input, attrs, field)?;
        }
    }

    Ok(())
}

fn reject_formatter(attrs: &[syn::Attribute], item: impl quote::ToTokens) -> syn::Result<()> {
    if FieldAttributes::parse(attrs)?.formatter.is_some() {
        return Err(syn::Error::new_spanned(
            item,
            "MemoryPack formatters must be applied to fields"
        ));
    }

    Ok(())
}

fn validate_formatter_field(
    input: &DeriveInput,
    attrs: &AttributeFlags,
    field: &syn::Field
) -> syn::Result<()> {
    let message = match &input.data {
        Data::Struct(data)
            if has_repr_c(&input.attrs) || (attrs.is_transparent && is_single_field_i32(data)) =>
        {
            "MemoryPack formatters cannot be used with unmanaged layouts"
        }
        Data::Struct(_) if should_skip_field(field) => {
            "MemoryPack formatters cannot be used on skipped fields"
        }
        Data::Struct(_) => return Ok(()),
        _ => "MemoryPack formatters are supported on struct fields"
    };
    Err(syn::Error::new_spanned(field, message))
}
