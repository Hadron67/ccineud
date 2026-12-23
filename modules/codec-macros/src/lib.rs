//! Derive macros for `ccineud_codec::Encode`, `ccineud_codec::Decode`,
//! `ccineud_codec::SemanticHash` and computed fields.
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
//! All extra annotations live in the single helper attribute `codec`. Each
//! attribute carries exactly one option and may be repeated:
//!
//! * `#[codec(encode_ctx = binding => expression)]` on a field changes the
//!   encode context of that field. `binding` names the current context in
//!   `expression`; the expression must evaluate to `&mut Target` and may use
//!   `self`.
//! * `#[codec(decode_ctx = binding => expression)]` does the same while
//!   decoding. The expression may also use fields decoded earlier, by name.
//! * `#[codec(ctx = binding => expression)]` writes both directions at once.
//! * `#[codec(encode_with = binding => expression)]` replaces the value
//!   encoding of a field with `expression`, which receives the encoder as
//!   `encoder` and the current context as `binding` and returns
//!   `Result<(), Error<...>>`. The enclosing record still declares the field.
//! * `#[codec(decode_with = binding => expression)]` replaces the value
//!   decoding of a field with `expression`, which receives the decoder as
//!   `decoder` and the current context as `binding` and returns the decoded
//!   value wrapped in `Result`.
//! * `#[codec(encode_when = binding => expression)]` encodes the field (both
//!   its declaration and its value) only when `expression` is true.
//! * `#[codec(decode_when = binding => expression)]` reads the field only when
//!   `expression` is true; otherwise it takes the field's default value.
//! * `#[codec(default = expression)]` supplies the value of a missing (or
//!   skipped) field while decoding. It is evaluated once, only when needed.
//! * `#[codec(skip)]` excludes a field from encoding and from the input.
//! * `#[codec(computed = expression)]` or `#[codec(computed = |binding: Type,
//!   ...| expression)]` marks a derived field of a named struct. It is never
//!   declared or written, and never read from the input; a structured input
//!   that contains its name is rejected as an unknown field. The `Computed`
//!   derive generates an associated function `compute_fields` that receives
//!   every non-computed field by value and the declared bindings, evaluates the
//!   expressions in declaration order (each must return
//!   `Result<T, Box<str>>`), and constructs the value. The function lives in
//!   the type's own crate (`pub(crate)`) so the shared finish method of the
//!   type calls it after every non-computed field is known. A type with
//!   computed fields must also derive `Computed`; its derived `Decode` calls
//!   `compute_fields` after the record is closed, and types whose expressions
//!   take bindings implement `Decode` manually and call the shared finish
//!   method. `computed` fields cannot be combined with other field options,
//!   unnamed fields, enums or `transparent`.
//! * `#[derive(SemanticHash)]` implements `ccineud_codec::SemanticHash` for
//!   structs and enums. Struct fields fold in declaration order and skip
//!   `computed` fields; an enum folds its variant index and payload fields.
//! * `#[codec(transparent)]` on a container with exactly one non-skipped field
//!   forwards the codec directly to that field.
//! * `#[codec(encode_ctx = Type)]` / `#[codec(decode_ctx = Type)]` on a
//!   container fixes the context type of the generated impl.
//! * `#[codec(encode_where = Predicate)]` / `#[codec(decode_where = Predicate)]`
//!   appends a where predicate to the generated impl.
//! * `#[codec(check = expression)]` on a container validates the decoded value
//!   before returning it. `self` in the expression is replaced by the value.
//!
//! Repeating a single-valued option, or combining `ctx` with
//! `encode_ctx`/`decode_ctx`, is a compile-time error.

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro2::{Group, Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, ToTokens};
use syn::{
    Attribute, Data, DataEnum, DataStruct, DeriveInput, Expr, Fields, FieldsNamed, FieldsUnnamed,
    GenericParam, Generics, Ident, LitStr, Meta, Type, Variant, WherePredicate,
};

#[proc_macro_derive(Encode, attributes(codec))]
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

#[proc_macro_derive(Decode, attributes(codec))]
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

