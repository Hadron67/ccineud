//! Assembly of single-line models and 3D models from parsed model files.
//!
//! This module implements the content-layer semantics of the model file
//! formats. The resource layer (`ccineud_resources::svg` and
//! `ccineud_resources::glb`) parses syntax and generic IR in the file's own
//! coordinate system: SVG files become their complete XML element tree plus
//! source-coordinate drawing instructions, while GLB files expose their complete
//! scene, node and mesh syntax together with source-coordinate geometry and
//! file positions. Here those parse results are interpreted and converted into
//! [`OneLineModelDef`] and [`Model3DDef`] values:
//!
//! * SVG: the complete syntax is read for `<ccineud:param>` declarations
//!   (the model parameter list in document order), `data-port` elements
//!   (`path`, `line`, `polyline`) that define ports, and
//!   `data-port-group`/`data-merge-group`/`data-main-port` that define port
//!   groups and their main port. Port anchors are derived from the element's
//!   drawing instructions after conversion from SVG's y-down frame to the
//!   game's y-up frame. The complete drawing of each non-main port element is
//!   skipped by a `BrIf` instruction while its port group is merged, while the
//!   main port element keeps its drawing; `<tspan data-l10n>` resolves an l10n key
//!   and `<tspan data-number>`/`<tspan data-text>` compile expressions against
//!   the model's own parameter list with `merged(group)` enabled. Labels are
//!   generated for text elements that have `tspan` children.
//! * GLB: the default scene is expanded with composed node transforms and
//!   converted to the game frame; default-scene `extras.params` declares the
//!   model parameter list and marker nodes provide the model ports in
//!   traversal order, mapping roles to external ports and waypoints.
//!
//! Model expressions are compiled once at resource-pack load time. Parameter
//! compatibility with a concrete behavior element definition is checked later
//! by [`crate::registry::bindings::ResourceBindings`].

use std::collections::{BTreeMap, HashSet};

use ccineud_resources::asset::ResourceAsset;
use ccineud_resources::error::{Location, PackError};
use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::glb::{
    self, Glb, GlbPrimitive, GlbPrimitiveMode, GlbTransform, RawJson as GlbRawJson,
    RawJsonKind as GlbRawJsonKind,
};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_resources::svg::{Svg, SvgAttribute, SvgContent, SvgElement};
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::compile;
use crate::expression::parse_type;
use crate::expression::{Expected, Variable};
use crate::expression::{Function, ParamSource, Type};
use crate::load::{model_bounds, symbol_bounds};
use crate::math::{BoundingBox, Vec3};
use crate::registry::model::{Model3DDef, ModelGeometrySlot, ModelParam, ModelPort, ModelPortId};
use crate::registry::param::validate_identifier;
use crate::registry::symbol::{
    OneLineModelDef, PortGroupDef, SymbolPort, SymbolShapeEntry, TextLabel, TextPart,
};
use crate::registry::L10nKey;

/// One SVG file loaded through the resource layer's byte parser.
///
/// The archive path and source text are kept only so that content-level
/// errors can still name a file and line/column until the node-tree loader
/// owns error positioning.
pub struct SvgFile {
    pub(crate) path: Box<str>,
    pub(crate) source: Box<str>,
    pub(crate) svg: Svg,
}

impl SvgFile {
    fn location(&self, offset: usize) -> Location {
        location_in_bytes(self.path.as_ref(), self.source.as_bytes(), offset)
    }

    fn error(&self, offset: usize, message: impl Into<Box<str>>) -> PackError {
        PackError::new(message).at(self.location(offset))
    }
}

fn location_in_bytes(path: &str, bytes: &[u8], offset: usize) -> Location {
    let offset = offset.min(bytes.len());
    let mut line = 1u32;
    let mut line_start = 0usize;
    for (index, byte) in bytes[..offset].iter().enumerate() {
        if *byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = String::from_utf8_lossy(&bytes[line_start..offset])
        .chars()
        .count()
        + 1;
    Location {
        file: Box::from(path),
        line,
        column: column as u32,
    }
}

impl ResourceAsset for SymbolShapeEntry {
    const EXTENSION: &'static str = ".svg";
    type Annotation = SvgFile;

    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, SvgFile), PackError> {
        let svg = ccineud_resources::svg::parse(bytes).map_err(|error| {
            PackError::new(error.message).at(location_in_bytes(path, bytes, error.offset))
        })?;
        let source = std::str::from_utf8(bytes)
            .map_err(|_| PackError::new("SVG file is not valid UTF-8"))?
            .to_owned()
            .into_boxed_str();
        Ok((
            SymbolShapeEntry(svg.shape.clone()),
            SvgFile {
                path: Box::from(path),
                source,
                svg,
            },
        ))
    }
}

fn at(location: &Location, message: impl Into<Box<str>>) -> PackError {
    PackError::new(message).at(location.clone())
}

/// One role key of a GLB port marker node.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum GlbRole {
    /// External port index.
    Port,
    /// Waypoint input port index.
    WaypointIn,
    /// Waypoint output port index.
    WaypointOut,
}

/// One GLB marker node with its derived model-space attachment data.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlbMarker {
    /// Location of the marker node.
    pub(crate) location: Location,
    /// Position in the game model frame.
    pub(crate) position: [f32; 3],
    /// Normalized normal in the game model frame.
    pub(crate) normal: [f32; 3],
    /// Normalized direction in the game model frame, or zero.
    pub(crate) direction: [f32; 3],
    /// Role assignments in the node's `extras`.
    pub(crate) roles: Vec<(GlbRole, u32)>,
}

/// A raw JSON value with the source location of each node.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawJson {
    /// Location of this JSON value.
    pub(crate) location: Location,
    /// Value payload.
    pub(crate) kind: RawJsonKind,
}

/// Payload of one [`RawJson`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RawJsonKind {
    /// `null`.
    Null,
    /// Boolean.
    Bool(bool),
    /// Finite JSON number.
    Number(f64),
    /// JSON string.
    String(Box<str>),
    /// JSON array.
    Array(Vec<RawJson>),
    /// JSON object with keys in source order.
    Object(Vec<RawJsonField>),
}

/// One key/value pair of a raw JSON object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawJsonField {
    /// Key text.
    pub(crate) name: Box<str>,
    /// Location of the key token.
    pub(crate) location: Location,
    /// Field value.
    pub(crate) value: RawJson,
}

/// GLB model metadata interpreted from a parsed file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlbAnnotation {
    /// Marker nodes reachable from the default scene in traversal order.
    pub(crate) markers: Vec<GlbMarker>,
    /// Raw default-scene `extras.params` value, when the field is present.
    pub(crate) params: Option<RawJson>,
}

fn is_xml_whitespace_text(text: &str) -> bool {
    text.chars()
        .all(|character| matches!(character, ' ' | '\t' | '\r' | '\n'))
}

fn attr<'a>(element: &'a SvgElement, name: &str) -> Option<&'a SvgAttribute> {
    element
        .attributes
        .iter()
        .find(|attribute| attribute.name.as_ref() == name)
}

fn unknown_data_error(file: &SvgFile, attribute: &SvgAttribute) -> PackError {
    let name = attribute.name.as_ref();
    let message = match name {
        "data-element" | "data-name" | "data-order" | "data-predicate" => {
            format!("attribute `{name}` is no longer supported")
        }
        _ => format!("unknown model attribute `{name}`"),
    };
    file.error(attribute.offset, message)
}

fn parse_u32(file: &SvgFile, attribute: &SvgAttribute, what: &str) -> Result<u32, PackError> {
    let text = attribute.value.as_ref();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(file.error(
            attribute.offset,
            format!(
                "attribute `{}` must be a non-negative integer, found `{text}`",
                attribute.name
            ),
        ));
    }
    let value = text
        .parse::<u32>()
        .map_err(|_| file.error(attribute.offset, format!("{what} is too large")))?;
    Ok(value)
}

fn parse_u16_attribute(
    file: &SvgFile,
    attribute: &SvgAttribute,
    what: &str,
) -> Result<u16, PackError> {
    let value = parse_u32(file, attribute, what)?;
    u16::try_from(value)
        .map_err(|_| file.error(attribute.offset, format!("{what} {value} is too large")))
}

fn parse_identifier_attribute(
    file: &SvgFile,
    attribute: &SvgAttribute,
) -> Result<Box<str>, PackError> {
    validate_identifier(attribute.value.as_ref(), true)
        .map_err(|message| file.error(attribute.offset, message))?;
    Ok(Box::from(attribute.value.as_ref()))
}

fn parse_model_type(file: &SvgFile, attribute: &SvgAttribute) -> Result<Type, PackError> {
    parse_type(attribute.value.as_ref()).map_err(|message| file.error(attribute.offset, message))
}

