use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DataStruct, Field, Fields, Lifetime, Member};

use crate::generation::attributes::FieldAttributes;
use crate::generation::helpers::{
    DeserializationMode,
    generate_field_deserialize_value,
    generate_field_serialize,
    generate_field_size_hint,
    get_field_order,
    should_skip_field
};

const MAX_MEMBER_COUNT: usize = 249;
const MAX_INLINE_LENGTH: usize = 127;
const REFERENCE_HEADER: u8 = 250;

struct FieldLayout<'a> {
    field: &'a Field,
    member: Member,
    binding: syn::Ident,
    order: usize,
    skipped: bool
}

pub fn generate_version_tolerant_serialize(data: &Data) -> TokenStream {
    let direct_fast_path = if has_formatter_fields(data) {
        quote! {}
    } else {
        quote! {
            if Self::SUPPORTS_DIRECT_UTF8_WRITE && Self::HAS_FAST_SIZE_HINT && writer.is_utf8() {
                let total = self.serialized_size_hint();
                let dst = writer.reserve_uninit(total);
                unsafe {
                    self.write_to_ptr_utf8(dst);
                    writer.advance_len(total);
                }
                return Ok(());
            }
        }
    };
    let body = generate_serialize(data, false);
    quote! {
        #direct_fast_path
        #body
    }
}

pub fn generate_version_tolerant_serialize_items(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! {};
    };

    let fields = field_layout(structure);
    let member_count = member_count(&fields);
    let active = sorted_active_fields(&fields);
    if member_count > MAX_MEMBER_COUNT
        || active.iter().any(|f| FieldAttributes::for_field(f.field).formatter.is_some())
    {
        return quote! {};
    }

    if member_count == 0 {
        return quote! {
            const FIXED_SIZE: Option<usize> = Some(1);
            const SUPPORTS_DIRECT_UTF8_WRITE: bool = true;
            const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = true;

            #[inline(always)]
            unsafe fn write_fixed_unchecked(&self, dst: *mut u8) {
                unsafe { *dst = 0; }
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

    let tys: Vec<_> = active.iter().map(|f| &f.field.ty).collect();
    let (len_bindings, len_vars, or_expr, slot_exprs, _body_expr) = vt_slot_lengths(&active, member_count);
    let members: Vec<_> = active.iter().map(|f| &f.member).collect();
    let slot_indices: Vec<usize> = (0..member_count).collect();

    quote! {
        const HAS_FAST_SIZE_HINT: bool =
            true #(&& <#tys as memorypack::MemoryPackSerialize>::HAS_FAST_SIZE_HINT)*;
        const SUPPORTS_DIRECT_UTF8_WRITE: bool =
            true #(&& <#tys as memorypack::MemoryPackSerialize>::SUPPORTS_DIRECT_UTF8_WRITE)*;
        const NULLABLE_SUPPORTS_DIRECT_UTF8_WRITE: bool = Self::SUPPORTS_DIRECT_UTF8_WRITE;

        #[inline(always)]
        unsafe fn write_to_ptr_utf8(&self, mut dst: *mut u8) -> *mut u8 {
            #(#len_bindings)*
            let __or = #or_expr;
            let _ = &(#(&#len_vars,)*);
            unsafe {
                *dst = #member_count as u8;
                dst = dst.add(1);
                if __or <= #MAX_INLINE_LENGTH {
                    #(*dst.add(#slot_indices) = (#slot_exprs) as u8;)*
                    dst = dst.add(#member_count);
                } else {
                    #(dst = memorypack::varint::write_varint_nonneg_to_ptr(dst, #slot_exprs);)*
                }
                #(dst = memorypack::MemoryPackSerialize::write_to_ptr_utf8(&self.#members, dst);)*
                dst
            }
        }
    }
}

pub fn generate_size_hint(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { 0 };
    };

    let fields = field_layout(structure);
    let member_count = member_count(&fields);
    if member_count == 0 {
        return quote! { 1 };
    }

    let active = sorted_active_fields(&fields);
    let (len_bindings, _len_vars, or_expr, slot_exprs, body_expr) = vt_slot_lengths(&active, member_count);
    quote! {
        #(#len_bindings)*
        let __or = #or_expr;
        let __body = #body_expr;
        if __or <= #MAX_INLINE_LENGTH {
            1 + #member_count + __body
        } else {
            1 + __body #(+ memorypack::varint::encoded_len(#slot_exprs))*
        }
    }
}

pub fn generate_version_tolerant_deserialize(data: &Data) -> TokenStream {
    generate_deserialize(data, false)
}

pub fn generate_serialize(data: &Data, circular: bool) -> TokenStream {
    let reference_header = serialize_reference(circular);
    let reference_id = circular.then(|| {
        quote! {
            memorypack::varint::write_varint(writer, i64::from(reference_id))?;
        }
    });
    serialize_members(data, circular, &reference_header, reference_id.as_ref())
}

pub fn generate_graph_serialize(data: &Data) -> TokenStream {
    let reference_id = quote! {
        memorypack::varint::write_varint(writer, i64::from(reference_id))?;
    };

    serialize_members(data, true, &quote! {}, Some(&reference_id))
}

pub fn generate_graph_deserialize(data: &Data) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    deserialize_members(structure, false)
}

