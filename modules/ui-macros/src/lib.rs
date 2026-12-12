//! `#[derive(Widget)]`: the compile-time part of the static widget tree.
//!
//! The macro reads `#[ui(...)]` on the type and its fields and generates the
//! base `ccineud_ui` trait implementations plus the event dispatch for the
//! application context declared with `#[ui(ctx = T)]`. It does not add fields:
//! layout state stays in the declared leaves and containers.
//!
//! Attribute grammar (derive helpers are single-segment attributes, so the
//! field forms live inside the single `#[ui(...)]` helper):
//!
//! * `#[ui(ctx = T)]`, `#[ui(layout = row | column | stack)]`,
//!   `#[ui(gap = N)]`, `#[ui(on_click_background = Self::handler)]` on the type;
//! * `#[ui(widget)]`, `#[ui(layout)]`, `#[ui(on_click = Self::handler)]`,
//!   `#[ui(on_click = Self::handler, no_child)]`,
//!   `#[ui(on_click = Self::handler, path = children[..])]`, and
//!   `#[ui(on_input = Self::handler)]` on a field.
//!
//! `path` is a `on_click` modifier. It names a slice-like child collection by
//! field path; `[..]` binds the index of the clicked child. The handler then
//! takes that index between `ctx` and `event`. `on_click` and `clear_focus` are
//! generated here; the remaining dispatch bodies are filled in when the widget
//! tree is implemented.

#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{
    parse_macro_input, parse_quote, Data, DeriveInput, ExprPath, Fields, Generics, Ident, LitFloat,
    Member, Type, WherePredicate,
};

/// Derives the widget traits for a struct or enum.
#[proc_macro_derive(Widget, attributes(ui))]
pub fn derive_widget(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let spec = parse_spec(input)?;
    let ctx = &spec.ctx;
    let types = spec.field_types();

    let name = &input.ident;

    let measure_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(::ccineud_ui::widget::Measure),
    );
    let layout_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(::ccineud_ui::widget::Layout),
    );
    let render_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(::ccineud_ui::widget::Render),
    );
    let hit_test_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(::ccineud_ui::widget::HitTest),
    );
    let focus_generics =
        bounded_generics(&input.generics, &types, quote!(::ccineud_ui::widget::Focus));
    let click_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(
            ::ccineud_ui::input::Click<#ctx>
                + ::ccineud_ui::widget::HitTest
                + ::ccineud_ui::widget::Focus
        ),
    );
    let input_generics = bounded_generics(
        &input.generics,
        &types,
        quote!(::ccineud_ui::input::Input<#ctx>),
    );

    let (measure_impl, measure_ty, measure_where) = measure_generics.split_for_impl();
    let (layout_impl, layout_ty, layout_where) = layout_generics.split_for_impl();
    let (render_impl, render_ty, render_where) = render_generics.split_for_impl();
    let (hit_impl, hit_ty, hit_where) = hit_test_generics.split_for_impl();
    let (focus_impl, focus_ty, focus_where) = focus_generics.split_for_impl();
    let (click_impl, click_ty, click_where) = click_generics.split_for_impl();
    let (input_impl, input_ty, input_where) = input_generics.split_for_impl();

    let uses_events = spec.uses_events();
    let ctx_ident = if uses_events {
        format_ident!("ctx")
    } else {
        format_ident!("_ctx")
    };
    let event_ident = if uses_events {
        format_ident!("event")
    } else {
        format_ident!("_event")
    };

    let click_body = spec.click_body(&ctx_ident, &event_ident);
    let clear_focus_body = spec.clear_focus_body();

    Ok(quote! {
        impl #measure_impl ::ccineud_ui::widget::Measure for #name #measure_ty #measure_where {
            fn measure(&self, _cx: &mut ::ccineud_ui::widget::MeasureCtx<'_>) -> ::ccineud_ui::paint::Size {
                todo!()
            }
        }

        impl #layout_impl ::ccineud_ui::widget::Layout for #name #layout_ty #layout_where {
            fn layout(&mut self, _rect: ::ccineud_ui::__private::Rect, _cx: &mut ::ccineud_ui::widget::LayoutCtx) {
                todo!()
            }
        }

        impl #render_impl ::ccineud_ui::widget::Render for #name #render_ty #render_where {
            fn render(&self, _cx: &mut ::ccineud_ui::widget::RenderCtx<'_>) {
                todo!()
            }
        }

        impl #hit_impl ::ccineud_ui::widget::HitTest for #name #hit_ty #hit_where {
            fn hit_test(&self, _pos: ::ccineud_ui::__private::Vec2<f32>) -> bool {
                todo!()
            }
        }

        impl #focus_impl ::ccineud_ui::widget::Focus for #name #focus_ty #focus_where {
            fn clear_focus(&mut self) {
                use ::ccineud_ui::widget::Focus as _;
                #clear_focus_body
            }

            fn is_focused(&self) -> bool {
                todo!()
            }
        }

        impl #click_impl ::ccineud_ui::input::Click<#ctx> for #name #click_ty #click_where {
            fn on_click(&mut self, #ctx_ident: &mut #ctx, #event_ident: &::ccineud_ui::input::ClickEvent) {
                use ::ccineud_ui::input::Click as _;
                use ::ccineud_ui::widget::Focus as _;
                use ::ccineud_ui::widget::HitTest as _;
                #click_body
            }
        }

        impl #input_impl ::ccineud_ui::input::Input<#ctx> for #name #input_ty #input_where {
            fn on_input(&mut self, _ctx: &mut #ctx, _event: &::ccineud_ui::input::InputEvent) {
                todo!()
            }
        }
    })
}