#[proc_macro_derive(Computed, attributes(codec))]
pub fn derive_computed(input: TokenStream) -> TokenStream {
    let input = match syn::parse::<DeriveInput>(input) {
        Ok(input) => input,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_computed(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_derive(SemanticHash, attributes(codec))]
pub fn derive_semantic_hash(input: TokenStream) -> TokenStream {
    let input = match syn::parse::<DeriveInput>(input) {
        Ok(input) => input,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_semantic_hash(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[derive(Clone)]
struct CtxBinding {
    binding: Ident,
    expr: Expr,
}

#[derive(Clone)]
struct ComputedExpr {
    params: Vec<(Ident, Type)>,
    expr: Expr,
}

struct FieldAttrs {
    encode_ctx: Option<CtxBinding>,
    decode_ctx: Option<CtxBinding>,
    encode_with: Option<CtxBinding>,
    decode_with: Option<CtxBinding>,
    encode_when: Option<CtxBinding>,
    decode_when: Option<CtxBinding>,
    default: Option<Expr>,
    skip: bool,
    computed: Option<ComputedExpr>,
}

#[derive(Default)]
struct ContainerAttrs {
    encode_ctx: Option<Type>,
    decode_ctx: Option<Type>,
    encode_where: Vec<WherePredicate>,
    decode_where: Vec<WherePredicate>,
    check: Option<Expr>,
    transparent: bool,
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

/// Names generated by the macro; every one is fresh against the input tokens.
struct Names {
    ctx: Ident,
    ctx_type: Ident,
    encoder_ty: Ident,
    decoder_ty: Ident,
    encoder: Ident,
    decoder: Ident,
    value: Ident,
    error: Ident,
    field_ctx: Ident,
    len: Ident,
}

impl Names {
    fn new(input: &DeriveInput) -> Names {
        let mut used: HashSet<String> = HashSet::new();
        collect_idents(input.to_token_stream(), &mut used);
        let mut fresh = |base: &str| fresh_ident(&mut used, base);
        Names {
            ctx: fresh("__ccineud_ctx"),
            ctx_type: fresh("C"),
            encoder_ty: fresh("__E"),
            decoder_ty: fresh("__D"),
            encoder: fresh("__ccineud_encoder"),
            decoder: fresh("__ccineud_decoder"),
            value: fresh("__ccineud_value"),
            error: fresh("__ccineud_error"),
            field_ctx: fresh("__ccineud_field_ctx"),
            len: fresh("__ccineud_len"),
        }
    }
}

fn fresh_ident(used: &mut HashSet<String>, base: &str) -> Ident {
    let mut name = String::from(base);
    while used.contains(&name) {
        name.insert_str(0, "__");
    }
    used.insert(name.clone());
    Ident::new(&name, Span::call_site())
}

fn expand_encode(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    let attrs = parse_container_attrs(&input.attrs)?;
    validate_container(&model, &attrs)?;
    let names = Names::new(&input);
    let original_generics = input.generics.clone();
    let mut generics = input.generics.clone();
    let concrete_ctx = attrs.encode_ctx.clone();
    let ctx_ty: TokenStream2 = if let Some(ty) = concrete_ctx {
        quote! { #ty }
    } else {
        add_context_param(&mut generics, &names.ctx_type);
        let ident = &names.ctx_type;
        quote! { #ident }
    };

    for field in active_fields(&model) {
        if field.attrs.encode_ctx.is_some() || field.attrs.encode_with.is_some() {
            continue;
        }
        let ty = &field.ty;
        let predicate: WherePredicate = syn::parse_quote! { #ty: ::ccineud_codec::Encode<#ctx_ty> };
        generics.make_where_clause().predicates.push(predicate);
    }
    for predicate in attrs.encode_where {
        generics.make_where_clause().predicates.push(predicate);
    }

    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = original_generics.split_for_impl();
    let ident = &model.ident;
    let encoder_ty = &names.encoder_ty;
    let encoder = &names.encoder;
    let ctx_param = &names.ctx;
    let body = encode_body(&model, &names, &ctx_ty, attrs.transparent)?;
    Ok(quote! {
        impl #impl_generics ::ccineud_codec::Encode<#ctx_ty> for #ident #type_generics #where_clause {
            fn encode<#encoder_ty>(
                &self,
                #encoder: &mut #encoder_ty,
                #ctx_param: &mut #ctx_ty,
            ) -> ::core::result::Result<
                (),
                ::ccineud_codec::Error<<#encoder_ty as ::ccineud_codec::Encoder>::Source>,
            >
            where
                #encoder_ty: ::ccineud_codec::Encoder,
            {
                #body
            }
        }
    })
}

fn expand_decode(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    let attrs = parse_container_attrs(&input.attrs)?;
    validate_container(&model, &attrs)?;
    let names = Names::new(&input);
    let original_generics = input.generics.clone();
    let mut generics = input.generics.clone();
    let concrete_ctx = attrs.decode_ctx.clone();
    let ctx_ty: TokenStream2 = if let Some(ty) = concrete_ctx {
        quote! { #ty }
    } else {
        add_context_param(&mut generics, &names.ctx_type);
        let ident = &names.ctx_type;
        quote! { #ident }
    };

    for field in active_fields(&model) {
        if field.attrs.decode_ctx.is_some() || field.attrs.decode_with.is_some() {
            continue;
        }
        let ty = &field.ty;
        let predicate: WherePredicate = syn::parse_quote! { #ty: ::ccineud_codec::Decode<#ctx_ty> };
        generics.make_where_clause().predicates.push(predicate);
    }
    for predicate in attrs.decode_where {
        generics.make_where_clause().predicates.push(predicate);
    }

    let decoder_ty = &names.decoder_ty;
    let decoder = &names.decoder;
    let ctx_param = &names.ctx;
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = original_generics.split_for_impl();
    let ident = &model.ident;
    let value = decode_body(
        &model,
        &names,
        &ctx_ty,
        attrs.transparent,
        attrs.check.as_ref(),
    )?;
    Ok(quote! {
        impl #impl_generics ::ccineud_codec::Decode<#ctx_ty> for #ident #type_generics #where_clause {
            fn decode<#decoder_ty>(
                #decoder: &mut #decoder_ty,
                #ctx_param: &mut #ctx_ty,
            ) -> ::core::result::Result<
                Self,
                ::ccineud_codec::Error<<#decoder_ty as ::ccineud_codec::Decoder>::Source>,
            >
            where
                #decoder_ty: ::ccineud_codec::Decoder,
            {
                #value
            }
        }
    })
}

fn expand_computed(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    validate_computed_positions(&model)?;
    let computed = computed_fields(&model);
    if computed.is_empty() {
        return Ok(TokenStream2::new());
    }
    let first = computed[0]
        .attrs
        .computed
        .as_ref()
        .expect("computed field has its expression");
    let params = &first.params;
    for field in &computed[1..] {
        let spec = field
            .attrs
            .computed
            .as_ref()
            .expect("computed field has its expression");
        let same_signature = spec.params.len() == params.len()
            && spec.params.iter().zip(params.iter()).all(|(left, right)| {
                let (left_name, left_ty) = left;
                let (right_name, right_ty) = right;
                left_name == right_name
                    && quote!(#left_ty).to_string() == quote!(#right_ty).to_string()
            });
        if !same_signature {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "every `codec(computed)` field must declare the same binding list",
            ));
        }
    }
    let mut reserved: HashSet<String> = HashSet::new();
    for field in &model.fields {
        if !reserved.insert(field.ident.as_ref().unwrap().to_string()) {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "duplicate field name in computed type",
            ));
        }
    }
    for (binding, _) in params {
        if !reserved.insert(binding.to_string()) {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "a `codec(computed)` binding may not shadow a field name",
            ));
        }
    }
    let mut parameters = Vec::new();
    for field in &model.fields {
        if field.attrs.computed.is_some() {
            continue;
        }
        let ident = field.ident.as_ref().unwrap();
        let ty = &field.ty;
        parameters.push(quote! { #ident: #ty });
    }
    for (binding, ty) in params {
        parameters.push(quote! { #binding: #ty });
    }
    let mut computed_names = Vec::new();
    let mut expressions = Vec::new();
    for field in &computed {
        let ident = field.ident.as_ref().unwrap();
        let spec = field
            .attrs
            .computed
            .as_ref()
            .expect("computed field has its expression");
        let expr = &spec.expr;
        let ty = &field.ty;
        let value_ident = Ident::new(
            &format!("__ccineud_computed_value_{}", field.index),
            Span::call_site(),
        );
        computed_names.push(quote! { #ident });
        expressions.push(quote! {
            {
                let #value_ident: ::core::result::Result<
                    #ty,
                    ::std::boxed::Box<::std::primitive::str>,
                > = { #expr };
                #value_ident?
            }
        });
    }
    let field_names: Vec<TokenStream2> = model
        .fields
        .iter()
        .map(|field| {
            let ident = field.ident.as_ref().unwrap();
            quote! { #ident }
        })
        .collect();
    let ident = &model.ident;
    let generics = input.generics.clone();
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #ident #type_generics #where_clause {
            #[allow(dead_code)]
            pub(crate) fn compute_fields(
                #(#parameters),*
            ) -> ::core::result::Result<Self, ::std::boxed::Box<::std::primitive::str>> {
                let (#(#computed_names,)*) = (#(#expressions,)*);
                ::core::result::Result::Ok(Self { #(#field_names),* })
            }
        }
    })
}

fn expand_semantic_hash(input: DeriveInput) -> syn::Result<TokenStream2> {
    let model = build_model(&input)?;
    validate_computed_positions(&model)?;
    let mut generics = input.generics.clone();
    for field in all_fields(&model) {
        if field.attrs.computed.is_some() {
            continue;
        }
        let ty = &field.ty;
        generics
            .make_where_clause()
            .predicates
            .push(syn::parse_quote! { #ty: ::ccineud_codec::SemanticHash });
    }
    let mut used: HashSet<String> = HashSet::new();
    collect_idents(input.to_token_stream(), &mut used);
    let hasher = fresh_ident(&mut used, "__ccineud_hasher");
    let state = fresh_ident(&mut used, "__ccineud_state");
    let body = semantic_hash_body(&model, &state);
    let ident = &model.ident;
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, type_generics, _) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::ccineud_codec::SemanticHash for #ident #type_generics #where_clause {
            fn semantic_hash<#hasher: ::ccineud_codec::SemanticHasher + ?Sized>(
                &self,
                #state: &mut #hasher,
            ) {
                #body
            }
        }
    })
}

fn semantic_hash_body(model: &Model, state: &Ident) -> TokenStream2 {
    match model.kind {
        ModelKind::NamedStruct => {
            let mut ops = Vec::new();
            for field in &model.fields {
                if field.attrs.computed.is_some() {
                    continue;
                }
                let ident = field.ident.as_ref().unwrap();
                ops.push(quote! {
                    ::ccineud_codec::SemanticHash::semantic_hash(&self.#ident, #state);
                });
            }
            quote! { #(#ops)* }
        }
        ModelKind::TupleSingle | ModelKind::TupleMany => {
            let mut ops = Vec::new();
            for field in &model.fields {
                let index = syn::Index::from(field.index);
                ops.push(quote! {
                    ::ccineud_codec::SemanticHash::semantic_hash(&self.#index, #state);
                });
            }
            quote! { #(#ops)* }
        }
        ModelKind::NamedEnum => {
            let mut arms = Vec::new();
            for variant in &model.variants {
                let variant_ident = &variant.ident;
                let index = variant.index;
                let pattern = match variant.kind {
                    VariantKind::Unit => quote! { Self::#variant_ident },
                    VariantKind::EmptyTuple => quote! { Self::#variant_ident() },
                    VariantKind::TupleSingle | VariantKind::TupleMany => {
                        let idents: Vec<TokenStream2> = variant
                            .fields
                            .iter()
                            .map(|field| {
                                let ident = Ident::new(
                                    &format!("__ccineud_value_{}", field.index),
                                    Span::call_site(),
                                );
                                quote! { #ident }
                            })
                            .collect();
                        quote! { Self::#variant_ident(#(#idents),*) }
                    }
                    VariantKind::Named => {
                        let bindings: Vec<TokenStream2> = variant
                            .fields
                            .iter()
                            .map(|field| {
                                let name = field.ident.as_ref().unwrap();
                                let ident = Ident::new(
                                    &format!("__ccineud_value_{}", field.index),
                                    Span::call_site(),
                                );
                                quote! { #name: #ident }
                            })
                            .collect();
                        quote! { Self::#variant_ident { #(#bindings),* } }
                    }
                };
                let payloads: Vec<TokenStream2> = variant
                    .fields
                    .iter()
                    .map(|field| {
                        let ident = Ident::new(
                            &format!("__ccineud_value_{}", field.index),
                            Span::call_site(),
                        );
                        quote! {
                            ::ccineud_codec::SemanticHash::semantic_hash(#ident, #state);
                        }
                    })
                    .collect();
                arms.push(quote! {
                    #pattern => {
                        ::ccineud_codec::SemanticHash::semantic_hash(&#index, #state);
                        #(#payloads)*
                    }
                });
            }
            quote! {
                match self {
                    #(#arms),*
                }
            }
        }
    }
}

fn validate_container(model: &Model, attrs: &ContainerAttrs) -> syn::Result<()> {
    validate_computed_positions(model)?;
    if attrs.transparent && all_fields(model).iter().any(|f| f.attrs.computed.is_some()) {
        return Err(syn::Error::new_spanned(
            &model.ident,
            "`codec(computed)` cannot be used with `codec(transparent)`",
        ));
    }
    for field in active_fields(model) {
        if (field.attrs.encode_when.is_some() || field.attrs.decode_when.is_some())
            && field.ident.is_none()
        {
            return Err(syn::Error::new(
                Span::call_site(),
                "`codec(encode_when)`/`codec(decode_when)` require named fields",
            ));
        }
    }
    if matches!(model.kind, ModelKind::NamedEnum) {
        if attrs.transparent {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "`codec(transparent)` is only valid on structs",
            ));
        }
        return Ok(());
    }
    let active = model
        .fields
        .iter()
        .filter(|field| is_wire_field(field))
        .count();
    if attrs.transparent || matches!(model.kind, ModelKind::TupleSingle) {
        if active != 1 {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "transparent struct requires exactly one non-skipped field",
            ));
        }
    }
    Ok(())
}

fn is_wire_field(field: &FieldInfo) -> bool {
    !field.attrs.skip && field.attrs.computed.is_none()
}

fn validate_computed_positions(model: &Model) -> syn::Result<()> {
    for field in all_fields(model) {
        if field.attrs.computed.is_some() && field.ident.is_none() {
            return Err(syn::Error::new_spanned(
                &model.ident,
                "`codec(computed)` requires named fields",
            ));
        }
    }
    if matches!(model.kind, ModelKind::NamedEnum)
        && all_fields(model)
            .iter()
            .any(|field| field.attrs.computed.is_some())
    {
        return Err(syn::Error::new_spanned(
            &model.ident,
            "`codec(computed)` is only valid on named structs",
        ));
    }
    Ok(())
}

fn computed_fields(model: &Model) -> Vec<&FieldInfo> {
    all_fields(model)
        .into_iter()
        .filter(|field| field.attrs.computed.is_some())
        .collect()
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

fn active_fields(model: &Model) -> Vec<&FieldInfo> {
    all_fields(model)
        .into_iter()
        .filter(|field| is_wire_field(field))
        .collect()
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
            attrs: parse_field_attrs(&field.attrs)?,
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
            attrs: parse_field_attrs(&field.attrs)?,
        });
    }
    Ok(fields)
}

fn parse_container_attrs(attrs: &[Attribute]) -> syn::Result<ContainerAttrs> {
    let mut parsed = ContainerAttrs::default();
    for attr in attrs {
        if attr.path().get_ident().map(|i| i.to_string()).as_deref() != Some("codec") {
            continue;
        }
        let (name, rhs) = parse_codec_option(attr)?;
        match name.as_str() {
            "encode_ctx" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(encode_ctx)` requires a type")
                })?;
                let ty: Type = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(&attr, "`codec(encode_ctx)` expects a context type")
                })?;
                set_once(&mut parsed.encode_ctx, ty, attr, "encode_ctx")?;
            }
            "decode_ctx" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(decode_ctx)` requires a type")
                })?;
                let ty: Type = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(&attr, "`codec(decode_ctx)` expects a context type")
                })?;
                set_once(&mut parsed.decode_ctx, ty, attr, "decode_ctx")?;
            }
            "encode_where" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(encode_where)` requires a predicate")
                })?;
                let predicate: WherePredicate = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(
                        &attr,
                        "`codec(encode_where)` expects a where predicate",
                    )
                })?;
                parsed.encode_where.push(predicate);
            }
            "decode_where" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(decode_where)` requires a predicate")
                })?;
                let predicate: WherePredicate = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(
                        &attr,
                        "`codec(decode_where)` expects a where predicate",
                    )
                })?;
                parsed.decode_where.push(predicate);
            }
            "check" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(check)` requires an expression")
                })?;
                let expr: Expr = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(&attr, "`codec(check)` expects an expression")
                })?;
                set_once(&mut parsed.check, expr, attr, "check")?;
            }
            "transparent" => {
                if rhs.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "`codec(transparent)` takes no value",
                    ));
                }
                if parsed.transparent {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(transparent)` option",
                    ));
                }
                parsed.transparent = true;
            }
            "skip" | "default" | "computed" | "encode_with" | "decode_with" | "encode_when"
            | "decode_when" => {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("`codec({name})` is only valid on fields"),
                ));
            }
            other => {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("unknown `codec` option `{other}`"),
                ));
            }
        }
    }
    Ok(parsed)
}

