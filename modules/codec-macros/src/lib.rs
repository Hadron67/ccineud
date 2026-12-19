//! Derive macros for `ccineud_codec::Encode` and `ccineud_codec::Decode`.
//!
//! The same structural rules are used by both directions:
//! * a named struct is a record (`begin_struct`, named `field`s, `end_struct`);
//! * a tuple struct with one field is transparent (the field value directly);
//! * a tuple struct with several fields is a sequence of that exact length;
//! * an enum selects a variant by its declaration index and snake_case name;
//!   a unit variant has no payload, a tuple payload of one field is
//!   transparent, several tuple fields are a sequence, and a named payload is
//!   a record. A named payload record may be empty; unit structs and empty
//!   tuple structs are rejected because they have no unambiguous form.
//!
//! Field attributes:
//! * `#[encode_ctx(TargetType = expression)]` (also `TargetType, expression`
//!   and shorthand `TargetType`, which uses `&mut *ctx`) overrides the context
//!   used while encoding one field. The expression sees the original `ctx` and
//!   must evaluate to `&mut TargetType`.
//! * `#[decode_ctx(...)]` does the same while decoding one field.
//! * `#[ctx(...)]` writes both attributes at once; `ctx` accepts one spec
//!   (same target type for both directions) or two specs separated by `;` (or
//!   two top-level assignments separated by `,`), giving encode and decode
//!   target types respectively.
//! * `#[default(expression)]` (also `#[default = expression]`) supplies the
//!   value of an absent field while decoding. The expression is evaluated only
//!   when the field is absent, in the field's decode context. Encoding ignores
//!   this attribute and always writes every field.
//!
//! Repeating an attribute, or combining `ctx` with `encode_ctx`/`decode_ctx`,
//! is a compile-time error.

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, ToTokens};
use syn::{
    Attribute, Data, DataEnum, DataStruct, DeriveInput, Expr, Fields, FieldsNamed, FieldsUnnamed,
    GenericParam, Generics, Ident, LitStr, Meta, Type, Variant, WherePredicate,
};

