use std::collections::BTreeSet;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{DataEnum, Fields, Lifetime, LitInt, Type};

pub fn generate_union_serialize(data_enum: &DataEnum) -> TokenStream {
    for variant in &data_enum.variants {
        match &variant.fields {
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {}
            _ => {
                return quote! {
                    compile_error!("Union variants must have exactly one unnamed field");
                };
            }
        }
    }

    let tags = match union_tags(data_enum) {
        Ok(tags) => tags,
        Err(error) => return error.to_compile_error()
    };
    let variants = data_enum
        .variants
        .iter()
        .zip(tags)
        .map(|(variant, tag)| {
            let variant_name = &variant.ident;
            if tag < 250 {
                let tag = tag as u8;
                quote! {
                    Self::#variant_name(inner) => {
                        writer.write_union_variant_short(#tag, inner)?;
                    }
                }
            } else {
                quote! {
                    Self::#variant_name(inner) => {
                        writer.write_u8(250)?;
                        writer.write_u16(#tag)?;
                        memorypack::MemoryPackSerialize::serialize(inner, writer)?;
                    }
                }
            }
        });

    quote! {
        match self {
            #(#variants)*
        }
    }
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

pub fn generate_union_serialize_items(data_enum: &DataEnum) -> TokenStream {
    let Some(variant_tys) = union_variant_types(data_enum) else {
        return quote! {};
    };

    let Ok(tags) = union_tags(data_enum) else {
        return quote! {};
    };

    let write_arms = data_enum.variants.iter().zip(tags).map(|(variant, tag)| {
        let variant_name = &variant.ident;
        if tag < 250 {
            let tag_u8 = tag as u8;
            quote! {
                Self::#variant_name(inner) => unsafe {
                    *dst = #tag_u8;
                    memorypack::MemoryPackSerialize::write_to_ptr_utf8(inner, dst.add(1))
                }
            }
        } else {
            quote! {
                Self::#variant_name(inner) => unsafe {
                    *dst = 250;
                    dst.add(1).cast::<u16>().write_unaligned(#tag.to_le());
                    memorypack::MemoryPackSerialize::write_to_ptr_utf8(inner, dst.add(3))
                }
            }
        }
    });

    quote! {
        const HAS_FAST_SIZE_HINT: bool =
            true #(&& <#variant_tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            true #(&& <#variant_tys as memorypack::MemoryPackSerialize>::SUPPORTS_DIRECT_UTF8_WRITE)*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            match self {
                #(#write_arms),*
            }
        }
    }
}

