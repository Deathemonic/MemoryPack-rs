use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, Ident, Lifetime};

use super::plan::{RegularFieldPlan, TargetSpec, wrap_cold};
use crate::generation::helpers::DeserializationMode;

pub fn generate_deserialize(data: &Data, lifetime: &Lifetime) -> (TokenStream, TokenStream) {
    let Data::Struct(data_struct) = data else {
        return (
            quote! { compile_error!("MemoryPackable deserialize can only be derived for structs"); },
            quote! {}
        );
    };

    let Some(plan) = RegularFieldPlan::from_fields(&data_struct.fields, DeserializationMode::Input)
    else {
        return (unit_body(), unit_items(lifetime));
    };

    let target = TargetSpec::input(lifetime);
    (deserialize_body(&plan, &target), deserialize_items(&plan, lifetime))
}

pub fn generate_arena_deserialize(
    data: &Data,
    lifetime: &Lifetime,
    arena: &Ident
) -> (TokenStream, TokenStream) {
    let Data::Struct(data_struct) = data else {
        return (
            quote! { compile_error!("MemoryPackable deserialize can only be derived for structs"); },
            quote! {}
        );
    };

    let Some(plan) = RegularFieldPlan::from_fields(&data_struct.fields, DeserializationMode::Arena)
    else {
        return (unit_body(), quote! {});
    };

    let target = TargetSpec::arena(lifetime, arena);
    (deserialize_body(&plan, &target), arena_items(&plan, lifetime, arena))
}

fn unit_body() -> TokenStream {
    quote! {
        let header = reader.read_u8()?;
        if header != 0 {
            return Err(memorypack::MemoryPackError::member_count(
                std::any::type_name::<Self>(),
                0,
                header
            ));
        }
        Ok(Self)
    }
}

fn unit_items(lifetime: &Lifetime) -> TokenStream {
    quote! {
        const USES_OPTIONAL_STATE: bool = false;
        const MIN_WIRE_SIZE: usize = 1;
        #[inline]
        fn deserialize_nullable(reader: &mut memorypack::MemoryPackReader<#lifetime>) -> Result<Option<Self>, memorypack::MemoryPackError> {
            let header = reader.read_u8()?;
            if header == 255 { return Ok(None); }
            if header != 0 {
                return Err(memorypack::MemoryPackError::member_count(std::any::type_name::<Self>(), 0, header));
            }
            Ok(Some(Self))
        }
    }
}

fn deserialize_body(plan: &RegularFieldPlan, target: &TargetSpec) -> TokenStream {
    if plan.supports_fixed_body() {
        return fixed_body_deserialize(plan, target);
    }

    let (count, skipped, direct, construct) =
        (plan.field_count, &plan.skipped, &plan.direct_reads, &plan.construct);
    let cold = fallback_cold(plan, target.mode);
    quote! {
        let header = reader.read_u8()?;
        if header == #count { #(#skipped)* #(#direct)* Ok(#construct) } else { #cold }
    }
}

fn fallback_cold(plan: &RegularFieldPlan, mode: DeserializationMode) -> TokenStream {
    let (count, skipped, checked, construct) =
        (plan.field_count, &plan.skipped, &plan.checked_reads, &plan.construct);

    wrap_cold(mode, &quote! {
        if header > #count {
            Err(memorypack::MemoryPackError::member_count(std::any::type_name::<Self>(), #count, header))
        } else {
            #(#skipped)* #(#checked)* Ok(#construct)
        }
    })
}

fn fixed_body_deserialize(plan: &RegularFieldPlan, target: &TargetSpec) -> TokenStream {
    let field_count = plan.field_count;
    let fixed_plan = plan.fixed_body_plan(target);
    let ptr_init = quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0 + 1).add(1) } };
    let fast_body = plan.coalesced_read(target, &ptr_init);
    let branches = plan.header_branches(false);
    let cold = wrap_cold(target.mode, &quote! { let header = reader.read_u8()?; #branches });
    quote! {
        #fixed_plan
        if reader.remaining_len() > __mp_r_0 && unsafe { *reader.as_ptr() } == #field_count {
            #fast_body
        }
        #cold
    }
}