pub fn generate_deserialize(data: &Data, circular: bool) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    let reference_header = deserialize_reference(circular);
    let members = deserialize_members(structure, circular);
    let fields = field_layout(structure);
    let expected = member_count(&fields);

    if !circular {
        let fast_path = generate_fast_vt_deserialize(structure, &fields, expected);
        let cold_body = quote! {
            let header = reader.read_u8()?;

            if usize::from(header) > #MAX_MEMBER_COUNT {
                return Err(memorypack::MemoryPackError::invalid_length(i32::from(header)));
            }

            let mut extended = [0_usize; #MAX_MEMBER_COUNT];
            let lengths = &mut extended[..usize::from(header)];
            for length in lengths.iter_mut() {
                *length = usize::try_from(memorypack::varint::read_varint(reader)?)
                    .map_err(|_| memorypack::MemoryPackError::UnexpectedEndOfBuffer)?;
            }

            #members
        };
        return quote! {
            #fast_path
            if Self::USES_OPTIONAL_STATE {
                memorypack::reader::call_cold(|| {
                    #cold_body
                })
            } else {
                reader.call_cold_cursor(|reader| {
                    #cold_body
                })
            }
        };
    }

    quote! {
        let header = reader.read_u8()?;
        #reference_header

        if usize::from(header) > #MAX_MEMBER_COUNT {
            return Err(memorypack::MemoryPackError::invalid_length(i32::from(header)));
        }

        let mut extended = [0_usize; #MAX_MEMBER_COUNT];
        let lengths = &mut extended[..usize::from(header)];
        for length in lengths.iter_mut() {
            *length = usize::try_from(memorypack::varint::read_varint(reader)?)
                .map_err(|_| memorypack::MemoryPackError::UnexpectedEndOfBuffer)?;
        }

        #members
    }
}

