//! `#[derive(Widget)]`: the compile-time part of the static widget tree.
//!
//! The macro reads `#[ui(...)]` on the type and its fields and generates the
//! base `ccineud_ui` trait implementations plus the event dispatch for the
//! event context declared with `#[ui(event_ctx = T)]`. It does not add fields:
//! layout state stays in the declared leaves and containers.
//!
//! Attribute grammar (derive helpers are single-segment attributes, so the
//! field forms live inside the single `#[ui(...)]` helper):
//!
//! * `#[ui(event_ctx = T)]`, `#[ui(layout = row | column | stack)]`,
//!   `#[ui(gap = N)]`, `#[ui(align = start | center | end | stretch)]`,
//!   `#[ui(on_click_background = Self::handler)]` on the type;
//! * `#[ui(widget)]`, `#[ui(layout)]`, `#[ui(on_click = Self::handler)]`,
//!   `#[ui(on_click = Self::handler, no_child)]`,
//!   `#[ui(on_click = Self::handler, path = children[..])]`, and
//!   `#[ui(on_input = Self::handler)]`, `#[ui(flex = N)]`,
//!   `#[ui(align_x = ...)]`, `#[ui(align_y = ...)]`, `#[ui(visible = expr)]`
//!   on a field.
//!
//! `visible` requires a widget field of a struct. The expression is evaluated
//! with `self` in every generated method; while it is false the field is
//! treated as if it were absent: it measures to nothing and takes no gap or
//! flex share, is not laid out or rendered, never hits, receives no input or
//! click, and reports no focus. Its focus is still cleared so a field that
//! becomes visible again does not reappear focused. `clear_focus` reaches
//! every field, including invisible ones.
//!
//! `event_ctx` on the type declares the event handler context: the generated
//! `Click` and `Input` impls are generic over that type. It does not affect
//! rendering, which has a separate context parameter.
//!
//! `path` is a `on_click` modifier. It names a slice-like child collection by
//! field path; expansion dispatches through the field's
//! `ccineud_ui::seq::IndexedEvents`, and `[..]` binds the index of the clicked
//! child in that collection. The handler then takes that index between
//! `event_ctx` and `event`. `on_click`, `on_input` and `clear_focus` are
//! generated here; measure, layout, render, hit testing and focus are generated
//! from the same field spec, with the type-level `layout`/`gap` arranging the
//! widget fields.
//!
//! On a field, `event_ctx` maps the event context:
//! `#[ui(event_ctx = ctx => Expr)]` dispatches the field's events with `Expr`
//! instead of the parent's context, where `ctx` (the pattern) names the parent
//! context and `self` is the deriving node. The child field is moved out and
//! back around the mapped dispatch, so it has to implement `Default`; the mapped
//! dispatch is expressed with the child's own context type at the call site,
//! which is why the macro adds no context bound to such a field.
//!
//! `render_ctx` is the render-pass counterpart:
//! `#[ui(render_ctx = ctx => Expr)]` renders the field with the mapped context.
//! A type using it gets a generated `Render` impl without field where-clauses:
//! the mapped context is a fresh type, so the ambient `Render<R, C>` assumptions
//! would otherwise unify `C` too early. Such a type must therefore be concrete
//! in its widget field types, like the event side.
//!
//! `#[ui(render_bound = Trait)]` on the type appends `Trait` to the renderer
//! bound of the generated `Render` impl, so a page can require the richer
//! renderer it draws its content with. The generated impl is
//! `impl<R: Painter + Trait, C: ?Sized> Render<R, C>` with fresh `R` and `C`.
//!
//! `flex` and `align` are the parent's decisions about the user of this type:
//! `flex` is the share of the leftover main-axis space a field takes, `align`
//! is the cross-axis alignment of every widget field, and `Stretch` is the
//! default; `align` requires `layout = row` or `column`. For `layout = stack`,
//! each field may set `align_x` and `align_y` (defaulting to `Stretch`); the
//! type itself only reports whether it can stretch, by combining the fields.
//!
//! Input events are forwarded to every widget field in declaration order, with
//! the parent handler of `on_input` after the field's own handler; a leaf
//! decides whether the event applies to it. In a stack the position-carrying
//! pointer events go only to the topmost hit field, the other fields receive
//! `PointerLeft` first, and a button release is also forwarded to all fields.

#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{
    parse_macro_input, parse_quote, Data, DeriveInput, Expr, ExprPath, Fields, GenericParam,
    Generics, Ident, LitFloat, Member, Type, TypeParamBound, WherePredicate,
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
    let (event_ctx_type, event_ctx_lifetimes) = fresh_event_ctx_lifetimes(&spec.event_ctx);
    let event_ctx = &event_ctx_type;
    let types = spec.field_types();

    let name = &input.ident;

    let uniform = |bound: proc_macro2::TokenStream| -> Vec<(Type, proc_macro2::TokenStream)> {
        types.iter().map(|ty| (ty.clone(), bound.clone())).collect()
    };

    let renderer = fresh_type_param(&input.generics, "R");
    let render_ctx = fresh_type_param(&input.generics, "C");

    let measure_generics = bounded_generics(
        &input.generics,
        &uniform(quote!(::ccineud_ui::widget::Measure)),
    );
    let layout_generics = bounded_generics(
        &input.generics,
        &uniform(quote!(
            ::ccineud_ui::widget::Measure + ::ccineud_ui::widget::Layout
        )),
    );
    let render_generics = {
        let mut generics = input.generics.clone();
        if let Some(bound) = &spec.render_bound {
            generics.params.push(parse_quote!(
                #renderer: ::ccineud_ui::paint::Painter + #bound
            ));
        } else {
            generics.params.push(parse_quote!(
                #renderer: ::ccineud_ui::paint::Painter
            ));
        }
        generics.params.push(parse_quote!(#render_ctx: ?Sized));
        if spec.uses_render_ctx() {
            // A mapped render context is a fresh type; field bounds would let
            // the ambient `Render<R, C>` assumptions unify `C` too early, so
            // the body proves them against the concrete field types instead.
            generics
        } else {
            bounded_generics(
                &generics,
                &uniform(quote!(
                    ::ccineud_ui::widget::Render<#renderer, #render_ctx>
                )),
            )
        }
    };
    let hit_test_generics = bounded_generics(
        &input.generics,
        &uniform(quote!(::ccineud_ui::widget::HitTest)),
    );
    let focus_generics = bounded_generics(
        &input.generics,
        &uniform(quote!(::ccineud_ui::widget::Focus)),
    );
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let self_ty = quote!(#name #ty_generics);
    let click_generics = with_self_bound(
        bounded_generics(
            &with_lifetimes(&input.generics, &event_ctx_lifetimes),
            &spec.click_bounds(event_ctx),
        ),
        &self_ty,
        quote!(::ccineud_ui::widget::Focus),
    );
    let input_generics = bounded_generics(
        &with_lifetimes(&input.generics, &event_ctx_lifetimes),
        &spec.input_bounds(event_ctx),
    );

    let (measure_impl, measure_ty, measure_where) = measure_generics.split_for_impl();
    let (layout_impl, layout_ty, layout_where) = layout_generics.split_for_impl();
    let (render_impl, _, render_where) = render_generics.split_for_impl();
    let (hit_impl, hit_ty, hit_where) = hit_test_generics.split_for_impl();
    let (focus_impl, focus_ty, focus_where) = focus_generics.split_for_impl();
    let (click_impl, _, click_where) = click_generics.split_for_impl();
    let (input_impl, _, input_where) = input_generics.split_for_impl();

    let uses_events = spec.uses_events();
    let event_ctx_ident = if uses_events {
        format_ident!("event_ctx")
    } else {
        format_ident!("_event_ctx")
    };
    let event_ident = if uses_events {
        format_ident!("event")
    } else {
        format_ident!("_event")
    };

    let click_body = spec.click_body(&event_ctx_ident, event_ctx, &event_ident);
    let input_body = spec.input_body(&event_ctx_ident, event_ctx, &event_ident);
    let clear_focus_body = spec.clear_focus_body();
    let measure_body = spec.measure_body();
    let stretchable_body = spec.stretchable_body();
    let layout_body = spec.layout_body();
    let render_body = spec.render_body();
    let hit_test_body = spec.hit_test_body();
    let is_focused_body = spec.is_focused_body();

    let render_impl = quote! {
        impl #render_impl ::ccineud_ui::widget::Render<#renderer, #render_ctx>
            for #name #ty_generics #render_where
        {
            #[allow(unused_variables)]
            fn render(
                &self,
                _theme: &::ccineud_ui::paint::Theme,
                _renderer: &mut #renderer,
                _ctx: &#render_ctx,
            ) {
                #render_body
            }
        }
    };

    Ok(quote! {
        impl #measure_impl ::ccineud_ui::widget::Measure for #name #measure_ty #measure_where {
            fn measure(&self, _cx: &mut ::ccineud_ui::widget::MeasureCtx<'_>) -> ::ccineud_ui::paint::Size {
                #measure_body
            }

            fn stretchable(&self, _axis: ::ccineud_ui::widget::Axis) -> bool {
                #stretchable_body
            }
        }

        impl #layout_impl ::ccineud_ui::widget::Layout for #name #layout_ty #layout_where {
            fn layout(&mut self, _rect: ::ccineud_ui::__private::Rect, _cx: &mut ::ccineud_ui::widget::LayoutCtx<'_>) {
                #layout_body
            }
        }

        #render_impl

        impl #hit_impl ::ccineud_ui::widget::HitTest for #name #hit_ty #hit_where {
            fn hit_test(&self, _pos: ::ccineud_ui::__private::Vec2<f32>) -> bool {
                #hit_test_body
            }
        }

        impl #focus_impl ::ccineud_ui::widget::Focus for #name #focus_ty #focus_where {
            fn clear_focus(&mut self) {
                #clear_focus_body
            }

            fn is_focused(&self) -> bool {
                #is_focused_body
            }
        }

        impl #click_impl ::ccineud_ui::input::Click<#event_ctx> for #name #ty_generics #click_where {
            #[allow(unused_variables)]
            fn on_click(&mut self, #event_ctx_ident: &mut #event_ctx, #event_ident: &::ccineud_ui::input::ClickEvent) {
                #click_body
            }
        }

        impl #input_impl ::ccineud_ui::input::Input<#event_ctx> for #name #ty_generics #input_where {
            #[allow(unused_variables)]
            fn on_input(&mut self, #event_ctx_ident: &mut #event_ctx, #event_ident: &::ccineud_ui::input::InputEvent) {
                #input_body
            }
        }
    })
}

