use proc_macro2::TokenStream;
use syn::meta::ParseNestedMeta;
use syn::token::Paren;
use syn::{Attribute, Expr, LitInt, Token, Type, parenthesized};

#[derive(Default)]
pub struct AttributeFlags {
    pub is_transparent: bool,
    pub is_flags: bool,
    pub is_union: bool,
    pub is_version_tolerant: bool,
    pub is_circular: bool,
    pub is_arena: bool,
    pub has_repr_i32: bool
}

#[derive(Default)]
pub struct FieldAttributes {
    pub formatter: Option<Type>,
    pub order: Option<usize>,
    pub skipped: bool
}

impl AttributeFlags {
    pub fn parse(attrs: &[Attribute]) -> Self {
        let mut result = Self::default();

        for attr in attrs {
            let Ok(list) = attr.meta.require_list() else {
                continue;
            };

            if attr.path().is_ident("repr") {
                let tokens = list.tokens.to_string();
                result.is_transparent = tokens.contains("transparent");
                result.has_repr_i32 = tokens.contains("i32");
            } else if attr.path().is_ident("memorypack") {
                result.parse_flags(&list.tokens.to_string());
            }
        }

        result
    }

    fn parse_flags(&mut self, tokens: &str) {
        self.is_flags = tokens.contains("flags");
        self.is_union = tokens.contains("union");
        self.is_version_tolerant = tokens.contains("version_tolerant");
        self.is_circular = tokens.contains("circular");
        self.is_arena = tokens.contains("arena");
    }
}

impl FieldAttributes {
    pub fn parse(attributes: &[Attribute]) -> syn::Result<Self> {
        let mut result = Self::default();

        for attribute in
            attributes.iter().filter(|attribute| attribute.path().is_ident("memorypack"))
        {
            attribute.parse_nested_meta(|meta| result.parse_item(&meta))?;
        }

        Ok(result)
    }

    pub fn for_field(field: &syn::Field) -> Self {
        Self::parse(&field.attrs).expect("MemoryPack field attributes have been validated")
    }

    fn parse_item(&mut self, meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
        if meta.path.is_ident("formatter") {
            if self.formatter.is_some() {
                return Err(meta.error("duplicate MemoryPack formatter"));
            }

            self.formatter = Some(meta.value()?.parse()?);
        } else if meta.path.is_ident("order") {
            self.order = Some(meta.value()?.parse::<LitInt>()?.base10_parse()?);
        } else if meta.path.is_ident("skip") || meta.path.is_ident("ignore") {
            self.skipped = true;
        } else if meta.input.peek(Token![=]) {
            let _: Expr = meta.value()?.parse()?;
        } else if meta.input.peek(Paren) {
            let content;
            parenthesized!(content in meta.input);
            let _: TokenStream = content.parse()?;
        }

        Ok(())
    }
}