fn generate_fast_vt_slot_read(field: &FieldLayout, len_idx: usize) -> TokenStream {
    let binding = &field.binding;
    if FieldAttributes::for_field(field.field).formatter.is_some() {
        let deserialize =
            generate_field_deserialize_value(field.field, DeserializationMode::Input);
        return quote! {
            let #binding = {
                let expected_len = usize::from(len_bytes[#len_idx]);
                if expected_len == 0 {
                    Default::default()
                } else {
                    let start = reader.as_ptr();
                    let value = #deserialize;
                    let consumed = (reader.as_ptr() as usize).wrapping_sub(start as usize);
                    if consumed != expected_len {
                        reader.finish_version_tolerant_field(expected_len, consumed)?;
                    }
                    value
                }
            };
        };
    }

    let ty = &field.field.ty;
    quote! {
        let #binding = {
            let expected_len = usize::from(len_bytes[#len_idx]);
            if expected_len == 0 {
                Default::default()
            } else if <#ty as memorypack::MemoryPackDeserialize>::FIXED_SIZE == Some(expected_len) {
                let src = unsafe { reader.read_ptr_unchecked(expected_len) };
                unsafe { <#ty as memorypack::MemoryPackDeserialize>::read_fixed_unchecked(src)? }
            } else if <#ty as memorypack::MemoryPackDeserialize>::FIXED_SIZE.is_some() {
                memorypack::reader::deserialize_vt_slot_slow::<#ty>(reader, expected_len)?
            } else {
                <#ty as memorypack::MemoryPackDeserialize>::deserialize_vt_slot(reader, expected_len)?
            }
        };
    }
}

pub fn generate_version_tolerant_deserialize_items(
    data: &Data,
    lifetime: &Lifetime
) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { const MIN_WIRE_SIZE: usize = 1; };
    };
    let fields = field_layout(structure);
    let expected = member_count(&fields);
    let active_tys: Vec<_> = fields
        .iter()
        .filter(|f| !f.skipped)
        .map(|f| &f.field.ty)
        .collect();
    let has_formatter = fields
        .iter()
        .any(|f| !f.skipped && FieldAttributes::for_field(f.field).formatter.is_some());
    let uses_optional_state = if has_formatter {
        quote! { const USES_OPTIONAL_STATE: bool = true; }
    } else {
        quote! {
            const USES_OPTIONAL_STATE: bool =
                false #(|| <#active_tys as memorypack::MemoryPackDeserialize<#lifetime>>::USES_OPTIONAL_STATE)*;
        }
    };
    let fast_path = generate_fast_vt_deserialize(structure, &fields, expected);

    quote! {
        const MIN_WIRE_SIZE: usize = 1;
        #uses_optional_state

        #[inline(always)]
        fn deserialize_slice(
            data: &#lifetime [u8]
        ) -> Result<Self, memorypack::MemoryPackError> {
            if Self::USES_OPTIONAL_STATE {
                let mut __mp_reader = memorypack::MemoryPackReader::new(data);
                let reader = &mut __mp_reader;
                #fast_path
            } else {
                let mut __mp_reader = ::core::mem::ManuallyDrop::new(
                    memorypack::MemoryPackReader::new(data)
                );
                let reader = &mut *__mp_reader;
                #fast_path
            }
            memorypack::reader::deserialize_slice_cold::<Self>(data)
        }
    }
}

