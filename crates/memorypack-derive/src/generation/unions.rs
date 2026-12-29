use std::collections::BTreeSet;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{DataEnum, Fields, Ident, Lifetime, LitInt, Type};

pub fn generate_union_serialize(data_enum: &DataEnum, tags: &[u16]) -> TokenStream {
    if union_variant_types(data_enum).is_none() {
        return quote! { compile_error!("Union variants must have exactly one unnamed field"); };
    }

    let variants =
        data_enum.variants.iter().zip(tags).map(|(v, &tag)| serialize_arm(&v.ident, tag));
    quote! { match self { #(#variants)* } }
}

pub fn generate_union_serialize_items(data_enum: &DataEnum, tags: &[u16]) -> TokenStream {
    let Some(tys) = union_variant_types(data_enum) else {
        return quote! {};
    };

    let arms = data_enum.variants.iter().zip(tags).map(|(v, &tag)| utf8_write_arm(&v.ident, tag));
    quote! {
        const HAS_FAST_SIZE_HINT: bool = true #(&& <#tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = true #(&& memorypack::reader::ser_supports_direct_utf8::<#tys>())*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 { match self { #(#arms),* } }
    }
}

pub fn generate_union_deserialize(name: &Ident, data: &DataEnum, tags: &[u16]) -> TokenStream {
    let short = union_arms(data, tags, false);
    let ext_branch = extended_branch(name, data, tags);

    quote! {
        let marker = reader.read_u8()?;
        match marker {
            #short
            250 => if Self::USES_OPTIONAL_STATE {
                memorypack::reader::call_cold(|| { #ext_branch })
            } else {
                reader.call_cold_cursor(|reader| { #ext_branch })
            },
            _ => Err(memorypack::MemoryPackError::unknown_union_tag(u16::from(marker), stringify!(#name)))
        }
    }
}

pub fn generate_union_deserialize_items(
    name: &Ident,
    data: &DataEnum,
    lifetime: &Lifetime
) -> TokenStream {
    let (Some(variant_tys), Ok(tags)) = (union_variant_types(data), union_tags(data)) else {
        return quote! { const MIN_WIRE_SIZE: usize = 1; };
    };

    let short_arms = short_slice_arms(data, &tags, lifetime);
    let ext_arm = extended_slice_arm(name, tags.iter().any(|&tag| tag >= 250));
    let slice_fn = union_slice_method(name, lifetime, &quote! { #short_arms #ext_arm });

    quote! {
        const MIN_WIRE_SIZE: usize = 1;
        const USES_OPTIONAL_STATE: bool =
            false #(|| <#variant_tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
        #slice_fn
    }
}

pub fn union_tags(data: &DataEnum) -> syn::Result<Vec<u16>> {
    let mut tags = Vec::new();
    let mut seen = BTreeSet::new();

    for (index, variant) in data.variants.iter().enumerate() {
        let tag = variant_tag(variant, index)?;

        if !seen.insert(tag) {
            return Err(syn::Error::new_spanned(variant, "Duplicate union tag"));
        }

        tags.push(tag);
    }

    Ok(tags)
}

fn serialize_arm(name: &Ident, tag: u16) -> TokenStream {
    let write = if tag < 250 {
        let tag = tag as u8;
        quote! { writer.write_union_variant_short(#tag, inner)?; }
    } else {
        quote! {
            writer.write_u8(250)?;
            writer.write_u16(#tag)?;
            memorypack::MemoryPackSerialize::serialize(inner, writer)?;
        }
    };
    quote! { Self::#name(inner) => { #write } }
}

fn utf8_write_arm(name: &Ident, tag: u16) -> TokenStream {
    if tag < 250 {
        let tag_u8 = tag as u8;
        return quote! {
            Self::#name(inner) => unsafe {
                *dst = #tag_u8;
                memorypack::MemoryPackSerialize::write_to_ptr_utf8(inner, dst.add(1))
            }
        };
    }

    quote! {
        Self::#name(inner) => unsafe {
            *dst = 250;
            dst.add(1).cast::<u16>().write_unaligned(#tag.to_le());
            memorypack::MemoryPackSerialize::write_to_ptr_utf8(inner, dst.add(3))
        }
    }
}

fn extended_branch(name: &Ident, data: &DataEnum, tags: &[u16]) -> TokenStream {
    let extended = union_arms(data, tags, true);

    if extended.is_empty() {
        return quote! {
            let tag = reader.read_u16()?;
            Err(memorypack::MemoryPackError::unknown_union_tag(tag, stringify!(#name)))
        };
    }

    quote! {
        let tag = reader.read_u16()?;
        match tag {
            #extended
            _ => Err(memorypack::MemoryPackError::unknown_union_tag(tag, stringify!(#name)))
        }
    }
}

fn short_slice_arms(data: &DataEnum, tags: &[u16], lifetime: &Lifetime) -> TokenStream {
    let arms = data
        .variants
        .iter()
        .zip(tags)
        .filter(|(_, tag)| **tag < 250)
        .filter_map(|(variant, &tag)| slice_arm(variant, tag as u8, lifetime));
    quote! { #(#arms)* }
}

fn slice_arm(variant: &syn::Variant, tag: u8, lifetime: &Lifetime) -> Option<TokenStream> {
    let name = &variant.ident;
    let ty = &variant.fields.iter().next()?.ty;

    Some(quote! {
        #tag => Ok(Self::#name(
            if memorypack::reader::de_fixed_size::<#ty>().is_some()
                || memorypack::reader::de_regular_fixed_body_size::<#ty>().is_some()
            {
                <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::deserialize_slice(rest)?
            } else {
                memorypack::reader::deserialize_slice_after_tag::<#ty>(data)?
            }
        )),
    })
}

fn extended_slice_arm(name: &Ident, has_extended: bool) -> TokenStream {
    if has_extended {
        return quote! { 250 => memorypack::reader::deserialize_slice_cold::<Self>(data), };
    }

    quote! {
        250 => {
            let [lo, hi, ..] = *rest else { return Err(memorypack::reader::err_eof()); };
            let tag = u16::from_le_bytes([lo, hi]);
            Err(memorypack::MemoryPackError::unknown_union_tag(tag, stringify!(#name)))
        }
    }
}

fn union_slice_method(name: &Ident, lifetime: &Lifetime, arms: &TokenStream) -> TokenStream {
    quote! {
        #[inline(always)]
        fn deserialize_slice(data: &#lifetime [u8]) -> Result<Self, memorypack::MemoryPackError> {
            let Some((&marker, rest)) = data.split_first() else {
                return Err(memorypack::reader::err_eof());
            };
            match marker {
                #arms
                _ => Err(memorypack::MemoryPackError::unknown_union_tag(u16::from(marker), stringify!(#name)))
            }
        }
    }
}

fn union_arms(data: &DataEnum, tags: &[u16], extended: bool) -> TokenStream {
    let mut arms = TokenStream::new();

    for (variant, &tag) in data.variants.iter().zip(tags) {
        if (tag >= 250) != extended {
            continue;
        }

        let ident = &variant.ident;
        let tag = proc_macro2::Literal::u16_unsuffixed(tag);
        arms.extend(quote! {
            #tag => memorypack::MemoryPackDeserialize::deserialize(reader).map(Self::#ident),
        });
    }

    arms
}

fn variant_tag(variant: &syn::Variant, index: usize) -> syn::Result<u16> {
    let attributes: Vec<_> =
        variant.attrs.iter().filter(|attribute| attribute.path().is_ident("tag")).collect();
    Ok(match attributes.as_slice() {
        [] => u16::try_from(index)
            .map_err(|_| syn::Error::new_spanned(variant, "Too many union variants"))?,
        [attribute] => attribute.parse_args::<LitInt>()?.base10_parse()?,
        _ => {
            return Err(syn::Error::new_spanned(variant, "Duplicate union tag attribute"));
        }
    })
}

fn union_variant_types(data_enum: &DataEnum) -> Option<Vec<&Type>> {
    let variant_tys: Vec<_> = data_enum
        .variants
        .iter()
        .filter_map(|variant| match &variant.fields {
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => Some(&fields.unnamed[0].ty),
            _ => None
        })
        .collect();

    (variant_tys.len() == data_enum.variants.len()).then_some(variant_tys)
}