fn deserialize_items(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let uses_opt = plan.uses_optional_state_const(lifetime);
    let slice_items = plan.supports_fixed_body().then(|| fixed_body_slice_items(plan, lifetime));
    let (nullable_body, nullable_attr) = nullable_body_and_attr(plan, lifetime);

    quote! {
        #slice_items #uses_opt
        const MIN_WIRE_SIZE: usize = 1;
        #nullable_attr
        fn deserialize_nullable(reader: &mut memorypack::MemoryPackReader<#lifetime>) -> Result<Option<Self>, memorypack::MemoryPackError> {
            let header = reader.read_u8()?;
            if header == 255 { return Ok(None); }
            #nullable_body
        }
    }
}

fn nullable_body_and_attr(
    plan: &RegularFieldPlan,
    lifetime: &Lifetime
) -> (TokenStream, TokenStream) {
    let branches = plan.header_branches(true);

    if !plan.supports_fixed_body() {
        return (branches, quote! { #[inline] });
    }

    let target = TargetSpec::input(lifetime);
    let (count, fixed_plan) = (plan.field_count, plan.fixed_body_plan(&target));
    let fast_body = plan
        .coalesced_read_some(&target, &quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0) } });
    let cold = wrap_cold(DeserializationMode::Input, &branches);
    let body = quote! {
        #fixed_plan
        if header == #count && reader.remaining_len() >= __mp_r_0 { #fast_body }
        #cold
    };
    (body, quote! { #[inline(always)] })
}

fn arena_items(plan: &RegularFieldPlan, lifetime: &Lifetime, arena: &Ident) -> TokenStream {
    if !plan.supports_fixed_body() {
        return quote! {};
    }

    let target = TargetSpec::arena(lifetime, arena);
    let (count, fixed_plan) = (plan.field_count, plan.fixed_body_plan(&target));
    let fast = plan.coalesced_read(&target, &header_ptr_init());
    quote! {
        #[inline(always)]
        fn deserialize_in_slice(data: &[u8], arena: &#lifetime #arena) -> Result<Self, memorypack::MemoryPackError> {
            #fixed_plan
            if data.len() > __mp_r_0 && unsafe { *data.as_ptr() } == #count {
                let mut __mp_reader = ::core::mem::ManuallyDrop::new(memorypack::MemoryPackReader::new(data));
                let reader = &mut *__mp_reader;
                #fast
            }
            memorypack::arena::deserialize_in_slice_cold::<#arena, Self>(data, arena)
        }
    }
}

fn header_ptr_init() -> TokenStream {
    quote! { unsafe { reader.read_ptr_unchecked(__mp_r_0 + 1).add(1) } }
}

fn fixed_body_slice_items(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let body_const = regular_fixed_body_const(plan, lifetime);
    let slice_fn = deserialize_slice_method(plan, lifetime);
    quote! { #body_const #slice_fn }
}

fn regular_fixed_body_const(plan: &RegularFieldPlan, _lifetime: &Lifetime) -> TokenStream {
    let tys = &plan.tys;
    quote! {
        const REGULAR_FIXED_BODY_SIZE: Option<usize> = {
            let mut total = Some(0_usize);
            #(total = match (total, memorypack::reader::de_fixed_size::<#tys>()) {
                (Some(sum), Some(size)) => sum.checked_add(size),
                _ => None
            };)*
            total
        };
        const TRUSTED_FAST_PATH: Option<memorypack::reader::TrustedFastPath> =
            Some(unsafe { memorypack::reader::TrustedFastPath::new() });
    }
}