fn parse_field_attrs(attrs: &[Attribute]) -> syn::Result<FieldAttrs> {
    let mut encode_ctx: Option<CtxBinding> = None;
    let mut decode_ctx: Option<CtxBinding> = None;
    let mut encode_with: Option<CtxBinding> = None;
    let mut decode_with: Option<CtxBinding> = None;
    let mut encode_when: Option<CtxBinding> = None;
    let mut decode_when: Option<CtxBinding> = None;
    let mut used_ctx = false;
    let mut default = None;
    let mut skip = false;
    let mut computed = None;
    for attr in attrs {
        if attr.path().get_ident().map(|i| i.to_string()).as_deref() != Some("codec") {
            continue;
        }
        let (name, rhs) = parse_codec_option(attr)?;
        match name.as_str() {
            "encode_ctx" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(encode_ctx)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if used_ctx || encode_with.is_some() {
                    return Err(conflict(attr));
                }
                if encode_ctx.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(encode_ctx)` option",
                    ));
                }
                encode_ctx = Some(binding);
            }
            "decode_ctx" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(decode_ctx)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if used_ctx || decode_with.is_some() {
                    return Err(conflict(attr));
                }
                if decode_ctx.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(decode_ctx)` option",
                    ));
                }
                decode_ctx = Some(binding);
            }
            "ctx" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(ctx)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if used_ctx
                    || encode_ctx.is_some()
                    || decode_ctx.is_some()
                    || encode_with.is_some()
                    || decode_with.is_some()
                {
                    return Err(conflict(attr));
                }
                encode_ctx = Some(binding.clone());
                decode_ctx = Some(binding);
                used_ctx = true;
            }
            "encode_with" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(encode_with)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if used_ctx || encode_ctx.is_some() {
                    return Err(conflict(attr));
                }
                if encode_with.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(encode_with)` option",
                    ));
                }
                encode_with = Some(binding);
            }
            "decode_with" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(decode_with)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if used_ctx || decode_ctx.is_some() {
                    return Err(conflict(attr));
                }
                if decode_with.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(decode_with)` option",
                    ));
                }
                decode_with = Some(binding);
            }
            "encode_when" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(encode_when)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if encode_when.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(encode_when)` option",
                    ));
                }
                encode_when = Some(binding);
            }
            "decode_when" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(decode_when)` requires `binding => expr`")
                })?;
                let binding = parse_ctx_binding(rhs, attr)?;
                if decode_when.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(decode_when)` option",
                    ));
                }
                decode_when = Some(binding);
            }
            "computed" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(
                        attr,
                        "`codec(computed)` requires an expression or `|binding: Type| expression`",
                    )
                })?;
                let parsed = parse_computed(rhs, attr)?;
                if computed.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(computed)` option",
                    ));
                }
                computed = Some(parsed);
            }
            "default" => {
                let rhs = rhs.ok_or_else(|| {
                    syn::Error::new_spanned(attr, "`codec(default)` requires an expression")
                })?;
                let expr: Expr = syn::parse2(rhs).map_err(|_| {
                    syn::Error::new_spanned(attr, "`codec(default)` expects an expression")
                })?;
                set_once(&mut default, expr, attr, "default")?;
            }
            "skip" => {
                if rhs.is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "`codec(skip)` takes no value",
                    ));
                }
                if skip {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate `codec(skip)` option",
                    ));
                }
                skip = true;
            }
            "transparent" | "check" | "encode_where" | "decode_where" => {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("`codec({name})` is only valid on containers"),
                ));
            }
            other => {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("unknown `codec` option `{other}`"),
                ));
            }
        }
    }
    if computed.is_some()
        && (skip
            || default.is_some()
            || encode_ctx.is_some()
            || decode_ctx.is_some()
            || encode_with.is_some()
            || decode_with.is_some()
            || encode_when.is_some()
            || decode_when.is_some())
    {
        return Err(syn::Error::new(
            Span::call_site(),
            "`codec(computed)` cannot be combined with other field options",
        ));
    }
    Ok(FieldAttrs {
        encode_ctx,
        decode_ctx,
        encode_with,
        decode_with,
        encode_when,
        decode_when,
        default,
        skip,
        computed,
    })
}