fn is_port_element(element: &SvgElement) -> bool {
    matches!(element.name.as_ref(), "path" | "line" | "polyline")
}

fn is_param_element(element: &SvgElement) -> bool {
    element.name.as_ref() == "ccineud:param"
}

fn is_tspan_element(element: &SvgElement) -> bool {
    element.name.as_ref() == "tspan"
}

fn is_text_element(element: &SvgElement) -> bool {
    element.name.as_ref() == "text"
}

fn allowed_svg_attribute(element_name: &str, attribute: &str) -> bool {
    if matches!(
        attribute,
        "id" | "class"
            | "fill"
            | "stroke"
            | "stroke-width"
            | "fill-opacity"
            | "stroke-opacity"
            | "font-size"
            | "text-anchor"
            | "fill-rule"
    ) {
        return true;
    }
    match element_name {
        "svg" => matches!(attribute, "width" | "height" | "version"),
        "g" => false,
        "path" => attribute == "d",
        "line" => matches!(attribute, "x1" | "y1" | "x2" | "y2"),
        "polyline" | "polygon" => attribute == "points",
        "rect" => matches!(attribute, "x" | "y" | "width" | "height" | "rx" | "ry"),
        "circle" => matches!(attribute, "cx" | "cy" | "r"),
        "text" => matches!(attribute, "x" | "y"),
        _ => false,
    }
}

fn validate_svg_syntax(file: &SvgFile) -> Result<(), PackError> {
    let root = file
        .svg
        .elements
        .first()
        .filter(|element| element.name.as_ref() == "svg")
        .ok_or_else(|| PackError::new("SVG model has no root `<svg>` element"))?;
    let root_ccineud = root
        .attributes
        .iter()
        .any(|attribute| attribute.name.as_ref() == "xmlns:ccineud");
    for element in &file.svg.elements {
        let name = element.name.as_ref();
        if name.contains(':') {
            if !(name == "ccineud:param" && root_ccineud) {
                return Err(file.error(element.offset, format!("unsupported element `<{name}>`")));
            }
        } else if !matches!(
            name,
            "svg"
                | "g"
                | "path"
                | "line"
                | "polyline"
                | "polygon"
                | "rect"
                | "circle"
                | "text"
                | "tspan"
        ) {
            return Err(file.error(element.offset, format!("unsupported element `<{name}>`")));
        }
        if name == "tspan" || name == "ccineud:param" {
            continue;
        }
        let is_root = element.parent.is_none();
        for attribute in &element.attributes {
            let attribute_name = attribute.name.as_ref();
            if attribute_name.starts_with("data-") || attribute_name == "xmlns" {
                continue;
            }
            if attribute_name.contains(':') {
                if is_root && attribute_name == "xmlns:ccineud" {
                    continue;
                }
                return Err(file.error(
                    attribute.offset,
                    format!("unsupported attribute `{attribute_name}` on `<{name}>`"),
                ));
            }
            if !allowed_svg_attribute(name, attribute_name) {
                return Err(file.error(
                    attribute.offset,
                    format!("unsupported attribute `{attribute_name}` on `<{name}>`"),
                ));
            }
        }
    }
    let mut text_ids: HashSet<Box<str>> = HashSet::new();
    for element in &file.svg.elements {
        if !is_text_element(element) {
            continue;
        }
        let Some(id) = attr(element, "id") else {
            continue;
        };
        if id.value.is_empty() {
            return Err(file.error(id.offset, "text element `id` must not be empty"));
        }
        if !text_ids.insert(id.value.clone()) {
            return Err(file.error(
                id.offset,
                format!("duplicate text element id `{}`", id.value),
            ));
        }
    }
    Ok(())
}

fn validate_data_attributes(file: &SvgFile) -> Result<(), PackError> {
    for element in &file.svg.elements {
        for attribute in &element.attributes {
            if !attribute.name.starts_with("data-") {
                continue;
            }
            match element.name.as_ref() {
                "tspan" | "ccineud:param" => {}
                "path" | "line" | "polyline" => {
                    if !matches!(
                        attribute.name.as_ref(),
                        "data-port" | "data-port-group" | "data-merge-group" | "data-main-port"
                    ) {
                        return Err(unknown_data_error(file, attribute));
                    }
                }
                _ => return Err(unknown_data_error(file, attribute)),
            }
        }
    }
    Ok(())
}

fn collect_params(file: &SvgFile, root: usize) -> Result<Vec<ModelParam>, PackError> {
    let mut params = Vec::new();
    let mut names: HashSet<Box<str>> = HashSet::new();
    for element in &file.svg.elements {
        if !is_param_element(element) {
            continue;
        }
        if element.parent != Some(root) {
            return Err(file.error(
                element.offset,
                "`<ccineud:param>` must be a direct child of the root `<svg>` element",
            ));
        }
        for content in &element.content {
            match content {
                SvgContent::Child(_) => {
                    return Err(file.error(
                        element.offset,
                        "`<ccineud:param>` must not contain child elements",
                    ))
                }
                SvgContent::Text(text) if !is_xml_whitespace_text(text) => {
                    return Err(file.error(
                        element.offset,
                        "`<ccineud:param>` must not contain character data",
                    ))
                }
                SvgContent::Text(_) => {}
            }
        }
        let mut name: Option<&SvgAttribute> = None;
        let mut typ: Option<&SvgAttribute> = None;
        for attribute in &element.attributes {
            match attribute.name.as_ref() {
                "name" if name.is_none() => name = Some(attribute),
                "type" if typ.is_none() => typ = Some(attribute),
                "name" | "type" => {
                    return Err(file.error(
                        attribute.offset,
                        format!("duplicate parameter attribute `{}`", attribute.name),
                    ))
                }
                other => {
                    return Err(file.error(
                        attribute.offset,
                        format!("`<ccineud:param>` does not accept attribute `{other}`"),
                    ))
                }
            }
        }
        let name = name.ok_or_else(|| {
            file.error(
                element.offset,
                "parameter declaration is missing the `name` attribute",
            )
        })?;
        let typ = typ.ok_or_else(|| {
            file.error(
                element.offset,
                "parameter declaration is missing the `type` attribute",
            )
        })?;
        let name_box = parse_identifier_attribute(file, name)?;
        if !names.insert(name_box.clone()) {
            return Err(file.error(
                name.offset,
                format!("duplicate model parameter name `{}`", name_box),
            ));
        }
        let typ = parse_model_type(file, typ)?;
        params.push(ModelParam {
            name: Str::Dynamic(name_box),
            typ,
        });
    }
    Ok(params)
}

struct PortInfo {
    element: usize,
    port_index: u32,
    group: u32,
    merge: u32,
    main: bool,
    port: SymbolPort,
    port_location: Location,
    merge_location: Location,
    main_location: Option<Location>,
}

fn shape_port_anchor(insts: &[DrawInst]) -> Option<(Vec2<f32>, Vec2<f32>)> {
    let mut current: Option<Vec2<f32>> = None;
    let mut position: Option<Vec2<f32>> = None;
    let mut direction = Vec2::ZERO;
    for inst in insts {
        match inst {
            DrawInst::MoveTo(to) => {
                current = Some(*to);
                position = Some(*to);
                direction = Vec2::ZERO;
            }
            DrawInst::LineTo(to) => {
                if let Some(previous) = current {
                    let delta = *to - previous;
                    if delta.x != 0.0 || delta.y != 0.0 {
                        let length = (delta.x * delta.x + delta.y * delta.y).sqrt();
                        if length > 0.0 && length.is_finite() {
                            direction = Vec2::new(delta.x / length, delta.y / length);
                        }
                    }
                }
                current = Some(*to);
                position = Some(*to);
            }
            _ => {}
        }
    }
    position.map(|position| (position, direction))
}