fn bounded_generics(
    generics: &Generics,
    fields: &[Type],
    bound: proc_macro2::TokenStream,
) -> Generics {
    let mut generics = generics.clone();
    if fields.is_empty() {
        return generics;
    }
    let where_clause = generics.make_where_clause();
    for field in fields {
        let predicate: WherePredicate = parse_quote!(#field: #bound);
        where_clause.predicates.push(predicate);
    }
    generics
}

struct WidgetSpec {
    ctx: Type,
    background: Option<ExprPath>,
    shape: Shape,
}

enum Shape {
    Struct(Vec<FieldSpec>),
    Enum(Vec<VariantSpec>),
}

struct VariantSpec {
    ident: Ident,
    kind: VariantKind,
}

enum VariantKind {
    Unit,
    Tuple(Vec<FieldSpec>),
    Struct(Vec<FieldSpec>),
}

struct FieldSpec {
    member: Member,
    ty: Type,
    click: Option<ClickSpec>,
}

struct ClickSpec {
    method: ExprPath,
    path: Option<IndexPath>,
    no_child: bool,
}

struct IndexPath {
    prefix: Vec<Ident>,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum FieldOwner {
    Struct,
    TupleVariant,
    StructVariant,
}

fn parse_spec(input: &DeriveInput) -> syn::Result<WidgetSpec> {
    let mut ctx = None;
    let mut background = None;
    for attribute in input.attrs.iter().filter(|attr| attr.path().is_ident("ui")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("ctx") {
                ctx = Some(meta.value()?.parse::<Type>()?);
            } else if meta.path.is_ident("layout") {
                let _: Ident = meta.value()?.parse()?;
            } else if meta.path.is_ident("gap") {
                let _: LitFloat = meta.value()?.parse()?;
            } else if meta.path.is_ident("on_click_background") {
                background = Some(meta.value()?.parse::<ExprPath>()?);
            } else {
                return Err(meta.error("unknown `ui` attribute on the type"));
            }
            Ok(())
        })?;
    }
    let ctx =
        ctx.ok_or_else(|| syn::Error::new_spanned(&input.ident, "missing `#[ui(ctx = T)]`"))?;
    let shape = parse_shape(input)?;
    if background.is_some() && matches!(shape, Shape::Enum(_)) {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`on_click_background` is only supported on structs",
        ));
    }
    Ok(WidgetSpec {
        ctx,
        background,
        shape,
    })
}

fn parse_shape(input: &DeriveInput) -> syn::Result<Shape> {
    match &input.data {
        Data::Struct(data) => Ok(Shape::Struct(parse_fields(
            &data.fields,
            FieldOwner::Struct,
        )?)),
        Data::Enum(data) => {
            let mut variants = Vec::with_capacity(data.variants.len());
            for variant in &data.variants {
                variants.push(VariantSpec {
                    ident: variant.ident.clone(),
                    kind: parse_variant(&variant.fields)?,
                });
            }
            Ok(Shape::Enum(variants))
        }
        Data::Union(_) => Err(syn::Error::new_spanned(
            &input.ident,
            "`Widget` cannot be derived for a union",
        )),
    }
}