fn parse_computed(tokens: TokenStream2, attr: &Attribute) -> syn::Result<ComputedExpr> {
    let starts_with_pipe = matches!(
        tokens.clone().into_iter().next(),
        Some(TokenTree::Punct(ref punct)) if punct.as_char() == '|'
    );
    if !starts_with_pipe {
        let expr: Expr = syn::parse2(tokens).map_err(|_| {
            syn::Error::new_spanned(attr, "`codec(computed)` expects an expression")
        })?;
        return Ok(ComputedExpr {
            params: Vec::new(),
            expr,
        });
    }
    let closure: syn::ExprClosure = syn::parse2(tokens).map_err(|_| {
        syn::Error::new_spanned(
            attr,
            "`codec(computed)` expects `|binding: Type, ...| expression`",
        )
    })?;
    if closure.movability.is_some()
        || closure.constness.is_some()
        || closure.asyncness.is_some()
        || closure.capture.is_some()
    {
        return Err(syn::Error::new_spanned(
            attr,
            "`codec(computed)` bindings cannot be `move`, `async`, `const` or `static`",
        ));
    }
    let mut params = Vec::with_capacity(closure.inputs.len());
    for input in &closure.inputs {
        let syn::Pat::Type(typed) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`codec(computed)` bindings must be `name: Type`",
            ));
        };
        let syn::Pat::Ident(ident) = typed.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                input,
                "`codec(computed)` bindings must be plain identifiers",
            ));
        };
        if ident.by_ref.is_some() || ident.mutability.is_some() || ident.subpat.is_some() {
            return Err(syn::Error::new_spanned(
                input,
                "`codec(computed)` bindings must be plain `name: Type` parameters",
            ));
        }
        params.push((ident.ident.clone(), (*typed.ty).clone()));
    }
    Ok(ComputedExpr {
        params,
        expr: *closure.body,
    })
}

fn conflict(attr: &Attribute) -> syn::Error {
    syn::Error::new_spanned(
        attr,
        "conflicting `codec(ctx)` and `codec(encode_ctx)`/`codec(decode_ctx)` options",
    )
}

fn set_once<T>(slot: &mut Option<T>, value: T, attr: &Attribute, name: &str) -> syn::Result<()> {
    if slot.is_some() {
        return Err(syn::Error::new_spanned(
            attr,
            format!("duplicate `codec({name})` option"),
        ));
    }
    *slot = Some(value);
    Ok(())
}