fn collect_ports(
    file: &SvgFile,
    shape: &SymbolShape,
) -> Result<(Vec<PortInfo>, Vec<PortGroupDef>), PackError> {
    let mut ports: Vec<PortInfo> = Vec::new();
    for (element_index, element) in file.svg.elements.iter().enumerate() {
        let Some(port_attr) = attr(element, "data-port") else {
            for name in ["data-port-group", "data-merge-group", "data-main-port"] {
                if let Some(attribute) = attr(element, name) {
                    return Err(file.error(
                        attribute.offset,
                        format!("attribute `{name}` requires `data-port` on the same element"),
                    ));
                }
            }
            continue;
        };
        if !is_port_element(element) {
            return Err(file.error(
                port_attr.offset,
                "`data-port` is only allowed on `<path>`, `<line>` and `<polyline>` elements",
            ));
        }
        let port_index = parse_u32(file, port_attr, "port index")?;
        if port_index > u32::from(u16::MAX) {
            return Err(file.error(
                port_attr.offset,
                format!("port index {port_index} is too large"),
            ));
        }
        let group_attr = attr(element, "data-port-group").ok_or_else(|| {
            file.error(
                element.offset,
                "a `data-port` element must declare `data-port-group`",
            )
        })?;
        let merge_attr = attr(element, "data-merge-group").ok_or_else(|| {
            file.error(
                element.offset,
                "a `data-port` element must declare `data-merge-group`",
            )
        })?;
        let group = u32::from(parse_u16_attribute(file, group_attr, "port group")?);
        let merge = u32::from(parse_u16_attribute(file, merge_attr, "merge group")?);
        let main_attr = attr(element, "data-main-port");
        let main = match main_attr {
            Some(attribute) => {
                if attribute.value.as_ref() != "true" {
                    return Err(file.error(
                        attribute.offset,
                        "`data-main-port` must be `true` when present",
                    ));
                }
                true
            }
            None => false,
        };
        let Some((position, direction)) = shape
            .draw_insts
            .get(element.drawing.clone())
            .and_then(shape_port_anchor)
        else {
            return Err(file.error(
                element.offset,
                "port element has no computable endpoint or direction",
            ));
        };
        if !position.x.is_finite()
            || !position.y.is_finite()
            || !direction.x.is_finite()
            || !direction.y.is_finite()
        {
            return Err(file.error(element.offset, "port position or direction is not finite"));
        }
        ports.push(PortInfo {
            element: element_index,
            port_index,
            group,
            merge,
            main,
            port: SymbolPort {
                pos: position,
                direction,
            },
            port_location: file.location(port_attr.offset),
            merge_location: file.location(merge_attr.offset),
            main_location: main_attr.map(|attribute| file.location(attribute.offset)),
        });
    }
    ports.sort_by_key(|port| port.port_index);
    for (expected, port) in ports.iter().enumerate() {
        if port.port_index as usize > expected {
            return Err(at(
                &port.port_location,
                format!(
                    "port indices must be contiguous from 0; expected {expected}, found {}",
                    port.port_index
                ),
            ));
        }
        if port.port_index as usize != expected {
            return Err(at(
                &port.port_location,
                format!("duplicate port index {}", port.port_index),
            ));
        }
    }
    let group_count = ports
        .iter()
        .map(|port| port.group as usize + 1)
        .max()
        .unwrap_or(0);
    let mut group_ports: Vec<Vec<usize>> = vec![Vec::new(); group_count];
    for (port_index, port) in ports.iter().enumerate() {
        group_ports[port.group as usize].push(port_index);
    }
    for (group, members) in group_ports.iter().enumerate() {
        if members.is_empty() {
            return Err(file.error(
                file.svg
                    .elements
                    .first()
                    .map(|element| element.offset)
                    .expect("root exists"),
                format!("port groups must be contiguous from 0; group {group} has no ports"),
            ));
        }
    }
    let mut definitions = Vec::with_capacity(group_count);
    for (group, members) in group_ports.iter().enumerate() {
        let merge = ports[members[0]].merge;
        for &port_index in &members[1..] {
            if ports[port_index].merge != merge {
                return Err(at(
                    &ports[port_index].merge_location,
                    format!(
                        "ports of group {group} declare different merge groups ({} and {})",
                        merge, ports[port_index].merge
                    ),
                ));
            }
        }
        let mut explicit_main: Option<usize> = None;
        for &port_index in members {
            if ports[port_index].main {
                if let Some(previous) = explicit_main {
                    let first = ports[previous].main_location.as_ref().unwrap();
                    let second = ports[port_index].main_location.as_ref().unwrap();
                    let _ = first;
                    return Err(at(
                        second,
                        format!("port group {group} declares more than one main port"),
                    ));
                }
                explicit_main = Some(port_index);
            }
        }
        let main_port = explicit_main.unwrap_or_else(|| *members.iter().min().expect("non-empty"));
        definitions.push(PortGroupDef {
            merge_group: merge as u16,
            main_port: main_port as u16,
        });
    }
    let _ = &ports;
    Ok((ports, definitions))
}

enum TspanKind {
    L10n(RegistryId<L10nKey>),
    Number {
        source: Box<str>,
        decimals: u8,
        location: Location,
    },
    Text {
        source: Box<str>,
        location: Location,
    },
}

