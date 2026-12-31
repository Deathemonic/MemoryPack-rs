use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{DataStruct, Fields, Lifetime, Type};

pub fn serialize(data: &DataStruct) -> TokenStream {
    let fields = field_layout(&data.fields);
    let fallback = serialize_fallback(&fields);

    quote! {
        if let Some(size) = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE {
            let dst = writer.reserve_uninit(size);
            unsafe {
                <Self as memorypack::MemoryPackSerialize>::write_fixed_unchecked(self, dst);
                writer.advance_len(size);
            }
            return Ok(());
        }
        #fallback
    }
}

pub fn serialize_items(data: &DataStruct) -> TokenStream {
    let fields = field_layout(&data.fields);
    let consts = serialize_consts(&fields);
    let write_fixed = write_fixed_method(&fields);
    let helpers = serialize_extra_methods();

    quote! { #consts #write_fixed #helpers }
}

pub fn deserialize(data: &DataStruct, lifetime: &Lifetime) -> TokenStream {
    let fields = field_layout(&data.fields);
    let fallback = deserialize_fallback(&data.fields, &fields);

    quote! {
        if let Some(size) = <Self as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE {
            let src = reader.read_ptr(size)?;
            return unsafe { <Self as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(src) };
        }
        #fallback
    }
}

pub fn deserialize_items(data: &DataStruct, lifetime: &Lifetime) -> TokenStream {
    let fields = field_layout(&data.fields);
    let consts = deserialize_consts(&fields, lifetime);
    let read_fixed = read_fixed_method(&data.fields, &fields, lifetime);
    let read_nullable = read_nullable_method();

    quote! { #consts #read_fixed #read_nullable }
}

pub fn size_hint(data: &DataStruct) -> TokenStream {
    let types = field_layout(&data.fields).into_iter().map(|(ty, _)| ty);

    quote! {{
        let mut offset = 0_usize;
        let mut max_alignment = 1_usize;
        #(
            let alignment = <#types as memorypack::MemoryPackFixedSize>::ALIGNMENT;
            offset = offset.next_multiple_of(alignment);
            offset += <#types as memorypack::MemoryPackFixedSize>::SIZE;
            if alignment > max_alignment { max_alignment = alignment; }
        )*
        if offset == 0 { 1 } else { offset.next_multiple_of(max_alignment) }
    }}
}

pub fn alignment(data: &DataStruct) -> TokenStream {
    let types = field_layout(&data.fields).into_iter().map(|(ty, _)| ty);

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

fn serialize_fallback(fields: &[(&Type, TokenStream)]) -> TokenStream {
    let body = (!fields.is_empty()).then(|| {
        let writes = fields.iter().map(|(ty, access)| serialize_field_write(ty, access));
        quote! { let mut offset = 0_usize; #(#writes)* let _ = offset; }
    });
    quote! {
        let start = writer.len();
        #body
        let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        while writer.len() < start + size { writer.write_u8(0)?; }
    }
}

fn serialize_field_write(ty: &Type, access: &TokenStream) -> TokenStream {
    quote! {
        let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
        offset = (offset + alignment - 1) & !(alignment - 1);
        while writer.len() < start + offset { writer.write_u8(0)?; }
        memorypack::MemoryPackSerialize::serialize(&self.#access, writer)?;
        offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
    }
}

fn serialize_consts(fields: &[(&Type, TokenStream)]) -> TokenStream {
    let tys: Vec<_> = fields.iter().map(|(ty, _)| *ty).collect();
    quote! {
        const FIXED_SIZE: Option<usize> = {
            let all = true #(&& memorypack::reader::ser_fixed_size::<#tys>().is_some())*;
            if all { Some(<Self as memorypack::MemoryPackFixedSize>::SIZE) } else { None }
        };
        const NULLABLE_FIXED_SIZE: Option<usize> =
            if <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some() {
                Some(<Self as memorypack::MemoryPackFixedSize>::NULLABLE_SIZE)
            } else { None };
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some();
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE.is_some();
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
    }
}

fn write_fixed_method(fields: &[(&Type, TokenStream)]) -> TokenStream {
    let body = if fields.is_empty() {
        quote! { ::core::ptr::write_bytes(dst, 0, size); }
    } else {
        let writes = fields.iter().map(|(ty, access)| write_fixed_field(ty, access));
        quote! { ::core::ptr::write_bytes(dst, 0, size); let mut offset = 0_usize; #(#writes)* let _ = offset; }
    };
    quote! {
        #[inline(always)]
        unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
            let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
            unsafe { #body }
        }
    }
}

fn write_fixed_field(ty: &Type, access: &TokenStream) -> TokenStream {
    quote! {
        let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
        offset = (offset + alignment - 1) & !(alignment - 1);
        <#ty as memorypack::MemoryPackSerialize>::write_fixed_unchecked(&self.#access, dst.add(offset));
        offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
    }
}

fn serialize_extra_methods() -> TokenStream {
    let nullable = write_nullable_method();
    let utf8 = write_utf8_method();
    quote! { #nullable #utf8 }
}

fn write_nullable_method() -> TokenStream {
    quote! {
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
    }
}

fn write_utf8_method() -> TokenStream {
    quote! {
        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            unsafe {
                self.write_fixed_unchecked(dst);
                dst.add(<Self as memorypack::MemoryPackFixedSize>::SIZE)
            }
        }
    }
}

fn deserialize_fallback(shape: &Fields, fields: &[(&Type, TokenStream)]) -> TokenStream {
    let values = field_vars(fields.len());
    let result = construct(shape, &values);

    if fields.is_empty() {
        return quote! { reader.skip(<Self as memorypack::MemoryPackFixedSize>::SIZE)?; Ok(#result) };
    }

    let reads = fields.iter().zip(&values).map(|((ty, _), var)| read_field(ty, var));
    quote! {
        let mut offset = 0_usize;
        let mut consumed = 0_usize;
        #(#reads)*
        let size = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        if size > consumed { reader.skip(size - consumed)?; }
        Ok(#result)
    }
}

fn deserialize_consts(fields: &[(&Type, TokenStream)], lifetime: &Lifetime) -> TokenStream {
    let tys: Vec<_> = fields.iter().map(|(ty, _)| *ty).collect();
    quote! {
        const FIXED_SIZE: Option<usize> = {
            let all = true #(&& memorypack::reader::de_fixed_size::<#tys>().is_some())*;
            if all { Some(<Self as memorypack::MemoryPackFixedSize>::SIZE) } else { None }
        };
        const NULLABLE_FIXED_SIZE: Option<usize> =
            if <Self as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE.is_some() {
                Some(<Self as memorypack::MemoryPackFixedSize>::NULLABLE_SIZE)
            } else { None };
        const MIN_WIRE_SIZE: usize = <Self as memorypack::MemoryPackFixedSize>::SIZE;
        const USES_OPTIONAL_STATE: bool = false;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
    }
}

fn read_fixed_method(
    shape: &Fields,
    fields: &[(&Type, TokenStream)],
    lifetime: &Lifetime
) -> TokenStream {
    let body = read_fixed_body(shape, fields, lifetime);
    quote! {
        #[inline(always)]
        unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, memorypack::MemoryPackError> { #body }
    }
}

fn read_fixed_body(
    shape: &Fields,
    fields: &[(&Type, TokenStream)],
    lifetime: &Lifetime
) -> TokenStream {
    let vars = field_vars(fields.len());
    let result = construct(shape, &vars);

    if fields.is_empty() {
        return quote! { let _ = src; Ok(#result) };
    }

    let reads = fields.iter().zip(&vars).map(|((ty, _), var)| read_fixed_field(ty, var, lifetime));
    quote! { let mut offset = 0_usize; #(#reads)* let _ = offset; Ok(#result) }
}

fn read_fixed_field(ty: &Type, var: &syn::Ident, lifetime: &Lifetime) -> TokenStream {
    quote! {
        let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
        offset = (offset + alignment - 1) & !(alignment - 1);
        let #var = unsafe { <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(src.add(offset))? };
        offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
    }
}

fn read_nullable_method() -> TokenStream {
    quote! {
        #[inline(always)]
        unsafe fn read_nullable_fixed_unchecked(src: *const u8) -> Result<Option<Self>, memorypack::MemoryPackError> {
            match unsafe { *src } {
                0 => Ok(None),
                1 => unsafe {
                    Self::read_fixed_unchecked(src.add(<Self as memorypack::MemoryPackFixedSize>::ALIGNMENT))
                }.map(Some),
                value => Err(memorypack::MemoryPackError::InvalidBoolean(value))
            }
        }
    }
}

fn field_vars(len: usize) -> Vec<syn::Ident> {
    (0..len).map(|index| format_ident!("field_{index}")).collect()
}

fn construct(fields: &Fields, values: &[syn::Ident]) -> TokenStream {
    match fields {
        Fields::Named(fields) => {
            let names = fields.named.iter().map(|field| &field.ident);
            quote! { Self { #(#names: #values),* } }
        }
        Fields::Unnamed(_) => quote! { Self(#(#values),*) },
        Fields::Unit => quote! { Self }
    }
}

fn read_field(ty: &Type, var: &syn::Ident) -> TokenStream {
    quote! {
        let alignment = <#ty as memorypack::MemoryPackFixedSize>::ALIGNMENT;
        offset = (offset + alignment - 1) & !(alignment - 1);
        if offset > consumed { reader.skip(offset - consumed)?; }
        let #var = memorypack::MemoryPackDeserialize::deserialize(reader)?;
        offset += <#ty as memorypack::MemoryPackFixedSize>::SIZE;
        consumed = offset;
    }
}

fn field_layout(fields: &Fields) -> Vec<(&Type, TokenStream)> {
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let member =
                field.ident.clone().map_or_else(|| syn::Member::from(i), syn::Member::Named);
            (&field.ty, quote! { #member })
        })
        .collect()
}
