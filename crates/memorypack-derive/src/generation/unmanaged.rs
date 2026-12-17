use proc_macro2::TokenStream;
use quote::quote;
use syn::{DataStruct, Fields, Lifetime};

pub fn serialize(data: &DataStruct) -> TokenStream {
    let fields = field_layout(&data.fields);
    let writes = fields.iter().map(|(ty, access)| {
        quote! {
            let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
            offset = (offset + alignment - 1) & !(alignment - 1);
            while writer.len() < start + offset { writer.write_u8(0)?; }
            memorypack::MemoryPackSerialize::serialize(&self.#access, writer)?;
            offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
        }
    });

    quote! {
        if let Some(size) = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE {
            let dst = writer.reserve_uninit(size);
            unsafe {
                <Self as memorypack::MemoryPackSerialize>::write_fixed_unchecked(self, dst);
                writer.advance_len(size);
            }
            return Ok(());
        }
        let start = writer.len();
        let mut offset = 0_usize;
        #(#writes)*
        let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        while writer.len() < start + size { writer.write_u8(0)?; }
    }
}

pub fn serialize_items(data: &DataStruct) -> TokenStream {
    let fields = field_layout(&data.fields);
    let tys: Vec<_> = fields.iter().map(|(ty, _)| *ty).collect();
    let accesses: Vec<_> = fields.iter().map(|(_, access)| access).collect();

    quote! {
        const FIXED_SIZE: Option<usize> = {
            let all = true #(&& <#tys as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some())*;
            if all {
                Some(<Self as memorypack::MemoryPackFixedSize>::SIZE)
            } else {
                None
            }
        };
        const NULLABLE_FIXED_SIZE: Option<usize> = if <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some() {
            Some(<Self as memorypack::MemoryPackFixedSize>::NULLABLE_SIZE)
        } else {
            None
        };
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some();
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some();

        #[inline(always)]
        unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
            let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
            unsafe {
                ::core::ptr::write_bytes(dst, 0, size);
                let mut offset = 0_usize;
                #(
                    let alignment = <#tys as memorypack::MemoryPackFixedSize>::ALIGNMENT;
                    offset = (offset + alignment - 1) & !(alignment - 1);
                    <#tys as memorypack::MemoryPackSerialize>::write_fixed_unchecked(&self.#accesses, dst.add(offset));
                    offset += <#tys as memorypack::MemoryPackFixedSize>::SIZE;
                )*
                let _ = offset;
            }
        }

        #[inline(always)]
        unsafe fn write_nullable_fixed_unchecked(value: Option<&Self>, dst: *mut u8) {
            let nullable_size = <Self as memorypack::MemoryPackFixedSize>::NULLABLE_SIZE;
            unsafe {
                ::core::ptr::write_bytes(dst, 0, nullable_size);
                if let Some(inner) = value {
                    *dst = 1;
                    inner.write_fixed_unchecked(dst.add(<Self as memorypack::MemoryPackFixedSize>::ALIGNMENT));
                }
            }
        }

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            unsafe {
                self.write_fixed_unchecked(dst);
                dst.add(<Self as memorypack::MemoryPackFixedSize>::SIZE)
            }
        }
    }
}