fn parse_tspans(
    file: &SvgFile,
    l10n: &Registry<L10nKey>,
) -> Result<Vec<Option<TspanKind>>, PackError> {
    let mut result: Vec<Option<TspanKind>> = (0..file.svg.elements.len()).map(|_| None).collect();
    for (index, element) in file.svg.elements.iter().enumerate() {
        if !is_tspan_element(element) {
            continue;
        }
        let Some(parent) = element.parent else {
            return Err(file.error(
                element.offset,
                "`<tspan>` must be a direct child of `<text>`",
            ));
        };
        if !is_text_element(&file.svg.elements[parent]) {
            return Err(file.error(
                element.offset,
                "`<tspan>` must be a direct child of `<text>`",
            ));
        }
        if element
            .content
            .iter()
            .any(|content| matches!(content, SvgContent::Child(_)))
        {
            return Err(file.error(element.offset, "`<tspan>` must not contain child elements"));
        }
        let mut l10n_attr: Option<&SvgAttribute> = None;
        let mut number_attr: Option<&SvgAttribute> = None;
        let mut decimals_attr: Option<&SvgAttribute> = None;
        let mut text_attr: Option<&SvgAttribute> = None;
        for attribute in &element.attributes {
            match attribute.name.as_ref() {
                "data-l10n" if l10n_attr.is_none() => l10n_attr = Some(attribute),
                "data-number" if number_attr.is_none() => number_attr = Some(attribute),
                "data-decimals" if decimals_attr.is_none() => decimals_attr = Some(attribute),
                "data-text" if text_attr.is_none() => text_attr = Some(attribute),
                other => {
                    return Err(file.error(
                        attribute.offset,
                        format!("`<tspan>` does not accept attribute `{other}`"),
                    ))
                }
            }
        }
        let kind = if let Some(attribute) = l10n_attr {
            if number_attr.is_some() || decimals_attr.is_some() || text_attr.is_some() {
                return Err(file.error(
                    attribute.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            let key = attribute.value.as_ref();
            let Some(id) = l10n.find(key) else {
                return Err(file.error(
                    attribute.offset,
                    format!("localization key `{key}` does not exist"),
                ));
            };
            TspanKind::L10n(id)
        } else if let (Some(number), Some(decimals)) = (number_attr, decimals_attr) {
            if text_attr.is_some() {
                return Err(file.error(
                    number.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            let decimals_text = decimals.value.as_ref();
            let decimals = if decimals_text.is_empty()
                || !decimals_text.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(file.error(
                    decimals.offset,
                    format!("`data-decimals` must be an unsigned integer, found `{decimals_text}`"),
                ));
            } else {
                decimals_text.parse::<u8>().map_err(|_| {
                    file.error(
                        decimals.offset,
                        format!("`data-decimals` value `{decimals_text}` is too large"),
                    )
                })?
            };
            TspanKind::Number {
                source: Box::from(number.value.as_ref()),
                decimals,
                location: file.location(number.offset),
            }
        } else if let Some(attribute) = text_attr {
            if number_attr.is_some() || decimals_attr.is_some() {
                return Err(file.error(
                    attribute.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            TspanKind::Text {
                source: Box::from(attribute.value.as_ref()),
                location: file.location(attribute.offset),
            }
        } else {
            return Err(file.error(
                element.offset,
                "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
            ));
        };
        result[index] = Some(kind);
    }
    Ok(result)
}

fn compile_model_expression(
    source: &str,
    variables: &[Variable],
    expected: Type,
    location: &Location,
) -> Result<Function, PackError> {
    compile::compile(source, variables, false, true, Expected::Value(expected))
        .map_err(|error| at(location, error.message))
}

fn params_to_variables(params: &[ModelParam]) -> Vec<Variable> {
    crate::expression::parameter_variables(
        params.iter().map(|param| (param.name.as_str(), param.typ)),
    )
}

fn validate_merged_groups(
    function: &Function,
    group_count: usize,
    location: &Location,
) -> Result<(), PackError> {
    for formal in &function.typ().formal_args {
        if let ParamSource::PortGroupMerged(group) = formal.source {
            if group as usize >= group_count {
                return Err(at(
                    location,
                    format!("`merged({group})` references an unknown port group"),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn build_one_line_models(
    files: &[(Box<str>, SvgFile)],
    shapes: &Registry<SymbolShapeEntry>,
    l10n: &Registry<L10nKey>,
) -> Result<(Registry<OneLineModelDef>, Registry<SymbolShapeEntry>), PackError> {
    let mut shape_builder = RegistryBuilder::with_capacity(files.len());
    let mut prepared = Vec::with_capacity(files.len());
    for (key, file) in files {
        let drawing = shapes.find(key).ok_or_else(|| {
            PackError::new(format!(
                "`{key}`: single-line model has no matching symbol shape"
            ))
        })?;
        let source = &shapes.get(drawing).expect("shape slot resolves").0;
        let shape = to_game_frame(source);
        validate_svg_syntax(file)?;
        let (ports, definitions) = collect_ports(file, &shape)?;
        let guarded = guard_port_drawings(file, &shape, &ports, &definitions)?;
        shape_builder.add(key, SymbolShapeEntry(guarded));
        prepared.push((ports, definitions));
    }
    let shapes = shape_builder
        .finish()
        .map_err(|error| PackError::new(error.to_string()))?;
    let mut builder = RegistryBuilder::with_capacity(files.len());
    for ((key, file), (ports, definitions)) in files.iter().zip(prepared) {
        let model = build_one_line_model(key, file, &shapes, l10n, ports, definitions)?;
        builder.add(key, model);
    }
    let models = builder
        .finish()
        .map_err(|error| PackError::new(error.to_string()))?;
    Ok((models, shapes))
}

fn flip_svg_position(position: Vec2<f32>) -> Vec2<f32> {
    Vec2::new(position.x, -position.y)
}

/// Converts one SVG drawing from SVG's y-down source frame to the y-up game
/// model frame.
fn to_game_frame(shape: &SymbolShape) -> SymbolShape {
    let draw_insts = shape
        .draw_insts
        .iter()
        .map(|inst| match inst {
            DrawInst::MoveTo(position) => DrawInst::MoveTo(flip_svg_position(*position)),
            DrawInst::LineTo(position) => DrawInst::LineTo(flip_svg_position(*position)),
            DrawInst::Circle {
                centre,
                radius,
                stroke,
                fill,
            } => DrawInst::Circle {
                centre: flip_svg_position(*centre),
                radius: *radius,
                stroke: *stroke,
                fill: *fill,
            },
            DrawInst::Text {
                pos,
                size,
                align,
                id,
                text,
                color,
            } => DrawInst::Text {
                pos: flip_svg_position(*pos),
                size: *size,
                align: *align,
                id: id.clone(),
                text: text.clone(),
                color: *color,
            },
            other => other.clone(),
        })
        .collect();
    SymbolShape { draw_insts }
}

/// Wraps the drawing of every non-main port element in a merged-state jump.
///
/// The whole instruction range of the element is skipped when its port group
/// is merged; the group's main port element and all other elements keep their
/// drawing. Port elements of a group emit disjoint ranges, so the guarded
/// stream is rebuilt in one pass with each branch target pointing just past
/// its element's original range.
fn guard_port_drawings(
    file: &SvgFile,
    shape: &SymbolShape,
    ports: &[PortInfo],
    definitions: &[PortGroupDef],
) -> Result<SymbolShape, PackError> {
    struct Guard {
        start: usize,
        end: usize,
        group: u16,
    }
    let mut guards: Vec<Guard> = Vec::new();
    for port in ports {
        let definition = &definitions[port.group as usize];
        if port.port_index == u32::from(definition.main_port) {
            continue;
        }
        let drawing = &file.svg.elements[port.element].drawing;
        if drawing.start < drawing.end {
            guards.push(Guard {
                start: drawing.start,
                end: drawing.end,
                group: port.group as u16,
            });
        }
    }
    guards.sort_by_key(|guard| guard.start);
    let mut draw_insts = Vec::with_capacity(shape.draw_insts.len() + guards.len());
    let mut cursor = 0;
    for guard in guards {
        debug_assert!(guard.start >= cursor);
        draw_insts.extend(shape.draw_insts[cursor..guard.start].iter().cloned());
        let branch = draw_insts.len();
        draw_insts.push(DrawInst::BrIf {
            condition: guard.group,
            target: 0,
        });
        draw_insts.extend(shape.draw_insts[guard.start..guard.end].iter().cloned());
        let target = u32::try_from(draw_insts.len())
            .map_err(|_| PackError::new("single-line drawing is too long"))?;
        draw_insts[branch] = DrawInst::BrIf {
            condition: guard.group,
            target,
        };
        cursor = guard.end;
    }
    draw_insts.extend(shape.draw_insts[cursor..].iter().cloned());
    Ok(SymbolShape { draw_insts })
}

fn build_one_line_model(
    key: &str,
    file: &SvgFile,
    shapes: &Registry<SymbolShapeEntry>,
    l10n: &Registry<L10nKey>,
    port_infos: Vec<PortInfo>,
    port_group_def: Vec<PortGroupDef>,
) -> Result<OneLineModelDef, PackError> {
    let root = file
        .svg
        .elements
        .first()
        .filter(|element| element.name.as_ref() == "svg")
        .ok_or_else(|| PackError::new(format!("`{key}`: SVG model has no root `<svg>` element")))?;
    validate_data_attributes(file)?;
    let params = collect_params(file, 0)?;
    let ports: Vec<SymbolPort> = port_infos.iter().map(|info| info.port.clone()).collect();
    let port_group: Vec<u16> = port_infos.iter().map(|info| info.group as u16).collect();
    let tspan_defs = parse_tspans(file, l10n)?;
    let variables = params_to_variables(&params);
    let mut compiled_tspans: Vec<Option<TextPart>> =
        (0..file.svg.elements.len()).map(|_| None).collect();
    for (index, definition) in tspan_defs.iter().enumerate() {
        let Some(definition) = definition else {
            continue;
        };
        let part = match definition {
            TspanKind::L10n(id) => TextPart::L10n(*id),
            TspanKind::Number {
                source,
                decimals,
                location,
            } => {
                let expr = compile_model_expression(source, &variables, Type::F64, location)?;
                validate_merged_groups(&expr, port_group_def.len(), location)?;
                TextPart::Number {
                    expr,
                    decimals: *decimals,
                }
            }
            TspanKind::Text { source, location } => {
                let expr = compile_model_expression(source, &variables, Type::Text, location)?;
                validate_merged_groups(&expr, port_group_def.len(), location)?;
                TextPart::Text { expr }
            }
        };
        compiled_tspans[index] = Some(part);
    }
    let mut labels: Vec<(Box<str>, TextLabel)> = Vec::new();
    for element in &file.svg.elements {
        if !is_text_element(element) {
            continue;
        }
        let has_tspan = element
            .content
            .iter()
            .any(|content| matches!(content, SvgContent::Child(_)));
        if !has_tspan {
            continue;
        }
        let Some(id_attr) = attr(element, "id") else {
            return Err(file.error(
                element.offset,
                "a text element with `<tspan>` children must have a non-empty `id`",
            ));
        };
        if id_attr.value.is_empty() {
            return Err(file.error(
                id_attr.offset,
                "a text element with `<tspan>` children must have a non-empty `id`",
            ));
        }
        let mut parts = Vec::new();
        for content in &element.content {
            match content {
                SvgContent::Text(text) => {
                    if !text.is_empty() {
                        parts.push(TextPart::Literal(Str::Dynamic(text.clone())));
                    }
                }
                SvgContent::Child(child) => {
                    let part = compiled_tspans
                        .get(*child)
                        .and_then(|part| part.clone())
                        .ok_or_else(|| {
                            file.error(
                                file.svg.elements[*child].offset,
                                "`<tspan>` could not be compiled",
                            )
                        })?;
                    parts.push(part);
                }
            }
        }
        labels.push((id_attr.value.clone(), TextLabel { parts }));
    }
    labels.sort_by(|left, right| left.0.cmp(&right.0));
    let drawing = shapes.find(key).ok_or_else(|| {
        PackError::new(format!(
            "`{key}`: single-line model has no matching symbol shape"
        ))
    })?;
    let shape = &shapes.get(drawing).expect("shape slot resolves").0;
    for inst in &shape.draw_insts {
        if let DrawInst::BrIf { condition, .. } = inst {
            if usize::from(*condition) >= port_group_def.len() {
                return Err(file.error(
                    root.offset,
                    format!("conditional drawing references unknown port group {condition}"),
                ));
            }
        }
    }
    let bounds: Rect =
        symbol_bounds(shape, &ports).map_err(|message| file.error(root.offset, message))?;
    Ok(OneLineModelDef {
        drawing,
        labels,
        ports,
        bounds,
        params,
        port_group,
        port_group_def,
    })
}

fn raw_params(raw: Option<&RawJson>, key: &str) -> Result<Vec<ModelParam>, PackError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let RawJsonKind::Array(items) = &raw.kind else {
        return Err(at(
            &raw.location,
            format!("`{key}`: default scene `extras.params` must be an array"),
        ));
    };
    let mut params = Vec::with_capacity(items.len());
    let mut names: HashSet<Box<str>> = HashSet::new();
    for item in items {
        let RawJsonKind::Object(fields) = &item.kind else {
            return Err(at(
                &item.location,
                format!("`{key}`: a parameter declaration must be an object"),
            ));
        };
        let mut name: Option<(&RawJson, &Location)> = None;
        let mut typ: Option<&RawJson> = None;
        for field in fields {
            match field.name.as_ref() {
                "name" => {
                    if name.is_some() {
                        return Err(at(
                            &field.location,
                            format!("`{key}`: duplicate parameter field `name`"),
                        ));
                    }
                    name = Some((&field.value, &field.location));
                }
                "typ" => {
                    if typ.is_some() {
                        return Err(at(
                            &field.location,
                            format!("`{key}`: duplicate parameter field `typ`"),
                        ));
                    }
                    typ = Some(&field.value);
                }
                other => {
                    return Err(at(
                        &field.location,
                        format!("`{key}`: unknown parameter field `{other}`"),
                    ))
                }
            }
        }
        let (name_value, name_location) = name.ok_or_else(|| {
            at(
                &item.location,
                format!("`{key}`: parameter declaration is missing field `name`"),
            )
        })?;
        let typ_value = typ.ok_or_else(|| {
            at(
                &item.location,
                format!("`{key}`: parameter declaration is missing field `typ`"),
            )
        })?;
        let RawJsonKind::String(name_text) = &name_value.kind else {
            return Err(at(
                &name_value.location,
                format!("`{key}`: parameter field `name` must be a string"),
            ));
        };
        validate_identifier(name_text.as_ref(), true)
            .map_err(|message| at(&name_value.location, message))?;
        if !names.insert(name_text.clone()) {
            return Err(at(
                name_location,
                format!("`{key}`: duplicate model parameter name `{name_text}`"),
            ));
        }
        let RawJsonKind::String(typ_text) = &typ_value.kind else {
            return Err(at(
                &typ_value.location,
                format!("`{key}`: parameter field `typ` must be a string"),
            ));
        };
        let typ =
            parse_type(typ_text.as_ref()).map_err(|message| at(&typ_value.location, message))?;
        params.push(ModelParam {
            name: Str::Dynamic(name_text.clone()),
            typ,
        });
    }
    Ok(params)
}

fn role_map(
    markers: &[GlbMarker],
    role: GlbRole,
    key: &str,
) -> Result<BTreeMap<u32, usize>, PackError> {
    let mut map = BTreeMap::new();
    for (marker_index, marker) in markers.iter().enumerate() {
        for (assigned, index) in &marker.roles {
            if *assigned != role {
                continue;
            }
            if map.insert(*index, marker_index).is_some() {
                return Err(at(
                    &marker.location,
                    format!("`{key}`: duplicate {:?} role index {index}", role),
                ));
            }
        }
    }
    for (expected, index) in map.keys().enumerate() {
        if *index as usize != expected {
            return Err(
                markers
                    .first()
                    .map(|marker| {
                        at(
                            &marker.location,
                            format!(
                                "`{key}`: {:?} role indices must be contiguous from 0; expected {expected}, found {index}",
                                role
                            ),
                        )
                    })
                    .unwrap_or_else(|| {
                        PackError::new(format!(
                            "`{key}`: {:?} role indices must be contiguous from 0",
                            role
                        ))
                    }),
            );
        }
    }
    Ok(map)
}

/// One GLB model file loaded from a model directory, retaining its expanded
/// runtime geometry while the marker and parameter metadata are handed to
/// [`build_models`].
pub(crate) struct GlbModelFile {
    pub(crate) geometry: ModelGeometry,
}

impl ResourceAsset for GlbModelFile {
    const EXTENSION: &'static str = ".glb";
    type Annotation = GlbAnnotation;

    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, Self::Annotation), PackError> {
        let parsed = glb::parse(bytes).map_err(|error| {
            at(
                &pack_location(path),
                format!("{} (byte offset {})", error.message, error.offset),
            )
        })?;
        let (geometry, annotation) = glb_model_annotation(&parsed, path)?;
        Ok((GlbModelFile { geometry }, annotation))
    }
}

fn pack_location(path: &str) -> Location {
    Location {
        file: Box::from(path),
        line: 1,
        column: 1,
    }
}

fn model_location(path: &str, _offset: usize) -> Location {
    pack_location(path)
}

fn glb_model_annotation(
    glb: &Glb,
    path: &str,
) -> Result<(ModelGeometry, GlbAnnotation), PackError> {
    let Some(scene_index) = glb.default_scene else {
        return Err(at(
            &pack_location(path),
            "missing default scene (`scene` field is absent)",
        ));
    };
    let scene = &glb.scenes[scene_index];
    let params = scene_params(scene);
    let (geometry, markers) = expand_model(glb, scene, path)?;
    validate_roles(&markers, path)?;
    Ok((
        geometry,
        GlbAnnotation {
            markers,
            params: params.map(|raw| legacy_raw_json(raw, path)),
        },
    ))
}

fn scene_params(scene: &ccineud_resources::glb::GlbScene) -> Option<&GlbRawJson> {
    let extras = scene.extras.as_ref()?;
    if !matches!(extras.kind, GlbRawJsonKind::Object(_)) {
        return None;
    }
    glb_json_field(extras, "params")
}

fn glb_json_field<'a>(value: &'a GlbRawJson, name: &str) -> Option<&'a GlbRawJson> {
    match &value.kind {
        GlbRawJsonKind::Object(fields) => fields
            .iter()
            .find(|field| field.name.as_ref() == name)
            .map(|field| &field.value),
        _ => None,
    }
}

fn glb_json_integer(value: &GlbRawJson, what: &str, path: &str) -> Result<u64, PackError> {
    let location = model_location(path, value.offset);
    match &value.kind {
        GlbRawJsonKind::Number(number) if number.is_finite() => {
            if *number < 0.0 || number.fract() != 0.0 || *number > 9_007_199_254_740_991.0 {
                Err(at(
                    &location,
                    format!("{what} must be a non-negative integer"),
                ))
            } else {
                Ok(*number as u64)
            }
        }
        GlbRawJsonKind::Number(_) => Err(at(&location, format!("{what} must be finite"))),
        _ => Err(at(&location, format!("{what} must be a number"))),
    }
}

fn legacy_raw_json(source: &GlbRawJson, path: &str) -> RawJson {
    let kind = match &source.kind {
        GlbRawJsonKind::Null => RawJsonKind::Null,
        GlbRawJsonKind::Bool(value) => RawJsonKind::Bool(*value),
        GlbRawJsonKind::Number(value) => RawJsonKind::Number(*value),
        GlbRawJsonKind::String(value) => RawJsonKind::String(value.clone()),
        GlbRawJsonKind::Array(items) => RawJsonKind::Array(
            items
                .iter()
                .map(|item| legacy_raw_json(item, path))
                .collect(),
        ),
        GlbRawJsonKind::Object(fields) => RawJsonKind::Object(
            fields
                .iter()
                .map(|field| RawJsonField {
                    name: field.name.clone(),
                    location: model_location(path, field.offset),
                    value: legacy_raw_json(&field.value, path),
                })
                .collect(),
        ),
    };
    RawJson {
        location: model_location(path, source.offset),
        kind,
    }
}

fn role_key(role: GlbRole) -> &'static str {
    match role {
        GlbRole::Port => "port",
        GlbRole::WaypointIn => "waypoint_in",
        GlbRole::WaypointOut => "waypoint_out",
    }
}

fn node_roles(glb: &Glb, node_index: usize, path: &str) -> Result<Vec<(GlbRole, u32)>, PackError> {
    let node = &glb.nodes[node_index];
    let Some(extras) = node.extras.as_ref() else {
        return Ok(Vec::new());
    };
    if !matches!(extras.kind, GlbRawJsonKind::Object(_)) {
        return Ok(Vec::new());
    }
    let mut roles = Vec::new();
    for role in [GlbRole::Port, GlbRole::WaypointIn, GlbRole::WaypointOut] {
        let Some(value) = glb_json_field(extras, role_key(role)) else {
            continue;
        };
        let number = glb_json_integer(value, role_key(role), path)?;
        let index = u32::try_from(number).map_err(|_| {
            at(
                &model_location(path, value.offset),
                format!("{} index {number} is too large", role_key(role)),
            )
        })?;
        if index > u32::from(u16::MAX) {
            return Err(at(
                &model_location(path, value.offset),
                format!(
                    "{} index {index} does not fit in a model port id",
                    role_key(role)
                ),
            ));
        }
        roles.push((role, index));
    }
    Ok(roles)
}

#[derive(Copy, Clone)]
struct Mat4 {
    m: [f64; 16],
}

impl Mat4 {
    const IDENTITY: Mat4 = Mat4 {
        m: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    };

    fn is_finite(&self) -> bool {
        self.m.iter().all(|value| value.is_finite())
    }

    fn multiply(&self, rhs: &Mat4) -> Mat4 {
        let mut result = [0.0f64; 16];
        for column in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0f64;
                for k in 0..4 {
                    sum += self.m[k * 4 + row] * rhs.m[column * 4 + k];
                }
                result[column * 4 + row] = sum;
            }
        }
        Mat4 { m: result }
    }

    fn transform_point(&self, point: [f32; 3]) -> [f64; 3] {
        let x = f64::from(point[0]);
        let y = f64::from(point[1]);
        let z = f64::from(point[2]);
        let m = &self.m;
        let tx = m[0] * x + m[4] * y + m[8] * z + m[12];
        let ty = m[1] * x + m[5] * y + m[9] * z + m[13];
        let tz = m[2] * x + m[6] * y + m[10] * z + m[14];
        let tw = m[3] * x + m[7] * y + m[11] * z + m[15];
        if tw == 1.0 {
            [tx, ty, tz]
        } else if tw == 0.0 || !tw.is_finite() {
            [f64::NAN, f64::NAN, f64::NAN]
        } else {
            [tx / tw, ty / tw, tz / tw]
        }
    }
}

fn trs_matrix(translation: [f64; 3], rotation: [f64; 4], scale: [f64; 3]) -> Mat4 {
    let [x, y, z, w] = rotation;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    Mat4 {
        m: [
            (1.0 - 2.0 * (yy + zz)) * scale[0],
            (2.0 * (xy + wz)) * scale[0],
            (2.0 * (xz - wy)) * scale[0],
            0.0,
            (2.0 * (xy - wz)) * scale[1],
            (1.0 - 2.0 * (xx + zz)) * scale[1],
            (2.0 * (yz + wx)) * scale[1],
            0.0,
            (2.0 * (xz + wy)) * scale[2],
            (2.0 * (yz - wx)) * scale[2],
            (1.0 - 2.0 * (xx + yy)) * scale[2],
            0.0,
            translation[0],
            translation[1],
            translation[2],
            1.0,
        ],
    }
}

fn local_matrix(transform: &GlbTransform) -> Mat4 {
    match transform {
        GlbTransform::Matrix(matrix) => Mat4 { m: *matrix },
        GlbTransform::Trs {
            translation,
            rotation,
            scale,
        } => {
            let [x, y, z, w] = *rotation;
            let norm = (x * x + y * y + z * z + w * w).sqrt();
            let rotation = if norm == 0.0 || !norm.is_finite() {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                [x / norm, y / norm, z / norm, w / norm]
            };
            trs_matrix(*translation, rotation, *scale)
        }
    }
}

struct Visit {
    node: usize,
    world: Mat4,
}

fn collect_visits(glb: &Glb, roots: &[usize], path: &str) -> Result<Vec<Visit>, PackError> {
    enum Task {
        Enter { node: usize, parent: Mat4 },
        Exit(usize),
    }
    let mut stack: Vec<Task> = Vec::new();
    for &root in roots.iter().rev() {
        stack.push(Task::Enter {
            node: root,
            parent: Mat4::IDENTITY,
        });
    }
    let mut active = vec![false; glb.nodes.len()];
    let mut visits_out = Vec::new();
    let max_visits = glb.nodes.len().saturating_mul(1024).saturating_add(1024);
    let mut visits = 0usize;
    while let Some(task) = stack.pop() {
        match task {
            Task::Enter { node, parent } => {
                if active[node] {
                    return Err(at(
                        &model_location(path, glb.nodes[node].offset),
                        format!("node graph contains a cycle through node {node}"),
                    ));
                }
                active[node] = true;
                let data = &glb.nodes[node];
                let local = local_matrix(&data.transform);
                let world = parent.multiply(&local);
                if !world.is_finite() {
                    return Err(at(
                        &model_location(path, data.offset),
                        format!("node {node} produces a non-finite world transform"),
                    ));
                }
                visits += 1;
                if visits > max_visits {
                    return Err(at(
                        &model_location(path, data.offset),
                        "node graph expands to too many node instances",
                    ));
                }
                visits_out.push(Visit { node, world });
                stack.push(Task::Exit(node));
                for &child in data.children.iter().rev() {
                    stack.push(Task::Enter {
                        node: child,
                        parent: world,
                    });
                }
            }
            Task::Exit(node) => {
                active[node] = false;
            }
        }
    }
    Ok(visits_out)
}

fn axial_point(point: [f64; 3]) -> [f64; 3] {
    [point[0], -point[2], point[1]]
}

fn normalize(value: [f64; 3]) -> Option<[f64; 3]> {
    let length = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
    if !length.is_finite() {
        return None;
    }
    if length == 0.0 {
        return Some([0.0, 0.0, 0.0]);
    }
    Some([value[0] / length, value[1] / length, value[2] / length])
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn expand_model(
    glb: &Glb,
    scene: &ccineud_resources::glb::GlbScene,
    path: &str,
) -> Result<(ModelGeometry, Vec<GlbMarker>), PackError> {
    let visits = collect_visits(glb, &scene.nodes, path)?;
    let mut mesh_marker = vec![false; glb.meshes.len()];
    let mut mesh_render = vec![false; glb.meshes.len()];
    let mut geometry = ModelGeometry::default();
    let mut markers = Vec::new();
    for visit in &visits {
        let data = &glb.nodes[visit.node];
        let roles = node_roles(glb, visit.node, path)?;
        if !roles.is_empty() {
            if !data.children.is_empty() {
                return Err(at(
                    &model_location(path, data.offset),
                    format!("port marker node {} must not have child nodes", visit.node),
                ));
            }
            let Some(mesh_index) = data.mesh else {
                return Err(at(
                    &model_location(path, data.offset),
                    format!("port marker node {} does not reference a mesh", visit.node),
                ));
            };
            let mesh = &glb.meshes[mesh_index];
            if mesh.primitives.len() != 1 {
                return Err(at(
                    &model_location(path, data.offset),
                    format!("port marker mesh {mesh_index} must contain exactly one primitive"),
                ));
            }
            let primitive = &mesh.primitives[0];
            if primitive.mode != GlbPrimitiveMode::LineStrip {
                return Err(at(
                    &model_location(path, data.offset),
                    format!("port marker mesh {mesh_index} must have a LINE_STRIP primitive"),
                ));
            }
            let local: Vec<[f32; 3]> = match &primitive.indices {
                Some(indices) => indices
                    .iter()
                    .map(|index| primitive.positions[*index as usize])
                    .collect(),
                None => primitive.positions.clone(),
            };
            if local.len() != 3 {
                return Err(at(
                    &model_location(path, data.offset),
                    format!("port marker mesh {mesh_index} must expand to exactly three vertices"),
                ));
            }
            let mut points = [[0.0f64; 3]; 3];
            for (slot, vertex) in local.iter().enumerate() {
                let point = axial_point(visit.world.transform_point(*vertex));
                if point.iter().any(|value| !value.is_finite()) {
                    return Err(at(
                        &model_location(path, data.offset),
                        format!("port marker node {} has a non-finite position", visit.node),
                    ));
                }
                points[slot] = point;
            }
            let direction = normalize(sub3(points[2], points[1])).ok_or_else(|| {
                at(
                    &model_location(path, data.offset),
                    format!("port marker node {} has a non-finite direction", visit.node),
                )
            })?;
            let normal = normalize(sub3(points[1], points[0])).ok_or_else(|| {
                at(
                    &model_location(path, data.offset),
                    format!("port marker node {} has a non-finite normal", visit.node),
                )
            })?;
            if normal == [0.0, 0.0, 0.0] {
                return Err(at(
                    &model_location(path, data.offset),
                    format!(
                        "port marker node {} has a zero-length normal segment",
                        visit.node
                    ),
                ));
            }
            let to_f32 = |value: [f64; 3]| -> Result<[f32; 3], PackError> {
                let converted = [value[0] as f32, value[1] as f32, value[2] as f32];
                if converted.iter().any(|component| !component.is_finite()) {
                    Err(at(
                        &model_location(path, data.offset),
                        format!("port marker node {} has a non-finite value", visit.node),
                    ))
                } else {
                    Ok(converted)
                }
            };
            markers.push(GlbMarker {
                location: model_location(path, data.offset),
                position: to_f32(points[2])?,
                normal: to_f32(normal)?,
                direction: to_f32(direction)?,
                roles,
            });
            mesh_marker[mesh_index] = true;
            continue;
        }
        if let Some(mesh_index) = data.mesh {
            mesh_render[mesh_index] = true;
            let mesh = &glb.meshes[mesh_index];
            for primitive in &mesh.primitives {
                if primitive.mode == GlbPrimitiveMode::LineStrip {
                    return Err(at(
                        &model_location(path, data.offset),
                        format!(
                            "node {} references LINE_STRIP mesh {mesh_index}; LINE_STRIP is only allowed in port marker meshes",
                            visit.node
                        ),
                    ));
                }
                append_primitive(&mut geometry, primitive, &visit.world, path, data.offset)?;
            }
        }
    }
    for (index, mesh) in glb.meshes.iter().enumerate() {
        if mesh_marker[index] && mesh_render[index] {
            return Err(at(
                &model_location(path, mesh.offset),
                format!(
                    "mesh {index} is used by both port marker nodes and ordinary rendering nodes"
                ),
            ));
        }
    }
    Ok((geometry, markers))
}

fn validate_roles(markers: &[GlbMarker], path: &str) -> Result<(), PackError> {
    let mut in_count = 0usize;
    let mut out_count = 0usize;
    for role in [GlbRole::Port, GlbRole::WaypointIn, GlbRole::WaypointOut] {
        let mut seen: BTreeMap<u32, &Location> = BTreeMap::new();
        for marker in markers {
            for (assigned_role, index) in &marker.roles {
                if *assigned_role != role {
                    continue;
                }
                if seen.insert(*index, &marker.location).is_some() {
                    return Err(at(
                        &marker.location,
                        format!("duplicate {} role index {index}", role_key(role)),
                    ));
                }
            }
        }
        for (expected, (index, location)) in seen.iter().enumerate() {
            if *index as usize != expected {
                return Err(at(
                    location,
                    format!(
                        "{} role indices must be contiguous from 0; expected {expected}, found {index}",
                        role_key(role)
                    ),
                ));
            }
        }
        match role {
            GlbRole::WaypointIn => in_count = seen.len(),
            GlbRole::WaypointOut => out_count = seen.len(),
            GlbRole::Port => {}
        }
    }
    if in_count != out_count {
        let location = markers
            .first()
            .map(|marker| marker.location.clone())
            .unwrap_or_else(|| pack_location(path));
        return Err(at(
            &location,
            format!(
                "waypoint_in and waypoint_out roles must have the same count ({in_count} vs {out_count})"
            ),
        ));
    }
    Ok(())
}

fn append_primitive(
    geometry: &mut ModelGeometry,
    primitive: &GlbPrimitive,
    world: &Mat4,
    path: &str,
    node_offset: usize,
) -> Result<(), PackError> {
    if primitive.positions.is_empty() {
        return Ok(());
    }
    let sequence_count = primitive
        .indices
        .as_ref()
        .map_or(primitive.positions.len(), |indices| indices.len());
    if sequence_count == 0 {
        return Ok(());
    }
    let mut transformed = Vec::with_capacity(primitive.positions.len());
    for &position in &primitive.positions {
        let world_point = world.transform_point(position);
        let x = world_point[0] as f32;
        let y = -world_point[2] as f32;
        let z = world_point[1] as f32;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(at(
                &model_location(path, node_offset),
                "transformed geometry contains a non-finite coordinate",
            ));
        }
        transformed.push([x, y, z]);
    }
    match primitive.mode {
        GlbPrimitiveMode::Triangles => {
            if let Some(indices) = &primitive.indices {
                for triangle in indices.chunks_exact(3) {
                    geometry
                        .triangles
                        .push(ccineud_resources::geometry::Triangle {
                            corners: [
                                transformed[triangle[0] as usize],
                                transformed[triangle[1] as usize],
                                transformed[triangle[2] as usize],
                            ],
                            color: primitive.color,
                        });
                }
            } else {
                for corners in transformed.chunks_exact(3) {
                    geometry
                        .triangles
                        .push(ccineud_resources::geometry::Triangle {
                            corners: [corners[0], corners[1], corners[2]],
                            color: primitive.color,
                        });
                }
            }
        }
        GlbPrimitiveMode::Lines => {
            if let Some(indices) = &primitive.indices {
                for pair in indices.chunks_exact(2) {
                    geometry
                        .lines
                        .push(ccineud_resources::geometry::LineSegment {
                            from: transformed[pair[0] as usize],
                            to: transformed[pair[1] as usize],
                            color: primitive.color,
                        });
                }
            } else {
                for pair in transformed.chunks_exact(2) {
                    geometry
                        .lines
                        .push(ccineud_resources::geometry::LineSegment {
                            from: pair[0],
                            to: pair[1],
                            color: primitive.color,
                        });
                }
            }
        }
        GlbPrimitiveMode::LineStrip => {
            return Err(at(
                &model_location(path, node_offset),
                "LINE_STRIP primitives are only allowed in port marker meshes",
            ));
        }
    }
    Ok(())
}

pub(crate) fn build_models(
    annotations: &[(Box<str>, GlbAnnotation)],
    geometries: &Registry<ModelGeometry>,
) -> Result<Registry<Model3DDef>, PackError> {
    let mut builder = RegistryBuilder::with_capacity(annotations.len());
    for (key, annotation) in annotations {
        let geometry = geometries
            .find(key)
            .map(|id| RegistryId::<ModelGeometrySlot>::new(id.index()))
            .ok_or_else(|| {
                PackError::new(format!("`{key}`: 3D model has no matching model geometry"))
            })?;
        let params = raw_params(annotation.params.as_ref(), key)?;
        let port_defs: Vec<ModelPort> = annotation
            .markers
            .iter()
            .map(|marker| ModelPort {
                position: Vec3::new(marker.position[0], marker.position[1], marker.position[2]),
                normal: Vec3::new(marker.normal[0], marker.normal[1], marker.normal[2]),
                direction: Vec3::new(
                    marker.direction[0],
                    marker.direction[1],
                    marker.direction[2],
                ),
            })
            .collect();
        let ports = role_map(&annotation.markers, GlbRole::Port, key)?;
        let inputs = role_map(&annotation.markers, GlbRole::WaypointIn, key)?;
        let outputs = role_map(&annotation.markers, GlbRole::WaypointOut, key)?;
        let external_ports: Vec<ModelPortId> = ports
            .values()
            .map(|marker_index| {
                u16::try_from(*marker_index)
                    .map(ModelPortId::new)
                    .map_err(|_| PackError::new(format!("`{key}`: too many model ports")))
            })
            .collect::<Result<Vec<_>, PackError>>()?;
        if inputs.len() != outputs.len() {
            let location = annotation
                .markers
                .first()
                .map(|marker| marker.location.clone())
                .unwrap_or_else(|| Location {
                    file: Box::from(key.as_ref()),
                    line: 1,
                    column: 1,
                });
            return Err(at(
                &location,
                format!("`{key}`: waypoint_in and waypoint_out roles must have the same count"),
            ));
        }
        let mut waypoint_ports = Vec::with_capacity(inputs.len());
        for index in 0..inputs.len() as u32 {
            let Some(input) = inputs.get(&index) else {
                continue;
            };
            let Some(output) = outputs.get(&index) else {
                continue;
            };
            let input = u16::try_from(*input)
                .map_err(|_| PackError::new(format!("`{key}`: too many model ports")))?;
            let output = u16::try_from(*output)
                .map_err(|_| PackError::new(format!("`{key}`: too many model ports")))?;
            waypoint_ports.push((ModelPortId::new(input), ModelPortId::new(output)));
        }
        let bounds: BoundingBox = model_bounds(
            geometries
                .get(RegistryId::new(geometry.index()))
                .expect("geometry slot resolves"),
            &port_defs,
        )
        .map_err(|message| PackError::new(format!("`{key}`: {message}")))?;
        builder.add(
            key,
            Model3DDef {
                geometry,
                port_defs,
                external_ports,
                waypoint_ports,
                params,
                bounds,
            },
        );
    }
    builder
        .finish()
        .map_err(|error| PackError::new(error.to_string()))
}

#[cfg(test)]
mod tests {
    use ccineud_resources::registry::RegistryBuilder;
    use ccineud_resources::svg::parse;
    use ccineud_util::math::Vec2;

    use super::build_one_line_models;
    use super::*;
    use crate::expression::{ParamSource, Type};

    fn model_from_svg(
        source: &str,
    ) -> Result<crate::registry::symbol::OneLineModelDef, ccineud_resources::error::PackError> {
        Ok(model_and_drawing_from_svg(source)?.0)
    }

    fn model_and_drawing_from_svg(
        source: &str,
    ) -> Result<
        (
            crate::registry::symbol::OneLineModelDef,
            ccineud_resources::shape::SymbolShape,
        ),
        ccineud_resources::error::PackError,
    > {
        let svg = parse(source.as_bytes())
            .map_err(|error| ccineud_resources::error::PackError::new(error.message))?;
        let shape = svg.shape.clone();
        let file = SvgFile {
            path: Box::from("symbols/test.svg"),
            source: Box::from(source),
            svg,
        };
        let mut shapes = RegistryBuilder::new();
        shapes.add("test", SymbolShapeEntry(shape));
        let shapes = shapes.finish().expect("shape table");
        let l10n = ccineud_resources::registry::Registry::default();
        let files = vec![(Box::from("test"), file)];
        let (registry, shapes) = build_one_line_models(&files, &shapes, &l10n)?;
        let model = registry.resolve("test").expect("model").clone();
        let drawing = shapes
            .get(model.drawing)
            .expect("guarded drawing exists")
            .0
            .clone();
        Ok((model, drawing))
    }

    #[test]
    fn non_main_port_drawings_are_guarded_by_the_group_state() {
        let (model, shape) = model_and_drawing_from_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0" stroke="#000" stroke-width="0.1"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" data-main-port="true" d="M 0 0 L 0 1" stroke="#000" stroke-width="0.1"/>
</svg>"##,
        )
        .expect("model loads");
        assert_eq!(model.port_group_def[0].main_port, 1);
        assert_eq!(shape.draw_insts.len(), 9);
        assert_eq!(
            shape.draw_insts[0],
            DrawInst::BrIf {
                condition: 0,
                target: 5,
            }
        );
        assert!(matches!(shape.draw_insts[5], DrawInst::BeginPath { .. }));
        assert!(shape
            .draw_insts
            .iter()
            .enumerate()
            .all(|(index, inst)| !matches!(inst, DrawInst::BrIf { .. }) || index == 0));
    }

    #[test]
    fn the_default_main_port_keeps_its_drawing_and_single_port_groups_are_unguarded() {
        let (model, shape) = model_and_drawing_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" d="M 0 0 L 0 1"/>
</svg>"#,
        )
        .expect("model loads");
        assert_eq!(model.port_group_def[0].main_port, 0);
        assert_eq!(shape.draw_insts.len(), 9);
        assert_eq!(
            shape.draw_insts[4],
            DrawInst::BrIf {
                condition: 0,
                target: 9,
            }
        );
        assert!(matches!(shape.draw_insts[0], DrawInst::BeginPath { .. }));
        assert!(matches!(shape.draw_insts[5], DrawInst::BeginPath { .. }));

        let (_, single) = model_and_drawing_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
</svg>"#,
        )
        .expect("single-port model loads");
        assert_eq!(single.draw_insts.len(), 4);
        assert!(single
            .draw_insts
            .iter()
            .all(|inst| !matches!(inst, DrawInst::BrIf { .. })));
    }

    #[test]
    fn svg_model_declares_params_ports_groups_and_compiled_labels() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:ccineud="urn:ccineud">
  <ccineud:param name="ratio" type="f64"/>
  <path data-port="0" data-port-group="0" data-merge-group="0" data-main-port="true" d="M 0 0 L 1 0"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" d="M 0 0 L 0 1"/>
  <text id="value" x="0" y="0"><tspan data-number="ratio * 2.0" data-decimals="1">0</tspan></text>
</svg>"#,
        )
        .expect("model loads");
        assert_eq!(model.params.len(), 1);
        assert_eq!(model.params[0].name.as_str(), "ratio");
        assert_eq!(model.params[0].typ, Type::F64);
        assert_eq!(model.ports.len(), 2);
        assert_eq!(model.ports[0].pos, Vec2::new(1.0, 0.0));
        assert_eq!(model.ports[0].direction, Vec2::new(1.0, 0.0));
        assert_eq!(model.ports[1].pos, Vec2::new(0.0, -1.0));
        assert_eq!(model.port_group, vec![0, 0]);
        assert_eq!(model.port_group_def[0].merge_group, 0);
        assert_eq!(model.port_group_def[0].main_port, 0);
        assert_eq!(model.labels.len(), 1);
        assert_eq!(model.labels[0].0.as_ref(), "value");
        let part = &model.labels[0].1.parts[0];
        match part {
            crate::registry::symbol::TextPart::Number { expr, decimals } => {
                assert_eq!(*decimals, 1);
                assert_eq!(expr.typ().formal_args[0].source, ParamSource::Param(0));
            }
            other => panic!("unexpected part {other:?}"),
        }
    }

    #[test]
    fn svg_default_main_port_is_the_smallest_port_of_the_group() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" d="M 0 0 L 0 1"/>
</svg>"#,
        )
        .expect("model loads");
        assert_eq!(model.port_group_def[0].main_port, 0);
    }

    #[test]
    fn svg_label_merged_group_is_validated_against_model_port_groups() {
        let valid = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="state" x="0" y="0"><tspan data-number="merged(0) ? 1.0 : 0.0" data-decimals="0">0</tspan></text>
</svg>"#,
        );
        assert!(valid.is_ok());
        let broken = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="state" x="0" y="0"><tspan data-number="merged(3) ? 1.0 : 0.0" data-decimals="0">0</tspan></text>
</svg>"#,
        );
        assert!(broken.is_err());
    }

    #[test]
    fn svg_label_expressions_see_model_params_and_merged_groups() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:ccineud="urn:ccineud">
  <ccineud:param name="ratio" type="f64"/>
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="value" x="0" y="0"><tspan data-number="merged(0) ? ratio : 0.0" data-decimals="1">0</tspan></text>
</svg>"#,
        )
        .expect("model loads");
        let crate::registry::symbol::TextPart::Number { expr, .. } = &model.labels[0].1.parts[0]
        else {
            panic!("label is a number expression");
        };
        let sources: Vec<ParamSource> = expr
            .typ()
            .formal_args
            .iter()
            .map(|formal| formal.source.clone())
            .collect();
        assert!(sources.contains(&ParamSource::Param(0)));
        assert!(sources.contains(&ParamSource::PortGroupMerged(0)));
    }

    fn location(line: u32) -> ccineud_resources::error::Location {
        ccineud_resources::error::Location {
            file: Box::from("models/test.glb"),
            line,
            column: 1,
        }
    }

    fn raw_object(fields: Vec<(&str, RawJson)>) -> RawJson {
        RawJson {
            location: location(1),
            kind: RawJsonKind::Object(
                fields
                    .into_iter()
                    .map(|(name, value)| RawJsonField {
                        name: Box::from(name),
                        location: location(1),
                        value,
                    })
                    .collect(),
            ),
        }
    }

    fn raw_string(value: &str) -> RawJson {
        RawJson {
            location: location(1),
            kind: RawJsonKind::String(Box::from(value)),
        }
    }

    fn marker(port: u32) -> GlbMarker {
        GlbMarker {
            location: location(1),
            position: [1.0, 2.0, 3.0],
            normal: [1.0, 0.0, 0.0],
            direction: [0.0, 1.0, 0.0],
            roles: vec![(GlbRole::Port, port)],
        }
    }

    fn build_model_from_annotation(
        annotation: GlbAnnotation,
    ) -> Result<crate::registry::model::Model3DDef, ccineud_resources::error::PackError> {
        let mut geometries = RegistryBuilder::new();
        geometries.add("test", ModelGeometry::default());
        let geometries = geometries.finish().expect("geometry table");
        let annotations = vec![(Box::from("test"), annotation)];
        let registry = super::build_models(&annotations, &geometries)?;
        Ok(registry.resolve("test").expect("model").clone())
    }

    #[test]
    fn glb_model_params_and_marker_roles_are_assembled() {
        let params = RawJson {
            location: location(1),
            kind: RawJsonKind::Array(vec![raw_object(vec![
                ("name", raw_string("closed")),
                ("typ", raw_string("bool")),
            ])]),
        };
        let model = build_model_from_annotation(GlbAnnotation {
            markers: vec![marker(0), marker(1)],
            params: Some(params),
        })
        .expect("model builds");
        assert_eq!(model.params.len(), 1);
        assert_eq!(model.params[0].name.as_str(), "closed");
        assert_eq!(model.params[0].typ, Type::Bool);
        assert_eq!(model.port_defs.len(), 2);
        assert_eq!(model.external_ports.len(), 2);
    }

    #[test]
    fn glb_model_params_reject_unknown_fields_and_bad_types() {
        for (name, typ) in [("bad field", "bool"), ("closed", "f32")] {
            let params = RawJson {
                location: location(1),
                kind: RawJsonKind::Array(vec![raw_object(vec![
                    ("name", raw_string(name)),
                    ("typ", raw_string(typ)),
                ])]),
            };
            assert!(build_model_from_annotation(GlbAnnotation {
                markers: Vec::new(),
                params: Some(params),
            })
            .is_err());
        }
        let duplicate = RawJson {
            location: location(1),
            kind: RawJsonKind::Array(vec![
                raw_object(vec![
                    ("name", raw_string("closed")),
                    ("typ", raw_string("bool")),
                ]),
                raw_object(vec![
                    ("name", raw_string("closed")),
                    ("typ", raw_string("bool")),
                ]),
            ]),
        };
        assert!(build_model_from_annotation(GlbAnnotation {
            markers: Vec::new(),
            params: Some(duplicate),
        })
        .is_err());
    }
}