pub fn generate_union_deserialize_items(
    name: &syn::Ident,
    data_enum: &DataEnum,
    lifetime: &Lifetime
) -> TokenStream {
    let Some(variant_tys) = union_variant_types(data_enum) else {
        return quote! { const MIN_WIRE_SIZE: usize = 1; };
    };
    let Ok(tags) = union_tags(data_enum) else {
        return quote! { const MIN_WIRE_SIZE: usize = 1; };
    };
    let has_extended = tags.iter().any(|&tag| tag >= 250);

    let uses_optional_state = quote! {
        const USES_OPTIONAL_STATE: bool =
            false #(|| <#variant_tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
    };
    let short_arms = data_enum
        .variants
        .iter()
        .zip(variant_tys)
        .zip(tags)
        .filter(|(_, tag)| *tag < 250)
        .map(|((variant, ty), tag)| {
            let variant_name = &variant.ident;
            let tag_u8 = tag as u8;
            quote! {
                #tag_u8 => Ok(Self::#variant_name(
                    if <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE.is_some()
                        || <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::REGULAR_FIXED_BODY_SIZE.is_some()
                    {
                        <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::deserialize_slice(rest)?
                    } else {
                        memorypack::reader::deserialize_slice_non_fixed::<#ty>(rest)?
                    }
                )),
            }
        });

    let extended_arm = if has_extended {
        quote! { 250 => memorypack::reader::deserialize_slice_cold::<Self>(data), }
    } else {
        quote! {
            250 => {
                let [lo, hi, ..] = *rest else {
                    return Err(memorypack::reader::err_eof());
                };
                let tag = u16::from_le_bytes([lo, hi]);
                Err(memorypack::MemoryPackError::unknown_union_tag(
                    tag,
                    stringify!(#name)
                ))
            }
        }
    };

    quote! {
        const MIN_WIRE_SIZE: usize = 1;
        #uses_optional_state

        #[inline(always)]
        fn deserialize_slice(
            data: &#lifetime [u8]
        ) -> Result<Self, memorypack::MemoryPackError> {
            let Some((&marker, rest)) = data.split_first() else {
                return Err(memorypack::reader::err_eof());
            };

            match marker {
                #(#short_arms)*
                #extended_arm
                _ => Err(memorypack::MemoryPackError::unknown_union_tag(
                    u16::from(marker),
                    stringify!(#name)
                ))
            }
        }
    }
}

pub fn generate_union_deserialize(name: &syn::Ident, data_enum: &DataEnum) -> TokenStream {
    let tags = match union_tags(data_enum) {
        Ok(tags) => tags,
        Err(error) => return error.to_compile_error()
    };

    let mut short_arms = Vec::new();
    let mut ext_arms = Vec::new();
    for (variant, tag) in data_enum.variants.iter().zip(tags) {
        let variant_name = &variant.ident;
        if tag < 250 {
            let tag_u8 = tag as u8;
            short_arms.push(quote! {
                #tag_u8 => {
                    let inner = memorypack::MemoryPackDeserialize::deserialize(reader)?;
                    Ok(Self::#variant_name(inner))
                }
            });
        } else {
            ext_arms.push(quote! {
                #tag => {
                    let inner = memorypack::MemoryPackDeserialize::deserialize(reader)?;
                    Ok(Self::#variant_name(inner))
                }
            });
        }
    }

    let ext_branch = if ext_arms.is_empty() {
        quote! {
            let tag = reader.read_u16()?;
            Err(memorypack::MemoryPackError::unknown_union_tag(
                tag,
                stringify!(#name)
            ))
        }
    } else {
        quote! {
            let tag = reader.read_u16()?;
            match tag {
                #(#ext_arms)*
                _ => Err(memorypack::MemoryPackError::unknown_union_tag(
                    tag,
                    stringify!(#name)
                ))
            }
        }
    };

    quote! {
        let marker = reader.read_u8()?;
        match marker {
            #(#short_arms)*
            250 => if Self::USES_OPTIONAL_STATE {
                memorypack::reader::call_cold(|| {
                    #ext_branch
                })
            } else {
                reader.call_cold_cursor(|reader| {
                    #ext_branch
                })
            },
            _ => Err(memorypack::MemoryPackError::unknown_union_tag(
                u16::from(marker),
                stringify!(#name)
            ))
        }
    }
}

pub fn union_tags(data: &DataEnum) -> syn::Result<Vec<u16>> {
    let mut tags = Vec::new();
    let mut seen = BTreeSet::new();

    for (index, variant) in data.variants.iter().enumerate() {
        let attributes: Vec<_> = variant
            .attrs
            .iter()
            .filter(|attribute| attribute.path().is_ident("tag"))
            .collect();
        let tag = match attributes.as_slice() {
            [] => u16::try_from(index)
                .map_err(|_| syn::Error::new_spanned(variant, "Too many union variants"))?,
            [attribute] => attribute.parse_args::<LitInt>()?.base10_parse()?,
            _ => return Err(syn::Error::new_spanned(variant, "Duplicate union tag attribute"))
        };

        if !seen.insert(tag) {
            return Err(syn::Error::new_spanned(variant, "Duplicate union tag"));
        }

        tags.push(tag);
    }

    Ok(tags)
}