/// Splits `#[codec(option ...)]` into the option name and the tokens after the
/// first top-level `=`.
fn parse_codec_option(attr: &Attribute) -> syn::Result<(String, Option<TokenStream2>)> {
    let tokens = match &attr.meta {
        Meta::List(list) => list.tokens.clone(),
        _ => {
            return Err(syn::Error::new_spanned(
                attr,
                "`codec` requires a parenthesized option",
            ));
        }
    };
    let mut iter = tokens.into_iter();
    let name = match iter.next() {
        Some(TokenTree::Ident(ident)) => ident.to_string(),
        _ => {
            return Err(syn::Error::new_spanned(
                attr,
                "`codec` expects an option name",
            ));
        }
    };
    let rest: TokenStream2 = iter.collect();
    if rest.is_empty() {
        return Ok((name, None));
    }
    let mut rest = rest.into_iter();
    match rest.next() {
        Some(TokenTree::Punct(punct)) if punct.as_char() == '=' => {}
        _ => {
            return Err(syn::Error::new_spanned(
                attr,
                "`codec` option expects `= value` or no value",
            ));
        }
    }
    let rhs: TokenStream2 = rest.collect();
    if rhs.is_empty() {
        return Err(syn::Error::new_spanned(
            attr,
            "`codec` option value is missing",
        ));
    }
    Ok((name, Some(rhs)))
}

fn parse_ctx_binding(tokens: TokenStream2, attr: &Attribute) -> syn::Result<CtxBinding> {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut arrow = None;
    for (index, tree) in trees.iter().enumerate() {
        if let TokenTree::Punct(punct) = tree {
            if punct.as_char() == '='
                && punct.spacing() == proc_macro2::Spacing::Joint
                && matches!(
                    trees.get(index + 1),
                    Some(TokenTree::Punct(next)) if next.as_char() == '>'
                )
            {
                arrow = Some(index);
                break;
            }
        }
    }
    let Some(index) = arrow else {
        return Err(syn::Error::new_spanned(
            attr,
            "field context requires `binding => expression`",
        ));
    };
    let lhs: TokenStream2 = trees[..index].iter().cloned().collect();
    let rhs: TokenStream2 = trees[index + 2..].iter().cloned().collect();
    let binding: Ident = syn::parse2(lhs).map_err(|_| {
        syn::Error::new_spanned(attr, "field context binding must be one identifier")
    })?;
    let expr: Expr = syn::parse2(rhs)
        .map_err(|_| syn::Error::new_spanned(attr, "field context expects an expression"))?;
    Ok(CtxBinding { binding, expr })
}