#[proc_macro_derive(
    Encode,
    attributes(encode_ctx, decode_ctx, ctx, default, encode_context, decode_context)
)]
pub fn derive_encode(input: TokenStream) -> TokenStream {
    let input = match syn::parse::<DeriveInput>(input) {
        Ok(input) => input,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_encode(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_derive(
    Decode,
    attributes(encode_ctx, decode_ctx, ctx, default, encode_context, decode_context)
)]
pub fn derive_decode(input: TokenStream) -> TokenStream {
    let input = match syn::parse::<DeriveInput>(input) {
        Ok(input) => input,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_decode(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[derive(Clone)]
struct CtxSpec {
    ty: Type,
    expr: Expr,
}

struct FieldAttrs {
    encode_ctx: Option<CtxSpec>,
    decode_ctx: Option<CtxSpec>,
    default: Option<Expr>,
}

struct FieldInfo {
    ident: Option<Ident>,
    ty: Type,
    key: Option<LitStr>,
    index: usize,
    attrs: FieldAttrs,
}

struct VariantInfo {
    ident: Ident,
    key: LitStr,
    index: u32,
    fields: Vec<FieldInfo>,
    kind: VariantKind,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum VariantKind {
    Unit,
    EmptyTuple,
    TupleSingle,
    TupleMany,
    Named,
}

struct Model {
    ident: Ident,
    kind: ModelKind,
    fields: Vec<FieldInfo>,
    variants: Vec<VariantInfo>,
}

enum ModelKind {
    NamedStruct,
    TupleSingle,
    TupleMany,
    NamedEnum,
}

fn expand_encode(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    let original_generics = input.generics.clone();
    let mut generics = input.generics.clone();
    let concrete_ctx = container_context(&input.attrs, "encode_context")?;
    let ctx_ident = fresh_type_ident(&input, "C");
    let ctx_ty: TokenStream2 = if let Some(ty) = concrete_ctx {
        quote! { #ty }
    } else {
        add_context_param(&mut generics, &ctx_ident);
        quote! { #ctx_ident }
    };

    for field in all_fields(&model) {
        let target = field
            .attrs
            .encode_ctx
            .as_ref()
            .map(|spec| spec.ty.clone())
            .unwrap_or_else(|| syn::parse_quote!(#ctx_ty));
        let ty = &field.ty;
        let predicate: WherePredicate = syn::parse_quote! { #ty: ::ccineud_codec::Encode<#target> };
        generics.make_where_clause().predicates.push(predicate);
    }

    let encoder_ident = fresh_type_ident(&input, "E");
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = original_generics.split_for_impl();
    let ident = &model.ident;
    let body = encode_body(&model, &ctx_ty)?;
    Ok(quote! {
        impl #impl_generics ::ccineud_codec::Encode<#ctx_ty> for #ident #type_generics #where_clause {
            fn encode<#encoder_ident>(
                &self,
                __ccineud_encoder: &mut #encoder_ident,
                ctx: &mut #ctx_ty,
            ) -> ::core::result::Result<
                (),
                ::ccineud_codec::Error<<#encoder_ident as ::ccineud_codec::Encoder>::Source>,
            >
            where
                #encoder_ident: ::ccineud_codec::Encoder,
            {
                #body
            }
        }
    })
}

fn expand_decode(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    let original_generics = input.generics.clone();
    let mut generics = input.generics.clone();
    let concrete_ctx = container_context(&input.attrs, "decode_context")?;
    let ctx_ident = fresh_type_ident(&input, "C");
    let ctx_ty: TokenStream2 = if let Some(ty) = concrete_ctx {
        quote! { #ty }
    } else {
        add_context_param(&mut generics, &ctx_ident);
        quote! { #ctx_ident }
    };

    for field in all_fields(&model) {
        let target = field
            .attrs
            .decode_ctx
            .as_ref()
            .map(|spec| spec.ty.clone())
            .unwrap_or_else(|| syn::parse_quote!(#ctx_ty));
        let ty = &field.ty;
        let predicate: WherePredicate = syn::parse_quote! { #ty: ::ccineud_codec::Decode<#target> };
        generics.make_where_clause().predicates.push(predicate);
    }

    let decoder_ident = fresh_type_ident(&input, "D");
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = original_generics.split_for_impl();
    let ident = &model.ident;
    let body = decode_body(&model, &ctx_ty, &decoder_ident)?;
    Ok(quote! {
        impl #impl_generics ::ccineud_codec::Decode<#ctx_ty> for #ident #type_generics #where_clause {
            fn decode<#decoder_ident>(
                __ccineud_decoder: &mut #decoder_ident,
                ctx: &mut #ctx_ty,
            ) -> ::core::result::Result<
                Self,
                ::ccineud_codec::Error<<#decoder_ident as ::ccineud_codec::Decoder>::Source>,
            >
            where
                #decoder_ident: ::ccineud_codec::Decoder,
            {
                #body
            }
        }
    })
}

fn build_model(input: &DeriveInput) -> syn::Result<Model> {
    let ident = input.ident.clone();
    match &input.data {
        Data::Struct(data) => build_struct_model(ident, data),
        Data::Enum(data) => build_enum_model(ident, data),
        Data::Union(data) => Err(syn::Error::new_spanned(
            &data.union_token,
            "`Encode`/`Decode` derives do not support unions; implement the trait manually",
        )),
    }
}

fn build_struct_model(ident: Ident, data: &DataStruct) -> syn::Result<Model> {
    match &data.fields {
        Fields::Unit => Err(syn::Error::new_spanned(
            &ident,
            "unit structs have no unambiguous structure; implement the trait manually",
        )),
        Fields::Unnamed(unnamed) => {
            let fields = collect_unnamed_fields(unnamed)?;
            if fields.is_empty() {
                return Err(syn::Error::new_spanned(
                    &ident,
                    "empty tuple structs have no unambiguous structure; implement the trait manually",
                ));
            }
            let kind = if fields.len() == 1 {
                ModelKind::TupleSingle
            } else {
                ModelKind::TupleMany
            };
            Ok(Model {
                ident,
                kind,
                fields,
                variants: Vec::new(),
            })
        }
        Fields::Named(named) => {
            let fields = collect_named_fields(named)?;
            Ok(Model {
                ident,
                kind: ModelKind::NamedStruct,
                fields,
                variants: Vec::new(),
            })
        }
    }
}

fn build_enum_model(ident: Ident, data: &DataEnum) -> syn::Result<Model> {
    if data.variants.is_empty() {
        return Err(syn::Error::new_spanned(
            &ident,
            "empty enums cannot be encoded or decoded",
        ));
    }
    let mut variants = Vec::with_capacity(data.variants.len());
    for (index, variant) in data.variants.iter().enumerate() {
        variants.push(collect_variant(variant, index as u32)?);
    }
    Ok(Model {
        ident,
        kind: ModelKind::NamedEnum,
        fields: Vec::new(),
        variants,
    })
}

fn collect_variant(variant: &Variant, index: u32) -> syn::Result<VariantInfo> {
    let ident = variant.ident.clone();
    let key = variant_key(&ident);
    match &variant.fields {
        Fields::Unit => Ok(VariantInfo {
            ident,
            key,
            index,
            fields: Vec::new(),
            kind: VariantKind::Unit,
        }),
        Fields::Unnamed(unnamed) => {
            let fields = collect_unnamed_fields(unnamed)?;
            let kind = if fields.is_empty() {
                VariantKind::EmptyTuple
            } else if fields.len() == 1 {
                VariantKind::TupleSingle
            } else {
                VariantKind::TupleMany
            };
            Ok(VariantInfo {
                ident,
                key,
                index,
                fields,
                kind,
            })
        }
        Fields::Named(named) => {
            let fields = collect_named_fields(named)?;
            Ok(VariantInfo {
                ident,
                key,
                index,
                fields,
                kind: VariantKind::Named,
            })
        }
    }
}

fn all_fields(model: &Model) -> Vec<&FieldInfo> {
    if matches!(model.kind, ModelKind::NamedEnum) {
        model
            .variants
            .iter()
            .flat_map(|v| v.fields.iter())
            .collect()
    } else {
        model.fields.iter().collect()
    }
}

fn collect_named_fields(named: &FieldsNamed) -> syn::Result<Vec<FieldInfo>> {
    let mut fields = Vec::with_capacity(named.named.len());
    for (index, field) in named.named.iter().enumerate() {
        let ident = field.ident.clone().ok_or_else(|| {
            syn::Error::new_spanned(field, "named field is missing its identifier")
        })?;
        let key = LitStr::new(
            ident
                .to_string()
                .strip_prefix("r#")
                .unwrap_or(&ident.to_string()),
            ident.span(),
        );
        fields.push(FieldInfo {
            ident: Some(ident),
            ty: field.ty.clone(),
            key: Some(key),
            index,
            attrs: parse_field_attrs(&field.attrs, index, true)?,
        });
    }
    Ok(fields)
}

fn collect_unnamed_fields(unnamed: &FieldsUnnamed) -> syn::Result<Vec<FieldInfo>> {
    let mut fields = Vec::with_capacity(unnamed.unnamed.len());
    for (index, field) in unnamed.unnamed.iter().enumerate() {
        fields.push(FieldInfo {
            ident: None,
            ty: field.ty.clone(),
            key: None,
            index,
            attrs: parse_field_attrs(field.attrs.as_slice(), index, false)?,
        });
    }
    Ok(fields)
}

fn container_context(attrs: &[Attribute], name: &str) -> syn::Result<Option<Type>> {
    let mut found: Option<Type> = None;
    for attr in attrs {
        let attr_name = attr
            .path()
            .get_ident()
            .map(|ident| ident.to_string())
            .unwrap_or_default();
        if attr_name != name {
            continue;
        }
        if found.is_some() {
            return Err(syn::Error::new_spanned(
                attr,
                "duplicate container context attribute",
            ));
        }
        let tokens = attr_tokens(attr)?;
        found = Some(parse_type(tokens.clone(), &tokens)?);
    }
    Ok(found)
}

fn parse_field_attrs(
    attrs: &[Attribute],
    index: usize,
    allow_default: bool,
) -> syn::Result<FieldAttrs> {
    let _ = index;
    let mut encode_ctx: Option<CtxSpec> = None;
    let mut decode_ctx: Option<CtxSpec> = None;
    let mut ctx_specs: Option<(Option<CtxSpec>, Option<CtxSpec>)> = None;
    let mut default: Option<Expr> = None;

    for attr in attrs {
        let name = attr
            .path()
            .get_ident()
            .map(|ident| ident.to_string())
            .unwrap_or_default();
        match name.as_str() {
            "encode_ctx" | "decode_ctx" => {
                let tokens = attr_tokens(attr)?;
                let specs = parse_ctx_specs(&tokens)?;
                if specs.len() != 1 {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "context attribute takes one target type and expression",
                    ));
                }
                let spec = specs.into_iter().next().unwrap();
                if name == "encode_ctx" {
                    if ctx_specs.is_some() || encode_ctx.is_some() {
                        return Err(syn::Error::new_spanned(
                            attr,
                            "duplicate or conflicting context attribute",
                        ));
                    }
                    encode_ctx = Some(spec);
                } else {
                    if ctx_specs.is_some() || decode_ctx.is_some() {
                        return Err(syn::Error::new_spanned(
                            attr,
                            "duplicate or conflicting context attribute",
                        ));
                    }
                    decode_ctx = Some(spec);
                }
            }
            "ctx" => {
                let tokens = attr_tokens(attr)?;
                let specs = parse_ctx_specs(&tokens)?;
                if specs.is_empty() || specs.len() > 2 {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "`ctx` takes one specification or two separated by `;`",
                    ));
                }
                if ctx_specs.is_some() || encode_ctx.is_some() || decode_ctx.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate or conflicting context attribute",
                    ));
                }
                if specs.len() == 1 {
                    let spec = specs.into_iter().next().unwrap();
                    ctx_specs = Some((Some(spec.clone()), Some(spec)));
                } else {
                    let mut iter = specs.into_iter();
                    ctx_specs = Some((iter.next(), iter.next()));
                }
            }
            "default" => {
                if !allow_default {
                    // Tuple fields are still fields; allow it so shared struct
                    // rules stay uniform.
                }
                if default.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `default` attribute",
                    ));
                }
                default = Some(parse_default_expr(attr)?);
            }
            _ => {}
        }
    }
    if let Some((enc, dec)) = ctx_specs {
        encode_ctx = enc;
        decode_ctx = dec;
    }
    Ok(FieldAttrs {
        encode_ctx,
        decode_ctx,
        default,
    })
}

fn attr_tokens(attr: &Attribute) -> syn::Result<TokenStream2> {
    match &attr.meta {
        Meta::List(list) => Ok(list.tokens.clone()),
        Meta::NameValue(value) => Ok(value.value.to_token_stream()),
        Meta::Path(_) => Err(syn::Error::new_spanned(
            attr,
            "attribute requires a target context type",
        )),
    }
}

fn parse_default_expr(attr: &Attribute) -> syn::Result<Expr> {
    match &attr.meta {
        Meta::List(list) => syn::parse2::<Expr>(list.tokens.clone())
            .map_err(|_| syn::Error::new_spanned(attr, "`default` requires a value expression")),
        Meta::NameValue(value) => Ok(value.value.clone()),
        Meta::Path(_) => Err(syn::Error::new_spanned(
            attr,
            "`default` requires a value expression",
        )),
    }
}

fn parse_ctx_specs(tokens: &TokenStream2) -> syn::Result<Vec<CtxSpec>> {
    let semicolon_parts = split_top_level(tokens, ';');
    if semicolon_parts.len() > 1 {
        return semicolon_parts
            .iter()
            .map(|part| parse_ctx_spec(part))
            .collect();
    }
    let comma_parts = split_top_level(tokens, ',');
    if comma_parts.len() == 2
        && find_top_level(tokens, '=').is_some()
        && find_top_level(&comma_parts[0], '=').is_some()
        && find_top_level(&comma_parts[1], '=').is_some()
    {
        return Ok(vec![
            parse_ctx_spec(&comma_parts[0])?,
            parse_ctx_spec(&comma_parts[1])?,
        ]);
    }
    Ok(vec![parse_ctx_spec(tokens)?])
}

fn parse_ctx_spec(tokens: &TokenStream2) -> syn::Result<CtxSpec> {
    if let Some(index) = find_top_level(tokens, '=') {
        let (left, right) = split_at_top_level(tokens, index);
        return Ok(CtxSpec {
            ty: parse_type(left, tokens)?,
            expr: parse_expr(right, tokens)?,
        });
    }
    if let Some(index) = find_top_level(tokens, ',') {
        let (left, right) = split_at_top_level(tokens, index);
        if !right.is_empty() {
            return Ok(CtxSpec {
                ty: parse_type(left, tokens)?,
                expr: parse_expr(right, tokens)?,
            });
        }
    }
    Ok(CtxSpec {
        ty: parse_type(tokens.clone(), tokens)?,
        expr: syn::parse_quote! { &mut *ctx },
    })
}

fn parse_type(tokens: TokenStream2, span_source: &TokenStream2) -> syn::Result<Type> {
    syn::parse2::<Type>(tokens).map_err(|error| {
        syn::Error::new_spanned(span_source, format!("expected a context type: {error}"))
    })
}

fn parse_expr(tokens: TokenStream2, span_source: &TokenStream2) -> syn::Result<Expr> {
    syn::parse2::<Expr>(tokens).map_err(|error| {
        syn::Error::new_spanned(
            span_source,
            format!("expected a context expression: {error}"),
        )
    })
}

fn split_top_level(tokens: &TokenStream2, separator: char) -> Vec<TokenStream2> {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for (index, tree) in trees.iter().enumerate() {
        if let TokenTree::Punct(punct) = tree {
            if punct.as_char() == separator {
                parts.push(trees[start..index].iter().cloned().collect());
                start = index + 1;
            }
        }
    }
    if start == 0 && parts.is_empty() {
        vec![tokens.clone()]
    } else {
        parts.push(trees[start..].iter().cloned().collect());
        parts
    }
}

fn find_top_level(tokens: &TokenStream2, needle: char) -> Option<usize> {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    for (index, tree) in trees.iter().enumerate() {
        if let TokenTree::Punct(punct) = tree {
            if punct.as_char() == needle {
                if needle == '=' && is_comparison_punct(&trees, index) {
                    continue;
                }
                return Some(index);
            }
        }
    }
    None
}

fn is_comparison_punct(trees: &[TokenTree], index: usize) -> bool {
    let is_eq = |tree: Option<&TokenTree>| matches!(tree, Some(TokenTree::Punct(p)) if matches!(p.as_char(), '=' | '<' | '>' | '!'));
    if is_eq(trees.get(index + 1)) {
        return true;
    }
    if let Some(TokenTree::Punct(prev)) = index.checked_sub(1).and_then(|i| trees.get(i)) {
        if matches!(
            prev.as_char(),
            '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '<' | '>' | '!'
        ) && prev.spacing() == proc_macro2::Spacing::Joint
        {
            return true;
        }
    }
    false
}

fn split_at_top_level(tokens: &TokenStream2, index: usize) -> (TokenStream2, TokenStream2) {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    (
        trees[..index].iter().cloned().collect(),
        trees[index + 1..].iter().cloned().collect(),
    )
}

fn encode_body(model: &Model, ctx: &TokenStream2) -> syn::Result<TokenStream2> {
    let name_lit = data_name(&model.ident);
    match model.kind {
        ModelKind::NamedStruct => {
            let field_ops = encode_fields(
                &model.fields,
                |field| {
                    let member = field.ident.as_ref().unwrap();
                    quote! { &self.#member }
                },
                ctx,
            )?;
            Ok(quote! {
                ::ccineud_codec::Encoder::begin_struct(__ccineud_encoder, #name_lit)?;
                #field_ops
                ::ccineud_codec::Encoder::end_struct(__ccineud_encoder)
            })
        }
        ModelKind::TupleSingle => {
            let field = &model.fields[0];
            let encoded = encode_one(field, quote! { &self.0 }, ctx)?;
            Ok(quote! {
                #encoded
                ::core::result::Result::Ok(())
            })
        }
        ModelKind::TupleMany => {
            let len = model.fields.len();
            let field_ops = encode_fields(
                &model.fields,
                |field| {
                    let index = syn::Index::from(field.index);
                    quote! { &self.#index }
                },
                ctx,
            )?;
            Ok(quote! {
                ::ccineud_codec::Encoder::begin_seq(__ccineud_encoder, #len)?;
                #field_ops
                ::ccineud_codec::Encoder::end_seq(__ccineud_encoder)
            })
        }
        ModelKind::NamedEnum => {
            let mut arms = Vec::new();
            for variant in &model.variants {
                let variant_ident = &variant.ident;
                let variant_key = &variant.key;
                let index = variant.index;
                let payload = match variant.kind {
                    VariantKind::Unit | VariantKind::EmptyTuple => quote! {},
                    VariantKind::TupleSingle => {
                        let field = &variant.fields[0];
                        encode_one(field, quote! { value }, ctx)?
                    }
                    VariantKind::TupleMany => {
                        let len = variant.fields.len();
                        let field_ops = encode_tuple_pattern_fields(&variant.fields, ctx)?;
                        quote! {
                            ::ccineud_codec::Encoder::begin_seq(__ccineud_encoder, #len)?;
                            #field_ops
                            ::ccineud_codec::Encoder::end_seq(__ccineud_encoder)?;
                        }
                    }
                    VariantKind::Named => {
                        let record_name = data_name(variant_ident);
                        let field_ops = encode_named_pattern_fields(&variant.fields, ctx)?;
                        quote! {
                            ::ccineud_codec::Encoder::begin_struct(__ccineud_encoder, #record_name)?;
                            #field_ops
                            ::ccineud_codec::Encoder::end_struct(__ccineud_encoder)?;
                        }
                    }
                };
                let pattern = match variant.kind {
                    VariantKind::Unit => quote! { Self::#variant_ident },
                    VariantKind::EmptyTuple => quote! { Self::#variant_ident() },
                    VariantKind::TupleSingle => quote! { Self::#variant_ident(value) },
                    VariantKind::TupleMany => {
                        let idents: Vec<Ident> = (0..variant.fields.len())
                            .map(|i| Ident::new(&format!("__value_{i}"), Span::call_site()))
                            .collect();
                        quote! { Self::#variant_ident(#(#idents),*) }
                    }
                    VariantKind::Named => {
                        let idents = named_pattern_idents(&variant.fields);
                        let names: Vec<&Ident> = variant
                            .fields
                            .iter()
                            .map(|f| f.ident.as_ref().unwrap())
                            .collect();
                        quote! { Self::#variant_ident { #(#names: #idents),* } }
                    }
                };
                arms.push(quote! {
                    #pattern => {
                        ::ccineud_codec::Encoder::begin_enum(__ccineud_encoder, #name_lit)?;
                        ::ccineud_codec::Encoder::variant(__ccineud_encoder, #index, #variant_key)?;
                        #payload
                        ::ccineud_codec::Encoder::end_enum(__ccineud_encoder)
                    }
                });
            }
            Ok(quote! {
                match self {
                    #(#arms),*
                }
            })
        }
    }
}

fn encode_tuple_pattern_fields(
    fields: &[FieldInfo],
    ctx: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut ops = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let value_ident = Ident::new(&format!("__value_{i}"), Span::call_site());
        ops.push(encode_one(field, quote! { #value_ident }, ctx)?);
    }
    Ok(quote! { #(#ops)* })
}

fn encode_named_pattern_fields(
    fields: &[FieldInfo],
    ctx: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut ops = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let value_ident = Ident::new(&format!("__value_{i}"), Span::call_site());
        let key = field.key.as_ref().unwrap();
        let encoded = encode_one(field, quote! { #value_ident }, ctx)?;
        ops.push(quote! {
            ::ccineud_codec::Encoder::field(__ccineud_encoder, #key)?;
            #encoded
        });
    }
    Ok(quote! { #(#ops)* })
}

fn encode_fields(
    fields: &[FieldInfo],
    access: impl Fn(&FieldInfo) -> TokenStream2,
    ctx: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut ops = Vec::new();
    for field in fields {
        let key = field.key.as_ref().unwrap();
        let value = access(field);
        let encoded = encode_one(field, value, ctx)?;
        ops.push(quote! {
            ::ccineud_codec::Encoder::field(__ccineud_encoder, #key)?;
            #encoded
        });
    }
    Ok(quote! { #(#ops)* })
}

fn encode_one(
    field: &FieldInfo,
    value: TokenStream2,
    ctx: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    if let Some(spec) = &field.attrs.encode_ctx {
        let target_ty = &spec.ty;
        let expr = &spec.expr;
        Ok(quote! {
            {
                let __ccineud_field_ctx: &mut #target_ty = #expr;
                <#ty as ::ccineud_codec::Encode<#target_ty>>::encode(
                    #value, __ccineud_encoder, __ccineud_field_ctx
                )?;
            }
        })
    } else {
        Ok(quote! {
            <#ty as ::ccineud_codec::Encode<#ctx>>::encode(#value, __ccineud_encoder, ctx)?;
        })
    }
}

fn decode_body(
    model: &Model,
    ctx: &TokenStream2,
    decoder_ident: &Ident,
) -> syn::Result<TokenStream2> {
    let name_lit = data_name(&model.ident);
    match model.kind {
        ModelKind::NamedStruct => {
            let bindings = decode_named_fields(&model.fields, ctx, decoder_ident)?;
            let names: Vec<&Ident> = model
                .fields
                .iter()
                .map(|f| f.ident.as_ref().unwrap())
                .collect();
            let values: Vec<Ident> = model.fields.iter().map(|f| field_var(f.index)).collect();
            Ok(quote! {
                ::ccineud_codec::Decoder::begin_struct(__ccineud_decoder, #name_lit)?;
                #bindings
                ::ccineud_codec::Decoder::end_struct(__ccineud_decoder)?;
                ::core::result::Result::Ok(Self {
                    #(#names: #values),*
                })
            })
        }
        ModelKind::TupleSingle => {
            let field = &model.fields[0];
            let value = decode_one_transparent(field, ctx)?;
            Ok(quote! {
                let __value = #value;
                ::core::result::Result::Ok(Self(__value))
            })
        }
        ModelKind::TupleMany => {
            let len = model.fields.len();
            let bindings = decode_tuple_fields(&model.fields, ctx, decoder_ident)?;
            let values: Vec<Ident> = model.fields.iter().map(|f| field_var(f.index)).collect();
            Ok(quote! {
                let __ccineud_len = ::ccineud_codec::Decoder::begin_seq(__ccineud_decoder)?;
                if __ccineud_len > #len {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                        ::std::format!(
                            "expected at most {} fields, found {}", #len, __ccineud_len
                        ),
                    ));
                }
                #bindings
                ::ccineud_codec::Decoder::end_seq(__ccineud_decoder)?;
                ::core::result::Result::Ok(Self(#(#values),*))
            })
        }
        ModelKind::NamedEnum => {
            let mut arms = Vec::new();
            for variant in &model.variants {
                let key = &variant.key;
                let variant_ident = &variant.ident;
                let decode_arm = decode_variant_payload(variant, ctx, decoder_ident)?;
                let constructor = match variant.kind {
                    VariantKind::Unit => quote! { Self::#variant_ident },
                    VariantKind::EmptyTuple => quote! { Self::#variant_ident() },
                    VariantKind::TupleSingle => quote! { Self::#variant_ident(__value) },
                    VariantKind::TupleMany => {
                        let values: Vec<Ident> =
                            variant.fields.iter().map(|f| field_var(f.index)).collect();
                        quote! { Self::#variant_ident(#(#values),*) }
                    }
                    VariantKind::Named => {
                        let names: Vec<&Ident> = variant
                            .fields
                            .iter()
                            .map(|f| f.ident.as_ref().unwrap())
                            .collect();
                        let values: Vec<Ident> =
                            variant.fields.iter().map(|f| field_var(f.index)).collect();
                        quote! { Self::#variant_ident { #(#names: #values),* } }
                    }
                };
                arms.push(quote! {
                    if ::ccineud_codec::Decoder::variant(__ccineud_decoder, #key)?.is_some() {
                        #decode_arm
                        ::ccineud_codec::Decoder::end_enum(__ccineud_decoder)?;
                        return ::core::result::Result::Ok(#constructor);
                    }
                });
            }
            Ok(quote! {
                ::ccineud_codec::Decoder::begin_enum(__ccineud_decoder, #name_lit)?;
                #(#arms)*
                ::ccineud_codec::Decoder::end_enum(__ccineud_decoder)?;
                ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                    ::std::format!("unknown variant of `{}`", #name_lit)
                ))
            })
        }
    }
}

fn decode_variant_payload(
    variant: &VariantInfo,
    ctx: &TokenStream2,
    decoder_ident: &Ident,
) -> syn::Result<TokenStream2> {
    match variant.kind {
        VariantKind::Unit | VariantKind::EmptyTuple => Ok(quote! {}),
        VariantKind::TupleSingle => {
            let field = &variant.fields[0];
            let value = decode_one(field, ctx, decoder_ident)?;
            Ok(quote! {
                let __value = #value;
            })
        }
        VariantKind::TupleMany => {
            let len = variant.fields.len();
            let bindings = decode_tuple_fields(&variant.fields, ctx, decoder_ident)?;
            Ok(quote! {
                let __ccineud_len = ::ccineud_codec::Decoder::begin_seq(__ccineud_decoder)?;
                if __ccineud_len > #len {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                        ::std::format!(
                            "expected at most {} fields, found {}", #len, __ccineud_len
                        ),
                    ));
                }
                #bindings
                ::ccineud_codec::Decoder::end_seq(__ccineud_decoder)?;
            })
        }
        VariantKind::Named => {
            let record_name = data_name(&variant.ident);
            let bindings = decode_named_fields(&variant.fields, ctx, decoder_ident)?;
            Ok(quote! {
                ::ccineud_codec::Decoder::begin_struct(__ccineud_decoder, #record_name)?;
                #bindings
                ::ccineud_codec::Decoder::end_struct(__ccineud_decoder)?;
            })
        }
    }
}

fn decode_named_fields(
    fields: &[FieldInfo],
    ctx: &TokenStream2,
    decoder_ident: &Ident,
) -> syn::Result<TokenStream2> {
    let mut code = Vec::new();
    for field in fields {
        let key = field.key.as_ref().unwrap();
        let var = field_var(field.index);
        let present = decode_one(field, ctx, decoder_ident)?;
        let missing = match &field.attrs.default {
            Some(default) => default_in_context(field, default, ctx, decoder_ident),
            None => {
                let message = format!("missing field `{}`", key.value());
                quote! {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(#message))
                }
            }
        };
        code.push(quote! {
            let #var = if ::ccineud_codec::Decoder::field(__ccineud_decoder, #key)? {
                #present
            } else {
                #missing
            };
        });
    }
    Ok(quote! { #(#code)* })
}

fn decode_tuple_fields(
    fields: &[FieldInfo],
    ctx: &TokenStream2,
    decoder_ident: &Ident,
) -> syn::Result<TokenStream2> {
    let mut code = Vec::new();
    for field in fields {
        let index = field.index;
        let var = field_var(index);
        let present = decode_one(field, ctx, decoder_ident)?;
        let missing = match &field.attrs.default {
            Some(default) => default_in_context(field, default, ctx, decoder_ident),
            None => {
                let message = format!("missing field `{index}`");
                quote! {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(#message))
                }
            }
        };
        code.push(quote! {
            let #var = if #index < __ccineud_len {
                #present
            } else {
                #missing
            };
        });
    }
    Ok(quote! { #(#code)* })
}

fn decode_one(
    field: &FieldInfo,
    ctx: &TokenStream2,
    decoder_ident: &Ident,
) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    if let Some(spec) = &field.attrs.decode_ctx {
        let target_ty = &spec.ty;
        let expr = &spec.expr;
        Ok(quote! {
            {
                let __ccineud_field_ctx: &mut #target_ty = #expr;
                <#decoder_ident as ::ccineud_codec::Decoder>::decode::<#ty, #target_ty>(
                    __ccineud_decoder,
                    __ccineud_field_ctx,
                )?
            }
        })
    } else {
        Ok(quote! {
            <#decoder_ident as ::ccineud_codec::Decoder>::decode::<#ty, #ctx>(
                __ccineud_decoder,
                ctx,
            )?
        })
    }
}

fn decode_one_transparent(field: &FieldInfo, ctx: &TokenStream2) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    if let Some(spec) = &field.attrs.decode_ctx {
        let target_ty = &spec.ty;
        let expr = &spec.expr;
        Ok(quote! {
            {
                let __ccineud_field_ctx: &mut #target_ty = #expr;
                <#ty as ::ccineud_codec::Decode<#target_ty>>::decode(
                    __ccineud_decoder,
                    __ccineud_field_ctx,
                )?
            }
        })
    } else {
        Ok(quote! {
            <#ty as ::ccineud_codec::Decode<#ctx>>::decode(
                __ccineud_decoder,
                ctx,
            )?
        })
    }
}

fn default_in_context(
    field: &FieldInfo,
    default: &Expr,
    ctx: &TokenStream2,
    _decoder_ident: &Ident,
) -> TokenStream2 {
    if let Some(spec) = &field.attrs.decode_ctx {
        let target_ty = &spec.ty;
        let expr = &spec.expr;
        quote! {
            {
                let __ccineud_field_ctx: &mut #target_ty = #expr;
                let ctx: &mut #target_ty = __ccineud_field_ctx;
                #default
            }
        }
    } else {
        let _ = ctx;
        quote! { { #default } }
    }
}

fn field_var(index: usize) -> Ident {
    Ident::new(&format!("__ccineud_field_{index}"), Span::call_site())
}

fn named_pattern_idents(fields: &[FieldInfo]) -> Vec<Ident> {
    fields
        .iter()
        .enumerate()
        .map(|(i, _)| Ident::new(&format!("__value_{i}"), Span::call_site()))
        .collect()
}

fn data_name(ident: &Ident) -> LitStr {
    let text = ident.to_string();
    LitStr::new(text.strip_prefix("r#").unwrap_or(&text), ident.span())
}

/// The key of an enum variant is its snake_case name without the raw-identifier
/// prefix.
fn variant_key(ident: &Ident) -> LitStr {
    let text = ident.to_string();
    let text = text.strip_prefix("r#").unwrap_or(&text);
    LitStr::new(&snake_case(text), ident.span())
}

fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + chars.len() / 2);
    let mut previous: Option<char> = None;
    for (index, character) in chars.iter().enumerate() {
        let current = *character;
        if current == '_' {
            out.push(current);
            previous = Some(current);
            continue;
        }
        if current.is_uppercase() {
            let after_lower_or_digit =
                matches!(previous, Some(c) if c.is_lowercase() || c.is_numeric());
            let after_upper_before_lower = matches!(previous, Some(c) if c.is_uppercase())
                && matches!(chars.get(index + 1), Some(c) if c.is_lowercase());
            if after_lower_or_digit || after_upper_before_lower {
                out.push('_');
            }
        }
        out.extend(current.to_lowercase());
        previous = Some(current);
    }
    out
}

fn fresh_type_ident(input: &DeriveInput, base: &str) -> Ident {
    let mut used = HashSet::new();
    collect_idents(input.to_token_stream(), &mut used);
    let mut name = String::from(base);
    while used.contains(&name) {
        name.insert(0, '_');
    }
    Ident::new(&name, Span::call_site())
}

fn collect_idents(tokens: TokenStream2, used: &mut HashSet<String>) {
    let mut pending = vec![tokens];
    while let Some(stream) = pending.pop() {
        for tree in stream {
            match tree {
                TokenTree::Ident(ident) => {
                    used.insert(ident.to_string());
                }
                TokenTree::Group(group) => pending.push(group.stream()),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }
}

fn add_context_param(generics: &mut Generics, ctx: &Ident) {
    let mut param: syn::TypeParam = syn::parse_quote!(#ctx);
    param.bounds.push(syn::parse_quote!(?Sized));
    generics.params.push(GenericParam::Type(param));
}

#[cfg(test)]
mod tests {
    #[test]
    fn snake_case_examples() {
        assert_eq!(super::snake_case("PortGroupMerged"), "port_group_merged");
        assert_eq!(super::snake_case("ResistorNetwork"), "resistor_network");
        assert_eq!(super::snake_case("HTTPStatus"), "http_status");
        assert_eq!(super::snake_case("HTTPServer"), "http_server");
        assert_eq!(super::snake_case("L10N"), "l10_n");
        assert_eq!(super::snake_case("V2Beta"), "v2_beta");
        assert_eq!(super::snake_case("Unit"), "unit");
        assert_eq!(super::snake_case("Already_Snake"), "already_snake");
    }
}