fn parse_variant(fields: &Fields) -> syn::Result<VariantKind> {
    match fields {
        Fields::Unit => Ok(VariantKind::Unit),
        Fields::Unnamed(_) => Ok(VariantKind::Tuple(parse_fields(
            fields,
            FieldOwner::TupleVariant,
        )?)),
        Fields::Named(_) => Ok(VariantKind::Struct(parse_fields(
            fields,
            FieldOwner::StructVariant,
        )?)),
    }
}

fn parse_fields(fields: &Fields, owner: FieldOwner) -> syn::Result<Vec<FieldSpec>> {
    let mut out = Vec::new();
    for (position, field) in fields.iter().enumerate() {
        let member = match &field.ident {
            Some(ident) => Member::Named(ident.clone()),
            None => Member::Unnamed(syn::Index::from(position)),
        };
        let mut widget = false;
        let mut click = None;
        let mut path = None;
        let mut no_child = false;
        let mut input = false;
        for attribute in field.attrs.iter().filter(|attr| attr.path().is_ident("ui")) {
            attribute.parse_nested_meta(|meta| {
                if meta.path.is_ident("widget") {
                    widget = true;
                } else if meta.path.is_ident("layout") {
                } else if meta.path.is_ident("on_click") {
                    click = Some(meta.value()?.parse::<ExprPath>()?);
                    widget = true;
                } else if meta.path.is_ident("path") {
                    path = Some(meta.value()?.parse::<IndexPath>()?);
                } else if meta.path.is_ident("no_child") {
                    no_child = true;
                } else if meta.path.is_ident("on_input") {
                    let _: ExprPath = meta.value()?.parse()?;
                    input = true;
                    widget = true;
                } else {
                    return Err(meta.error("unknown `ui` attribute on a field"));
                }
                Ok(())
            })?;
        }
        if owner != FieldOwner::Struct && (click.is_some() || path.is_some() || no_child || input) {
            return Err(syn::Error::new_spanned(
                field,
                "handlers are not supported on enum variant fields",
            ));
        }
        if path.is_some() && click.is_none() {
            return Err(syn::Error::new_spanned(field, "`path` requires `on_click`"));
        }
        if no_child && click.is_none() {
            return Err(syn::Error::new_spanned(
                field,
                "`no_child` requires `on_click`",
            ));
        }
        let click = click.map(|method| ClickSpec {
            method,
            path,
            no_child,
        });
        let include = match owner {
            FieldOwner::Struct | FieldOwner::StructVariant => widget,
            FieldOwner::TupleVariant => true,
        };
        if include {
            out.push(FieldSpec {
                member,
                ty: field.ty.clone(),
                click,
            });
        }
    }
    Ok(out)
}

impl WidgetSpec {
    fn field_types(&self) -> Vec<Type> {
        let mut out = Vec::new();
        match &self.shape {
            Shape::Struct(fields) => {
                out.extend(fields.iter().map(|field| field.ty.clone()));
            }
            Shape::Enum(variants) => {
                for variant in variants {
                    match &variant.kind {
                        VariantKind::Unit => {}
                        VariantKind::Tuple(fields) | VariantKind::Struct(fields) => {
                            out.extend(fields.iter().map(|field| field.ty.clone()));
                        }
                    }
                }
            }
        }
        out
    }

    fn uses_events(&self) -> bool {
        !self.field_types().is_empty() || self.background.is_some()
    }

