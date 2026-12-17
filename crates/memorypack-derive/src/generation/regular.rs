use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, Field, Fields, Ident, Lifetime};

use crate::generation::attributes::FieldAttributes;
use crate::generation::helpers::{
    DeserializationMode,
    generate_field_deserialize_value,
    generate_field_serialize,
    prepare_ordered_fields,
    should_skip_field
};

fn field_has_formatter(field: &Field) -> bool {
    FieldAttributes::for_field(field).formatter.is_some()
}

pub fn generate_serialize(data: &Data) -> TokenStream {
    let Data::Struct(data_struct) = data else {
        return quote! {
            compile_error!("MemoryPackable serialize can only be derived for structs");
        };
    };

    match &data_struct.fields {
        Fields::Named(fields) => {
            let serialized_fields: Vec<_> = fields
                .named
                .iter()
                .filter(|f| !should_skip_field(f))
                .collect();
            let ordered = prepare_ordered_fields(&serialized_fields);
            let field_count = ordered.len() as u8;

            let serialize_fields: Vec<_> = ordered
                .iter()
                .map(|ordered_field| {
                    let name = ordered_field.ident;
                    generate_field_serialize(ordered_field.field, &quote! { &self.#name })
                })
                .collect();

            serialize_struct_body(field_count, &serialize_fields)
        }
        Fields::Unnamed(fields) => {
            let field_count = fields.unnamed.len() as u8;
            let serialize_fields: Vec<_> = fields
                .unnamed
                .iter()
                .enumerate()
                .map(|(i, field)| {
                    let index = syn::Index::from(i);
                    generate_field_serialize(field, &quote! { &self.#index })
                })
                .collect();

            serialize_struct_body(field_count, &serialize_fields)
        }
        Fields::Unit => quote! { writer.write_u8(0)?; }
    }
}

fn serialize_struct_body(field_count: u8, serialize_fields: &[TokenStream]) -> TokenStream {
    quote! {
        if let Some(total) = <Self as memorypack::MemoryPackSerialize>::FIXED_SIZE {
            let dst = writer.reserve_uninit(total);
            unsafe {
                self.write_fixed_unchecked(dst);
                writer.advance_len(total)
            };
            return Ok(());
        }
        if Self::SUPPORTS_DIRECT_UTF8_WRITE && Self::HAS_FAST_SIZE_HINT && writer.is_utf8() {
            let total = self.serialized_size_hint();
            let dst = writer.reserve_uninit(total);
            unsafe {
                self.write_to_ptr_utf8(dst);
                writer.advance_len(total)
            };
            return Ok(());
        }
        writer.write_u8(#field_count)?;
        #(#serialize_fields)*
    }
}

pub fn generate_serialize_items(data: &Data) -> TokenStream {
    let Data::Struct(data_struct) = data else {
        return quote! {};
    };

    match &data_struct.fields {
        Fields::Named(fields) => {
            let serialized_fields: Vec<_> = fields
                .named
                .iter()
                .filter(|f| !should_skip_field(f))
                .collect();
            let ordered = prepare_ordered_fields(&serialized_fields);
            let accesses: Vec<_> = ordered
                .iter()
                .map(|o| {
                    let name = o.ident;
                    quote! { #name }
                })
                .collect();
            let field_refs: Vec<_> = ordered.iter().map(|o| o.field).collect();
            regular_serialize_items(&field_refs, &accesses)
        }
        Fields::Unnamed(fields) => {
            let field_refs: Vec<_> = fields.unnamed.iter().collect();
            let accesses: Vec<_> = (0..field_refs.len())
                .map(|i| {
                    let index = syn::Index::from(i);
                    quote! { #index }
                })
                .collect();
            regular_serialize_items(&field_refs, &accesses)
        }
        Fields::Unit => quote! {
            const FIXED_SIZE: Option<usize> = Some(1);
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
                unsafe { *dst = 0 };
            }

            #[inline(always)]
            unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
                unsafe {
                    *dst = 0;
                    dst.add(1)
                }
            }
        }
    }
}

fn regular_serialize_items(fields: &[&Field], accesses: &[TokenStream]) -> TokenStream {
    if fields.iter().any(|field| field_has_formatter(field)) {
        return quote! {};
    }

    let field_count = fields.len() as u8;
    let tys: Vec<_> = fields.iter().map(|f| &f.ty).collect();

    if fields.is_empty() {
        return quote! {
            const FIXED_SIZE: Option<usize> = Some(1);
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
                unsafe { *dst = 0 };
            }

            #[inline(always)]
            unsafe fn write_to_ptr_utf8(&self, dst: *mut u8) -> *mut u8 {
                unsafe {
                    *dst = 0;
                    dst.add(1)
                }
            }
        };
    }

    quote! {
        const FIXED_SIZE: Option<usize> = {
            let sizes = [#(<#tys as memorypack::MemoryPackSerialize>::FIXED_SIZE),*];
            let mut total = 1_usize;
            let mut index = 0_usize;
            let mut ok = true;
            while index < sizes.len() {
                match sizes[index] {
                    Some(size) => total += size,
                    None => {
                        ok = false;
                        break;
                    }
                }
                index += 1;
            }
            if ok { Some(total) } else { None }
        };
        const HAS_FAST_SIZE_HINT: bool =
            true #(&& <#tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            true #(&& <#tys as memorypack::MemoryPackSerialize>::SUPPORTS_DIRECT_UTF8_WRITE)*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;

        #[inline(always)]
        unsafe fn write_fixed_unchecked(&self, mut dst: *mut u8) {
            unsafe {
                *dst = #field_count;
                dst = dst.add(1);
                #(
                    if let Some(size) = <#tys as memorypack::MemoryPackSerialize>::FIXED_SIZE {
                        memorypack::MemoryPackSerialize::write_fixed_unchecked(&self.#accesses, dst);
                        dst = dst.add(size);
                    }
                )*
            }
            let _ = dst;
        }

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, mut dst: *mut u8) -> *mut u8 {
            unsafe {
                *dst = #field_count;
                dst = dst.add(1);
                #(
                    dst = memorypack::MemoryPackSerialize::write_to_ptr_utf8(&self.#accesses, dst);
                )*
                dst
            }
        }
    }
}

struct RegularFieldPlan {
    tys: Vec<TokenStream>,
    vars: Vec<TokenStream>,
    skipped: Vec<TokenStream>,
    direct_reads: Vec<TokenStream>,
    direct_values: Vec<TokenStream>,
    checked_reads: Vec<TokenStream>,
    construct: TokenStream,
    field_count: u8,
    has_formatter: bool
}

impl RegularFieldPlan {
    fn from_named(fields: &syn::FieldsNamed, mode: DeserializationMode) -> Self {
        let serialized_fields: Vec<_> = fields
            .named
            .iter()
            .filter(|f| !should_skip_field(f))
            .collect();
        let ordered = prepare_ordered_fields(&serialized_fields);
        let field_count = ordered.len() as u8;
        let all_field_names: Vec<_> = fields.named.iter().map(|f| &f.ident).collect();
        let skipped = fields
            .named
            .iter()
            .filter(|field| should_skip_field(field))
            .map(|field| {
                let name = &field.ident;
                quote! { let #name = Default::default(); }
            })
            .collect();
        let vars: Vec<_> = ordered
            .iter()
            .map(|o| {
                let name = o.ident;
                quote! { #name }
            })
            .collect();
        let ordered_fields: Vec<_> = ordered.iter().map(|o| o.field).collect();
        let (direct_reads, direct_values, checked_reads) = build_reads(&ordered_fields, &vars, mode);
        let tys = ordered_fields
            .iter()
            .map(|f| {
                let ty = &f.ty;
                quote! { #ty }
            })
            .collect();
        let has_formatter = ordered_fields.iter().any(|f| field_has_formatter(f));
        Self {
            tys,
            vars,
            skipped,
            direct_reads,
            direct_values,
            checked_reads,
            construct: quote! { Self { #(#all_field_names),* } },
            field_count,
            has_formatter
        }
    }

    fn from_unnamed(fields: &syn::FieldsUnnamed, mode: DeserializationMode) -> Self {
        let len = fields.unnamed.len();
        let field_count = len as u8;
        let vars: Vec<_> = (0..len)
            .map(|i| {
                let ident =
                    syn::Ident::new(&format!("field_{i}"), proc_macro2::Span::call_site());
                quote! { #ident }
            })
            .collect();
        let ordered_fields: Vec<_> = fields.unnamed.iter().collect();
        let (direct_reads, direct_values, checked_reads) = build_reads(&ordered_fields, &vars, mode);
        let tys = ordered_fields
            .iter()
            .map(|f| {
                let ty = &f.ty;
                quote! { #ty }
            })
            .collect();
        let has_formatter = ordered_fields.iter().any(|f| field_has_formatter(f));
        Self {
            tys,
            vars: vars.clone(),
            skipped: Vec::new(),
            direct_reads,
            direct_values,
            checked_reads,
            construct: quote! { Self(#(#vars),*) },
            field_count,
            has_formatter
        }
    }

    const fn supports_fixed_body(&self) -> bool {
        !self.tys.is_empty() && !self.has_formatter
    }
}

fn build_reads(
    ordered_fields: &[&Field],
    vars: &[TokenStream],
    mode: DeserializationMode
) -> (Vec<TokenStream>, Vec<TokenStream>, Vec<TokenStream>) {
    let direct_values: Vec<_> = ordered_fields
        .iter()
        .map(|field| generate_field_deserialize_value(field, mode))
        .collect();
    let direct = direct_values
        .iter()
        .zip(vars)
        .map(|(read, var)| quote! { let #var = #read; })
        .collect();
    let checked = direct_values
        .iter()
        .zip(vars)
        .enumerate()
        .map(|(index, (read, var))| {
            let position = index as u8;
            quote! { let #var = if header > #position { #read } else { Default::default() }; }
        })
        .collect();
    (direct, direct_values, checked)
}

fn header_branch_deserialize(plan: &RegularFieldPlan, wrap_some: bool) -> TokenStream {
    let field_count = plan.field_count;
    let skipped = &plan.skipped;
    let direct_reads = &plan.direct_reads;
    let checked_reads = &plan.checked_reads;
    let construct = &plan.construct;
    let ok_value = if wrap_some {
        quote! { Some(#construct) }
    } else {
        construct.clone()
    };

    quote! {
        if header == #field_count {
            #(#skipped)*
            #(#direct_reads)*
            Ok(#ok_value)
        } else if header > #field_count {
            Err(memorypack::MemoryPackError::member_count(
                std::any::type_name::<Self>(),
                #field_count,
                header
            ))
        } else {
            #(#skipped)*
            #(#checked_reads)*
            Ok(#ok_value)
        }
    }
}

fn mode_trait_and_method(
    mode: DeserializationMode,
    lifetime: &Lifetime,
    arena_type: Option<&Ident>
) -> (TokenStream, syn::Ident) {
    match (mode, arena_type) {
        (DeserializationMode::Arena, Some(arena)) => (
            quote! { memorypack::MemoryPackDeserializeIn<#lifetime, #arena> },
            format_ident!("read_fixed_unchecked_in")
        ),
        _ => (
            quote! { memorypack::MemoryPackDeserialize<#lifetime> },
            format_ident!("read_fixed_unchecked")
        )
    }
}

fn wrap_cold_deserialize(mode: DeserializationMode, body: &TokenStream) -> TokenStream {
    match mode {
        DeserializationMode::Arena => quote! {
            reader.call_cold_cursor(|reader| {
                #body
            })
        },
        DeserializationMode::Input => quote! {
            if Self::USES_OPTIONAL_STATE {
                memorypack::reader::call_cold(|| {
                    #body
                })
            } else {
                reader.call_cold_cursor(|reader| {
                    #body
                })
            }
        }
    }
}

fn uses_optional_state_const(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    if plan.has_formatter {
        quote! { const USES_OPTIONAL_STATE: bool = true; }
    } else {
        let tys = &plan.tys;
        quote! {
            const USES_OPTIONAL_STATE: bool =
                false #(|| <#tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
        }
    }
}

fn fixed_body_plan(plan: &RegularFieldPlan, trait_path: &TokenStream) -> TokenStream {
    let n = plan.tys.len();
    let fixed_lets = plan.tys.iter().enumerate().map(|(index, ty)| {
        let f_var = format_ident!("__mp_f_{index}");
        quote! {
            let #f_var: Option<usize> = <#ty as #trait_path>::FIXED_SIZE;
        }
    });
    let run_lets = (0..n).rev().map(|index| {
        let f_var = format_ident!("__mp_f_{index}");
        let r_var = format_ident!("__mp_r_{index}");
        if index + 1 == n {
            quote! { let #r_var: usize = #f_var.unwrap_or(0); }
        } else {
            let next_r = format_ident!("__mp_r_{}", index + 1);
            quote! {
                let #r_var: usize = match #f_var {
                    Some(s) => s + #next_r,
                    None => 0
                };
            }
        }
    });
    quote! {
        #(#fixed_lets)*
        #(#run_lets)*
    }
}

fn coalesced_run_read_stmt(
    plan: &RegularFieldPlan,
    trait_path: &TokenStream,
    read_method: &syn::Ident,
    ptr_init: &TokenStream,
    wrap_some: bool
) -> TokenStream {
    let skipped = &plan.skipped;
    let tys = &plan.tys;
    let vars = &plan.vars;
    let direct_values = &plan.direct_values;
    let construct = &plan.construct;
    let ok_value = if wrap_some {
        quote! { Some(#construct) }
    } else {
        construct.clone()
    };

    let field_stmts = (0..tys.len()).map(|index| {
        let ty = &tys[index];
        let var = &vars[index];
        let direct_value = &direct_values[index];
        let f_var = format_ident!("__mp_f_{index}");
        let r_var = format_ident!("__mp_r_{index}");
        let refresh_ptr = if index == 0 {
            quote! {}
        } else {
            let prev_f = format_ident!("__mp_f_{}", index - 1);
            quote! {
                if #prev_f.is_none() {
                    __run_ptr = reader.read_ptr(#r_var)?;
                }
            }
        };
        quote! {
            let #var = if let Some(__mp_sz) = #f_var {
                #refresh_ptr
                let __val = unsafe { <#ty as #trait_path>::#read_method(__run_ptr)? };
                __run_ptr = unsafe { __run_ptr.add(__mp_sz) };
                __val
            } else {
                #direct_value
            };
        }
    });

    quote! {
        #[allow(unused_variables, unused_mut, unused_assignments)]
        let mut __run_ptr = #ptr_init;
        #(#skipped)*
        #(#field_stmts)*
        return Ok(#ok_value);
    }
}

pub fn generate_deserialize(
    data: &Data,
    mode: DeserializationMode,
    lifetime: &Lifetime,
    arena_type: Option<&Ident>
) -> TokenStream {
    let Data::Struct(data_struct) = data else {
        return quote! {
            compile_error!("MemoryPackable deserialize can only be derived for structs");
        };
    };

    let plan = match &data_struct.fields {
        Fields::Named(fields) => RegularFieldPlan::from_named(fields, mode),
        Fields::Unnamed(fields) => RegularFieldPlan::from_unnamed(fields, mode),
        Fields::Unit => {
            return quote! {
                let header = reader.read_u8()?;
                if header != 0 {
                    return Err(memorypack::MemoryPackError::member_count(
                        std::any::type_name::<Self>(),
                        0,
                        header
                    ));
                }
                Ok(Self)
            };
        }
    };

    let field_count = plan.field_count;
    let skipped = &plan.skipped;
    let direct_reads = &plan.direct_reads;
    let checked_reads = &plan.checked_reads;
    let construct = &plan.construct;
    let branches = header_branch_deserialize(&plan, false);

    if plan.supports_fixed_body() {
        let (trait_path, read_method) = mode_trait_and_method(mode, lifetime, arena_type);
        let fixed_plan = fixed_body_plan(&plan, &trait_path);
        let fast_body = coalesced_run_read_stmt(
            &plan,
            &trait_path,
            &read_method,
            &quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0 + 1).add(1) } },
            false
        );
        let cold = wrap_cold_deserialize(
            mode,
            &quote! {
                let header = reader.read_u8()?;
                #branches
            }
        );
        return quote! {
            #fixed_plan
            if reader.remaining_len() > __mp_r_0
                && unsafe { *reader.as_ptr() } == #field_count
            {
                #fast_body
            }
            #cold
        };
    }

    let cold = wrap_cold_deserialize(
        mode,
        &quote! {
            if header > #field_count {
                Err(memorypack::MemoryPackError::member_count(
                    std::any::type_name::<Self>(),
                    #field_count,
                    header
                ))
            } else {
                #(#skipped)*
                #(#checked_reads)*
                Ok(#construct)
            }
        }
    );

    quote! {
        let header = reader.read_u8()?;
        if header == #field_count {
            #(#skipped)*
            #(#direct_reads)*
            Ok(#construct)
        } else {
            #cold
        }
    }
}

pub fn generate_deserialize_items(data: &Data, lifetime: &Lifetime) -> TokenStream {
    let Data::Struct(data_struct) = data else {
        return quote! {};
    };

    let (extra_consts, with_header_body, nullable_attr) = match &data_struct.fields {
        Fields::Named(fields) => {
            let plan = RegularFieldPlan::from_named(fields, DeserializationMode::Input);
            items_for_plan(&plan, lifetime)
        }
        Fields::Unnamed(fields) => {
            let plan = RegularFieldPlan::from_unnamed(fields, DeserializationMode::Input);
            items_for_plan(&plan, lifetime)
        }
        Fields::Unit => (
            quote! { const USES_OPTIONAL_STATE: bool = false; },
            quote! {
                if header != 0 {
                    return Err(memorypack::MemoryPackError::member_count(
                        std::any::type_name::<Self>(),
                        0,
                        header
                    ));
                }
                Ok(Some(Self))
            },
            quote! { #[inline] }
        )
    };

    quote! {
        #extra_consts
        const MIN_WIRE_SIZE: usize = 1;

        #nullable_attr
        fn deserialize_nullable(
            reader: &mut memorypack::MemoryPackReader<#lifetime>
        ) -> Result<Option<Self>, memorypack::MemoryPackError> {
            let header = reader.read_u8()?;
            if header == 255 {
                return Ok(None);
            }
            #with_header_body
        }
    }
}

pub fn generate_arena_deserialize_items(
    data: &Data,
    lifetime: &Lifetime,
    arena_type: &Ident
) -> TokenStream {
    let Data::Struct(data_struct) = data else {
        return quote! {};
    };
    let plan = match &data_struct.fields {
        Fields::Named(fields) => RegularFieldPlan::from_named(fields, DeserializationMode::Arena),
        Fields::Unnamed(fields) => {
            RegularFieldPlan::from_unnamed(fields, DeserializationMode::Arena)
        }
        Fields::Unit => return quote! {}
    };
    if !plan.supports_fixed_body() {
        return quote! {};
    }

    let field_count = plan.field_count;
    let (trait_path, read_method) =
        mode_trait_and_method(DeserializationMode::Arena, lifetime, Some(arena_type));
    let fixed_plan = fixed_body_plan(&plan, &trait_path);
    let fast_body = coalesced_run_read_stmt(
        &plan,
        &trait_path,
        &read_method,
        &quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0 + 1).add(1) } },
        false
    );

    quote! {
        #[inline(always)]
        fn deserialize_in_slice(
            data: &[u8],
            arena: &#lifetime #arena_type
        ) -> Result<Self, memorypack::MemoryPackError> {
            #fixed_plan
            if data.len() > __mp_r_0 && unsafe { *data.as_ptr() } == #field_count {
                let mut __mp_reader = ::core::mem::ManuallyDrop::new(
                    memorypack::MemoryPackReader::new(data)
                );
                let reader = &mut *__mp_reader;
                #fast_body
            }
            memorypack::arena::deserialize_in_slice_cold::<#arena_type, Self>(data, arena)
        }
    }
}

fn fixed_body_deserialize_slice_body(
    plan: &RegularFieldPlan,
    lifetime: &Lifetime
) -> TokenStream {
    let field_count = plan.field_count;
    let tys = &plan.tys;
    let vars = &plan.vars;
    let skipped = &plan.skipped;
    let construct = &plan.construct;

    if tys.is_empty() {
        return quote! {
            if data.len() > __mp_body && unsafe { *data.as_ptr() } == #field_count {
                #(#skipped)*
                return Ok(#construct);
            }
            let Some((&__mp_header, _)) = data.split_first() else {
                return Err(memorypack::reader::err_eof());
            };
            if __mp_header > #field_count {
                return Err(memorypack::MemoryPackError::member_count(
                    std::any::type_name::<Self>(),
                    #field_count,
                    __mp_header
                ));
            }
            #(#skipped)*
            return Ok(#construct);
        };
    }

    let slice_reads = tys.iter().zip(vars).map(|(ty, var)| {
        quote! {
            let #var = {
                let __val = unsafe {
                    <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(__run_ptr)?
                };
                __run_ptr = unsafe {
                    __run_ptr.add(
                        <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE.unwrap_or(0)
                    )
                };
                __val
            };
        }
    });
    let checked_slice_reads = tys.iter().zip(vars).enumerate().map(|(index, (ty, var))| {
        let pos = index as u8;
        quote! {
            let #var = if __mp_header > #pos {
                let __mp_sz = <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE
                    .unwrap_or(0);
                if __mp_rest.len() < __mp_sz {
                    return Err(memorypack::reader::err_eof());
                }
                let __val = unsafe {
                    <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(
                        __mp_rest.as_ptr()
                    )?
                };
                __mp_rest = unsafe { __mp_rest.get_unchecked(__mp_sz..) };
                __val
            } else {
                Default::default()
            };
        }
    });

    quote! {
        if data.len() > __mp_body && unsafe { *data.as_ptr() } == #field_count {
            let mut __run_ptr = unsafe { data.as_ptr().add(1) };
            #(#skipped)*
            #(#slice_reads)*
            let _ = __run_ptr;
            return Ok(#construct);
        }
        let Some((&__mp_header, mut __mp_rest)) = data.split_first() else {
            return Err(memorypack::reader::err_eof());
        };
        if __mp_header > #field_count {
            return Err(memorypack::MemoryPackError::member_count(
                std::any::type_name::<Self>(),
                #field_count,
                __mp_header
            ));
        }
        #(#skipped)*
        #(#checked_slice_reads)*
        let _ = __mp_rest;
        return Ok(#construct);
    }
}

fn fixed_body_deserialize_slice_items(
    plan: &RegularFieldPlan,
    lifetime: &Lifetime
) -> TokenStream {
    let tys = &plan.tys;
    let field_count = plan.field_count;
    let body_logic = fixed_body_deserialize_slice_body(plan, lifetime);
    let (trait_path, read_method) = mode_trait_and_method(DeserializationMode::Input, lifetime, None);
    let fixed_plan = fixed_body_plan(plan, &trait_path);
    let fast_body = coalesced_run_read_stmt(
        plan,
        &trait_path,
        &read_method,
        &quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0 + 1).add(1) } },
        false
    );

    quote! {
        const REGULAR_FIXED_BODY_SIZE: Option<usize> = {
            let sizes = [#(<#tys as memorypack::MemoryPackDeserialize<#lifetime>>::FIXED_SIZE),*];
            let mut total = 0_usize;
            let mut index = 0_usize;
            let mut ok = true;
            while index < sizes.len() {
                match sizes[index] {
                    Some(size) => total += size,
                    None => {
                        ok = false;
                        break;
                    }
                }
                index += 1;
            }
            if ok { Some(total) } else { None }
        };

        #[inline(always)]
        fn deserialize_slice(
            data: &#lifetime [u8]
        ) -> Result<Self, memorypack::MemoryPackError> {
            if let Some(__mp_body) = Self::REGULAR_FIXED_BODY_SIZE {
                #body_logic
            }

            #fixed_plan
            if data.len() > __mp_r_0 && unsafe { *data.as_ptr() } == #field_count {
                if Self::USES_OPTIONAL_STATE {
                    let mut __mp_reader = memorypack::MemoryPackReader::new(data);
                    let reader = &mut __mp_reader;
                    #fast_body
                } else {
                    let mut __mp_reader = ::core::mem::ManuallyDrop::new(
                        memorypack::MemoryPackReader::new(data)
                    );
                    let reader = &mut *__mp_reader;
                    #fast_body
                }
            }
            memorypack::reader::deserialize_slice_cold::<Self>(data)
        }
    }
}

fn items_for_plan(
    plan: &RegularFieldPlan,
    lifetime: &Lifetime
) -> (TokenStream, TokenStream, TokenStream) {
    let field_count = plan.field_count;
    let uses_opt = uses_optional_state_const(plan, lifetime);
    let regular_fixed_body_const = if plan.supports_fixed_body() {
        let fixed_items = fixed_body_deserialize_slice_items(plan, lifetime);
        quote! {
            #fixed_items
            #uses_opt
        }
    } else {
        uses_opt
    };

    let branches = header_branch_deserialize(plan, true);
    let (body, nullable_attr) = if plan.supports_fixed_body() {
        let (trait_path, read_method) =
            mode_trait_and_method(DeserializationMode::Input, lifetime, None);
        let fixed_plan = fixed_body_plan(plan, &trait_path);
        let fast_body = coalesced_run_read_stmt(
            plan,
            &trait_path,
            &read_method,
            &quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0) } },
            true
        );
        let cold = wrap_cold_deserialize(DeserializationMode::Input, &branches);
        (
            quote! {
                #fixed_plan
                if header == #field_count && reader.remaining_len() >= __mp_r_0 {
                    #fast_body
                }
                #cold
            },
            quote! { #[inline(always)] }
        )
    } else {
        (quote! { #branches }, quote! { #[inline] })
    };

    (regular_fixed_body_const, body, nullable_attr)
}
