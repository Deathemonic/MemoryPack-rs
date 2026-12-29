use proc_macro2::TokenStream;
use quote::{format_ident, quote};

pub fn generate_enum_serialize() -> TokenStream {
    quote! { writer.write_i32(*self as i32)?; }
}

pub fn generate_enum_serialize_items() -> TokenStream {
    i32_serialize_items(&quote! { *self as i32 }, &quote! { *inner as i32 })
}

pub fn generate_enum_deserialize_safe(name: &syn::Ident, data_enum: &syn::DataEnum) -> TokenStream {
    let body = enum_match_from_value(name, data_enum);

    quote! {
        let value = reader.read_i32()?;
        #body
    }
}

pub fn generate_enum_deserialize_items(
    name: &syn::Ident,
    data_enum: &syn::DataEnum
) -> TokenStream {
    i32_deserialize_items(&enum_match_from_value(name, data_enum))
}

pub fn generate_transparent_serialize() -> TokenStream {
    quote! { writer.write_i32(self.0)?; }
}

pub fn generate_transparent_serialize_items() -> TokenStream {
    i32_serialize_items(&quote! { self.0 }, &quote! { inner.0 })
}

pub fn generate_transparent_deserialize() -> TokenStream {
    quote! { Ok(Self(reader.read_i32()?)) }
}

pub fn generate_transparent_deserialize_items() -> TokenStream {
    i32_deserialize_items(&quote! { Ok(Self(value)) })
}

pub fn generate_flags_impls(name: &syn::Ident) -> TokenStream {
    let ops = flag_operators(name);
    quote! {
        impl #name {
            #[inline]
            pub const fn contains(self, other: Self) -> bool { (self.0 & other.0) == other.0 }
            #[inline]
            pub const fn is_empty(self) -> bool { self.0 == 0 }
        }
        #ops
    }
}

fn i32_serialize_items(self_value: &TokenStream, inner_value: &TokenStream) -> TokenStream {
    let write_methods = i32_write_methods(self_value, inner_value);
    quote! {
        const FIXED_SIZE: Option<usize> = Some(4);
        const NULLABLE_FIXED_SIZE: Option<usize> = Some(8);
        const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
        #write_methods
    }
}

fn i32_write_methods(self_value: &TokenStream, inner_value: &TokenStream) -> TokenStream {
    let nullable = i32_write_nullable(inner_value);
    quote! {
        #[inline(always)]
        unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
            unsafe { dst.cast::<i32>().write_unaligned((#self_value).to_le()); }
        }
        #nullable
        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
            unsafe { self.write_fixed_unchecked(dst); dst.add(4) }
        }
    }
}

fn i32_write_nullable(inner_value: &TokenStream) -> TokenStream {
    quote! {
        #[inline(always)]
        unsafe fn write_nullable_fixed_unchecked(value: Option<&Self>, dst: *mut u8) {
            unsafe {
                ::core::ptr::write_bytes(dst, 0, 8);
                if let Some(inner) = value {
                    *dst = 1;
                    dst.add(4).cast::<i32>().write_unaligned((#inner_value).to_le());
                }
            }
        }
    }
}

fn i32_deserialize_items(body: &TokenStream) -> TokenStream {
    let read_methods = i32_read_methods(body);
    quote! {
        const FIXED_SIZE: Option<usize> = Some(4);
        const NULLABLE_FIXED_SIZE: Option<usize> = Some(8);
        const MIN_WIRE_SIZE: usize = 4;
        const USES_OPTIONAL_STATE: bool = false;
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
        #read_methods
    }
}

fn i32_read_methods(body: &TokenStream) -> TokenStream {
    quote! {
        #[inline(always)]
        unsafe fn read_fixed_unchecked(src: *const u8) -> Result<Self, memorypack::MemoryPackError> {
            let value = i32::from_le(unsafe { src.cast::<i32>().read_unaligned() });
            #body
        }
        #[inline(always)]
        unsafe fn read_nullable_fixed_unchecked(src: *const u8) -> Result<Option<Self>, memorypack::MemoryPackError> {
            match unsafe { *src } {
                0 => Ok(None),
                1 => unsafe { Self::read_fixed_unchecked(src.add(4)) }.map(Some),
                value => Err(memorypack::MemoryPackError::InvalidBoolean(value))
            }
        }
    }
}

fn flag_operators(name: &syn::Ident) -> TokenStream {
    quote! {
        impl std::ops::BitOr for #name {
            type Output = Self;
            #[inline] fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) }
        }
        impl std::ops::BitAnd for #name {
            type Output = Self;
            #[inline] fn bitand(self, rhs: Self) -> Self { Self(self.0 & rhs.0) }
        }
        impl std::ops::BitXor for #name {
            type Output = Self;
            #[inline] fn bitxor(self, rhs: Self) -> Self { Self(self.0 ^ rhs.0) }
        }
        impl std::ops::Not for #name {
            type Output = Self;
            #[inline] fn not(self) -> Self { Self(!self.0) }
        }
    }
}

fn enum_match_from_value(name: &syn::Ident, data_enum: &syn::DataEnum) -> TokenStream {
    let variants: Vec<_> = data_enum.variants.iter().map(|v| &v.ident).collect();
    let ids: Vec<_> = (0..variants.len()).map(|i| format_ident!("__MP_VAR_{i}")).collect();
    quote! {
        #(const #ids: i32 = #name::#variants as i32;)*
        match value {
            #(#ids => Ok(Self::#variants),)*
            _ => Err(memorypack::MemoryPackError::invalid_enum_discriminant(value, stringify!(#name)))
        }
    }
}