    fn click_body(&self, ctx: &Ident, event: &Ident) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let checks = fields
                    .iter()
                    .rev()
                    .map(|field| field.click_check(ctx, event))
                    .collect::<Vec<_>>();
                let background = match &self.background {
                    Some(handler) => quote!(#handler(self, #ctx, #event);),
                    None => quote!(),
                };
                quote! {
                    self.clear_focus();
                    #(#checks)*
                    #background
                }
            }
            Shape::Enum(variants) => {
                let arms = variants
                    .iter()
                    .map(|variant| variant.click_arm(ctx, event))
                    .collect::<Vec<_>>();
                quote! {
                    self.clear_focus();
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn clear_focus_body(&self) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let calls = fields.iter().map(|field| {
                    let member = &field.member;
                    quote!(self.#member.clear_focus();)
                });
                quote! {
                    #(#calls)*
                }
            }
            Shape::Enum(variants) => {
                let arms = variants
                    .iter()
                    .map(|variant| variant.clear_focus_arm())
                    .collect::<Vec<_>>();
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }
}

impl FieldSpec {
    fn click_check(&self, ctx: &Ident, event: &Ident) -> proc_macro2::TokenStream {
        let member = &self.member;
        let Some(click) = &self.click else {
            return quote! {
                if self.#member.hit_test(#event.position) {
                    self.#member.on_click(#ctx, #event);
                    return;
                }
            };
        };
        let method = &click.method;
        let target = if click.no_child {
            quote!()
        } else {
            quote!(self.#member.on_click(#ctx, #event);)
        };
        match &click.path {
            None => quote! {
                if self.#member.hit_test(#event.position) {
                    #target
                    #method(self, #ctx, #event);
                    return;
                }
            },
            Some(path) => {
                let collection = path.collection(member);
                let target = if click.no_child {
                    quote!()
                } else {
                    quote!(#collection[index].on_click(#ctx, #event);)
                };
                quote! {
                    if let Some(index) = #collection.iter().rposition(|child| child.hit_test(#event.position)) {
                        #target
                        #method(self, #ctx, index, #event);
                        return;
                    }
                }
            }
        }
    }

    fn binding(&self) -> Option<&Ident> {
        match &self.member {
            Member::Named(ident) => Some(ident),
            Member::Unnamed(_) => None,
        }
    }
}

impl IndexPath {
    fn collection(&self, member: &Member) -> proc_macro2::TokenStream {
        let prefix = &self.prefix;
        quote!(self.#member #(.#prefix)*)
    }
}

impl VariantSpec {
    fn click_arm(&self, ctx: &Ident, event: &Ident) -> proc_macro2::TokenStream {
        let ident = &self.ident;
        match &self.kind {
            VariantKind::Unit => quote! {
                Self::#ident => {},
            },
            VariantKind::Tuple(fields) => {
                let bindings = tuple_bindings(fields.len());
                let calls = bindings
                    .iter()
                    .map(|binding| quote!(#binding.on_click(#ctx, #event);))
                    .collect::<Vec<_>>();
                quote! {
                    Self::#ident(#(#bindings),*) => {
                        #(#calls)*
                    },
                }
            }
            VariantKind::Struct(fields) => {
                let bindings = fields
                    .iter()
                    .filter_map(|field| field.binding().cloned())
                    .collect::<Vec<_>>();
                let calls = bindings
                    .iter()
                    .map(|binding| quote!(#binding.on_click(#ctx, #event);))
                    .collect::<Vec<_>>();
                quote! {
                    Self::#ident { #(#bindings,)* .. } => {
                        #(#calls)*
                    },
                }
            }
        }
    }

    fn clear_focus_arm(&self) -> proc_macro2::TokenStream {
        let ident = &self.ident;
        match &self.kind {
            VariantKind::Unit => quote! {
                Self::#ident => {},
            },
            VariantKind::Tuple(fields) => {
                let bindings = tuple_bindings(fields.len());
                let calls = bindings
                    .iter()
                    .map(|binding| quote!(#binding.clear_focus();))
                    .collect::<Vec<_>>();
                quote! {
                    Self::#ident(#(#bindings),*) => {
                        #(#calls)*
                    },
                }
            }
            VariantKind::Struct(fields) => {
                let bindings = fields
                    .iter()
                    .filter_map(|field| field.binding().cloned())
                    .collect::<Vec<_>>();
                let calls = bindings
                    .iter()
                    .map(|binding| quote!(#binding.clear_focus();))
                    .collect::<Vec<_>>();
                quote! {
                    Self::#ident { #(#bindings,)* .. } => {
                        #(#calls)*
                    },
                }
            }
        }
    }
}

fn tuple_bindings(count: usize) -> Vec<Ident> {
    (0..count)
        .map(|index| format_ident!("field{}", index))
        .collect()
}

impl Parse for IndexPath {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut prefix = Vec::new();
        while input.peek(Ident) {
            prefix.push(input.parse::<Ident>()?);
            if input.peek(syn::Token![.]) {
                input.parse::<syn::Token![.]>()?;
                if !input.peek(Ident) {
                    return Err(input.error("expected a field name after `.` in `path`"));
                }
            } else {
                break;
            }
        }
        if !input.peek(syn::token::Bracket) {
            return Err(input.error("expected `[..]` in `path`"));
        }
        let content;
        syn::bracketed!(content in input);
        content.parse::<syn::Token![..]>()?;
        if !content.is_empty() {
            return Err(content.error("`path` only supports `[..]`"));
        }
        if !input.is_empty() && !input.peek(syn::Token![,]) {
            return Err(input.error("`[..]` must be the last segment of `path`"));
        }
        Ok(IndexPath { prefix })
    }
}

#[cfg(test)]
mod tests {
    use super::expand;
    use syn::DeriveInput;

    fn expand_source(source: &str) -> syn::Result<String> {
        let input: DeriveInput = syn::parse_str(source).expect("test source must parse");
        expand(&input).map(|tokens| tokens.to_string())
    }

    fn assert_error(source: &str, message: &str) {
        let error = expand_source(source).expect_err("expansion must fail");
        assert!(
            error.to_string().contains(message),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn accepts_a_path_click_handler() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..])]
                tabs: Row<Vec<Button>>,
            }
            "#,
        )
        .expect("path form must expand");
        assert!(tokens.contains("rposition"));
        assert!(tokens.contains("on_tab"));
        assert!(tokens.contains("index"));
    }

