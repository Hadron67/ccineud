//! `ccineud-common`: the **shared game logic** of ccineud.
//!
//! This crate contains what `ccineud-main` and `ccineud-client` share:
//! expression evaluation, behavior content definitions, world rules and
//! protocol definitions. It does **not** carry resource file format parsing
//! (不承载资源文件格式解析): ZIP/YAML/SVG/XML/GLB/JSON parsing, coordinate and
//! colour file conversions and the resource-layer drawing/mesh data live in
//! `ccineud-resources`, which this crate depends on. Only game metadata and
//! expressions built on top of those resource-layer values are defined here.
//!
//! The crate holds:
//! * [`expression`]: the typed instruction-list expression language content uses
//!   to compute parameters, labels and variant predicates;
//! * [`proto`]: the messages between main and render, their payloads and their
//!   codecs;
//! * [`registry`]: behavior tables (element and line definitions, tags, tile
//!   types with their state ranges, terrain presets) with their deterministic
//!   content hash, and the client-owned resource tables (localization, element
//!   metadata, symbols and 3D models);
//! * [`manifest`]: pack manifest metadata filtering; reads `format`/`name` and
//!   hands the remaining pack record to the pack's handwritten loader;
//! * [`world`]: the object model (elements, nets, lines and waypoints), the
//!   finite terrain regions, the behavior pack and the mirrored simulation run
//!   state owned by each world;
//! * `content`: the built-in behavior pack, compiled only with the `content`
//!   feature, which only `ccineud-main` enables. Resource packs are client-side
//!   and are not built here.
//!
//! Rules that hold everywhere:
//! * no concrete implementation of I/O, wall clock, threads, random numbers or
//!   platform APIs; interface declarations such as the file-system
//!   request/event contract are allowed, with their implementations living in
//!   the platform crates. The crate compiles for wasm unchanged;
//! * only the standard library plus [`ccineud_util`] are used, so there is one
//!   definition of every wire type instead of one per side;
//! * content is descriptive: the engine dispatches on tags and expressions, never
//!   on a hard-coded element type;
//! * anything that is hashed or serialized is ordered by stable key, never by
//!   hash-map iteration order.

#![forbid(unsafe_code)]

use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;

/// Checks the field names of one loaded record and returns the selected field
/// cursors.
///
/// The macro expands the duplicate, unknown and missing-field checks for the
/// listed fields. `required` fields are returned unwrapped, `optional` fields
/// as `Option`, in the listed order. Errors carry the given field path and the
/// position of the offending field (or the record for a missing field).
macro_rules! record_fields {
    (
        $node:expr,
        $path:expr,
        required [$($req:ident),* $(,)?],
        optional [$($opt:ident),* $(,)?] $(,)?
    ) => {{
        let __records = $node.records()?;
        record_fields!(@fields &__records, $node, $path, required [$($req),*], optional [$($opt),*])
    }};
    (
        @fields $fields:expr,
        $node:expr,
        $path:expr,
        required [$($req:ident),* $(,)?],
        optional [$($opt:ident),* $(,)?] $(,)?
    ) => {{
        let __fields = $fields;
        let __path: &str = $path;
        let __known: &[&str] = &[$(stringify!($req)),*, $(stringify!($opt)),*];
        for (__index, (__key, __value)) in __fields.iter().enumerate() {
            if __fields[..__index].iter().any(|(__other, _)| __other == __key) {
                return ::core::result::Result::Err(
                    __value.error(format!("{}: duplicate field `{}`", __path, __key)),
                );
            }
            if !__known.contains(&__key.as_ref()) {
                return ::core::result::Result::Err(
                    __value.error(format!("{}: unknown field `{}`", __path, __key)),
                );
            }
        }
        ::core::result::Result::Ok((
            $({
                let __name = stringify!($req);
                __fields
                    .iter()
                    .find(|(__key, _)| __key.as_ref() == __name)
                    .map(|(_, __value)| __value.clone())
                    .ok_or_else(|| {
                        $node.error(format!("{}: missing field `{}`", __path, __name))
                    })?
            },)*
            $({
                let __name = stringify!($opt);
                __fields
                    .iter()
                    .find(|(__key, _)| __key.as_ref() == __name)
                    .map(|(_, __value)| __value.clone())
            },)*
        ))
    }};
}

/// Adds the field path to the message of a loading error without moving its
/// location or reference chain.
pub(crate) fn read_at<T>(
    _node: &NodeCursor<'_>,
    path: &str,
    value: Result<T, PackError>,
) -> Result<T, PackError> {
    value.map_err(|mut error| {
        error.message = format!("{path}: {}", error.message).into_boxed_str();
        error
    })
}

/// Returns the single variant name and payload of an enum written as a
/// single-key mapping.
pub(crate) fn load_enum_variant<'a>(
    node: &NodeCursor<'a>,
    path: &str,
    name: &str,
) -> Result<(Box<str>, NodeCursor<'a>), PackError> {
    let fields = read_at(node, path, node.records())?;
    if fields.len() != 1 {
        return Err(node.error(format!(
            "{path}: expected a single-key mapping for a variant of `{name}`, found {} keys",
            fields.len()
        )));
    }
    let (variant, payload) = fields.into_iter().next().expect("one field");
    Ok((variant, payload))
}

/// Loads an `Option` written as `none` or a single-key `some` mapping.
pub(crate) fn load_option<T>(
    node: &NodeCursor<'_>,
    path: &str,
    load: impl FnOnce(&NodeCursor<'_>, &str) -> Result<T, PackError>,
) -> Result<Option<T>, PackError> {
    if node.kind() == ccineud_resources::node::NodeKind::Str {
        let text = load_string_value(node, path)?;
        if text == "none" {
            return Ok(None);
        }
        return Err(node.error(format!(
            "{path}: expected `none` or a single-key `some` mapping, found `{text}`"
        )));
    }
    let (variant, payload) = load_enum_variant(node, path, "Option")?;
    if variant.as_ref() == "some" {
        return load(&payload, &format!("{path}.some")).map(Some);
    }
    Err(node.error(format!("{path}: unknown variant `{variant}` of `Option`")))
}

fn load_string_value<'a>(node: &NodeCursor<'a>, path: &str) -> Result<&'a str, PackError> {
    read_at(node, path, node.string())
}

pub mod expression;
pub mod fs;
pub mod load;
pub mod manifest;
pub mod math;
pub mod proto;
pub mod registry;
mod resource_models;
pub mod world;

#[cfg(test)]
pub(crate) mod testing;