fn bounded_generics(generics: &Generics, fields: &[(Type, proc_macro2::TokenStream)]) -> Generics {
    let mut generics = generics.clone();
    if fields.is_empty() {
        return generics;
    }
    let where_clause = generics.make_where_clause();
    for (field, bound) in fields {
        let predicate: WherePredicate = parse_quote!(#field: #bound);
        where_clause.predicates.push(predicate);
    }
    generics
}

/// Adds one more where predicate on the deriving type itself.
fn with_self_bound(
    mut generics: Generics,
    self_ty: &proc_macro2::TokenStream,
    bound: proc_macro2::TokenStream,
) -> Generics {
    let predicate: WherePredicate = parse_quote!(#self_ty: #bound);
    generics.make_where_clause().predicates.push(predicate);
    generics
}

/// A type parameter name that the deriving type does not use yet.
///
/// The generated `Render` impl needs a renderer parameter; a type that already
/// has a generic of that name keeps it, so `R2`, `R3`, … are tried in order.
fn fresh_type_param(generics: &Generics, base: &str) -> Ident {
    let taken: Vec<String> = generics
        .params
        .iter()
        .map(|param| match param {
            GenericParam::Type(ty) => ty.ident.to_string(),
            GenericParam::Lifetime(lifetime) => lifetime.lifetime.ident.to_string(),
            GenericParam::Const(constant) => constant.ident.to_string(),
        })
        .collect();
    let mut candidate = base.to_owned();
    let mut suffix = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base}{suffix}");
        suffix += 1;
    }
    format_ident!("{candidate}")
}

/// Type generics plus the lifetimes the `event_ctx` type needs.
///
/// A type attribute may name its context as `Ctx<'_, '_>`; the impl header
/// accepts that, but the generated where predicates do not. The anonymous
/// lifetimes are therefore replaced by the named ones the impl declares.
fn with_lifetimes(generics: &Generics, lifetimes: &[syn::Lifetime]) -> Generics {
    let mut generics = generics.clone();
    for lifetime in lifetimes {
        let param: GenericParam = parse_quote!(#lifetime);
        generics.params.push(param);
    }
    generics
}

/// Replaces every `'_` of `ty` by a generated lifetime name.
fn fresh_event_ctx_lifetimes(ty: &Type) -> (Type, Vec<syn::Lifetime>) {
    let mut ty = ty.clone();
    let mut index = 0usize;
    let mut lifetimes = Vec::new();
    rename_lifetimes(&mut ty, &mut index, &mut lifetimes);
    (ty, lifetimes)
}

fn rename_lifetimes(ty: &mut Type, index: &mut usize, lifetimes: &mut Vec<syn::Lifetime>) {
    match ty {
        Type::Path(path) => {
            for segment in &mut path.path.segments {
                if let syn::PathArguments::AngleBracketed(bracketed) = &mut segment.arguments {
                    for argument in &mut bracketed.args {
                        match argument {
                            syn::GenericArgument::Lifetime(lifetime) => {
                                rename_lifetime(lifetime, index, lifetimes)
                            }
                            syn::GenericArgument::Type(ty) => {
                                rename_lifetimes(ty, index, lifetimes)
                            }
                            syn::GenericArgument::AssocType(assoc) => {
                                rename_lifetimes(&mut assoc.ty, index, lifetimes)
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Type::Reference(reference) => {
            if let Some(lifetime) = &mut reference.lifetime {
                rename_lifetime(lifetime, index, lifetimes);
            }
            rename_lifetimes(&mut reference.elem, index, lifetimes);
        }
        Type::Tuple(tuple) => {
            for element in &mut tuple.elems {
                rename_lifetimes(element, index, lifetimes);
            }
        }
        Type::Group(group) => rename_lifetimes(&mut group.elem, index, lifetimes),
        Type::Paren(paren) => rename_lifetimes(&mut paren.elem, index, lifetimes),
        Type::Slice(slice) => rename_lifetimes(&mut slice.elem, index, lifetimes),
        Type::Array(array) => rename_lifetimes(&mut array.elem, index, lifetimes),
        _ => {}
    }
}

fn rename_lifetime(
    lifetime: &mut syn::Lifetime,
    index: &mut usize,
    lifetimes: &mut Vec<syn::Lifetime>,
) {
    if lifetime.ident.to_string().as_str() != "_" {
        return;
    }
    let fresh = syn::Lifetime::new(&format!("'event_ctx{index}"), lifetime.span());
    *index += 1;
    *lifetime = fresh.clone();
    lifetimes.push(fresh);
}

struct WidgetSpec {
    /// Event handler context declared by `#[ui(event_ctx = T)]`.
    event_ctx: Type,
    background: Option<ExprPath>,
    /// Extra trait bound the generated `Render` impl requires of the renderer.
    render_bound: Option<TypeParamBound>,
    /// Arrangement of the widget fields of the deriving type.
    ///
    /// Consumed by the generated measure and layout bodies; it is not written
    /// into `MeasureCtx`/`LayoutCtx`.
    arrangement: Arrangement,
    /// Cross-axis alignment of every widget field.
    ///
    /// Consumed by the generated layout and stretchability bodies; it is not
    /// written into `MeasureCtx`/`LayoutCtx`.
    align: Alignment,
    /// Gap between adjacent widget fields of the deriving type.
    ///
    /// Consumed by the generated measure and layout bodies; it is not written
    /// into `MeasureCtx`/`LayoutCtx`.
    gap: f32,
    shape: Shape,
}

/// Arrangement of the widget fields of one deriving type.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Arrangement {
    Row,
    Column,
    Stack,
}

/// Cross-axis alignment of the widget fields of one deriving type.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Alignment {
    Start,
    Center,
    End,
    Stretch,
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
    input: Option<ExprPath>,
    /// Expression mapping the parent event context to the child's.
    event_ctx: Option<CtxMap>,
    /// Expression mapping the parent render context to the child's.
    render_ctx: Option<CtxMap>,
    /// Share of the leftover main-axis space this field takes.
    flex: f32,
    /// Horizontal alignment of this field in a `layout = stack` container.
    align_x: Option<Alignment>,
    /// Vertical alignment of this field in a `layout = stack` container.
    align_y: Option<Alignment>,
    /// Expression that gates the field: while false the field behaves as if
    /// it were absent from the tree.
    visible: Option<Expr>,
}

/// `pattern => expression` context mapping of one field.
///
/// `pattern` names the parent context inside `expression`; the mapping is
/// evaluated only when the field is dispatched (events) or rendered.
struct CtxMap {
    name: Ident,
    expr: Expr,
}

impl Parse for CtxMap {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        input.parse::<syn::Token![=>]>()?;
        let expr: Expr = input.parse()?;
        Ok(CtxMap { name, expr })
    }
}

struct ClickSpec {
    method: ExprPath,
    path: Option<IndexPath>,
    no_child: bool,
}

/// Shape of a `path` value; expansion goes through the field's
/// `IndexedEvents`, so only the form is kept.
struct IndexPath;

#[derive(Copy, Clone, PartialEq, Eq)]
enum FieldOwner {
    Struct,
    TupleVariant,
    StructVariant,
}

fn parse_spec(input: &DeriveInput) -> syn::Result<WidgetSpec> {
    let mut event_ctx = None;
    let mut background = None;
    let mut render_bound = None;
    let mut arrangement = Arrangement::Column;
    let mut align = Alignment::Stretch;
    let mut align_given = false;
    let mut gap = 0.0f32;
    for attribute in input.attrs.iter().filter(|attr| attr.path().is_ident("ui")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("event_ctx") {
                event_ctx = Some(meta.value()?.parse::<Type>()?);
            } else if meta.path.is_ident("layout") {
                let value: Ident = meta.value()?.parse()?;
                arrangement = match value.to_string().as_str() {
                    "row" => Arrangement::Row,
                    "column" => Arrangement::Column,
                    "stack" => Arrangement::Stack,
                    _ => {
                        return Err(
                            meta.error("unknown `ui` layout; expected `row`, `column` or `stack`")
                        )
                    }
                };
            } else if meta.path.is_ident("align") {
                align = parse_alignment(&meta)?;
                align_given = true;
            } else if meta.path.is_ident("gap") {
                gap = meta.value()?.parse::<LitFloat>()?.base10_parse()?;
            } else if meta.path.is_ident("on_click_background") {
                background = Some(meta.value()?.parse::<ExprPath>()?);
            } else if meta.path.is_ident("render_bound") {
                render_bound = Some(meta.value()?.parse::<TypeParamBound>()?);
            } else {
                return Err(meta.error("unknown `ui` attribute on the type"));
            }
            Ok(())
        })?;
    }
    let event_ctx = event_ctx
        .ok_or_else(|| syn::Error::new_spanned(&input.ident, "missing `#[ui(event_ctx = T)]`"))?;
    let shape = parse_shape(input, arrangement)?;
    if background.is_some() && matches!(shape, Shape::Enum(_)) {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`on_click_background` is only supported on structs",
        ));
    }
    if arrangement == Arrangement::Stack {
        if align_given {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "`align` requires `layout = row` or `layout = column`; use field `align_x` and `align_y` with `layout = stack`",
            ));
        }
        if let Shape::Struct(fields) = &shape {
            if fields.iter().any(|field| field.flex > 0.0) {
                return Err(syn::Error::new_spanned(
                    &input.ident,
                    "`flex` requires `layout = row` or `layout = column`",
                ));
            }
        }
    }
    Ok(WidgetSpec {
        event_ctx,
        background,
        render_bound,
        arrangement,
        align,
        gap,
        shape,
    })
}