fn deserialize_slice_method(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let body_logic = fixed_body_slice_logic(plan, lifetime);
    let reader_path = slice_reader_path(plan, lifetime);
    quote! {
        #[inline(always)]
        fn deserialize_slice(data: &#lifetime [u8]) -> Result<Self, memorypack::MemoryPackError> {
            if let Some(__mp_body) = Self::REGULAR_FIXED_BODY_SIZE { #body_logic }
            #reader_path
            memorypack::reader::deserialize_slice_cold::<Self>(data)
        }
    }
}

fn slice_reader_path(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let target = TargetSpec::input(lifetime);
    let (count, fixed_plan) = (plan.field_count, plan.fixed_body_plan(&target));
    let dispatch = reader_dispatch(&plan.coalesced_read(&target, &header_ptr_init()));
    quote! {
        #fixed_plan
        if data.len() > __mp_r_0 && unsafe { *data.as_ptr() } == #count { #dispatch }
    }
}

fn reader_dispatch(fast: &TokenStream) -> TokenStream {
    quote! {
        if Self::USES_OPTIONAL_STATE {
            let mut __mp_reader = memorypack::MemoryPackReader::new(data);
            let reader = &mut __mp_reader;
            #fast
        } else {
            let mut __mp_reader = ::core::mem::ManuallyDrop::new(memorypack::MemoryPackReader::new(data));
            let reader = &mut *__mp_reader;
            #fast
        }
    }
}

fn fixed_body_slice_logic(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let (count, skipped, construct) = (plan.field_count, &plan.skipped, &plan.construct);
    let slice_reads = slice_fast_reads(plan, lifetime);
    let fallback = fixed_body_slice_fallback(plan, lifetime);
    quote! {
        if data.len() > __mp_body && unsafe { *data.as_ptr() } == #count {
            let mut __run_ptr = unsafe { data.as_ptr().add(1) };
            #(#skipped)* #(#slice_reads)*
            let _ = __run_ptr;
            return Ok(#construct);
        }
        #fallback
    }
}

fn fixed_body_slice_fallback(plan: &RegularFieldPlan, lifetime: &Lifetime) -> TokenStream {
    let (count, skipped, construct) = (plan.field_count, &plan.skipped, &plan.construct);
    let checked_reads = slice_checked_reads(plan, lifetime);
    quote! {
        let Some((&__mp_header, mut __mp_rest)) = data.split_first() else {
            return Err(memorypack::reader::err_eof());
        };
        if __mp_header > #count {
            return Err(memorypack::MemoryPackError::member_count(std::any::type_name::<Self>(), #count, __mp_header));
        }
        #(#skipped)* #(#checked_reads)*
        let _ = __mp_rest;
        return Ok(#construct);
    }
}

fn slice_fast_reads(plan: &RegularFieldPlan, lifetime: &Lifetime) -> Vec<TokenStream> {
    plan.tys
        .iter()
        .zip(&plan.vars)
        .map(|(ty, var)| {
            quote! {
                let #var = {
                    let __val = unsafe { <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(__run_ptr)? };
                    __run_ptr = unsafe { __run_ptr.add(memorypack::reader::de_fixed_size::<#ty>().unwrap_or(0)) };
                    __val
                };
            }
        })
        .collect()
}

fn slice_checked_reads(plan: &RegularFieldPlan, lifetime: &Lifetime) -> Vec<TokenStream> {
    plan.tys
        .iter()
        .zip(&plan.vars)
        .enumerate()
        .map(|(i, (ty, var))| {
            let pos = i as u8;
            quote! {
                let #var = if __mp_header > #pos {
                    let __mp_sz = memorypack::reader::de_fixed_size::<#ty>().unwrap_or(0);
                    if __mp_rest.len() < __mp_sz { return Err(memorypack::reader::err_eof()); }
                    let __val = unsafe { <#ty as memorypack::MemoryPackDeserialize<#lifetime>>::read_fixed_unchecked(__mp_rest.as_ptr())? };
                    __mp_rest = unsafe { __mp_rest.get_unchecked(__mp_sz..) };
                    __val
                } else { Default::default() };
            }
        })
        .collect()
}