pub fn deserialize(data: &DataStruct, lifetime: &Lifetime) -> TokenStream {
    let fields = field_layout(&data.fields);
    let reads = fields.iter().enumerate().map(|(index, (ty, _))| {
        let var = syn::Ident::new(&format!("field_{index}"), proc_macro2::Span::call_site());

        quote! {
            let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
            offset = (offset + alignment - 1) & !(alignment - 1);
            if offset > consumed { reader.skip(offset - consumed)?; }
            let #var = memorypack::MemoryPackDeserialize::deserialize(reader)?;
            offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
            consumed = offset;
        }
    });
    let values: Vec<_> = (0..fields.len())
        .map(|index| syn::Ident::new(&format!("field_{index}"), proc_macro2::Span::call_site()))
        .collect();
    let result = match &data.fields {
        Fields::Named(fields) => {
            let names = fields
                .named
                .iter()
                .map(|field| field.ident.as_ref().expect("named field"));
            let assignments = names
                .zip(values.iter())
                .map(|(name, value)| quote! { #name: #value });

            quote! { Self { #(#assignments),* } }
        }
        Fields::Unnamed(_) => quote! { Self(#(#values),*) },
        Fields::Unit => quote! { Self }
    };

    quote! {
        if let Some(size) = <Self as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE {
            let src = reader.read_ptr(size)?;
            return unsafe { <Self as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(src) };
        }
        let mut offset = 0_usize;
        let mut consumed = 0_usize;
        #(#reads)*
        let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        if size > consumed { reader.skip(size - consumed)?; }
        Ok(#result)
    }
}

pub fn deserialize_items(data: &DataStruct, lifetime: &Lifetime) -> TokenStream {
    let fields = field_layout(&data.fields);
    let tys: Vec<_> = fields.iter().map(|(ty, _)| *ty).collect();
    let vars: Vec<_> = (0..fields.len())
        .map(|index| syn::Ident::new(&format!("field_{index}"), proc_macro2::Span::call_site()))
        .collect();
    let result = match &data.fields {
        Fields::Named(fields) => {
            let names = fields
                .named
                .iter()
                .map(|field| field.ident.as_ref().expect("named field"));
            let assignments = names
                .zip(vars.iter())
                .map(|(name, value)| quote! { #name: #value });

            quote! { Self { #(#assignments),* } }
        }
        Fields::Unnamed(_) => quote! { Self(#(#vars),*) },
        Fields::Unit => quote! { Self }
    };

    quote! {
        const FIXED_SIZE: Option<usize> = {
            let all = true #(&& <#tys as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE.is_some())*;
            if all {
                Some(<Self as memorypack::MemoryPackFixedSize>::SIZE)
            } else {
                None
            }
        };
        const NULLABLE_FIXED_SIZE: Option<usize> = if <Self as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE.is_some() {
            Some(<Self as memorypack::MemoryPackFixedSize>::NULLABLE_SIZE)
        } else {
            None
        };
        const MIN_WIRE_SIZE: usize = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        const USES_OPTIONAL_STATE: bool = false;

        #[inline(always)]
        unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, memorypack::MemoryPackError> {
            let mut offset = 0_usize;
            #(
                let alignment = <#tys as memorypack::MemoryPackFixedSize>::ALIGNMENT;
                offset = (offset + alignment - 1) & !(alignment - 1);
                let #vars = unsafe { <#tys as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(src.add(offset))? };
                offset += <#tys as memorypack::MemoryPackFixedSize>::SIZE;
            )*
            let _ = offset;
            Ok(#result)
        }

        #[inline(always)]
        unsafe fn read_nullable_fixed_unchecked(src: *const u8) -> Result<Option<Self>, memorypack::MemoryPackError> {
            match unsafe { *src } {
                0 => Ok(None),
                1 => unsafe {
                    Self::read_fixed_unchecked(src.add(<Self as memorypack::MemoryPackFixedSize>::ALIGNMENT))
                }
                .map(Some),
                value => Err(memorypack::MemoryPackError::InvalidBoolean(value))
            }
        }
    }
}

pub fn size_hint(data: &DataStruct) -> TokenStream {
    let types = field_layout(&data.fields)
        .into_iter()
        .map(|(ty, _)| ty);

    quote! {{
        let mut offset = 0_usize;
        let mut max_alignment = 1_usize;
        #(
            let alignment = <#types as memorypack::MemoryPackFixedSize>::ALIGNMENT;
            offset = offset.next_multiple_of(alignment);
            offset += <#types as memorypack::MemoryPackFixedSize>::SIZE;

            if alignment > max_alignment {
                max_alignment = alignment;
            }
        )*

        if offset == 0 { 1 } else { offset.next_multiple_of(max_alignment) }
    }}
}

pub fn alignment(data: &DataStruct) -> TokenStream {
    let types = field_layout(&data.fields)
        .into_iter()
        .map(|(ty, _)| ty);

    quote! {{
        let mut alignment = 1_usize;

        #(
            if <#types as memorypack::MemoryPackFixedSize>::ALIGNMENT > alignment {
                alignment = <#types as memorypack::MemoryPackFixedSize>::ALIGNMENT;
            }
        )*

        alignment
    }}
}

fn field_layout(fields: &Fields) -> Vec<(&syn::Type, TokenStream)> {
    match fields {
        Fields::Named(fields) => fields
            .named
            .iter()
            .map(|field| {
                let name = field.ident.as_ref().expect("named field");

                (&field.ty, quote! { #name })
            })
            .collect(),
        Fields::Unnamed(fields) => fields
            .unnamed
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let index = syn::Index::from(index);

                (&field.ty, quote! { #index })
            })
            .collect(),
        Fields::Unit => Vec::new()
    }
}