fn parse_alignment(meta: &syn::meta::ParseNestedMeta) -> syn::Result<Alignment> {
    let value: Ident = meta.value()?.parse()?;
    match value.to_string().as_str() {
        "start" => Ok(Alignment::Start),
        "center" => Ok(Alignment::Center),
        "end" => Ok(Alignment::End),
        "stretch" => Ok(Alignment::Stretch),
        _ => Err(meta.error("unknown `ui` align; expected `start`, `center`, `end` or `stretch`")),
    }
}

fn parse_shape(input: &DeriveInput, arrangement: Arrangement) -> syn::Result<Shape> {
    match &input.data {
        Data::Struct(data) => Ok(Shape::Struct(parse_fields(
            &data.fields,
            FieldOwner::Struct,
            arrangement,
        )?)),
        Data::Enum(data) => {
            let mut variants = Vec::with_capacity(data.variants.len());
            for variant in &data.variants {
                variants.push(VariantSpec {
                    ident: variant.ident.clone(),
                    kind: parse_variant(&variant.fields, arrangement)?,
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

fn parse_variant(fields: &Fields, arrangement: Arrangement) -> syn::Result<VariantKind> {
    match fields {
        Fields::Unit => Ok(VariantKind::Unit),
        Fields::Unnamed(_) => Ok(VariantKind::Tuple(parse_fields(
            fields,
            FieldOwner::TupleVariant,
            arrangement,
        )?)),
        Fields::Named(_) => Ok(VariantKind::Struct(parse_fields(
            fields,
            FieldOwner::StructVariant,
            arrangement,
        )?)),
    }
}

fn parse_fields(
    fields: &Fields,
    owner: FieldOwner,
    arrangement: Arrangement,
) -> syn::Result<Vec<FieldSpec>> {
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
        let mut input = None;
        let mut event_ctx = None;
        let mut render_ctx = None;
        let mut flex = None;
        let mut align_x = None;
        let mut align_y = None;
        let mut visible = None;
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
                    input = Some(meta.value()?.parse::<ExprPath>()?);
                    widget = true;
                } else if meta.path.is_ident("event_ctx") {
                    event_ctx = Some(meta.value()?.parse::<CtxMap>()?);
                    widget = true;
                } else if meta.path.is_ident("render_ctx") {
                    render_ctx = Some(meta.value()?.parse::<CtxMap>()?);
                    widget = true;
                } else if meta.path.is_ident("flex") {
                    flex = Some(meta.value()?.parse::<LitFloat>()?.base10_parse()?);
                } else if meta.path.is_ident("align_x") {
                    align_x = Some(parse_alignment(&meta)?);
                } else if meta.path.is_ident("align_y") {
                    align_y = Some(parse_alignment(&meta)?);
                } else if meta.path.is_ident("visible") {
                    visible = Some(meta.value()?.parse::<Expr>()?);
                } else {
                    return Err(meta.error("unknown `ui` attribute on a field"));
                }
                Ok(())
            })?;
        }
        if flex.is_some() && owner != FieldOwner::Struct {
            return Err(syn::Error::new_spanned(
                field,
                "`flex` is not supported on enum variant fields",
            ));
        }
        if (align_x.is_some() || align_y.is_some())
            && (owner != FieldOwner::Struct || arrangement != Arrangement::Stack)
        {
            return Err(syn::Error::new_spanned(
                field,
                "`align_x` and `align_y` require a struct field of a `layout = stack` container",
            ));
        }
        if event_ctx.is_some() && owner != FieldOwner::Struct {
            return Err(syn::Error::new_spanned(
                field,
                "`event_ctx` is not supported on enum variant fields",
            ));
        }
        if render_ctx.is_some() && owner != FieldOwner::Struct {
            return Err(syn::Error::new_spanned(
                field,
                "`render_ctx` is not supported on enum variant fields",
            ));
        }
        if visible.is_some() && owner != FieldOwner::Struct {
            return Err(syn::Error::new_spanned(
                field,
                "`visible` is not supported on enum variant fields",
            ));
        }
        if event_ctx.is_some() && path.is_some() {
            return Err(syn::Error::new_spanned(
                field,
                "`event_ctx` cannot be combined with `path`",
            ));
        }
        if owner != FieldOwner::Struct
            && (click.is_some() || path.is_some() || no_child || input.is_some())
        {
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
        if flex.is_some() && !include {
            return Err(syn::Error::new_spanned(
                field,
                "`flex` requires a widget field",
            ));
        }
        if (align_x.is_some() || align_y.is_some()) && !include {
            return Err(syn::Error::new_spanned(
                field,
                "`align_x` and `align_y` require a widget field",
            ));
        }
        if visible.is_some() && !include {
            return Err(syn::Error::new_spanned(
                field,
                "`visible` requires a widget field",
            ));
        }
        if include {
            out.push(FieldSpec {
                member,
                ty: field.ty.clone(),
                click,
                input,
                event_ctx,
                render_ctx,
                flex: flex.unwrap_or(0.0),
                align_x,
                align_y,
                visible,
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

    /// Whether any field maps the render context of its subtree.
    fn uses_render_ctx(&self) -> bool {
        match &self.shape {
            Shape::Struct(fields) => fields.iter().any(|field| field.render_ctx.is_some()),
            Shape::Enum(_) => false,
        }
    }

    /// Where-clause bounds of the generated `on_click` for every widget field.
    fn click_bounds(&self, event_ctx: &Type) -> Vec<(Type, proc_macro2::TokenStream)> {
        let mut out = Vec::new();
        match &self.shape {
            Shape::Struct(fields) => {
                for field in fields {
                    out.push((field.ty.clone(), field.click_bound(event_ctx)));
                }
            }
            Shape::Enum(variants) => {
                for variant in variants {
                    if let VariantKind::Tuple(fields) | VariantKind::Struct(fields) = &variant.kind
                    {
                        for field in fields {
                            let ty = &field.ty;
                            out.push((ty.clone(), quote!(::ccineud_ui::input::Click<#event_ctx>)));
                        }
                    }
                }
            }
        }
        out
    }

    /// Where-clause bounds of the generated `on_input`.
    ///
    /// A mapped field receives its own context, which the macro cannot name, so
    /// it carries no input bound and the mapped call site checks it instead.
    fn input_bounds(&self, event_ctx: &Type) -> Vec<(Type, proc_macro2::TokenStream)> {
        let mut out = Vec::new();
        match &self.shape {
            Shape::Struct(fields) => {
                for field in fields {
                    if self.arrangement == Arrangement::Stack {
                        out.push((field.ty.clone(), quote!(::ccineud_ui::widget::HitTest)));
                    }
                    if field.event_ctx.is_none() {
                        out.push((
                            field.ty.clone(),
                            quote!(::ccineud_ui::input::Input<#event_ctx>),
                        ));
                    }
                }
            }
            Shape::Enum(variants) => {
                for variant in variants {
                    if let VariantKind::Tuple(fields) | VariantKind::Struct(fields) = &variant.kind
                    {
                        for field in fields {
                            let ty = &field.ty;
                            out.push((ty.clone(), quote!(::ccineud_ui::input::Input<#event_ctx>)));
                        }
                    }
                }
            }
        }
        out
    }

    fn click_body(
        &self,
        event_ctx: &Ident,
        event_ctx_ty: &Type,
        event: &Ident,
    ) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let checks = fields
                    .iter()
                    .rev()
                    .map(|field| {
                        let check = field.click_check(event_ctx, event_ctx_ty, event);
                        field.guarded(check)
                    })
                    .collect::<Vec<_>>();
                let background = match &self.background {
                    Some(handler) => quote!(#handler(self, #event_ctx, #event);),
                    None => quote!(),
                };
                quote! {
                    ::ccineud_ui::widget::Focus::clear_focus(self);
                    #(#checks)*
                    #background
                }
            }
            Shape::Enum(variants) => {
                let arms = variants
                    .iter()
                    .map(|variant| {
                        variant.arms(quote!(), |bindings| {
                            let calls = bindings.iter().map(|binding| {
                                quote!(::ccineud_ui::input::Click::<#event_ctx_ty>::on_click(#binding, #event_ctx, #event);)
                            });
                            quote!(#(#calls)*)
                        })
                    })
                    .collect::<Vec<_>>();
                quote! {
                    ::ccineud_ui::widget::Focus::clear_focus(self);
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn input_body(
        &self,
        event_ctx: &Ident,
        event_ctx_ty: &Type,
        event: &Ident,
    ) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                if self.arrangement == Arrangement::Stack && !fields.is_empty() {
                    let mut hit_checks = Vec::new();
                    for (index, field) in fields.iter().enumerate().rev() {
                        let member = &field.member;
                        let test = field.visible_test(quote!(
                            ::ccineud_ui::widget::HitTest::hit_test(&self.#member, __pos)
                        ));
                        hit_checks.push(quote! {
                            if __target.is_none() && #test {
                                __target = Some(#index);
                            }
                        });
                    }
                    let event_expr = quote!(event);
                    let left_expr = quote!(&__left);
                    let dispatches = fields.iter().enumerate().map(|(index, field)| {
                        let call =
                            field.guarded(field.input_call(event_ctx, event_ctx_ty, &event_expr));
                        let left_call =
                            field.guarded(field.input_call(event_ctx, event_ctx_ty, &left_expr));
                        quote! {
                            if __target == Some(#index) {
                                #call
                            } else {
                                #left_call
                                if __release {
                                    #call
                                }
                            }
                        }
                    });
                    let broadcasts = fields.iter().map(|field| {
                        field.guarded(field.input_call(event_ctx, event_ctx_ty, &event_expr))
                    });
                    return quote! {
                        if let Some(__pos) = ::ccineud_ui::input::pointer_position(event) {
                            let mut __target: Option<usize> = None;
                            #(#hit_checks)*
                            let __release = ::ccineud_ui::input::is_pointer_release(event);
                            let __left = ::ccineud_ui::input::InputEvent::PointerLeft;
                            #(#dispatches)*
                        } else {
                            #(#broadcasts)*
                        }
                    };
                }
                let calls = fields.iter().map(|field| {
                    field.guarded(field.input_call(event_ctx, event_ctx_ty, &quote!(event)))
                });
                quote! {
                    #(#calls)*
                }
            }
            Shape::Enum(variants) => {
                let arms = variants
                    .iter()
                    .map(|variant| {
                        variant.arms(quote!(), |bindings| {
                            let calls = bindings.iter().map(|binding| {
                                quote!(::ccineud_ui::input::Input::<#event_ctx_ty>::on_input(#binding, #event_ctx, #event);)
                            });
                            quote!(#(#calls)*)
                        })
                    })
                    .collect::<Vec<_>>();
                quote! {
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
                    quote!(::ccineud_ui::widget::Focus::clear_focus(&mut self.#member);)
                });
                quote! {
                    #(#calls)*
                }
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(), |bindings| {
                        let calls = bindings.iter().map(
                            |binding| quote!(::ccineud_ui::widget::Focus::clear_focus(#binding);),
                        );
                        quote!(#(#calls)*)
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn measure_body(&self) -> proc_macro2::TokenStream {
        let gap = self.gap;
        match &self.shape {
            Shape::Struct(fields) => {
                let accessors = fields
                    .iter()
                    .map(|field| {
                        let member = &field.member;
                        quote!(&self.#member)
                    })
                    .collect::<Vec<_>>();
                let visible = fields
                    .iter()
                    .map(|field| field.visible.clone())
                    .collect::<Vec<_>>();
                arrangement_measure(self.arrangement, gap, &accessors, &visible)
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(::ccineud_ui::paint::Size::default()), |bindings| {
                        let accessors = bindings
                            .iter()
                            .map(|binding| quote!(&*#binding))
                            .collect::<Vec<_>>();
                        arrangement_measure(
                            self.arrangement,
                            gap,
                            &accessors,
                            &vec![None::<Expr>; accessors.len()],
                        )
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn layout_body(&self) -> proc_macro2::TokenStream {
        let gap = self.gap;
        match &self.shape {
            Shape::Struct(fields) => {
                let flex = fields.iter().map(|field| field.flex).collect::<Vec<_>>();
                let align_x = fields
                    .iter()
                    .map(|field| field.align_x.unwrap_or(Alignment::Stretch))
                    .collect::<Vec<_>>();
                let align_y = fields
                    .iter()
                    .map(|field| field.align_y.unwrap_or(Alignment::Stretch))
                    .collect::<Vec<_>>();
                let pairs = fields
                    .iter()
                    .map(|field| {
                        let member = &field.member;
                        (quote!(&self.#member), quote!(&mut self.#member))
                    })
                    .collect::<Vec<_>>();
                let visible = fields
                    .iter()
                    .map(|field| field.visible.clone())
                    .collect::<Vec<_>>();
                arrangement_layout(
                    self.arrangement,
                    self.align,
                    gap,
                    &pairs,
                    &flex,
                    &align_x,
                    &align_y,
                    &visible,
                )
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(), |bindings| {
                        // A variant with a single widget field forwards the
                        // parent rectangle unchanged; a variant with several
                        // fields falls back to the type's arrangement.
                        if let [binding] = bindings {
                            quote!(
                                ::ccineud_ui::widget::Layout::layout(#binding, _rect, &mut *_cx);
                            )
                        } else {
                            let fields = bindings
                                .iter()
                                .map(|binding| (quote!(&*#binding), quote!(#binding)))
                                .collect::<Vec<_>>();
                            let flex = vec![0.0f32; fields.len()];
                            let align_x = vec![Alignment::Stretch; fields.len()];
                            let align_y = vec![Alignment::Stretch; fields.len()];
                            arrangement_layout(
                                self.arrangement,
                                self.align,
                                gap,
                                &fields,
                                &flex,
                                &align_x,
                                &align_y,
                                &fields.iter().map(|_| None).collect::<Vec<_>>(),
                            )
                        }
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn render_body(&self) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let calls = fields.iter().map(|field| {
                    let member = &field.member;
                    let call = match &field.render_ctx {
                        Some(map) => {
                            let name = &map.name;
                            let expr = &map.expr;
                            quote! {
                                {
                                    let #name = _ctx;
                                    let __mapped = #expr;
                                    ::ccineud_ui::__private::render_with(
                                        _theme,
                                        _renderer,
                                        &self.#member,
                                        &__mapped,
                                    );
                                }
                            }
                        }
                        None => quote!(::ccineud_ui::widget::Render::render(
                            &self.#member,
                            _theme,
                            _renderer,
                            _ctx,
                        );),
                    };
                    field.guarded(call)
                });
                quote!(#(#calls)*)
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(), |bindings| {
                        let calls = bindings.iter().map(|binding| {
                            quote!(::ccineud_ui::widget::Render::render(
                                &*#binding,
                                _theme,
                                _renderer,
                                _ctx,
                            );)
                        });
                        quote!(#(#calls)*)
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn hit_test_body(&self) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let checks = fields.iter().map(|field| {
                    let member = &field.member;
                    let test = field.visible_test(
                        quote!(::ccineud_ui::widget::HitTest::hit_test(&self.#member, _pos)),
                    );
                    quote! {
                        if #test {
                            __hit = true;
                        }
                    }
                });
                quote! {
                    let mut __hit = false;
                    #(#checks)*
                    __hit
                }
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(false), |bindings| {
                        let checks = bindings.iter().map(|binding| {
                            quote!(::ccineud_ui::widget::HitTest::hit_test(&*#binding, _pos))
                        });
                        quote!(false #(|| #checks)*)
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn is_focused_body(&self) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let checks = fields.iter().map(|field| {
                    let member = &field.member;
                    let test = field.visible_test(
                        quote!(::ccineud_ui::widget::Focus::is_focused(&self.#member)),
                    );
                    quote! {
                        if #test {
                            __focused = true;
                        }
                    }
                });
                quote! {
                    let mut __focused = false;
                    #(#checks)*
                    __focused
                }
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(false), |bindings| {
                        let checks = bindings.iter().map(
                            |binding| quote!(::ccineud_ui::widget::Focus::is_focused(&*#binding)),
                        );
                        quote!(false #(|| #checks)*)
                    })
                });
                quote! {
                    match self {
                        #(#arms)*
                    }
                }
            }
        }
    }

    fn stretchable_body(&self) -> proc_macro2::TokenStream {
        match &self.shape {
            Shape::Struct(fields) => {
                let accessors = fields
                    .iter()
                    .map(|field| {
                        let member = &field.member;
                        quote!(&self.#member)
                    })
                    .collect::<Vec<_>>();
                let flex = fields.iter().map(|field| field.flex).collect::<Vec<_>>();
                let visible = fields
                    .iter()
                    .map(|field| field.visible.clone())
                    .collect::<Vec<_>>();
                let align_x = fields
                    .iter()
                    .map(|field| field.align_x.unwrap_or(Alignment::Stretch))
                    .collect::<Vec<_>>();
                let align_y = fields
                    .iter()
                    .map(|field| field.align_y.unwrap_or(Alignment::Stretch))
                    .collect::<Vec<_>>();
                arrangement_stretchable(
                    self.arrangement,
                    self.align,
                    &accessors,
                    &flex,
                    &align_x,
                    &align_y,
                    &visible,
                )
            }
            Shape::Enum(variants) => {
                let arms = variants.iter().map(|variant| {
                    variant.arms(quote!(false), |bindings| {
                        if let [binding] = bindings {
                            quote!(
                                ::ccineud_ui::widget::Measure::stretchable(&*#binding, _axis)
                            )
                        } else {
                            let accessors = bindings
                                .iter()
                                .map(|binding| quote!(&*#binding))
                                .collect::<Vec<_>>();
                            let flex = vec![0.0f32; accessors.len()];
                            let align_x = vec![Alignment::Stretch; accessors.len()];
                            let align_y = vec![Alignment::Stretch; accessors.len()];
                            arrangement_stretchable(
                                self.arrangement,
                                self.align,
                                &accessors,
                                &flex,
                                &align_x,
                                &align_y,
                                &vec![None::<Expr>; accessors.len()],
                            )
                        }
                    })
                });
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
    /// `test` gated by this field's visibility expression.
    fn visible_test(&self, test: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
        match &self.visible {
            Some(expr) => quote!((#expr) && (#test)),
            None => test,
        }
    }

    /// A statement that runs only while this field is visible.
    fn guarded(&self, body: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
        match &self.visible {
            Some(expr) => quote! {
                if #expr {
                    #body
                }
            },
            None => body,
        }
    }

    fn click_bound(&self, event_ctx: &Type) -> proc_macro2::TokenStream {
        if self.event_ctx.is_some() {
            return quote!(::ccineud_ui::widget::HitTest);
        }
        match &self.click {
            Some(ClickSpec { path: Some(_), .. }) => {
                quote!(::ccineud_ui::seq::IndexedEvents<#event_ctx>)
            }
            _ => quote!(
                ::ccineud_ui::input::Click<#event_ctx>
                    + ::ccineud_ui::widget::HitTest
            ),
        }
    }

    fn click_check(
        &self,
        event_ctx: &Ident,
        event_ctx_ty: &Type,
        event: &Ident,
    ) -> proc_macro2::TokenStream {
        let member = &self.member;
        if let Some(map) = &self.event_ctx {
            let name = &map.name;
            let expr = &map.expr;
            let handler = match &self.click {
                Some(click) => {
                    let method = &click.method;
                    quote!(#method(self, #event_ctx, #event);)
                }
                None => quote!(),
            };
            return quote! {
                if ::ccineud_ui::widget::HitTest::hit_test(&self.#member, #event.position) {
                    let mut __field = ::core::mem::take(&mut self.#member);
                    {
                        let #name = &mut *#event_ctx;
                        let mut __mapped = #expr;
                        ::ccineud_ui::input::Click::on_click(
                            &mut __field,
                            &mut __mapped,
                            #event,
                        );
                    }
                    self.#member = __field;
                    #handler
                    return;
                }
            };
        }
        let Some(click) = &self.click else {
            return quote! {
                if ::ccineud_ui::widget::HitTest::hit_test(&self.#member, #event.position) {
                    ::ccineud_ui::input::Click::<#event_ctx_ty>::on_click(&mut self.#member, #event_ctx, #event);
                    return;
                }
            };
        };
        let method = &click.method;
        let target = if click.no_child {
            quote!()
        } else {
            quote!(::ccineud_ui::input::Click::<#event_ctx_ty>::on_click(&mut self.#member, #event_ctx, #event);)
        };
        match &click.path {
            None => quote! {
                if ::ccineud_ui::widget::HitTest::hit_test(&self.#member, #event.position) {
                    #target
                    #method(self, #event_ctx, #event);
                    return;
                }
            },
            Some(_) => {
                let target = if click.no_child {
                    quote!()
                } else {
                    quote!(::ccineud_ui::seq::IndexedEvents::<#event_ctx_ty>::on_click_at(&mut self.#member, index, #event_ctx, #event);)
                };
                quote! {
                    if let Some(index) = ::ccineud_ui::seq::IndexedEvents::<#event_ctx_ty>::hit_index(&self.#member, #event.position) {
                        #target
                        #method(self, #event_ctx, index, #event);
                        return;
                    }
                }
            }
        }
    }

    fn input_call(
        &self,
        event_ctx: &Ident,
        event_ctx_ty: &Type,
        event: &proc_macro2::TokenStream,
    ) -> proc_macro2::TokenStream {
        let member = &self.member;
        if let Some(map) = &self.event_ctx {
            let name = &map.name;
            let expr = &map.expr;
            let handler = match &self.input {
                Some(method) => quote!(#method(self, #event_ctx, #event);),
                None => quote!(),
            };
            return quote! {
                let mut __field = ::core::mem::take(&mut self.#member);
                {
                    let #name = &mut *#event_ctx;
                    let mut __mapped = #expr;
                    ::ccineud_ui::input::Input::on_input(&mut __field, &mut __mapped, #event);
                }
                self.#member = __field;
                #handler
            };
        }
        let target = quote!(::ccineud_ui::input::Input::<#event_ctx_ty>::on_input(&mut self.#member, #event_ctx, #event););
        match &self.input {
            Some(method) => quote! {
                #target
                #method(self, #event_ctx, #event);
            },
            None => target,
        }
    }
}

impl VariantSpec {
    /// Match arm that applies `body` to the bindings of the variant's widget
    /// fields; `unit` is the body of a unit variant.
    fn arms(
        &self,
        unit: proc_macro2::TokenStream,
        body: impl FnOnce(&[Ident]) -> proc_macro2::TokenStream,
    ) -> proc_macro2::TokenStream {
        let ident = &self.ident;
        match &self.kind {
            VariantKind::Unit => quote! {
                Self::#ident => {
                    #unit
                },
            },
            VariantKind::Tuple(fields) => {
                let bindings = tuple_bindings(fields.len());
                let body = body(&bindings);
                quote! {
                    Self::#ident(#(#bindings),*) => {
                        #body
                    },
                }
            }
            VariantKind::Struct(fields) => {
                let bindings = tuple_bindings(fields.len());
                let patterns = fields
                    .iter()
                    .zip(bindings.iter())
                    .map(|(field, binding)| {
                        let member = &field.member;
                        quote!(#member: #binding)
                    })
                    .collect::<Vec<_>>();
                let body = body(&bindings);
                quote! {
                    Self::#ident { #(#patterns,)* .. } => {
                        #body
                    },
                }
            }
        }
    }
}

/// Measure body of widget fields arranged as `arrangement`, separated by
/// `gap` on the main axis.
fn arrangement_measure(
    arrangement: Arrangement,
    gap: f32,
    accessors: &[proc_macro2::TokenStream],
    visible: &[Option<Expr>],
) -> proc_macro2::TokenStream {
    if accessors.is_empty() {
        return quote!(::ccineud_ui::paint::Size::default());
    }
    match arrangement {
        Arrangement::Row => {
            let steps = accessors.iter().zip(visible).map(|(accessor, visible)| {
                let step = quote! {
                    if count > 0 {
                        width += #gap;
                    }
                    let size = ::ccineud_ui::widget::Measure::measure(#accessor, &mut *_cx);
                    width += size.w;
                    height = height.max(size.h);
                    count += 1;
                };
                conditional(visible.as_ref(), step)
            });
            quote! {
                let mut width = 0.0f32;
                let mut height = 0.0f32;
                let mut count = 0usize;
                #(#steps)*
                ::ccineud_ui::paint::Size { w: width, h: height }
            }
        }
        Arrangement::Column => {
            let steps = accessors.iter().zip(visible).map(|(accessor, visible)| {
                let step = quote! {
                    if count > 0 {
                        height += #gap;
                    }
                    let size = ::ccineud_ui::widget::Measure::measure(#accessor, &mut *_cx);
                    width = width.max(size.w);
                    height += size.h;
                    count += 1;
                };
                conditional(visible.as_ref(), step)
            });
            quote! {
                let mut width = 0.0f32;
                let mut height = 0.0f32;
                let mut count = 0usize;
                #(#steps)*
                ::ccineud_ui::paint::Size { w: width, h: height }
            }
        }
        Arrangement::Stack => {
            let steps = accessors.iter().zip(visible).map(|(accessor, visible)| {
                let step = quote! {
                    let size = ::ccineud_ui::widget::Measure::measure(#accessor, &mut *_cx);
                    width = width.max(size.w);
                    height = height.max(size.h);
                };
                conditional(visible.as_ref(), step)
            });
            quote! {
                let mut width = 0.0f32;
                let mut height = 0.0f32;
                #(#steps)*
                ::ccineud_ui::paint::Size { w: width, h: height }
            }
        }
    }
}

/// Layout body of widget fields arranged as `arrangement`, separated by `gap`
/// on the main axis and placed by `align` on the cross axis.
///
/// Each field is measured here, because the layout pass does not carry the
/// sizes of the measure pass. `flex` holds the parent-given weight of each field
/// and is ignored for fields that report themselves unstretchable on the main
/// axis; `fields` holds the shared and mutable accessors of one widget field
/// each.
fn arrangement_layout(
    arrangement: Arrangement,
    align: Alignment,
    gap: f32,
    fields: &[(proc_macro2::TokenStream, proc_macro2::TokenStream)],
    flex: &[f32],
    align_x: &[Alignment],
    align_y: &[Alignment],
    visible: &[Option<Expr>],
) -> proc_macro2::TokenStream {
    if fields.is_empty() {
        return quote!();
    }
    let align = alignment_tokens(align);
    let count = fields.len();
    match arrangement {
        Arrangement::Row => {
            let measure_steps = fields.iter().enumerate().map(|(index, (shared, _))| {
                let weight = flex[index];
                let step = quote! {
                    let size = ::ccineud_ui::widget::Measure::measure(
                        #shared,
                        &mut ::ccineud_ui::widget::MeasureCtx {
                            text: _cx.text,
                            scale: _cx.scale,
                            font_size: _cx.font_size,
                        },
                    );
                    measured[count] = size;
                    bases[count] = size.w;
                    weights[count] = if ::ccineud_ui::widget::Measure::stretchable(
                        #shared,
                        ::ccineud_ui::widget::Axis::Row,
                    ) {
                        #weight
                    } else {
                        0.0f32
                    };
                    count += 1;
                };
                conditional(visible[index].as_ref(), step)
            });
            let place_steps = fields.iter().enumerate().map(|(index, (shared, mutable))| {
                let step = quote! {
                    let size = measured[slot];
                    let extent = extents[slot];
                    let (top, bottom) = ::ccineud_ui::container::align_cross(
                        #align,
                        _rect.min.y,
                        _rect.max.y,
                        size.h,
                        ::ccineud_ui::widget::Measure::stretchable(
                            #shared,
                            ::ccineud_ui::widget::Axis::Column,
                        ),
                    );
                    let child_rect = ::ccineud_ui::__private::Rect::from_corners(
                        ::ccineud_ui::__private::Vec2::new(cursor, top),
                        ::ccineud_ui::__private::Vec2::new(cursor + extent, bottom),
                    );
                    ::ccineud_ui::widget::Layout::layout(#mutable, child_rect, &mut *_cx);
                    cursor += extent + #gap;
                    slot += 1;
                };
                conditional_with_else(
                    visible[index].as_ref(),
                    step,
                    quote!(::ccineud_ui::widget::Focus::clear_focus(#mutable);),
                )
            });
            quote! {
                let mut measured = [::ccineud_ui::paint::Size::default(); #count];
                let mut bases = [0.0f32; #count];
                let mut weights = [0.0f32; #count];
                let mut count = 0usize;
                #(#measure_steps)*
                let extents = ::ccineud_ui::container::flex_sizes(
                    _rect.max.x - _rect.min.x,
                    &bases[..count],
                    &weights[..count],
                    #gap,
                );
                let mut cursor = _rect.min.x;
                let mut slot = 0usize;
                #(#place_steps)*
            }
        }
        Arrangement::Column => {
            let measure_steps = fields.iter().enumerate().map(|(index, (shared, _))| {
                let weight = flex[index];
                let step = quote! {
                    let size = ::ccineud_ui::widget::Measure::measure(
                        #shared,
                        &mut ::ccineud_ui::widget::MeasureCtx {
                            text: _cx.text,
                            scale: _cx.scale,
                            font_size: _cx.font_size,
                        },
                    );
                    measured[count] = size;
                    bases[count] = size.h;
                    weights[count] = if ::ccineud_ui::widget::Measure::stretchable(
                        #shared,
                        ::ccineud_ui::widget::Axis::Column,
                    ) {
                        #weight
                    } else {
                        0.0f32
                    };
                    count += 1;
                };
                conditional(visible[index].as_ref(), step)
            });
            let place_steps = fields.iter().enumerate().map(|(index, (shared, mutable))| {
                let step = quote! {
                    let size = measured[slot];
                    let extent = extents[slot];
                    let (left, right) = ::ccineud_ui::container::align_cross(
                        #align,
                        _rect.min.x,
                        _rect.max.x,
                        size.w,
                        ::ccineud_ui::widget::Measure::stretchable(
                            #shared,
                            ::ccineud_ui::widget::Axis::Row,
                        ),
                    );
                    let child_rect = ::ccineud_ui::__private::Rect::from_corners(
                        ::ccineud_ui::__private::Vec2::new(left, cursor),
                        ::ccineud_ui::__private::Vec2::new(right, cursor + extent),
                    );
                    ::ccineud_ui::widget::Layout::layout(#mutable, child_rect, &mut *_cx);
                    cursor += extent + #gap;
                    slot += 1;
                };
                conditional_with_else(
                    visible[index].as_ref(),
                    step,
                    quote!(::ccineud_ui::widget::Focus::clear_focus(#mutable);),
                )
            });
            quote! {
                let mut measured = [::ccineud_ui::paint::Size::default(); #count];
                let mut bases = [0.0f32; #count];
                let mut weights = [0.0f32; #count];
                let mut count = 0usize;
                #(#measure_steps)*
                let extents = ::ccineud_ui::container::flex_sizes(
                    _rect.max.y - _rect.min.y,
                    &bases[..count],
                    &weights[..count],
                    #gap,
                );
                let mut cursor = _rect.min.y;
                let mut slot = 0usize;
                #(#place_steps)*
            }
        }
        Arrangement::Stack => {
            let measure_steps = fields.iter().enumerate().map(|(index, (shared, _))| {
                let step = quote! {
                    measured[#index] = ::ccineud_ui::widget::Measure::measure(
                        #shared,
                        &mut ::ccineud_ui::widget::MeasureCtx {
                            text: _cx.text,
                            scale: _cx.scale,
                            font_size: _cx.font_size,
                        },
                    );
                };
                conditional(visible[index].as_ref(), step)
            });
            let place_steps = fields.iter().enumerate().map(|(index, (shared, mutable))| {
                let align_x = alignment_tokens(align_x[index]);
                let align_y = alignment_tokens(align_y[index]);
                let step = quote! {
                    let size = measured[#index];
                    let (left, right) = ::ccineud_ui::container::align_cross(
                        #align_x,
                        _rect.min.x,
                        _rect.max.x,
                        size.w,
                        ::ccineud_ui::widget::Measure::stretchable(
                            #shared,
                            ::ccineud_ui::widget::Axis::Row,
                        ),
                    );
                    let (top, bottom) = ::ccineud_ui::container::align_cross(
                        #align_y,
                        _rect.min.y,
                        _rect.max.y,
                        size.h,
                        ::ccineud_ui::widget::Measure::stretchable(
                            #shared,
                            ::ccineud_ui::widget::Axis::Column,
                        ),
                    );
                    let child_rect = ::ccineud_ui::__private::Rect::from_corners(
                        ::ccineud_ui::__private::Vec2::new(left, top),
                        ::ccineud_ui::__private::Vec2::new(right, bottom),
                    );
                    ::ccineud_ui::widget::Layout::layout(#mutable, child_rect, &mut *_cx);
                };
                conditional_with_else(
                    visible[index].as_ref(),
                    step,
                    quote!(::ccineud_ui::widget::Focus::clear_focus(#mutable);),
                )
            });
            quote! {
                let mut measured = [::ccineud_ui::paint::Size::default(); #count];
                #(#measure_steps)*
                #(#place_steps)*
            }
        }
    }
}

/// Stretchability body of widget fields arranged as `arrangement`.
///
/// A sequence container can use extra space on its main axis only when it
/// passes that space to a stretchable field, and on its cross axis according to
/// `align`; a stack passes the whole rectangle to every field.
fn arrangement_stretchable(
    arrangement: Arrangement,
    align: Alignment,
    accessors: &[proc_macro2::TokenStream],
    flex: &[f32],
    align_x: &[Alignment],
    align_y: &[Alignment],
    visible: &[Option<Expr>],
) -> proc_macro2::TokenStream {
    if accessors.is_empty() {
        return quote!(false);
    }
    let cross_checks = accessors.iter().zip(visible).map(|(accessor, visible)| {
        visible_and(
            visible.as_ref(),
            quote! {
            ::ccineud_ui::widget::Measure::stretchable(#accessor, _axis)
            },
        )
    });
    match arrangement {
        Arrangement::Stack => {
            let row_checks =
                accessors
                    .iter()
                    .zip(visible)
                    .enumerate()
                    .map(|(index, (accessor, visible))| {
                        let align = alignment_tokens(align_x[index]);
                        visible_and(
                            visible.as_ref(),
                            quote! {
                            ::ccineud_ui::container::align_uses_space(
                                #align,
                                ::ccineud_ui::widget::Measure::stretchable(
                                    #accessor,
                                    ::ccineud_ui::widget::Axis::Row,
                                ),
                            )
                            },
                        )
                    });
            let column_checks =
                accessors
                    .iter()
                    .zip(visible)
                    .enumerate()
                    .map(|(index, (accessor, visible))| {
                        let align = alignment_tokens(align_y[index]);
                        visible_and(
                            visible.as_ref(),
                            quote! {
                            ::ccineud_ui::container::align_uses_space(
                                #align,
                                ::ccineud_ui::widget::Measure::stretchable(
                                    #accessor,
                                    ::ccineud_ui::widget::Axis::Column,
                                ),
                            )
                            },
                        )
                    });
            quote! {
                match _axis {
                    ::ccineud_ui::widget::Axis::Row => false #(|| #row_checks)*,
                    ::ccineud_ui::widget::Axis::Column => false #(|| #column_checks)*,
                }
            }
        }
        Arrangement::Row | Arrangement::Column => {
            let main = match arrangement {
                Arrangement::Row => quote!(::ccineud_ui::widget::Axis::Row),
                _ => quote!(::ccineud_ui::widget::Axis::Column),
            };
            let main_checks = flex
                .iter()
                .zip(accessors)
                .zip(visible)
                .filter(|((weight, _), _)| **weight > 0.0)
                .map(|((_, accessor), visible)| {
                    visible_and(
                        visible.as_ref(),
                        quote! {
                        ::ccineud_ui::widget::Measure::stretchable(#accessor, #main)
                        },
                    )
                });
            let cross = match align {
                Alignment::Start => quote!(false),
                Alignment::Center | Alignment::End => quote!(true),
                Alignment::Stretch => quote!(false #(|| #cross_checks)*),
            };
            quote! {
                match _axis {
                    #main => false #(|| #main_checks)*,
                    _ => #cross,
                }
            }
        }
    }
}

/// Tokens of one cross-axis alignment value.
fn alignment_tokens(align: Alignment) -> proc_macro2::TokenStream {
    match align {
        Alignment::Start => quote!(::ccineud_ui::widget::Align::Start),
        Alignment::Center => quote!(::ccineud_ui::widget::Align::Center),
        Alignment::End => quote!(::ccineud_ui::widget::Align::End),
        Alignment::Stretch => quote!(::ccineud_ui::widget::Align::Stretch),
    }
}

/// A statement that runs only while the field is visible.
fn conditional(visible: Option<&Expr>, body: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    match visible {
        Some(expr) => quote! {
            if #expr {
                #body
            }
        },
        None => body,
    }
}

/// A statement for the visible case and another for the hidden case.
fn conditional_with_else(
    visible: Option<&Expr>,
    body: proc_macro2::TokenStream,
    hidden: proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    match visible {
        Some(expr) => quote! {
            if #expr {
                #body
            } else {
                #hidden
            }
        },
        None => body,
    }
}

/// `test` narrowed by the field's visibility when it has one.
fn visible_and(visible: Option<&Expr>, test: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    match visible {
        Some(expr) => quote!((#expr) && (#test)),
        None => test,
    }
}

fn tuple_bindings(count: usize) -> Vec<Ident> {
    (0..count)
        .map(|index| format_ident!("field{}", index))
        .collect()
}

impl Parse for IndexPath {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        while input.peek(Ident) {
            input.parse::<Ident>()?;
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
        Ok(IndexPath)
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..])]
                tabs: Row<Button>,
            }
            "#,
        )
        .expect("path form must expand");
        assert!(tokens.contains("hit_index"));
        assert!(tokens.contains("on_tab"));
        assert!(tokens.contains("index"));
    }

    #[test]
    fn accepts_a_root_path() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_item, path = child.children[..])]
                panel: Region<Row<Button>>,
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(path = children[..])]
                #[ui(on_click = Self::on_tab)]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..], no_child)]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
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
    fn accepts_a_layout_and_a_gap() {
        expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = stack, gap = 6.0)]
            struct Panel {
                #[ui(widget)]
                body: Button,
            }
            "#,
        )
        .expect("layout and gap must expand");
    }

    #[test]
    fn accepts_field_alignments_in_a_stack() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = stack)]
            struct Panel {
                #[ui(widget)]
                fill: Button,
                #[ui(widget, align_x = end, align_y = start)]
                corner: Button,
            }
            "#,
        )
        .expect("field alignments must expand");
        assert!(tokens.contains("align_cross"));
        assert!(tokens.contains("align_uses_space"));
        assert!(tokens.contains("pointer_position"));
        assert!(tokens.contains("is_pointer_release"));
    }

    #[test]
    fn accepts_a_visibility_condition() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Panel {
                #[ui(widget, visible = self.shown)]
                body: Button,
            }
            "#,
        )
        .expect("a visibility condition must expand");
        assert!(tokens.contains("self . shown"));
    }

    #[test]
    fn rejects_visibility_without_a_widget_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Panel {
                #[ui(visible = self.shown)]
                shown: bool,
            }
            "#,
            "`visible` requires a widget field",
        );
    }

    #[test]
    fn rejects_visibility_on_enum_fields() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            enum Panel {
                Form(#[ui(visible = self.shown)] Button),
            }
            "#,
            "`visible` is not supported on enum variant fields",
        );
    }

    #[test]
    fn rejects_field_alignments_outside_a_stack() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = row)]
            struct Panel {
                #[ui(widget, align_x = start)]
                body: Button,
            }
            "#,
            "`align_x` and `align_y` require a struct field of a `layout = stack` container",
        );
    }

    #[test]
    fn rejects_field_alignments_on_enum_fields() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = stack)]
            enum Panel {
                Form(#[ui(align_y = start)] Button),
            }
            "#,
            "`align_x` and `align_y` require a struct field of a `layout = stack` container",
        );
    }

    #[test]
    fn rejects_an_unknown_layout() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = diagonal)]
            struct Panel {
                #[ui(widget)]
                body: Button,
            }
            "#,
            "unknown `ui` layout",
        );
    }

    #[test]
    fn rejects_path_without_on_click() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(path = children[..])]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[0])]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children[..].label)]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children)]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
            struct Bar {
                #[ui(widget)]
                #[ui(on_click = Self::on_tab, path = children.[..])]
                tabs: Row<Button>,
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
            #[ui(event_ctx = C)]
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
            #[ui(event_ctx = C, on_click_background = Self::on_background)]
            enum Dialog {
                None,
            }
            "#,
            "`on_click_background` is only supported on structs",
        );
    }

    #[test]
    fn accepts_an_alignment_and_a_flex_weight() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = row, gap = 4.0, align = center)]
            struct Panel {
                #[ui(widget)]
                left: Button,
                #[ui(widget, flex = 1.5)]
                right: Button,
            }
            "#,
        )
        .expect("align and flex must expand");
        assert!(tokens.contains("flex_sizes"));
        assert!(tokens.contains("align_cross"));
        assert!(tokens.contains("stretchable"));
        assert!(tokens.contains("Align :: Center"));
        assert!(tokens.contains("1.5"));
    }

    #[test]
    fn rejects_an_unknown_alignment() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = row, align = middle)]
            struct Panel {
                #[ui(widget)]
                body: Button,
            }
            "#,
            "unknown `ui` align",
        );
    }

    #[test]
    fn rejects_alignment_on_a_stack() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = stack, align = center)]
            struct Panel {
                #[ui(widget)]
                body: Button,
            }
            "#,
            "`align` requires `layout = row` or `layout = column`",
        );
    }

    #[test]
    fn rejects_flex_on_a_stack() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = stack)]
            struct Panel {
                #[ui(widget, flex = 1.0)]
                body: Button,
            }
            "#,
            "`flex` requires `layout = row` or `layout = column`",
        );
    }

    #[test]
    fn rejects_flex_on_an_enum_variant_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            enum Dialog {
                None,
                Button(#[ui(flex = 1.0)] Button),
            }
            "#,
            "`flex` is not supported on enum variant fields",
        );
    }

    #[test]
    fn rejects_flex_without_a_widget_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, layout = row)]
            struct Panel {
                #[ui(flex = 1.0)]
                label: String,
            }
            "#,
            "`flex` requires a widget field",
        );
    }

    #[test]
    fn the_default_render_impl_is_generic_over_a_painter_and_a_context() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Panel {
                #[ui(widget)]
                body: Button,
            }
            "#,
        )
        .expect("a plain widget must expand");

        assert!(tokens.contains("paint :: Painter"));
        assert!(tokens.contains("Render < R , C >"));
        assert!(tokens.contains("C : ? Sized"));
        assert!(tokens.contains("Button : :: ccineud_ui :: widget :: Render < R , C >"));
    }

    #[test]
    fn a_taken_renderer_name_is_bumped() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Panel<R, C> {
                #[ui(widget)]
                body: R,
            }
            "#,
        )
        .expect("a generic widget must expand");

        assert!(tokens.contains("R2"));
        assert!(tokens.contains("C2"));
        assert!(tokens.contains("R2 : :: ccineud_ui :: paint :: Painter"));
        assert!(tokens.contains("C2 : ? Sized"));
    }

    #[test]
    fn rejects_a_removed_render_mode() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, render = manual)]
            struct Page {
                #[ui(widget)]
                body: Button,
            }
            "#,
            "unknown `ui` attribute on the type",
        );
    }

    #[test]
    fn rejects_a_missing_event_ctx() {
        assert_error(
            r#"
            #[derive(Widget)]
            struct Page {
                #[ui(widget)]
                body: Button,
            }
            "#,
            "missing `#[ui(event_ctx = T)]`",
        );
    }

    #[test]
    fn a_render_bound_extends_the_renderer_bound() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C, render_bound = crate::view::ViewRenderer)]
            struct Page {
                #[ui(widget)]
                body: Button,
            }
            "#,
        )
        .expect("a render bound must expand");

        assert!(tokens.contains("paint :: Painter + crate :: view :: ViewRenderer"));
    }

    #[test]
    fn a_render_ctx_field_renders_through_the_mapped_context() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Page {
                #[ui(widget, render_ctx = ctx => PageCtx::new(&self.data))]
                middle: Middle,
            }
            "#,
        )
        .expect("a mapped render field must expand");

        assert!(tokens.contains(":: ccineud_ui :: __private :: render_with"));
        assert!(tokens.contains("PageCtx :: new"));
        assert!(
            !tokens.contains("Middle : :: ccineud_ui :: widget :: Render < R , C >"),
            "a mapped render field must not contribute a where bound: {tokens}"
        );
    }

    #[test]
    fn rejects_render_ctx_on_an_enum_variant_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            enum Dialog {
                None,
                Form(#[ui(render_ctx = ctx => PageCtx::new())] Button),
            }
            "#,
            "`render_ctx` is not supported on enum variant fields",
        );
    }

    #[test]
    fn an_event_ctx_expression_dispatches_through_the_mapped_context() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Page {
                #[ui(widget, event_ctx = ctx => Mapped::new(ctx, &mut self.data))]
                middle: Middle,
            }
            "#,
        )
        .expect("a mapped field must expand");

        assert!(tokens.contains(":: core :: mem :: take"));
        assert!(tokens.contains("Mapped :: new"));
        assert!(tokens.contains("__mapped"));
        assert!(tokens.contains("Middle : :: ccineud_ui :: widget :: HitTest"));
    }

    #[test]
    fn an_anonymous_context_lifetime_is_named_in_the_impl() {
        let tokens = expand_source(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = Mapped<'_, '_>)]
            struct Middle {
                #[ui(widget)]
                body: Button,
            }
            "#,
        )
        .expect("a lifetime context must expand");

        assert!(tokens.contains("'event_ctx0"));
        assert!(tokens.contains("'event_ctx1"));
        assert!(tokens.contains("Click < Mapped < 'event_ctx0 , 'event_ctx1 > >"));
    }

    #[test]
    fn rejects_event_ctx_on_an_enum_variant_field() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            enum Dialog {
                None,
                Form(#[ui(event_ctx = ctx => Mapped::new(ctx))] Button),
            }
            "#,
            "`event_ctx` is not supported on enum variant fields",
        );
    }

    #[test]
    fn rejects_event_ctx_with_a_path() {
        assert_error(
            r#"
            #[derive(Widget)]
            #[ui(event_ctx = C)]
            struct Page {
                #[ui(widget, on_click = Self::on_item, path = [..], event_ctx = ctx => Mapped::new(ctx))]
                items: Vec<Button>,
            }
            "#,
            "`event_ctx` cannot be combined with `path`",
        );
    }
}