fn generate_fast_vt_deserialize(
    structure: &DataStruct,
    fields: &[FieldLayout],
    expected: usize
) -> TokenStream {
    let skipped_inits: Vec<_> = fields
        .iter()
        .filter(|f| f.skipped)
        .map(|f| {
            let b = &f.binding;
            quote! { let #b = Default::default(); }
        })
        .collect();
    let construct = construct_value(structure, fields);

    if expected == 0 {
        return quote! {
            if reader.peek_u8() == Some(0) {
                unsafe { reader.advance_unchecked(1) };
                #(#skipped_inits)*
                return Ok(#construct);
            }
        };
    }

    let expected_u8 = expected as u8;
    let slot_reads = (0..expected).map(|order| {
        fields.iter().find(|f| !f.skipped && f.order == order).map_or_else(
            || {
                let len_idx = order;
                quote! {
                    let gap_len = usize::from(len_bytes[#len_idx]);
                    if gap_len > 0 {
                        reader.skip(gap_len)?;
                    }
                }
            },
            |field| generate_fast_vt_slot_read(field, order)
        )
    });
    let body_indices: Vec<usize> = (0..expected).collect();

    quote! {
        if reader.remaining_len() > #expected && reader.peek_u8() == Some(#expected_u8) {
            let len_bytes = unsafe {
                let ptr = reader.read_ptr_unchecked(0);
                ptr.add(1).cast::<[u8; #expected]>().read_unaligned()
            };
            if len_bytes.iter().fold(0_u8, |acc, &b| acc | b) < 128 {
                let __body_len = 0_usize #(+ usize::from(len_bytes[#body_indices]))*;
                if reader.remaining_len() <= #expected + __body_len {
                    return Err(memorypack::reader::err_eof());
                }
                unsafe { reader.advance_unchecked(#expected + 1); }
                #(#skipped_inits)*
                #(#slot_reads)*
                return Ok(#construct);
            }
        }
    }
}

fn sorted_active_fields<'a>(fields: &'a [FieldLayout<'a>]) -> Vec<&'a FieldLayout<'a>> {
    let mut active: Vec<_> = fields.iter().filter(|f| !f.skipped).collect();
    active.sort_by_key(|f| f.order);
    active
}

fn has_formatter_fields(data: &Data) -> bool {
    let Data::Struct(structure) = data else {
        return false;
    };
    structure
        .fields
        .iter()
        .any(|f| !should_skip_field(f) && FieldAttributes::for_field(f).formatter.is_some())
}

fn vt_slot_lengths(
    active: &[&FieldLayout<'_>],
    member_count: usize
) -> (Vec<TokenStream>, Vec<syn::Ident>, TokenStream, Vec<TokenStream>, TokenStream) {
    let mut len_bindings = Vec::with_capacity(active.len());
    let mut len_vars = Vec::with_capacity(active.len());
    for field in active {
        let len_var = format_ident!("__vt_len_{}", field.order);
        let member = &field.member;
        let hint = generate_field_size_hint(field.field, &quote! { &self.#member });
        len_bindings.push(quote! { let #len_var = #hint; });
        len_vars.push(len_var);
    }

    let slot_exprs: Vec<TokenStream> = (0..member_count)
        .map(|order| {
            active
                .iter()
                .find(|f| f.order == order)
                .map_or_else(
                    || quote! { 0_usize },
                    |f| {
                        let var = format_ident!("__vt_len_{}", f.order);
                        quote! { #var }
                    }
                )
        })
        .collect();
    let or_expr = quote! { 0_usize #(| #len_vars)* };
    let body_expr = quote! { 0_usize #(+ #len_vars)* };
    (len_bindings, len_vars, or_expr, slot_exprs, body_expr)
}

fn field_layout(structure: &DataStruct) -> Vec<FieldLayout<'_>> {
    structure
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let member = field
                .ident
                .clone()
                .map_or_else(|| Member::Unnamed(index.into()), Member::Named);

            FieldLayout {
                field,
                member,
                binding: format_ident!("field_{index}"),
                order: get_field_order(field).unwrap_or(index),
                skipped: should_skip_field(field)
            }
        })
        .collect()
}

fn member_count(fields: &[FieldLayout]) -> usize {
    fields
        .iter()
        .filter(|field| !field.skipped)
        .map(|field| field.order + 1)
        .max()
        .unwrap_or(0)
}

fn serialize_field(field: &FieldLayout) -> TokenStream {
    let FieldLayout { member, order, .. } = field;
    let serialize = generate_field_serialize(field.field, &quote! { &self.#member });

    quote! {
        let start = writer.len();
        #serialize
        let field_len = writer.len() - start;
        field_lengths[#order] = field_len;
        or_lengths |= field_len;
    }
}

fn deserialize_field(field: &FieldLayout) -> TokenStream {
    let FieldLayout { binding, order, .. } = field;
    let deserialize = generate_field_deserialize_value(field.field, DeserializationMode::Input);

    quote! {
        #order if length > 0 => {
            #binding = #deserialize;
        }
    }
}

fn construct_value(structure: &DataStruct, fields: &[FieldLayout]) -> TokenStream {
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

fn serialize_reference(circular: bool) -> TokenStream {
    if !circular {
        return quote! {};
    }

    quote! {
        let (existing, reference_id) = writer.optional_state
            .get_or_insert_with(memorypack::MemoryPackWriterOptionalState::new)
            .get_or_add_reference(self);

        if existing {
            writer.write_object_reference_id(reference_id)?;

            return Ok(());
        }
    }
}

fn deserialize_reference(circular: bool) -> TokenStream {
    if !circular {
        return quote! {};
    }

    quote! {
        if header == #REFERENCE_HEADER {
            let reference_id = memorypack::varint::read_varint(reader)? as u32;

            return reader.optional_state
                .get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
                .get_object_reference(reference_id);
        }
    }
}

fn serialize_members(
    data: &Data,
    circular: bool,
    reference_header: &TokenStream,
    reference_id: Option<&TokenStream>
) -> TokenStream {
    let Data::Struct(structure) = data else {
        return quote! { compile_error!("MemoryPackable requires a struct"); };
    };

    let fields = field_layout(structure);
    let member_count = member_count(&fields);

    if member_count > MAX_MEMBER_COUNT {
        return quote! { compile_error!("MemoryPack objects support at most 249 members"); };
    }

    let active = sorted_active_fields(&fields);
    let writes = active.into_iter().map(serialize_field);

    let header_alloc = if circular {
        quote! {
            writer.write_u8(#member_count as u8)?;
            let lengths_position = writer.buffer.len();
            writer.buffer.resize(lengths_position + #member_count, 0);
        }
    } else {
        quote! {
            let header_pos = writer.len();
            let header_dst = writer.reserve_uninit(1 + #member_count);
            unsafe {
                *header_dst = #member_count as u8;
                ::core::ptr::write_bytes(header_dst.add(1), 0, #member_count);
                writer.advance_len(1 + #member_count)
            };
            let lengths_position = header_pos + 1;
        }
    };

    quote! {
        #reference_header
        #header_alloc
        #reference_id
        let mut field_lengths = [0_usize; #member_count];
        let mut or_lengths = 0_usize;
        #(#writes)*

        if or_lengths <= #MAX_INLINE_LENGTH {
            unsafe {
                let dst = writer.buffer.as_mut_ptr().add(lengths_position);
                for (index, length) in field_lengths.into_iter().enumerate() {
                    *dst.add(index) = length as u8;
                }
            }
        } else {
            memorypack::varint::write_vt_lengths_cold(writer, lengths_position, &field_lengths)?;
        }
    }
}

fn deserialize_members(structure: &DataStruct, circular: bool) -> TokenStream {
    let fields = field_layout(structure);
    let bindings = fields
        .iter()
        .map(|field| &field.binding)
        .collect::<Vec<_>>();
    let reads = fields
        .iter()
        .filter(|field| !field.skipped)
        .map(deserialize_field);
    let construct = construct_value(structure, &fields);
    let reference_register = circular.then(|| {
        quote! {
            let reference_id = memorypack::varint::read_varint(reader)? as u32;
            let placeholder = #construct;
            reader.optional_state.get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
                .add_object_reference(reference_id, placeholder)?;
            #(let mut #bindings = Default::default();)*
        }
    });
    let reference_update = circular.then(|| {
        quote! {
            reader.optional_state.get_or_insert_with(memorypack::MemoryPackReaderOptionalState::new)
                .update_object_reference(reference_id, result.clone())?;
        }
    });

    quote! {
        #(let mut #bindings = Default::default();)*
        #reference_register

        for (order, &length) in lengths.iter().enumerate() {
            let start = reader.cursor_pos();

            match order {
                #(#reads)*
                _ => {}
            }

            let consumed = reader.cursor_pos() - start;
            if consumed != length {
                reader.finish_version_tolerant_field(length, consumed)?;
            }
        }

        let result = #construct;
        #reference_update

        Ok(result)
    }
}