fn encode_body(
    model: &Model,
    names: &Names,
    ctx_ty: &TokenStream2,
    transparent: bool,
) -> syn::Result<TokenStream2> {
    let name_lit = data_name(&model.ident);
    let encoder = &names.encoder;
    let ctx = &names.ctx;
    match model.kind {
        ModelKind::NamedStruct => {
            if transparent {
                let field = effective_field(&model.fields)?;
                let member = field.ident.as_ref().unwrap();
                let encoded =
                    encode_one(field, quote! { &self.#member }, encoder, ctx, names, ctx_ty)?;
                return Ok(quote! {
                    #encoded
                    ::core::result::Result::Ok(())
                });
            }
            let mut ops = Vec::new();
            for field in &model.fields {
                if !is_wire_field(field) {
                    continue;
                }
                let key = field.key.as_ref().unwrap();
                let member = field.ident.as_ref().unwrap();
                let encoded =
                    encode_one(field, quote! { &self.#member }, encoder, ctx, names, ctx_ty)?;
                if let Some(spec) = &field.attrs.encode_when {
                    let binding = &spec.binding;
                    let expr = &spec.expr;
                    ops.push(quote! {
                        if {
                            let #binding = &mut *#ctx;
                            #expr
                        } {
                            ::ccineud_codec::Encoder::field(#encoder, #key)?;
                            #encoded
                        }
                    });
                } else {
                    ops.push(quote! {
                        ::ccineud_codec::Encoder::field(#encoder, #key)?;
                        #encoded
                    });
                }
            }
            Ok(quote! {
                ::ccineud_codec::Encoder::begin_struct(#encoder, #name_lit)?;
                #(#ops)*
                ::ccineud_codec::Encoder::end_struct(#encoder)
            })
        }
        ModelKind::TupleSingle => {
            let field = effective_field(&model.fields)?;
            let encoded = encode_one(field, quote! { &self.0 }, encoder, ctx, names, ctx_ty)?;
            Ok(quote! {
                #encoded
                ::core::result::Result::Ok(())
            })
        }
        ModelKind::TupleMany => {
            if transparent {
                let field = effective_field(&model.fields)?;
                let index = syn::Index::from(field.index);
                let encoded =
                    encode_one(field, quote! { &self.#index }, encoder, ctx, names, ctx_ty)?;
                return Ok(quote! {
                    #encoded
                    ::core::result::Result::Ok(())
                });
            }
            let len = model.fields.iter().filter(|f| !f.attrs.skip).count();
            let mut ops = Vec::new();
            for field in &model.fields {
                if field.attrs.skip {
                    continue;
                }
                let index = syn::Index::from(field.index);
                let encoded =
                    encode_one(field, quote! { &self.#index }, encoder, ctx, names, ctx_ty)?;
                ops.push(encoded);
            }
            Ok(quote! {
                ::ccineud_codec::Encoder::begin_seq(#encoder, #len)?;
                #(#ops)*
                ::ccineud_codec::Encoder::end_seq(#encoder)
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
                        if field.attrs.skip {
                            quote! {}
                        } else {
                            encode_one(field, quote! { value }, encoder, ctx, names, ctx_ty)?
                        }
                    }
                    VariantKind::TupleMany => {
                        let len = variant.fields.iter().filter(|f| !f.attrs.skip).count();
                        let field_ops = encode_tuple_pattern_fields(
                            &variant.fields,
                            encoder,
                            ctx,
                            names,
                            ctx_ty,
                        )?;
                        quote! {
                            ::ccineud_codec::Encoder::begin_seq(#encoder, #len)?;
                            #field_ops
                            ::ccineud_codec::Encoder::end_seq(#encoder)?;
                        }
                    }
                    VariantKind::Named => {
                        let record_name = data_name(variant_ident);
                        let field_ops = encode_named_pattern_fields(
                            &variant.fields,
                            encoder,
                            ctx,
                            names,
                            ctx_ty,
                        )?;
                        quote! {
                            ::ccineud_codec::Encoder::begin_struct(#encoder, #record_name)?;
                            #field_ops
                            ::ccineud_codec::Encoder::end_struct(#encoder)?;
                        }
                    }
                };
                let pattern = match variant.kind {
                    VariantKind::Unit => quote! { Self::#variant_ident },
                    VariantKind::EmptyTuple => quote! { Self::#variant_ident() },
                    VariantKind::TupleSingle => {
                        if variant.fields[0].attrs.skip {
                            quote! { Self::#variant_ident(_) }
                        } else {
                            quote! { Self::#variant_ident(value) }
                        }
                    }
                    VariantKind::TupleMany => {
                        let idents: Vec<TokenStream2> = variant
                            .fields
                            .iter()
                            .enumerate()
                            .map(|(i, field)| {
                                if field.attrs.skip {
                                    quote! { _ }
                                } else {
                                    let ident =
                                        Ident::new(&format!("__value_{i}"), Span::call_site());
                                    quote! { #ident }
                                }
                            })
                            .collect();
                        quote! { Self::#variant_ident(#(#idents),*) }
                    }
                    VariantKind::Named => {
                        let names: Vec<&Ident> = variant
                            .fields
                            .iter()
                            .map(|f| f.ident.as_ref().unwrap())
                            .collect();
                        let idents = named_pattern_idents(&variant.fields);
                        quote! { Self::#variant_ident { #(#names: #idents),* } }
                    }
                };
                arms.push(quote! {
                    #pattern => {
                        ::ccineud_codec::Encoder::begin_enum(#encoder, #name_lit)?;
                        ::ccineud_codec::Encoder::variant(#encoder, #index, #variant_key)?;
                        #payload
                        ::ccineud_codec::Encoder::end_enum(#encoder)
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

fn effective_field(fields: &[FieldInfo]) -> syn::Result<&FieldInfo> {
    let mut active = fields.iter().filter(|field| !field.attrs.skip);
    let first = active
        .next()
        .ok_or_else(|| syn::Error::new(Span::call_site(), "transparent container has no field"))?;
    if active.next().is_some() {
        return Err(syn::Error::new(
            Span::call_site(),
            "transparent container has more than one field",
        ));
    }
    Ok(first)
}

fn encode_tuple_pattern_fields(
    fields: &[FieldInfo],
    encoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut ops = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        if field.attrs.skip {
            continue;
        }
        let value_ident = Ident::new(&format!("__value_{i}"), Span::call_site());
        ops.push(encode_one(
            field,
            quote! { #value_ident },
            encoder,
            ctx,
            names,
            ctx_ty,
        )?);
    }
    Ok(quote! { #(#ops)* })
}

fn encode_named_pattern_fields(
    fields: &[FieldInfo],
    encoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut ops = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        if !is_wire_field(field) {
            continue;
        }
        let value_ident = Ident::new(&format!("__value_{i}"), Span::call_site());
        let key = field.key.as_ref().unwrap();
        let encoded = encode_one(field, quote! { #value_ident }, encoder, ctx, names, ctx_ty)?;
        if let Some(spec) = &field.attrs.encode_when {
            let binding = &spec.binding;
            let expr = &spec.expr;
            ops.push(quote! {
                if {
                    let #binding = &mut *#ctx;
                    #expr
                } {
                    ::ccineud_codec::Encoder::field(#encoder, #key)?;
                    #encoded
                }
            });
        } else {
            ops.push(quote! {
                ::ccineud_codec::Encoder::field(#encoder, #key)?;
                #encoded
            });
        }
    }
    Ok(quote! { #(#ops)* })
}

fn encode_one(
    field: &FieldInfo,
    value: TokenStream2,
    encoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    if let Some(spec) = &field.attrs.encode_with {
        let binding = &spec.binding;
        let expr = &spec.expr;
        return Ok(quote! {
            {
                let #binding = &mut *#ctx;
                let encoder = &mut *#encoder;
                #expr?;
            }
        });
    }
    if let Some(spec) = &field.attrs.encode_ctx {
        let binding = &spec.binding;
        let expr = &spec.expr;
        let field_ctx = &names.field_ctx;
        Ok(quote! {
            {
                let #binding = &mut *#ctx;
                let #field_ctx = #expr;
                <#ty as ::ccineud_codec::Encode<_>>::encode(
                    #value,
                    #encoder,
                    #field_ctx,
                )?;
            }
        })
    } else {
        Ok(quote! {
            <#ty as ::ccineud_codec::Encode<#ctx_ty>>::encode(#value, #encoder, #ctx)?;
        })
    }
}

fn decode_body(
    model: &Model,
    names: &Names,
    ctx_ty: &TokenStream2,
    transparent: bool,
    check: Option<&Expr>,
) -> syn::Result<TokenStream2> {
    let name_lit = data_name(&model.ident);
    let decoder = &names.decoder;
    let ctx = &names.ctx;
    let value = &names.value;
    match model.kind {
        ModelKind::NamedStruct => {
            if transparent {
                let field = effective_field(&model.fields)?;
                let decoded = decode_transparent_one(field, decoder, ctx, names, ctx_ty)?;
                let var = Ident::new("__ccineud_transparent", Span::call_site());
                let mut fields = Vec::new();
                for item in &model.fields {
                    let ident = item.ident.as_ref().unwrap();
                    if std::ptr::eq(item, field) {
                        fields.push(quote! { #ident: #var });
                    } else {
                        let default = default_value(item, ctx, names);
                        fields.push(quote! { #ident: #default });
                    }
                }
                let finish = finish_tokens(value, check, &names.error);
                Ok(quote! {
                    let #var = #decoded;
                    let #value = Self { #(#fields),* };
                    #finish
                })
            } else if computed_fields(model).is_empty() {
                let mut ops = Vec::new();
                for field in &model.fields {
                    let ident = field.ident.as_ref().unwrap();
                    ops.push(decode_field_local(
                        field,
                        quote! { #ident },
                        decoder,
                        ctx,
                        names,
                        ctx_ty,
                    )?);
                }
                let fields: Vec<TokenStream2> = model
                    .fields
                    .iter()
                    .map(|field| {
                        let ident = field.ident.as_ref().unwrap();
                        quote! { #ident: #ident }
                    })
                    .collect();
                let finish = finish_tokens(value, check, &names.error);
                Ok(quote! {
                    ::ccineud_codec::Decoder::begin_struct(#decoder, #name_lit)?;
                    #(#ops)*
                    ::ccineud_codec::Decoder::end_struct(#decoder)?;
                    let #value = Self { #(#fields),* };
                    #finish
                })
            } else {
                let computed = computed_fields(model);
                if computed.iter().any(|field| {
                    field
                        .attrs
                        .computed
                        .as_ref()
                        .is_some_and(|spec| !spec.params.is_empty())
                }) {
                    return Err(syn::Error::new_spanned(
                        &model.ident,
                        "a type with `codec(computed)` bindings must implement `Decode` manually and call the shared finish method",
                    ));
                }
                let mut ops = Vec::new();
                let mut args = Vec::new();
                for field in &model.fields {
                    if field.attrs.computed.is_some() {
                        continue;
                    }
                    let ident = field.ident.as_ref().unwrap();
                    ops.push(decode_field_local(
                        field,
                        quote! { #ident },
                        decoder,
                        ctx,
                        names,
                        ctx_ty,
                    )?);
                    args.push(quote! { #ident });
                }
                let finish = finish_tokens(value, check, &names.error);
                Ok(quote! {
                    ::ccineud_codec::Decoder::begin_struct(#decoder, #name_lit)?;
                    #(#ops)*
                    ::ccineud_codec::Decoder::end_struct(#decoder)?;
                    let #value = Self::compute_fields(#(#args),*)
                        .map_err(::ccineud_codec::Error::invalid)?;
                    #finish
                })
            }
        }
        ModelKind::TupleSingle => {
            let field = effective_field(&model.fields)?;
            let field_var = Ident::new("__ccineud_transparent", Span::call_site());
            let decoded = decode_transparent_one(field, decoder, ctx, names, ctx_ty)?;
            let mut values = Vec::new();
            for item in &model.fields {
                if std::ptr::eq(item, field) {
                    values.push(quote! { #field_var });
                } else {
                    values.push(default_value(item, ctx, names));
                }
            }
            let finish = finish_tokens(value, check, &names.error);
            Ok(quote! {
                let #field_var = #decoded;
                let #value = Self(#(#values),*);
                #finish
            })
        }
        ModelKind::TupleMany => {
            if transparent {
                let field = effective_field(&model.fields)?;
                let field_var = Ident::new("__ccineud_transparent", Span::call_site());
                let decoded = decode_transparent_one(field, decoder, ctx, names, ctx_ty)?;
                let mut values = Vec::new();
                for item in &model.fields {
                    if std::ptr::eq(item, field) {
                        values.push(quote! { #field_var });
                    } else {
                        values.push(default_value(item, ctx, names));
                    }
                }
                let finish = finish_tokens(value, check, &names.error);
                return Ok(quote! {
                    let #field_var = #decoded;
                    let #value = Self(#(#values),*);
                    #finish
                });
            }
            let len = model.fields.iter().filter(|f| !f.attrs.skip).count();
            let len_var = &names.len;
            let mut ops = Vec::new();
            let mut position = 0usize;
            for field in &model.fields {
                let var = Ident::new(
                    &format!("__ccineud_field_{}", field.index),
                    Span::call_site(),
                );
                if !field.attrs.skip {
                    ops.push(decode_sequence_field_local(
                        field,
                        position,
                        quote! { #var },
                        decoder,
                        ctx,
                        names,
                        ctx_ty,
                        len_var,
                    )?);
                    position += 1;
                } else {
                    let value = default_value(field, ctx, names);
                    ops.push(quote! { let #var = #value; });
                }
            }
            let values: Vec<TokenStream2> = model
                .fields
                .iter()
                .map(|field| {
                    let var = Ident::new(
                        &format!("__ccineud_field_{}", field.index),
                        Span::call_site(),
                    );
                    quote! { #var }
                })
                .collect();
            let finish = finish_tokens(value, check, &names.error);
            Ok(quote! {
                let #len_var = ::ccineud_codec::Decoder::begin_seq(#decoder)?;
                if #len_var > #len {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                        ::std::format!(
                            "expected at most {} fields, found {}",
                            #len,
                            #len_var
                        ),
                    ));
                }
                #(#ops)*
                ::ccineud_codec::Decoder::end_seq(#decoder)?;
                let #value = Self(#(#values),*);
                #finish
            })
        }
        ModelKind::NamedEnum => {
            let mut arms = Vec::new();
            for variant in &model.variants {
                let key = &variant.key;
                let decode_arm = decode_variant_payload(variant, decoder, ctx, names, ctx_ty)?;
                let condition = quote! {
                    ::ccineud_codec::Decoder::variant(#decoder, #key)?.is_some()
                };
                arms.push((condition, decode_arm));
            }
            let finish = finish_tokens(value, check, &names.error);
            let mut chain = quote! {
                {
                    ::ccineud_codec::Decoder::end_enum(#decoder)?;
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                        ::std::format!("unknown variant of `{}`", #name_lit)
                    ));
                }
            };
            for (condition, decode_arm) in arms.into_iter().rev() {
                chain = quote! {
                    if #condition {
                        #decode_arm
                    } else {
                        #chain
                    }
                };
            }
            Ok(quote! {
                ::ccineud_codec::Decoder::begin_enum(#decoder, #name_lit)?;
                let #value = {
                    #chain
                };
                #finish
            })
        }
    }
}

fn decode_variant_payload(
    variant: &VariantInfo,
    decoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    if let VariantKind::Named = variant.kind {
        let record_name = data_name(&variant.ident);
        let mut ops = Vec::new();
        for field in &variant.fields {
            let ident = field.ident.as_ref().unwrap();
            ops.push(decode_field_local(
                field,
                quote! { #ident },
                decoder,
                ctx,
                names,
                ctx_ty,
            )?);
        }
        let fields: Vec<TokenStream2> = variant
            .fields
            .iter()
            .map(|field| {
                let ident = field.ident.as_ref().unwrap();
                quote! { #ident: #ident }
            })
            .collect();
        let variant_ident = &variant.ident;
        Ok(quote! {
            ::ccineud_codec::Decoder::begin_struct(#decoder, #record_name)?;
            #(#ops)*
            ::ccineud_codec::Decoder::end_struct(#decoder)?;
            ::ccineud_codec::Decoder::end_enum(#decoder)?;
            Self::#variant_ident { #(#fields),* }
        })
    } else {
        let variant_ident = &variant.ident;
        let payload = match variant.kind {
            VariantKind::Unit => {
                return Ok(quote! {
                    ::ccineud_codec::Decoder::end_enum(#decoder)?;
                    Self::#variant_ident
                });
            }
            VariantKind::EmptyTuple => {
                return Ok(quote! {
                    ::ccineud_codec::Decoder::end_enum(#decoder)?;
                    Self::#variant_ident()
                });
            }
            VariantKind::TupleSingle => {
                let field = &variant.fields[0];
                if field.attrs.skip {
                    let default = default_value(field, ctx, names);
                    quote! {
                        let __ccineud_transparent = #default;
                    }
                } else {
                    let decoded = decode_one(field, decoder, ctx, names, ctx_ty)?;
                    quote! { let __ccineud_transparent = #decoded; }
                }
            }
            VariantKind::TupleMany => {
                let len = variant.fields.iter().filter(|f| !f.attrs.skip).count();
                let len_var = &names.len;
                let mut ops = Vec::new();
                let mut position = 0usize;
                for field in &variant.fields {
                    let var = Ident::new(
                        &format!("__ccineud_field_{}", field.index),
                        Span::call_site(),
                    );
                    if field.attrs.skip {
                        let value = default_value(field, ctx, names);
                        ops.push(quote! { let #var = #value; });
                    } else {
                        ops.push(decode_sequence_field_local(
                            field,
                            position,
                            quote! { #var },
                            decoder,
                            ctx,
                            names,
                            ctx_ty,
                            len_var,
                        )?);
                        position += 1;
                    }
                }
                quote! {
                    let #len_var = ::ccineud_codec::Decoder::begin_seq(#decoder)?;
                    if #len_var > #len {
                        return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                            ::std::format!(
                                "expected at most {} fields, found {}",
                                #len,
                                #len_var
                            ),
                        ));
                    }
                    #(#ops)*
                    ::ccineud_codec::Decoder::end_seq(#decoder)?;
                }
            }
            VariantKind::Named => unreachable!(),
        };
        let constructor = match variant.kind {
            VariantKind::TupleSingle => quote! { Self::#variant_ident(__ccineud_transparent) },
            VariantKind::TupleMany => {
                let values: Vec<TokenStream2> = variant
                    .fields
                    .iter()
                    .map(|field| {
                        let var = Ident::new(
                            &format!("__ccineud_field_{}", field.index),
                            Span::call_site(),
                        );
                        quote! { #var }
                    })
                    .collect();
                quote! { Self::#variant_ident(#(#values),*) }
            }
            VariantKind::Unit | VariantKind::EmptyTuple | VariantKind::Named => unreachable!(),
        };
        Ok(quote! {
            #payload
            ::ccineud_codec::Decoder::end_enum(#decoder)?;
            #constructor
        })
    }
}

fn decode_field_local(
    field: &FieldInfo,
    var: TokenStream2,
    decoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    if field.attrs.skip {
        let value = default_value(field, ctx, names);
        return Ok(quote! { let #var = #value; });
    }
    let key = field.key.as_ref().unwrap();
    let present = decode_one(field, decoder, ctx, names, ctx_ty)?;
    let missing = missing_tokens(field, &key.value(), ctx, names);
    if let Some(spec) = &field.attrs.decode_when {
        let binding = &spec.binding;
        let expr = &spec.expr;
        Ok(quote! {
            let #var = if {
                let #binding = &mut *#ctx;
                #expr
            } && ::ccineud_codec::Decoder::field(#decoder, #key)? {
                #present
            } else {
                #missing
            };
        })
    } else {
        Ok(quote! {
            let #var = if ::ccineud_codec::Decoder::field(#decoder, #key)? {
                #present
            } else {
                #missing
            };
        })
    }
}

fn decode_sequence_field_local(
    field: &FieldInfo,
    position: usize,
    var: TokenStream2,
    decoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
    len_var: &Ident,
) -> syn::Result<TokenStream2> {
    if field.attrs.skip {
        let value = default_value(field, ctx, names);
        return Ok(quote! { let #var = #value; });
    }
    let present = decode_one(field, decoder, ctx, names, ctx_ty)?;
    let missing = missing_tokens(field, &position.to_string(), ctx, names);
    Ok(quote! {
        let #var = if #position < #len_var {
            #present
        } else {
            #missing
        };
    })
}

fn missing_tokens(field: &FieldInfo, position: &str, ctx: &Ident, _names: &Names) -> TokenStream2 {
    match &field.attrs.default {
        Some(default) => default_tokens(field, default, ctx),
        None => {
            let message = format!("missing field `{position}`");
            quote! {
                return ::core::result::Result::Err(::ccineud_codec::Error::invalid(#message))
            }
        }
    }
}

fn default_value(field: &FieldInfo, ctx: &Ident, _names: &Names) -> TokenStream2 {
    match &field.attrs.default {
        Some(default) => default_tokens(field, default, ctx),
        None => quote! { ::core::default::Default::default() },
    }
}

fn default_tokens(field: &FieldInfo, default: &Expr, ctx: &Ident) -> TokenStream2 {
    let binding = field
        .attrs
        .decode_when
        .as_ref()
        .map(|spec| &spec.binding)
        .or_else(|| field.attrs.decode_ctx.as_ref().map(|spec| &spec.binding));
    if let Some(binding) = binding {
        quote! {
            {
                let #binding = &mut *#ctx;
                #default
            }
        }
    } else {
        quote! { { #default } }
    }
}

/// Decodes the single effective field of a transparent container. The outer
/// value frame is consumed directly by the field type, so this must call the
/// `Decode` trait directly instead of going through `Decoder::decode`.
fn decode_transparent_one(
    field: &FieldInfo,
    decoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    if let Some(spec) = &field.attrs.decode_ctx {
        let binding = &spec.binding;
        let expr = &spec.expr;
        let field_ctx = &names.field_ctx;
        Ok(quote! {
            {
                let #binding = &mut *#ctx;
                let #field_ctx = #expr;
                <#ty as ::ccineud_codec::Decode<_>>::decode(
                    #decoder,
                    #field_ctx,
                )?
            }
        })
    } else {
        Ok(quote! {
            <#ty as ::ccineud_codec::Decode<#ctx_ty>>::decode(
                #decoder,
                #ctx,
            )?
        })
    }
}

fn decode_one(
    field: &FieldInfo,
    decoder: &Ident,
    ctx: &Ident,
    names: &Names,
    ctx_ty: &TokenStream2,
) -> syn::Result<TokenStream2> {
    let ty = &field.ty;
    let decoder_ty = &names.decoder_ty;
    if let Some(spec) = &field.attrs.decode_with {
        let binding = &spec.binding;
        let expr = &spec.expr;
        return Ok(quote! {
            {
                let #binding = &mut *#ctx;
                let decoder = &mut *#decoder;
                (#expr)?
            }
        });
    }
    if let Some(spec) = &field.attrs.decode_ctx {
        let binding = &spec.binding;
        let expr = &spec.expr;
        let field_ctx = &names.field_ctx;
        Ok(quote! {
            {
                let #binding = &mut *#ctx;
                let #field_ctx = #expr;
                <#decoder_ty as ::ccineud_codec::Decoder>::decode::<#ty, _>(
                    #decoder,
                    #field_ctx,
                )?
            }
        })
    } else {
        Ok(quote! {
            <#decoder_ty as ::ccineud_codec::Decoder>::decode::<#ty, #ctx_ty>(
                #decoder,
                #ctx,
            )?
        })
    }
}

fn finish_tokens(value: &Ident, check: Option<&Expr>, error: &Ident) -> TokenStream2 {
    match check {
        Some(expr) => {
            let tokens = replace_self(expr.to_token_stream(), value);
            quote! {
                if let ::core::result::Result::Err(#error) = #tokens {
                    return ::core::result::Result::Err(::ccineud_codec::Error::invalid(
                        ::std::string::ToString::to_string(&#error)
                    ));
                }
                ::core::result::Result::Ok(#value)
            }
        }
        None => quote! { ::core::result::Result::Ok(#value) },
    }
}

fn replace_self(tokens: TokenStream2, replacement: &Ident) -> TokenStream2 {
    let mut out = TokenStream2::new();
    for tree in tokens {
        match tree {
            TokenTree::Ident(ident) if ident.to_string() == "self" => {
                out.extend(quote! { #replacement });
            }
            TokenTree::Group(group) => {
                let mut replaced =
                    Group::new(group.delimiter(), replace_self(group.stream(), replacement));
                replaced.set_span(group.span());
                out.extend(TokenStream2::from(TokenTree::Group(replaced)));
            }
            other => out.extend(TokenStream2::from(other)),
        }
    }
    out
}

fn named_pattern_idents(fields: &[FieldInfo]) -> Vec<TokenStream2> {
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            if field.attrs.skip {
                quote! { _ }
            } else {
                let ident = Ident::new(&format!("__value_{i}"), Span::call_site());
                quote! { #ident }
            }
        })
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

fn collect_idents(tokens: TokenStream2, used: &mut HashSet<String>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let mut index = 0;
    while index < trees.len() {
        match &trees[index] {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                // Skip an attribute: `#` followed by its bracketed group.
                index += 2;
            }
            TokenTree::Ident(ident) => {
                used.insert(ident.to_string());
                index += 1;
            }
            TokenTree::Group(group) => {
                collect_idents(group.stream(), used);
                index += 1;
            }
            TokenTree::Punct(_) | TokenTree::Literal(_) => {
                index += 1;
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