    #[test]
    fn accepts_a_root_path() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_item, path = [..])]
                items: Vec<Button>,
            }
            "#,
        )
        .expect("root path must expand");
    }

    #[test]
    fn accepts_a_nested_path() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_item, path = child.children[..])]
                panel: Region<Row<Vec<Button>>>,
            }
            "#,
        )
        .expect("nested path must expand");
    }

    #[test]
    fn accepts_path_before_on_click() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(path = children[..])]
                #[ui(on_click = Self::on_tab)]
                tabs: Row<Vec<Button>>,
            }
            "#,
        )
        .expect("attribute order must not matter");
    }

    #[test]
    fn accepts_path_with_no_child() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..], no_child)]
                tabs: Row<Vec<Button>>,
            }
            "#,
        )
        .expect("path and no_child must share one attribute");
    }

    #[test]
    fn accepts_legacy_handlers() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_save, no_child)]
                save: Button,
            }
            "#,
        )
        .expect("legacy form must expand");
    }

    #[test]
    fn rejects_path_without_on_click() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(path = children[..])]
                tabs: Row<Vec<Button>>,
            }
            "#,
            "`path` requires `on_click`",
        );
    }

    #[test]
    fn rejects_no_child_without_on_click() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget, no_child)]
                save: Button,
            }
            "#,
            "`no_child` requires `on_click`",
        );
    }

    #[test]
    fn rejects_a_fixed_index() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[0])]
                tabs: Row<Vec<Button>>,
            }
            "#,
            "expected `..`",
        );
    }

    #[test]
    fn rejects_a_trailing_segment() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..].label)]
                tabs: Row<Vec<Button>>,
            }
            "#,
            "last segment",
        );
    }

    #[test]
    fn rejects_a_missing_wildcard() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children)]
                tabs: Row<Vec<Button>>,
            }
            "#,
            "expected `[..]`",
        );
    }

    #[test]
    fn rejects_a_dot_without_a_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children.[..])]
                tabs: Row<Vec<Button>>,
            }
            "#,
            "expected a field name after `.`",
        );
    }

    #[test]
    fn rejects_an_enum_variant_handler() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C)]
            enum Dialog {
                None,
                Button(#[ui(on_click = Self::on_button)] Button),
            }
            "#,
            "handlers are not supported on enum variant fields",
        );
    }

    #[test]
    fn rejects_an_enum_background() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(ctx = C, on_click_background = Self::on_background)]
            enum Dialog {
                None,
            }
            "#,
            "`on_click_background` is only supported on structs",
        );
    }
}
