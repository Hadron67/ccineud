//! `#[derive(Load)]` for `ccineud_resources::loader::Load`.
//!
//! The macro only forwards fields to the loader: named fields are read from a
//! mapping, tuple structs from a sequence (a single field directly), and enum
//! variants from a string for unit variants or a single-key mapping for payload
//! variants. Keys are the Rust field names and the snake_case variant names.
//! There are no rename, skip or default attributes; types that need such rules
//! implement `Load` by hand.
//!
//! Unit structs and empty tuple structs are rejected at compile time. A named
//! struct with no fields and a named payload variant with no fields expect an
//! empty mapping. A tuple enum variant with no fields is a unit variant.

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, ToTokens};
use syn::{
    Data, DataEnum, DataStruct, DeriveInput, Fields, FieldsNamed, FieldsUnnamed, GenericParam,
    Generics, Ident, LitStr, Type, WherePredicate,
};

struct NamedField {
    ident: Ident,
    key: LitStr,
    ty: Type,
}

#[proc_macro_derive(Load)]
pub fn derive_load(input: TokenStream) -> TokenStream {
    let input = match syn::parse::<DeriveInput>(input) {
        Ok(input) => input,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand(input: DeriveInput) -> syn::Result<TokenStream2> {
    let DeriveInput {
        ident,
        generics,
        data,
        ..
    } = input;
    let field_types = collect_field_types(&data)?;
    let ctx = context_ident(&ident, &generics, &field_types);

    let mut impl_source = generics.clone();
    impl_source
        .params
        .push(GenericParam::Type(syn::parse_quote! { #ctx }));
    {
        let predicate: WherePredicate = syn::parse_quote! { #ctx: ?Sized };
        impl_source.make_where_clause().predicates.push(predicate);
    }
    for ty in &field_types {
        let predicate: WherePredicate =
            syn::parse_quote! { #ty: ::ccineud_resources::loader::Load<#ctx> };
        impl_source.make_where_clause().predicates.push(predicate);
    }
    let (_, ty_generics, _) = generics.split_for_impl();
    let (impl_generics, _, where_clause) = impl_source.split_for_impl();

    let body = match &data {
        Data::Struct(data_struct) => struct_body(data_struct, &ident, &ctx)?,
        Data::Enum(data_enum) => enum_body(data_enum, &ctx)?,
        Data::Union(data_union) => {
            return Err(syn::Error::new_spanned(
                &data_union.union_token,
                "`#[derive(Load)]` does not support unions; implement `Load` manually",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics ::ccineud_resources::loader::Load<#ctx> for #ident #ty_generics #where_clause {
            fn load(
                node: ::ccineud_resources::loader::NodeId,
                loader: &mut ::ccineud_resources::loader::Loader,
                ctx: &mut #ctx,
            ) -> ::core::result::Result<Self, ::ccineud_resources::error::PackError> {
                #body
            }
        }
    })
}

fn collect_field_types(data: &Data) -> syn::Result<Vec<Type>> {
    let mut types = Vec::new();
    let mut seen = HashSet::new();
    match data {
        Data::Struct(data_struct) => collect_fields(&data_struct.fields, &mut types, &mut seen),
        Data::Enum(data_enum) => {
            for variant in data_enum.variants.iter() {
                collect_fields(&variant.fields, &mut types, &mut seen);
            }
        }
        Data::Union(_) => {
            // Rejected by `expand` after collecting; the union's fields are not
            // used for bounds.
        }
    }
    Ok(types)
}

fn collect_fields(fields: &Fields, types: &mut Vec<Type>, seen: &mut HashSet<String>) {
    for field in fields.iter() {
        let ty = &field.ty;
        let key = ty.to_token_stream().to_string();
        if seen.insert(key) {
            types.push(ty.clone());
        }
    }
}

/// Picks the name of the generated context generic parameter. `C` is used when
/// the type generics and field types do not mention it; otherwise a fresh
/// underscore-prefixed name avoids shadowing a type the user referred to.
fn context_ident(ident: &Ident, generics: &Generics, field_types: &[Type]) -> Ident {
    let mut used = HashSet::new();
    collect_idents(quote!(#ident), &mut used);
    collect_idents(quote!(#generics), &mut used);
    for ty in field_types {
        collect_idents(quote!(#ty), &mut used);
    }
    let mut name = String::from("C");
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

fn struct_body(data: &DataStruct, ident: &Ident, ctx: &Ident) -> syn::Result<TokenStream2> {
    let node = quote!(node);
    match &data.fields {
        Fields::Named(named) => {
            let fields = named_fields(named)?;
            let (setup, assignments) = named_setup(&fields, &node, ctx);
            let inits = assignments
                .iter()
                .map(|(field, value)| quote! { #field: #value });
            Ok(quote! {
                #setup
                ::core::result::Result::Ok(Self { #(#inits),* })
            })
        }
        Fields::Unnamed(unnamed) => {
            let types = unnamed_types(unnamed);
            if types.is_empty() {
                return Err(syn::Error::new_spanned(
                    ident,
                    "`#[derive(Load)]` does not support empty tuple structs; implement `Load` manually",
                ));
            }
            let (setup, values) = tuple_setup(&types, &node, ctx);
            Ok(quote! {
                #setup
                ::core::result::Result::Ok(Self(#(#values),*))
            })
        }
        Fields::Unit => Err(syn::Error::new_spanned(
            ident,
            "`#[derive(Load)]` does not support unit structs; implement `Load` manually",
        )),
    }
}

fn enum_body(data: &DataEnum, ctx: &Ident) -> syn::Result<TokenStream2> {
    let mut unit_arms = Vec::new();
    let mut payload_arms = Vec::new();
    for variant in data.variants.iter() {
        let variant_ident = &variant.ident;
        let key = variant_key(variant_ident);
        match &variant.fields {
            Fields::Unit => unit_arms.push(quote! {
                #key => ::core::result::Result::Ok(Self::#variant_ident),
            }),
            Fields::Named(named) => {
                let fields = named_fields(named)?;
                let payload = quote!(__ccineud_payload_node);
                let (setup, assignments) = named_setup(&fields, &payload, ctx);
                let inits = assignments
                    .iter()
                    .map(|(field, value)| quote! { #field: #value });
                payload_arms.push(quote! {
                    #key => {
                        #setup
                        ::core::result::Result::Ok(Self::#variant_ident { #(#inits),* })
                    }
                });
            }
            Fields::Unnamed(unnamed) if unnamed.unnamed.is_empty() => unit_arms.push(quote! {
                #key => ::core::result::Result::Ok(Self::#variant_ident()),
            }),
            Fields::Unnamed(unnamed) => {
                let types = unnamed_types(unnamed);
                let payload = quote!(__ccineud_payload_node);
                let (setup, values) = tuple_setup(&types, &payload, ctx);
                payload_arms.push(quote! {
                    #key => {
                        #setup
                        ::core::result::Result::Ok(Self::#variant_ident(#(#values),*))
                    }
                });
            }
        }
    }

    Ok(quote! {
        if loader.is_scalar(node)? {
            let __ccineud_name = loader.string(node)?;
            match __ccineud_name.as_str() {
                #(#unit_arms)*
                _ => ::core::result::Result::Err(loader.error(
                    node,
                    ::std::format!("unknown variant `{}`", __ccineud_name),
                )),
            }
        } else if loader.is_mapping(node)? {
            let mut __ccineud_entries = loader.mapping(node)?;
            if __ccineud_entries.len() != 1 {
                return ::core::result::Result::Err(loader.error(
                    node,
                    ::std::format!(
                        "expected a single-key mapping for an enum variant, found {} keys",
                        __ccineud_entries.len(),
                    ),
                ));
            }
            let (__ccineud_key, __ccineud_payload_node) = match __ccineud_entries.pop() {
                ::core::option::Option::Some(__ccineud_entry) => __ccineud_entry,
                ::core::option::Option::None => {
                    return ::core::result::Result::Err(loader.error(
                        node,
                        "expected a single-key mapping for an enum variant",
                    ));
                }
            };
            match __ccineud_key.as_ref() {
                #(#payload_arms)*
                _ => ::core::result::Result::Err(loader.error(
                    node,
                    ::std::format!("unknown variant `{}`", __ccineud_key),
                )),
            }
        } else {
            ::core::result::Result::Err(loader.error(
                node,
                "expected a string or a mapping for an enum variant",
            ))
        }
    })
}

fn named_fields(fields: &FieldsNamed) -> syn::Result<Vec<NamedField>> {
    let mut result = Vec::new();
    for field in fields.named.iter() {
        let ident = match &field.ident {
            Some(ident) => ident.clone(),
            None => {
                return Err(syn::Error::new_spanned(
                    field,
                    "named field without an identifier",
                ));
            }
        };
        result.push(NamedField {
            key: field_key(&ident),
            ident,
            ty: field.ty.clone(),
        });
    }
    Ok(result)
}

fn unnamed_types(fields: &FieldsUnnamed) -> Vec<Type> {
    fields
        .unnamed
        .iter()
        .map(|field| field.ty.clone())
        .collect()
}

/// Reads a mapping at `node` into local variables, one per named field, and
/// returns the tokens that perform the read plus the field/value pairs to build
/// the value from.
fn named_setup(
    fields: &[NamedField],
    node: &TokenStream2,
    ctx: &Ident,
) -> (TokenStream2, Vec<(Ident, Ident)>) {
    let mut declarations = Vec::new();
    let mut arms = Vec::new();
    let mut bindings = Vec::new();
    let mut assignments = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let ty = &field.ty;
        let key = &field.key;
        let slot = Ident::new(&format!("__ccineud_field_{index}"), Span::call_site());
        let value = Ident::new(&format!("__ccineud_value_{index}"), Span::call_site());
        declarations.push(quote! {
            let mut #slot: ::core::option::Option<#ty> = ::core::option::Option::None;
        });
        arms.push(quote! {
            #key => {
                if #slot.is_some() {
                    return ::core::result::Result::Err(loader.error(
                        __ccineud_value_node,
                        ::std::format!("duplicate field `{}`", __ccineud_key),
                    ));
                }
                #slot = ::core::option::Option::Some(
                    loader.load::<#ty, #ctx>(__ccineud_value_node, ctx)?,
                );
            }
        });
        bindings.push(quote! {
            let #value = match #slot {
                ::core::option::Option::Some(__ccineud_loaded) => __ccineud_loaded,
                ::core::option::Option::None => {
                    <#ty as ::ccineud_resources::loader::Load<#ctx>>::load_missing(loader, ctx, #key)
                        .map_err(|__ccineud_error| loader.locate(#node, __ccineud_error))?
                }
            };
        });
        assignments.push((field.ident.clone(), value));
    }
    let setup = quote! {
        #(#declarations)*
        for (__ccineud_key, __ccineud_value_node) in loader.mapping(#node)? {
            match __ccineud_key.as_ref() {
                #(#arms)*
                _ => {
                    return ::core::result::Result::Err(loader.error(
                        __ccineud_value_node,
                        ::std::format!("unknown field `{}`", __ccineud_key),
                    ));
                }
            }
        }
        #(#bindings)*
    };
    (setup, assignments)
}

/// Reads the fields of a tuple struct or tuple variant at `node` into local
/// variables. A single field is read directly from `node`; two or more fields
/// are read from a sequence with an exact length.
fn tuple_setup(fields: &[Type], node: &TokenStream2, ctx: &Ident) -> (TokenStream2, Vec<Ident>) {
    let count = fields.len();
    if count == 1 {
        let ty = &fields[0];
        let value = Ident::new("__ccineud_value_0", Span::call_site());
        let setup = quote! {
            let #value = loader.load::<#ty, #ctx>(#node, ctx)?;
        };
        return (setup, vec![value]);
    }

    let mut parts = Vec::new();
    let mut values = Vec::new();
    parts.push(quote! {
        let __ccineud_items = loader.sequence(#node)?;
        if __ccineud_items.len() != #count {
            return ::core::result::Result::Err(loader.error(
                #node,
                ::std::format!(
                    "expected {} fields, found {}",
                    #count,
                    __ccineud_items.len(),
                ),
            ));
        }
        let mut __ccineud_items = __ccineud_items.into_iter();
    });
    for (index, ty) in fields.iter().enumerate() {
        let item = Ident::new(&format!("__ccineud_item_{index}"), Span::call_site());
        let value = Ident::new(&format!("__ccineud_value_{index}"), Span::call_site());
        parts.push(quote! {
            let #item = match __ccineud_items.next() {
                ::core::option::Option::Some(#item) => #item,
                ::core::option::Option::None => {
                    return ::core::result::Result::Err(loader.error(
                        #node,
                        ::std::format!("expected {} fields", #count),
                    ));
                }
            };
            let #value = loader.load::<#ty, #ctx>(#item, ctx)?;
        });
        values.push(value);
    }
    (quote! { #(#parts)* }, values)
}

/// The YAML key of a field is its Rust name without the raw-identifier prefix.
fn field_key(ident: &Ident) -> LitStr {
    let name = ident.to_string();
    let name = name.strip_prefix("r#").unwrap_or(&name);
    LitStr::new(name, ident.span())
}

/// The YAML key of an enum variant is its snake_case name without the
/// raw-identifier prefix.
fn variant_key(ident: &Ident) -> LitStr {
    let name = ident.to_string();
    let name = name.strip_prefix("r#").unwrap_or(&name);
    LitStr::new(&snake_case(name), ident.span())
}

/// Converts a variant name to snake_case: underscores are inserted before an
/// uppercase letter that follows a lowercase letter or digit, and between an
/// uppercase letter and a following lowercase letter after another uppercase
/// letter (`HTTPStatus` becomes `http_status`).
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
