use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Field, Fields, Ident, Lifetime};

use crate::generation::helpers::{
    DeserializationMode,
    field_has_formatter,
    generate_field_deserialize_value,
    prepare_ordered_fields,
    should_skip_field
};

pub struct TargetSpec {
    pub mode: DeserializationMode,
    pub trait_path: TokenStream,
    pub read_method: Ident
}

pub struct RegularFieldPlan {
    pub tys: Vec<TokenStream>,
    pub vars: Vec<TokenStream>,
    pub skipped: Vec<TokenStream>,
    pub direct_reads: Vec<TokenStream>,
    pub direct_values: Vec<TokenStream>,
    pub checked_reads: Vec<TokenStream>,
    pub construct: TokenStream,
    pub field_count: u8,
    pub has_formatter: bool
}

impl TargetSpec {
    pub fn input(lifetime: &Lifetime) -> Self {
        Self {
            mode: DeserializationMode::Input,
            trait_path: quote! { memorypack::MemoryPackDeserialize<#lifetime> },
            read_method: format_ident!("read_fixed_unchecked")
        }
    }

    pub fn arena(lifetime: &Lifetime, arena: &Ident) -> Self {
        Self {
            mode: DeserializationMode::Arena,
            trait_path: quote! { memorypack::MemoryPackDeserializeIn<#lifetime, #arena> },
            read_method: format_ident!("read_fixed_unchecked_in")
        }
    }
}

impl RegularFieldPlan {
    pub fn from_fields(fields: &Fields, mode: DeserializationMode) -> Option<Self> {
        match fields {
            Fields::Named(named) => Some(Self::named_plan(named, mode)),
            Fields::Unnamed(unnamed) => Some(Self::unnamed_plan(unnamed, mode)),
            Fields::Unit => None
        }
    }

    pub const fn supports_fixed_body(&self) -> bool { !self.tys.is_empty() && !self.has_formatter }

    pub fn header_branches(&self, wrap_some: bool) -> TokenStream {
        let count = self.field_count;
        let (skipped, direct, checked) = (&self.skipped, &self.direct_reads, &self.checked_reads);
        let ok = self.ok_value(wrap_some);
        quote! {
            if header == #count {
                #(#skipped)* #(#direct)* Ok(#ok)
            } else if header > #count {
                Err(memorypack::MemoryPackError::member_count(std::any::type_name::<Self>(), #count, header))
            } else {
                #(#skipped)* #(#checked)* Ok(#ok)
            }
        }
    }

    pub fn fixed_body_plan(&self, target: &TargetSpec) -> TokenStream {
        let trait_path = &target.trait_path;
        let is_input = matches!(target.mode, DeserializationMode::Input);
        let fixed_lets = self.tys.iter().enumerate().map(|(i, ty)| {
            let f_var = format_ident!("__mp_f_{i}");
            if is_input {
                quote! { let #f_var: Option<usize> = memorypack::reader::de_fixed_size::<#ty>(); }
            } else {
                quote! { let #f_var: Option<usize> = <#ty as #trait_path>::FIXED_SIZE; }
            }
        });

        let run_lets = (0..self.tys.len()).rev().map(|i| run_len_binding(i, self.tys.len()));
        quote! { #(#fixed_lets)* #(#run_lets)* }
    }

    pub fn coalesced_read(&self, target: &TargetSpec, ptr_init: &TokenStream) -> TokenStream {
        self.coalesced_body(target, ptr_init, false)
    }

    pub fn coalesced_read_some(&self, target: &TargetSpec, ptr_init: &TokenStream) -> TokenStream {
        self.coalesced_body(target, ptr_init, true)
    }

    pub fn uses_optional_state_const(&self, lifetime: &Lifetime) -> TokenStream {
        if self.has_formatter {
            return quote! { const USES_OPTIONAL_STATE: bool = true; };
        }

        let tys = &self.tys;
        quote! {
            const USES_OPTIONAL_STATE: bool =
                false #(|| <#tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
        }
    }

    fn named_plan(fields: &syn::FieldsNamed, mode: DeserializationMode) -> Self {
        let serialized: Vec<_> = fields.named.iter().filter(|f| !should_skip_field(f)).collect();
        let ordered = prepare_ordered_fields(&serialized);
        let vars = ordered
            .iter()
            .map(|o| {
                let n = o.ident;
                quote! { #n }
            })
            .collect();
        let field_refs: Vec<_> = ordered.iter().map(|o| o.field).collect();
        let names = fields.named.iter().map(|f| &f.ident);
        let layout = (vars, skipped_inits(fields), quote! { Self { #(#names),* } });
        Self::build(&field_refs, layout, mode)
    }

    fn unnamed_plan(fields: &syn::FieldsUnnamed, mode: DeserializationMode) -> Self {
        let vars: Vec<_> = (0..fields.unnamed.len())
            .map(|i| {
                let id = format_ident!("field_{i}");
                quote! { #id }
            })
            .collect();
        let field_refs: Vec<_> = fields.unnamed.iter().collect();
        let construct = quote! { Self(#(#vars),*) };
        Self::build(&field_refs, (vars, Vec::new(), construct), mode)
    }

    fn build(
        fields: &[&Field],
        (vars, skipped, construct): (Vec<TokenStream>, Vec<TokenStream>, TokenStream),
        mode: DeserializationMode
    ) -> Self {
        let (direct_reads, direct_values, checked_reads) = build_reads(fields, &vars, mode);

        Self {
            tys: field_types(fields),
            vars,
            skipped,
            direct_reads,
            direct_values,
            checked_reads,
            construct,
            field_count: fields.len() as u8,
            has_formatter: fields.iter().any(|f| field_has_formatter(f))
        }
    }

    fn coalesced_body(
        &self,
        target: &TargetSpec,
        ptr_init: &TokenStream,
        wrap_some: bool
    ) -> TokenStream {
        let skipped = &self.skipped;
        let ok_value = self.ok_value(wrap_some);
        let stmts = (0..self.tys.len()).map(|i| self.coalesced_field_stmt(i, target));
        quote! {
            let mut __run_ptr = #ptr_init;
            #(#skipped)*
            #(#stmts)*
            let _ = __run_ptr;
            return Ok(#ok_value);
        }
    }

    fn coalesced_field_stmt(&self, index: usize, target: &TargetSpec) -> TokenStream {
        let (ty, var, direct) = (&self.tys[index], &self.vars[index], &self.direct_values[index]);
        let (trait_path, read_method) = (&target.trait_path, &target.read_method);
        let f_var = format_ident!("__mp_f_{index}");
        let refresh = refresh_ptr_stmt(index);
        quote! {
            let #var = if let Some(__mp_sz) = #f_var {
                #refresh
                let __val = unsafe { <#ty as #trait_path>::#read_method(__run_ptr)? };
                __run_ptr = unsafe { __run_ptr.add(__mp_sz) };
                __val
            } else {
                #direct
            };
        }
    }

    fn ok_value(&self, wrap_some: bool) -> TokenStream {
        let construct = &self.construct;
        if wrap_some {
            quote! { Some(#construct) }
        } else {
            construct.clone()
        }
    }
}

pub fn wrap_cold(mode: DeserializationMode, body: &TokenStream) -> TokenStream {
    match mode {
        DeserializationMode::Arena => quote! {
            reader.call_cold_cursor(|reader| { #body })
        },
        DeserializationMode::Input => quote! {
            if Self::USES_OPTIONAL_STATE {
                memorypack::reader::call_cold(|| { #body })
            } else {
                reader.call_cold_cursor(|reader| { #body })
            }
        }
    }
}

fn run_len_binding(index: usize, len: usize) -> TokenStream {
    let f_var = format_ident!("__mp_f_{index}");
    let r_var = format_ident!("__mp_r_{index}");

    if index + 1 == len {
        return quote! { let #r_var: usize = #f_var.unwrap_or(0); };
    }

    let next_r = format_ident!("__mp_r_{}", index + 1);
    quote! {
        let #r_var: usize = match #f_var {
            Some(s) => s + #next_r,
            None => 0
        };
    }
}

fn refresh_ptr_stmt(index: usize) -> TokenStream {
    if index == 0 {
        return quote! {};
    }

    let prev_f = format_ident!("__mp_f_{}", index - 1);
    let r_var = format_ident!("__mp_r_{index}");
    quote! {
        if #prev_f.is_none() {
            __run_ptr = reader.read_ptr(#r_var)?;
        }
    }
}

fn skipped_inits(fields: &syn::FieldsNamed) -> Vec<TokenStream> {
    fields
        .named
        .iter()
        .filter(|field| should_skip_field(field))
        .map(|field| {
            let name = &field.ident;
            quote! { let #name = Default::default(); }
        })
        .collect()
}

fn field_types(fields: &[&Field]) -> Vec<TokenStream> {
    fields
        .iter()
        .map(|f| {
            let ty = &f.ty;
            quote! { #ty }
        })
        .collect()
}

fn build_reads(
    ordered_fields: &[&Field],
    vars: &[TokenStream],
    mode: DeserializationMode
) -> (Vec<TokenStream>, Vec<TokenStream>, Vec<TokenStream>) {
    let direct_values: Vec<_> =
        ordered_fields.iter().map(|field| generate_field_deserialize_value(field, mode)).collect();
    let direct = direct_values.iter().zip(vars).map(|(r, v)| quote! { let #v = #r; }).collect();
    let checked = build_checked_reads(&direct_values, vars);
    (direct, direct_values, checked)
}

fn build_checked_reads(direct_values: &[TokenStream], vars: &[TokenStream]) -> Vec<TokenStream> {
    direct_values
        .iter()
        .zip(vars)
        .enumerate()
        .map(|(i, (read, var))| {
            let pos = i as u8;
            quote! { let #var = if header > #pos { #read } else { Default::default() }; }
        })
        .collect()
}
