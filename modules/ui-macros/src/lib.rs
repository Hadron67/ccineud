//! `#[derive(Widget)]`: the compile-time part of the static widget tree.
//!
//! The macro reads `#[ui(...)]` on the type and its fields and generates the
//! base `ccineud_ui` trait implementations plus the event dispatch for the
//! application context declared with `#[ui(ctx = T)]`. It does not add fields:
//! layout state stays in the declared leaves and containers.
//!
//! Attribute grammar (the doc's `#[ui::...]` spelling is not valid Rust for a
//! derive helper, so the field forms live inside the single helper attribute):
//!
//! * `#[ui(ctx = T)]`, `#[ui(layout = row | column | stack)]`,
//!   `#[ui(gap = N)]`, `#[ui(on_click_background = Self::handler)]` on the type;
//! * `#[ui(widget)]`, `#[ui(layout)]`, `#[ui(on_click = Self::handler)]`,
//!   `#[ui(on_click = Self::handler, no_child)]`, and
//!   `#[ui(on_input = Self::handler)]` on a field.
//!
//! Every widget field is constrained to implement the trait generated for it, so
//! a field marked as a widget but of an unsupported type fails to compile. The
//! dispatch bodies are filled in when the widget tree is implemented.

#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, parse_quote, Attribute, Data, DeriveInput, ExprPath, Fields, Generics,
    Ident, LitFloat, Type, WherePredicate,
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
    let ctx = type_context(input)?;
    let fields = widget_fields(input)?;

    let name = &input.ident;

    let measure_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::widget::Measure),
    );
    let layout_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::widget::Layout),
    );
    let render_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::widget::Render),
    );
    let hit_test_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::widget::HitTest),
    );
    let focus_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::widget::Focus),
    );
    let click_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::input::Click<#ctx>),
    );
    let input_generics = bounded_generics(
        &input.generics,
        &fields,
        quote!(::ccineud_ui::input::Input<#ctx>),
    );

    let (measure_impl, measure_ty, measure_where) = measure_generics.split_for_impl();
    let (layout_impl, layout_ty, layout_where) = layout_generics.split_for_impl();
    let (render_impl, render_ty, render_where) = render_generics.split_for_impl();
    let (hit_impl, hit_ty, hit_where) = hit_test_generics.split_for_impl();
    let (focus_impl, focus_ty, focus_where) = focus_generics.split_for_impl();
    let (click_impl, click_ty, click_where) = click_generics.split_for_impl();
    let (input_impl, input_ty, input_where) = input_generics.split_for_impl();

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
                todo!()
            }

            fn is_focused(&self) -> bool {
                todo!()
            }
        }

        impl #click_impl ::ccineud_ui::input::Click<#ctx> for #name #click_ty #click_where {
            fn on_click(&mut self, _ctx: &mut #ctx, _event: &::ccineud_ui::input::ClickEvent) {
                todo!()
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

fn type_context(input: &DeriveInput) -> syn::Result<Type> {
    let mut ctx = None;
    for attribute in input.attrs.iter().filter(|attr| attr.path().is_ident("ui")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("ctx") {
                ctx = Some(meta.value()?.parse::<Type>()?);
            } else if meta.path.is_ident("layout") {
                let _: Ident = meta.value()?.parse()?;
            } else if meta.path.is_ident("gap") {
                let _: LitFloat = meta.value()?.parse()?;
            } else if meta.path.is_ident("on_click_background") {
                let _: ExprPath = meta.value()?.parse()?;
            } else {
                return Err(meta.error("unknown `ui` attribute on the type"));
            }
            Ok(())
        })?;
    }
    ctx.ok_or_else(|| syn::Error::new_spanned(&input.ident, "missing `#[ui(ctx = T)]`"))
}

fn widget_fields(input: &DeriveInput) -> syn::Result<Vec<Type>> {
    let mut fields_out = Vec::new();
    match &input.data {
        Data::Struct(data) => collect_widget_fields(&data.fields, false, &mut fields_out)?,
        Data::Enum(data) => {
            for variant in &data.variants {
                let tuple_variant = matches!(variant.fields, Fields::Unnamed(_));
                collect_widget_fields(&variant.fields, tuple_variant, &mut fields_out)?;
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "`Widget` cannot be derived for a union",
            ));
        }
    }
    Ok(fields_out)
}

fn collect_widget_fields(
    fields: &Fields,
    tuple_variant: bool,
    out: &mut Vec<Type>,
) -> syn::Result<()> {
    for field in fields {
        let widget = field_is_widget(&field.attrs)?;
        if widget || tuple_variant {
            out.push(field.ty.clone());
        }
    }
    Ok(())
}

fn field_is_widget(attrs: &[Attribute]) -> syn::Result<bool> {
    let mut widget = false;
    for attribute in attrs.iter().filter(|attr| attr.path().is_ident("ui")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("widget") {
                widget = true;
                Ok(())
            } else if meta.path.is_ident("layout") {
                Ok(())
            } else if meta.path.is_ident("on_click") || meta.path.is_ident("on_input") {
                let _: ExprPath = meta.value()?.parse()?;
                widget = true;
                Ok(())
            } else if meta.path.is_ident("no_child") {
                Ok(())
            } else {
                Err(meta.error("unknown `ui` attribute on a field"))
            }
        })?;
    }
    Ok(widget)
}
