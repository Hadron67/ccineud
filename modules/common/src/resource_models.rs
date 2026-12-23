//! Interpretation of parsed SVG and GLB model files into model values.
//!
//! This module implements the content-layer semantics of the model file
//! formats. The resource layer (`ccineud_resources::svg` and
//! `ccineud_resources::glb`) parses syntax and generic IR in the file's own
//! coordinate system: SVG files become their complete XML element tree plus
//! source-coordinate drawing instructions, while GLB files expose their complete
//! scene, node and mesh syntax together with source-coordinate geometry and
//! file positions. The independent conversion functions here interpret those
//! parse results and return [`OneLineModelDef`] and [`Model3DDef`] values:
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
//! Conversion functions return [`ParseError`] with a zero-based byte offset in
//! the source file and do not know archive paths; caller loaders attach the
//! source node, file path, reference chain and line/column. Conversion results
//! are not cached: each use of a parsed file re-runs the conversion.
//!
//! Both model types recompute their derived `bounds` and run their structural
//! checks through the shared `finish` method of their defining module.

use std::collections::{BTreeMap, HashSet};

use ccineud_resources::asset::ResourceAsset;
use ccineud_resources::error::{Location, PackError, ParseError};
use ccineud_resources::geometry::{LineSegment, ModelGeometry, Triangle};
use ccineud_resources::glb::{
    Glb, GlbPrimitive, GlbPrimitiveMode, GlbScene, GlbTransform, RawJson as GlbRawJson,
    RawJsonKind as GlbRawJsonKind,
};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_resources::svg::{Svg, SvgAttribute, SvgContent, SvgElement};
use ccineud_util::math::Vec2;
use ccineud_util::str::Str;

use crate::expression::compile;
use crate::expression::parse_type;
use crate::expression::{Expected, Variable};
use crate::expression::{Function, ParamSource, Type};
use crate::math::Vec3;
use crate::registry::model::{Model3DDef, ModelParam, ModelPort, ModelPortId};
use crate::registry::param::validate_identifier;
use crate::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort, TextLabel, TextPart};
use crate::registry::L10nKey;

/// One SVG file loaded through the legacy resource-layer directory loader.
///
/// The archive path and source text are kept only so that conversion errors can
/// be located in the file until the node-tree loader owns positioning.
pub(crate) struct SvgAsset {
    path: Box<str>,
    source: Box<str>,
    svg: Svg,
}

impl SvgAsset {
    fn error(&self, error: ParseError) -> PackError {
        PackError::new(error.message).at(location_in_bytes(
            &self.path,
            self.source.as_bytes(),
            error.offset,
        ))
    }
}

impl ResourceAsset for SvgAsset {
    const EXTENSION: &'static str = ".svg";
    type Annotation = ();

    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, ()), PackError> {
        let svg = ccineud_resources::svg::parse(bytes).map_err(|error| {
            PackError::new(error.message).at(location_in_bytes(path, bytes, error.offset))
        })?;
        let source = std::str::from_utf8(bytes)
            .map_err(|_| PackError::new("SVG file is not valid UTF-8"))?
            .to_owned()
            .into_boxed_str();
        Ok((
            SvgAsset {
                path: Box::from(path),
                source,
                svg,
            },
            (),
        ))
    }
}

/// One GLB file loaded through the legacy resource-layer directory loader.
pub(crate) struct GlbAsset {
    path: Box<str>,
    source: Box<[u8]>,
    glb: Glb,
}

impl GlbAsset {
    fn error(&self, error: ParseError) -> PackError {
        PackError::new(error.message).at(location_in_bytes(&self.path, &self.source, error.offset))
    }
}

impl ResourceAsset for GlbAsset {
    const EXTENSION: &'static str = ".glb";
    type Annotation = ();

    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, ()), PackError> {
        let glb = ccineud_resources::glb::parse(bytes).map_err(|error| {
            PackError::new(error.message).at(location_in_bytes(path, bytes, error.offset))
        })?;
        Ok((
            GlbAsset {
                path: Box::from(path),
                source: Box::from(bytes),
                glb,
            },
            (),
        ))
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

fn parse_error(offset: usize, message: impl Into<Box<str>>) -> ParseError {
    ParseError {
        offset,
        message: message.into(),
    }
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

fn unknown_data_error(attribute: &SvgAttribute) -> ParseError {
    let name = attribute.name.as_ref();
    let message = match name {
        "data-element" | "data-name" | "data-order" | "data-predicate" => {
            format!("attribute `{name}` is no longer supported")
        }
        _ => format!("unknown model attribute `{name}`"),
    };
    parse_error(attribute.offset, message)
}

fn parse_u32(attribute: &SvgAttribute, what: &str) -> Result<u32, ParseError> {
    let text = attribute.value.as_ref();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(parse_error(
            attribute.offset,
            format!(
                "attribute `{}` must be a non-negative integer, found `{text}`",
                attribute.name
            ),
        ));
    }
    let value = text
        .parse::<u32>()
        .map_err(|_| parse_error(attribute.offset, format!("{what} is too large")))?;
    Ok(value)
}

fn parse_u16_attribute(attribute: &SvgAttribute, what: &str) -> Result<u16, ParseError> {
    let value = parse_u32(attribute, what)?;
    u16::try_from(value)
        .map_err(|_| parse_error(attribute.offset, format!("{what} {value} is too large")))
}

fn parse_identifier_attribute(attribute: &SvgAttribute) -> Result<Box<str>, ParseError> {
    validate_identifier(attribute.value.as_ref(), true)
        .map_err(|message| parse_error(attribute.offset, message))?;
    Ok(Box::from(attribute.value.as_ref()))
}

fn parse_model_type(attribute: &SvgAttribute) -> Result<Type, ParseError> {
    parse_type(attribute.value.as_ref()).map_err(|message| parse_error(attribute.offset, message))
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

fn validate_svg_syntax(svg: &Svg) -> Result<(), ParseError> {
    let root = svg
        .elements
        .first()
        .filter(|element| element.name.as_ref() == "svg")
        .ok_or_else(|| {
            parse_error(
                svg.elements
                    .first()
                    .map(|element| element.offset)
                    .unwrap_or(0),
                "SVG model has no root `<svg>` element",
            )
        })?;
    let root_ccineud = root
        .attributes
        .iter()
        .any(|attribute| attribute.name.as_ref() == "xmlns:ccineud");
    for element in &svg.elements {
        let name = element.name.as_ref();
        if name.contains(':') {
            if !(name == "ccineud:param" && root_ccineud) {
                return Err(parse_error(
                    element.offset,
                    format!("unsupported element `<{name}>`"),
                ));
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
            return Err(parse_error(
                element.offset,
                format!("unsupported element `<{name}>`"),
            ));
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
                return Err(parse_error(
                    attribute.offset,
                    format!("unsupported attribute `{attribute_name}` on `<{name}>`"),
                ));
            }
            if !allowed_svg_attribute(name, attribute_name) {
                return Err(parse_error(
                    attribute.offset,
                    format!("unsupported attribute `{attribute_name}` on `<{name}>`"),
                ));
            }
        }
    }
    let mut text_ids: HashSet<Box<str>> = HashSet::new();
    for element in &svg.elements {
        if !is_text_element(element) {
            continue;
        }
        let Some(id) = attr(element, "id") else {
            continue;
        };
        if id.value.is_empty() {
            return Err(parse_error(
                id.offset,
                "text element `id` must not be empty",
            ));
        }
        if !text_ids.insert(id.value.clone()) {
            return Err(parse_error(
                id.offset,
                format!("duplicate text element id `{}`", id.value),
            ));
        }
    }
    Ok(())
}

fn validate_data_attributes(svg: &Svg) -> Result<(), ParseError> {
    for element in &svg.elements {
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
                        return Err(unknown_data_error(attribute));
                    }
                }
                _ => return Err(unknown_data_error(attribute)),
            }
        }
    }
    Ok(())
}

fn collect_params(svg: &Svg, root: usize) -> Result<Vec<ModelParam>, ParseError> {
    let mut params = Vec::new();
    let mut names: HashSet<Box<str>> = HashSet::new();
    for element in &svg.elements {
        if !is_param_element(element) {
            continue;
        }
        if element.parent != Some(root) {
            return Err(parse_error(
                element.offset,
                "`<ccineud:param>` must be a direct child of the root `<svg>` element",
            ));
        }
        for content in &element.content {
            match content {
                SvgContent::Child(_) => {
                    return Err(parse_error(
                        element.offset,
                        "`<ccineud:param>` must not contain child elements",
                    ))
                }
                SvgContent::Text(text) if !is_xml_whitespace_text(text) => {
                    return Err(parse_error(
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
                    return Err(parse_error(
                        attribute.offset,
                        format!("duplicate parameter attribute `{}`", attribute.name),
                    ))
                }
                other => {
                    return Err(parse_error(
                        attribute.offset,
                        format!("`<ccineud:param>` does not accept attribute `{other}`"),
                    ))
                }
            }
        }
        let name = name.ok_or_else(|| {
            parse_error(
                element.offset,
                "parameter declaration is missing the `name` attribute",
            )
        })?;
        let typ = typ.ok_or_else(|| {
            parse_error(
                element.offset,
                "parameter declaration is missing the `type` attribute",
            )
        })?;
        let name_box = parse_identifier_attribute(name)?;
        if !names.insert(name_box.clone()) {
            return Err(parse_error(
                name.offset,
                format!("duplicate model parameter name `{name_box}`"),
            ));
        }
        let typ = parse_model_type(typ)?;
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
    port_offset: usize,
    merge_offset: usize,
    main_offset: Option<usize>,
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
    svg: &Svg,
    shape: &SymbolShape,
) -> Result<(Vec<PortInfo>, Vec<PortGroupDef>), ParseError> {
    let root_offset = svg
        .elements
        .first()
        .map(|element| element.offset)
        .unwrap_or(0);
    let mut ports: Vec<PortInfo> = Vec::new();
    for (element_index, element) in svg.elements.iter().enumerate() {
        let Some(port_attr) = attr(element, "data-port") else {
            for name in ["data-port-group", "data-merge-group", "data-main-port"] {
                if let Some(attribute) = attr(element, name) {
                    return Err(parse_error(
                        attribute.offset,
                        format!("attribute `{name}` requires `data-port` on the same element"),
                    ));
                }
            }
            continue;
        };
        if !is_port_element(element) {
            return Err(parse_error(
                port_attr.offset,
                "`data-port` is only allowed on `<path>`, `<line>` and `<polyline>` elements",
            ));
        }
        let port_index = parse_u32(port_attr, "port index")?;
        if port_index > u32::from(u16::MAX) {
            return Err(parse_error(
                port_attr.offset,
                format!("port index {port_index} is too large"),
            ));
        }
        let group_attr = attr(element, "data-port-group").ok_or_else(|| {
            parse_error(
                element.offset,
                "a `data-port` element must declare `data-port-group`",
            )
        })?;
        let merge_attr = attr(element, "data-merge-group").ok_or_else(|| {
            parse_error(
                element.offset,
                "a `data-port` element must declare `data-merge-group`",
            )
        })?;
        let group = u32::from(parse_u16_attribute(group_attr, "port group")?);
        let merge = u32::from(parse_u16_attribute(merge_attr, "merge group")?);
        let main_attr = attr(element, "data-main-port");
        let main = match main_attr {
            Some(attribute) => {
                if attribute.value.as_ref() != "true" {
                    return Err(parse_error(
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
            return Err(parse_error(
                element.offset,
                "port element has no computable endpoint or direction",
            ));
        };
        if !position.x.is_finite()
            || !position.y.is_finite()
            || !direction.x.is_finite()
            || !direction.y.is_finite()
        {
            return Err(parse_error(
                element.offset,
                "port position or direction is not finite",
            ));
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
            port_offset: port_attr.offset,
            merge_offset: merge_attr.offset,
            main_offset: main_attr.map(|attribute| attribute.offset),
        });
    }
    ports.sort_by_key(|port| port.port_index);
    for (expected, port) in ports.iter().enumerate() {
        if port.port_index as usize > expected {
            return Err(parse_error(
                port.port_offset,
                format!(
                    "port indices must be contiguous from 0; expected {expected}, found {}",
                    port.port_index
                ),
            ));
        }
        if port.port_index as usize != expected {
            return Err(parse_error(
                port.port_offset,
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
            return Err(parse_error(
                root_offset,
                format!("port groups must be contiguous from 0; group {group} has no ports"),
            ));
        }
    }
    let mut definitions = Vec::with_capacity(group_count);
    for (group, members) in group_ports.iter().enumerate() {
        let merge = ports[members[0]].merge;
        for &port_index in &members[1..] {
            if ports[port_index].merge != merge {
                return Err(parse_error(
                    ports[port_index].merge_offset,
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
                    let _ = ports[previous].main_offset;
                    let second = ports[port_index]
                        .main_offset
                        .unwrap_or(ports[port_index].port_offset);
                    return Err(parse_error(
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
    Ok((ports, definitions))
}

enum TspanKind {
    L10n(RegistryId<L10nKey>),
    Number {
        source: Box<str>,
        decimals: u8,
        offset: usize,
    },
    Text {
        source: Box<str>,
        offset: usize,
    },
}

fn parse_tspans(svg: &Svg, l10n: &Registry<L10nKey>) -> Result<Vec<Option<TspanKind>>, ParseError> {
    let mut result: Vec<Option<TspanKind>> = (0..svg.elements.len()).map(|_| None).collect();
    for (index, element) in svg.elements.iter().enumerate() {
        if !is_tspan_element(element) {
            continue;
        }
        let Some(parent) = element.parent else {
            return Err(parse_error(
                element.offset,
                "`<tspan>` must be a direct child of `<text>`",
            ));
        };
        if !is_text_element(&svg.elements[parent]) {
            return Err(parse_error(
                element.offset,
                "`<tspan>` must be a direct child of `<text>`",
            ));
        }
        if element
            .content
            .iter()
            .any(|content| matches!(content, SvgContent::Child(_)))
        {
            return Err(parse_error(
                element.offset,
                "`<tspan>` must not contain child elements",
            ));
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
                    return Err(parse_error(
                        attribute.offset,
                        format!("`<tspan>` does not accept attribute `{other}`"),
                    ))
                }
            }
        }
        let kind = if let Some(attribute) = l10n_attr {
            if number_attr.is_some() || decimals_attr.is_some() || text_attr.is_some() {
                return Err(parse_error(
                    attribute.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            let key = attribute.value.as_ref();
            let Some(id) = l10n.find(key) else {
                return Err(parse_error(
                    attribute.offset,
                    format!("localization key `{key}` does not exist"),
                ));
            };
            TspanKind::L10n(id)
        } else if let (Some(number), Some(decimals)) = (number_attr, decimals_attr) {
            if text_attr.is_some() {
                return Err(parse_error(
                    number.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            let decimals_text = decimals.value.as_ref();
            let decimals = if decimals_text.is_empty()
                || !decimals_text.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(parse_error(
                    decimals.offset,
                    format!("`data-decimals` must be an unsigned integer, found `{decimals_text}`"),
                ));
            } else {
                decimals_text.parse::<u8>().map_err(|_| {
                    parse_error(
                        decimals.offset,
                        format!("`data-decimals` value `{decimals_text}` is too large"),
                    )
                })?
            };
            TspanKind::Number {
                source: Box::from(number.value.as_ref()),
                decimals,
                offset: number.offset,
            }
        } else if let Some(attribute) = text_attr {
            if number_attr.is_some() || decimals_attr.is_some() {
                return Err(parse_error(
                    attribute.offset,
                    "`<tspan>` must carry exactly one of data-l10n, data-number/data-decimals or data-text",
                ));
            }
            TspanKind::Text {
                source: Box::from(attribute.value.as_ref()),
                offset: attribute.offset,
            }
        } else {
            return Err(parse_error(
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
    offset: usize,
) -> Result<Function, ParseError> {
    compile::compile(source, variables, false, true, Expected::Value(expected))
        .map_err(|error| parse_error(offset, error.message))
}

fn params_to_variables(params: &[ModelParam]) -> Vec<Variable> {
    crate::expression::parameter_variables(
        params.iter().map(|param| (param.name.as_str(), param.typ)),
    )
}

fn validate_merged_groups(
    function: &Function,
    group_count: usize,
    offset: usize,
) -> Result<(), ParseError> {
    for formal in &function.typ().formal_args {
        if let ParamSource::PortGroupMerged(group) = formal.source {
            if group as usize >= group_count {
                return Err(parse_error(
                    offset,
                    format!("`merged({group})` references an unknown port group"),
                ));
            }
        }
    }
    Ok(())
}

fn compile_labels(
    svg: &Svg,
    params: &[ModelParam],
    port_group_def: &[PortGroupDef],
    l10n: &Registry<L10nKey>,
) -> Result<Vec<(Box<str>, TextLabel)>, ParseError> {
    let tspan_defs = parse_tspans(svg, l10n)?;
    let variables = params_to_variables(params);
    let mut compiled_tspans: Vec<Option<TextPart>> =
        (0..svg.elements.len()).map(|_| None).collect();
    for (index, definition) in tspan_defs.iter().enumerate() {
        let Some(definition) = definition else {
            continue;
        };
        let part = match definition {
            TspanKind::L10n(id) => TextPart::L10n(*id),
            TspanKind::Number {
                source,
                decimals,
                offset,
            } => {
                let expr = compile_model_expression(source, &variables, Type::F64, *offset)?;
                validate_merged_groups(&expr, port_group_def.len(), *offset)?;
                TextPart::Number {
                    expr,
                    decimals: *decimals,
                }
            }
            TspanKind::Text { source, offset } => {
                let expr = compile_model_expression(source, &variables, Type::Text, *offset)?;
                validate_merged_groups(&expr, port_group_def.len(), *offset)?;
                TextPart::Text { expr }
            }
        };
        compiled_tspans[index] = Some(part);
    }
    let mut labels: Vec<(Box<str>, TextLabel)> = Vec::new();
    for element in &svg.elements {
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
            return Err(parse_error(
                element.offset,
                "a text element with `<tspan>` children must have a non-empty `id`",
            ));
        };
        if id_attr.value.is_empty() {
            return Err(parse_error(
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
                            parse_error(
                                svg.elements[*child].offset,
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
    Ok(labels)
}

pub(crate) fn build_one_line_models(
    assets: &Registry<SvgAsset>,
    l10n: &Registry<L10nKey>,
) -> Result<Registry<OneLineModelDef>, PackError> {
    let mut builder = RegistryBuilder::with_capacity(assets.len());
    for (id, asset) in assets.iter() {
        let key = assets
            .key_of(id)
            .ok_or_else(|| PackError::new("single-line model entry has no key"))?;
        let model =
            one_line_model_from_svg(&asset.svg, l10n).map_err(|error| asset.error(error))?;
        builder.add(key, model);
    }
    builder
        .finish()
        .map_err(|error| PackError::new(error.to_string()))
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
    svg: &Svg,
    shape: &SymbolShape,
    ports: &[PortInfo],
    definitions: &[PortGroupDef],
    root_offset: usize,
) -> Result<SymbolShape, ParseError> {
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
        let drawing = &svg.elements[port.element].drawing;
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
            .map_err(|_| parse_error(root_offset, "single-line drawing is too long"))?;
        draw_insts[branch] = DrawInst::BrIf {
            condition: guard.group,
            target,
        };
        cursor = guard.end;
    }
    draw_insts.extend(shape.draw_insts[cursor..].iter().cloned());
    Ok(SymbolShape { draw_insts })
}

/// Converts one parsed SVG file into a single-line model value.
///
/// The conversion parses parameters, ports, port groups and labels, converts
/// the drawing to the game frame, guards port drawings by merged state and
/// compiles label expressions with the model's parameters and
/// `merged(group)` enabled. Label expressions use merged state.
pub(crate) fn one_line_model_from_svg(
    svg: &Svg,
    l10n: &Registry<L10nKey>,
) -> Result<OneLineModelDef, ParseError> {
    validate_svg_syntax(svg)?;
    validate_data_attributes(svg)?;
    let root = svg
        .elements
        .first()
        .expect("validated SVG has a root element");
    let shape = to_game_frame(&svg.shape);
    let (ports_info, port_group_def) = collect_ports(svg, &shape)?;
    let params = collect_params(svg, 0)?;
    let labels = compile_labels(svg, &params, &port_group_def, l10n)?;
    let ports: Vec<SymbolPort> = ports_info.iter().map(|info| info.port.clone()).collect();
    let port_group: Vec<u16> = ports_info.iter().map(|info| info.group as u16).collect();
    let drawing = guard_port_drawings(svg, &shape, &ports_info, &port_group_def, root.offset)?;
    OneLineModelDef::finish(drawing, params, labels, ports, port_group, port_group_def)
        .map_err(|message| parse_error(root.offset, message))
}

fn raw_params(raw: Option<&GlbRawJson>) -> Result<Vec<ModelParam>, ParseError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let GlbRawJsonKind::Array(items) = &raw.kind else {
        return Err(parse_error(
            raw.offset,
            "default scene `extras.params` must be an array",
        ));
    };
    let mut params = Vec::with_capacity(items.len());
    let mut names: HashSet<Box<str>> = HashSet::new();
    for item in items {
        let GlbRawJsonKind::Object(fields) = &item.kind else {
            return Err(parse_error(
                item.offset,
                "a parameter declaration must be an object",
            ));
        };
        let mut name: Option<(&GlbRawJson, usize)> = None;
        let mut typ: Option<&GlbRawJson> = None;
        for field in fields {
            match field.name.as_ref() {
                "name" => {
                    if name.is_some() {
                        return Err(parse_error(
                            field.offset,
                            "duplicate parameter field `name`",
                        ));
                    }
                    name = Some((&field.value, field.offset));
                }
                "typ" => {
                    if typ.is_some() {
                        return Err(parse_error(field.offset, "duplicate parameter field `typ`"));
                    }
                    typ = Some(&field.value);
                }
                other => {
                    return Err(parse_error(
                        field.offset,
                        format!("unknown parameter field `{other}`"),
                    ))
                }
            }
        }
        let (name_value, name_offset) = name.ok_or_else(|| {
            parse_error(item.offset, "parameter declaration is missing field `name`")
        })?;
        let typ_value = typ.ok_or_else(|| {
            parse_error(item.offset, "parameter declaration is missing field `typ`")
        })?;
        let GlbRawJsonKind::String(name_text) = &name_value.kind else {
            return Err(parse_error(
                name_value.offset,
                "parameter field `name` must be a string",
            ));
        };
        validate_identifier(name_text.as_ref(), true)
            .map_err(|message| parse_error(name_value.offset, message))?;
        if !names.insert(name_text.clone()) {
            return Err(parse_error(
                name_offset,
                format!("duplicate model parameter name `{name_text}`"),
            ));
        }
        let GlbRawJsonKind::String(typ_text) = &typ_value.kind else {
            return Err(parse_error(
                typ_value.offset,
                "parameter field `typ` must be a string",
            ));
        };
        let typ = parse_type(typ_text.as_ref())
            .map_err(|message| parse_error(typ_value.offset, message))?;
        params.push(ModelParam {
            name: Str::Dynamic(name_text.clone()),
            typ,
        });
    }
    Ok(params)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Role {
    Port,
    WaypointIn,
    WaypointOut,
}

impl Role {
    fn key(self) -> &'static str {
        match self {
            Role::Port => "port",
            Role::WaypointIn => "waypoint_in",
            Role::WaypointOut => "waypoint_out",
        }
    }
}

struct Marker {
    offset: usize,
    position: [f32; 3],
    normal: [f32; 3],
    direction: [f32; 3],
    roles: Vec<(Role, u32)>,
}

fn scene_params(scene: &GlbScene) -> Option<&GlbRawJson> {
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

fn glb_json_integer(value: &GlbRawJson, what: &str) -> Result<u64, ParseError> {
    match &value.kind {
        GlbRawJsonKind::Number(number) if number.is_finite() => {
            if *number < 0.0 || number.fract() != 0.0 || *number > 9_007_199_254_740_991.0 {
                Err(parse_error(
                    value.offset,
                    format!("{what} must be a non-negative integer"),
                ))
            } else {
                Ok(*number as u64)
            }
        }
        GlbRawJsonKind::Number(_) => {
            Err(parse_error(value.offset, format!("{what} must be finite")))
        }
        _ => Err(parse_error(
            value.offset,
            format!("{what} must be a number"),
        )),
    }
}

fn node_roles(glb: &Glb, node_index: usize) -> Result<Vec<(Role, u32)>, ParseError> {
    let node = &glb.nodes[node_index];
    let Some(extras) = node.extras.as_ref() else {
        return Ok(Vec::new());
    };
    if !matches!(extras.kind, GlbRawJsonKind::Object(_)) {
        return Ok(Vec::new());
    }
    let mut roles = Vec::new();
    for role in [Role::Port, Role::WaypointIn, Role::WaypointOut] {
        let key = role.key();
        let Some(value) = glb_json_field(extras, key) else {
            continue;
        };
        let number = glb_json_integer(value, key)?;
        let index = u32::try_from(number)
            .map_err(|_| parse_error(value.offset, format!("{key} index {number} is too large")))?;
        if index > u32::from(u16::MAX) {
            return Err(parse_error(
                value.offset,
                format!("{key} index {index} does not fit in a model port id"),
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

fn collect_visits(glb: &Glb, roots: &[usize]) -> Result<Vec<Visit>, ParseError> {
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
                    return Err(parse_error(
                        glb.nodes[node].offset,
                        format!("node graph contains a cycle through node {node}"),
                    ));
                }
                active[node] = true;
                let data = &glb.nodes[node];
                let local = local_matrix(&data.transform);
                let world = parent.multiply(&local);
                if !world.is_finite() {
                    return Err(parse_error(
                        data.offset,
                        format!("node {node} produces a non-finite world transform"),
                    ));
                }
                visits += 1;
                if visits > max_visits {
                    return Err(parse_error(
                        data.offset,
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

fn expand_model(glb: &Glb, scene: &GlbScene) -> Result<(ModelGeometry, Vec<Marker>), ParseError> {
    let visits = collect_visits(glb, &scene.nodes)?;
    let mut mesh_marker = vec![false; glb.meshes.len()];
    let mut mesh_render = vec![false; glb.meshes.len()];
    let mut geometry = ModelGeometry::default();
    let mut markers = Vec::new();
    for visit in &visits {
        let data = &glb.nodes[visit.node];
        let roles = node_roles(glb, visit.node)?;
        if !roles.is_empty() {
            if !data.children.is_empty() {
                return Err(parse_error(
                    data.offset,
                    format!("port marker node {} must not have child nodes", visit.node),
                ));
            }
            let Some(mesh_index) = data.mesh else {
                return Err(parse_error(
                    data.offset,
                    format!("port marker node {} does not reference a mesh", visit.node),
                ));
            };
            let mesh = &glb.meshes[mesh_index];
            if mesh.primitives.len() != 1 {
                return Err(parse_error(
                    data.offset,
                    format!("port marker mesh {mesh_index} must contain exactly one primitive"),
                ));
            }
            let primitive = &mesh.primitives[0];
            if primitive.mode != GlbPrimitiveMode::LineStrip {
                return Err(parse_error(
                    data.offset,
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
                return Err(parse_error(
                    data.offset,
                    format!("port marker mesh {mesh_index} must expand to exactly three vertices"),
                ));
            }
            let mut points = [[0.0f64; 3]; 3];
            for (slot, vertex) in local.iter().enumerate() {
                let point = axial_point(visit.world.transform_point(*vertex));
                if point.iter().any(|value| !value.is_finite()) {
                    return Err(parse_error(
                        data.offset,
                        format!("port marker node {} has a non-finite position", visit.node),
                    ));
                }
                points[slot] = point;
            }
            let direction = normalize(sub3(points[2], points[1])).ok_or_else(|| {
                parse_error(
                    data.offset,
                    format!("port marker node {} has a non-finite direction", visit.node),
                )
            })?;
            let normal = normalize(sub3(points[1], points[0])).ok_or_else(|| {
                parse_error(
                    data.offset,
                    format!("port marker node {} has a non-finite normal", visit.node),
                )
            })?;
            if normal == [0.0, 0.0, 0.0] {
                return Err(parse_error(
                    data.offset,
                    format!(
                        "port marker node {} has a zero-length normal segment",
                        visit.node
                    ),
                ));
            }
            let to_f32 = |value: [f64; 3]| -> Result<[f32; 3], ParseError> {
                let converted = [value[0] as f32, value[1] as f32, value[2] as f32];
                if converted.iter().any(|component| !component.is_finite()) {
                    Err(parse_error(
                        data.offset,
                        format!("port marker node {} has a non-finite value", visit.node),
                    ))
                } else {
                    Ok(converted)
                }
            };
            markers.push(Marker {
                offset: data.offset,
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
                    return Err(parse_error(
                        data.offset,
                        format!(
                            "node {} references LINE_STRIP mesh {mesh_index}; LINE_STRIP is only allowed in port marker meshes",
                            visit.node
                        ),
                    ));
                }
                append_primitive(&mut geometry, primitive, &visit.world, data.offset)?;
            }
        }
    }
    for (index, mesh) in glb.meshes.iter().enumerate() {
        if mesh_marker[index] && mesh_render[index] {
            return Err(parse_error(
                mesh.offset,
                format!(
                    "mesh {index} is used by both port marker nodes and ordinary rendering nodes"
                ),
            ));
        }
    }
    Ok((geometry, markers))
}

fn role_map(markers: &[Marker], role: Role) -> Result<BTreeMap<u32, usize>, ParseError> {
    let mut map = BTreeMap::new();
    for (marker_index, marker) in markers.iter().enumerate() {
        for (assigned, index) in &marker.roles {
            if *assigned != role {
                continue;
            }
            if map.insert(*index, marker_index).is_some() {
                return Err(parse_error(
                    marker.offset,
                    format!("duplicate {} role index {index}", role.key()),
                ));
            }
        }
    }
    for (expected, index) in map.keys().enumerate() {
        if *index as usize != expected {
            let offset = markers[map[index]].offset;
            return Err(parse_error(
                offset,
                format!(
                    "{} role indices must be contiguous from 0; expected {expected}, found {index}",
                    role.key()
                ),
            ));
        }
    }
    Ok(map)
}

fn validate_roles(
    markers: &[Marker],
) -> Result<
    (
        BTreeMap<u32, usize>,
        BTreeMap<u32, usize>,
        BTreeMap<u32, usize>,
    ),
    ParseError,
> {
    let ports = role_map(markers, Role::Port)?;
    let inputs = role_map(markers, Role::WaypointIn)?;
    let outputs = role_map(markers, Role::WaypointOut)?;
    if inputs.len() != outputs.len() {
        let offset = markers.first().map(|marker| marker.offset).unwrap_or(0);
        return Err(parse_error(
            offset,
            format!(
                "waypoint_in and waypoint_out roles must have the same count ({} vs {})",
                inputs.len(),
                outputs.len()
            ),
        ));
    }
    Ok((ports, inputs, outputs))
}

fn append_primitive(
    geometry: &mut ModelGeometry,
    primitive: &GlbPrimitive,
    world: &Mat4,
    node_offset: usize,
) -> Result<(), ParseError> {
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
            return Err(parse_error(
                node_offset,
                "transformed geometry contains a non-finite coordinate",
            ));
        }
        transformed.push([x, y, z]);
    }
    match primitive.mode {
        GlbPrimitiveMode::Triangles => {
            if let Some(indices) = &primitive.indices {
                for triangle in indices.chunks_exact(3) {
                    geometry.triangles.push(Triangle {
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
                    geometry.triangles.push(Triangle {
                        corners: [corners[0], corners[1], corners[2]],
                        color: primitive.color,
                    });
                }
            }
        }
        GlbPrimitiveMode::Lines => {
            if let Some(indices) = &primitive.indices {
                for pair in indices.chunks_exact(2) {
                    geometry.lines.push(LineSegment {
                        from: transformed[pair[0] as usize],
                        to: transformed[pair[1] as usize],
                        color: primitive.color,
                    });
                }
            } else {
                for pair in transformed.chunks_exact(2) {
                    geometry.lines.push(LineSegment {
                        from: pair[0],
                        to: pair[1],
                        color: primitive.color,
                    });
                }
            }
        }
        GlbPrimitiveMode::LineStrip => {
            return Err(parse_error(
                node_offset,
                "LINE_STRIP primitives are only allowed in port marker meshes",
            ));
        }
    }
    Ok(())
}

/// Converts one parsed GLB file into a 3D model value.
///
/// The conversion expands the default scene with node transforms, converts
/// coordinates to the game frame, parses `extras.params` and port marker role
/// assignments, and builds the model with its derived boundary.
pub(crate) fn model3d_from_glb(glb: &Glb) -> Result<Model3DDef, ParseError> {
    let scene_index = glb
        .default_scene
        .ok_or_else(|| parse_error(0, "missing default scene (`scene` field is absent)"))?;
    let scene = glb
        .scenes
        .get(scene_index)
        .ok_or_else(|| parse_error(0, "default scene index is out of range"))?;
    let params = raw_params(scene_params(scene))?;
    let (geometry, markers) = expand_model(glb, scene)?;
    let (ports, inputs, outputs) = validate_roles(&markers)?;
    let port_defs: Vec<ModelPort> = markers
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
    let to_port_id = |marker_index: usize| -> Result<ModelPortId, ParseError> {
        u16::try_from(marker_index)
            .map(ModelPortId::new)
            .map_err(|_| parse_error(scene.offset, "too many model ports"))
    };
    let external_ports: Vec<ModelPortId> = ports
        .values()
        .map(|marker_index| to_port_id(*marker_index))
        .collect::<Result<Vec<_>, ParseError>>()?;
    let mut waypoint_ports = Vec::with_capacity(inputs.len());
    for index in 0..inputs.len() as u32 {
        let Some(input) = inputs.get(&index) else {
            continue;
        };
        let Some(output) = outputs.get(&index) else {
            continue;
        };
        waypoint_ports.push((to_port_id(*input)?, to_port_id(*output)?));
    }
    Model3DDef::finish(geometry, port_defs, external_ports, waypoint_ports, params)
        .map_err(|message| parse_error(scene.offset, message))
}

pub(crate) fn build_models(assets: &Registry<GlbAsset>) -> Result<Registry<Model3DDef>, PackError> {
    let mut builder = RegistryBuilder::with_capacity(assets.len());
    for (id, asset) in assets.iter() {
        let key = assets
            .key_of(id)
            .ok_or_else(|| PackError::new("3D model entry has no key"))?;
        let model = model3d_from_glb(&asset.glb).map_err(|error| asset.error(error))?;
        builder.add(key, model);
    }
    builder
        .finish()
        .map_err(|error| PackError::new(error.to_string()))
}

#[cfg(test)]
mod tests {
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_resources::error::ParseError;
    use ccineud_resources::registry::{Registry, RegistryBuilder};
    use ccineud_resources::shape::DrawInst;
    use ccineud_util::math::Vec2;
    use ccineud_util::str::Str;

    use super::{model3d_from_glb, one_line_model_from_svg};
    use crate::expression::{ParamSource, Type};
    use crate::math::{BoundingBox, Vec3};
    use crate::registry::model::{Model3DDef, ModelPortId};
    use crate::registry::symbol::{OneLineModelDef, TextPart};
    use crate::registry::L10nKey;

    fn l10n(entries: &[&str]) -> Registry<L10nKey> {
        let mut builder = RegistryBuilder::new();
        for key in entries {
            builder.add(key, L10nKey::new(Str::Static("text")));
        }
        builder.finish().expect("unique l10n keys")
    }

    fn parse_svg(source: &str) -> ccineud_resources::svg::Svg {
        ccineud_resources::svg::parse(source.as_bytes()).expect("SVG syntax parses")
    }

    fn model_from_svg(source: &str) -> Result<OneLineModelDef, ParseError> {
        one_line_model_from_svg(&parse_svg(source), &Registry::default())
    }

    fn model_from_svg_with_l10n(
        source: &str,
        l10n: &Registry<L10nKey>,
    ) -> Result<OneLineModelDef, ParseError> {
        one_line_model_from_svg(&parse_svg(source), l10n)
    }

    fn f32_bytes(values: &[f32]) -> Vec<u8> {
        let mut out = Vec::new();
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn glb_bytes(json: &str, bin: &[u8]) -> Vec<u8> {
        const JSON_CHUNK: u32 = 0x4E4F534A;
        const BIN_CHUNK: u32 = 0x004E4942;
        let mut json_bytes = json.as_bytes().to_vec();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        if !bin.is_empty() {
            let mut bin_bytes = bin.to_vec();
            while bin_bytes.len() % 4 != 0 {
                bin_bytes.push(0);
            }
            out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&BIN_CHUNK.to_le_bytes());
            out.extend_from_slice(&bin_bytes);
        }
        let length = (out.len() as u32).to_le_bytes();
        out[8..12].copy_from_slice(&length);
        out
    }

    fn model_from_glb(json: &str, bin: &[u8]) -> Result<Model3DDef, ParseError> {
        let parsed =
            ccineud_resources::glb::parse(&glb_bytes(json, bin)).expect("GLB syntax parses");
        model3d_from_glb(&parsed)
    }

    const TRIANGLE_JSON: &str = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0], "extras": {"params": [{"name": "closed", "typ": "bool"}]}}],
  "scene": 0
}"#;

    fn triangle_bin() -> Vec<u8> {
        f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0])
    }

    #[test]
    fn non_main_port_drawings_are_guarded_by_the_group_state() {
        let model = model_from_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0" stroke="#000" stroke-width="0.1"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" data-main-port="true" d="M 0 0 L 0 1" stroke="#000" stroke-width="0.1"/>
</svg>"##,
        )
        .expect("model loads");
        assert_eq!(model.port_group_def[0].main_port, 1);
        assert_eq!(model.drawing.draw_insts.len(), 9);
        assert_eq!(
            model.drawing.draw_insts[0],
            DrawInst::BrIf {
                condition: 0,
                target: 5,
            }
        );
        assert!(matches!(
            model.drawing.draw_insts[5],
            DrawInst::BeginPath { .. }
        ));
        assert!(model
            .drawing
            .draw_insts
            .iter()
            .enumerate()
            .all(|(index, inst)| !matches!(inst, DrawInst::BrIf { .. }) || index == 0));
    }

    #[test]
    fn the_default_main_port_keeps_its_drawing_and_single_port_groups_are_unguarded() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" d="M 0 0 L 0 1"/>
</svg>"#,
        )
        .expect("model loads");
        assert_eq!(model.port_group_def[0].main_port, 0);
        assert_eq!(model.drawing.draw_insts.len(), 9);
        assert_eq!(
            model.drawing.draw_insts[4],
            DrawInst::BrIf {
                condition: 0,
                target: 9,
            }
        );
        assert!(matches!(
            model.drawing.draw_insts[0],
            DrawInst::BeginPath { .. }
        ));
        assert!(matches!(
            model.drawing.draw_insts[5],
            DrawInst::BeginPath { .. }
        ));

        let single = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
</svg>"#,
        )
        .expect("single-port model loads");
        assert_eq!(single.drawing.draw_insts.len(), 4);
        assert!(single
            .drawing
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
            TextPart::Number { expr, decimals } => {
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
        let TextPart::Number { expr, .. } = &model.labels[0].1.parts[0] else {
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

    #[test]
    fn svg_model_bounds_are_derived_and_not_stored() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
</svg>"#,
        )
        .expect("model loads");
        assert_eq!(model.bounds.min, Vec2::new(0.0, 0.0));
        assert_eq!(model.bounds.max, Vec2::new(1.0, 0.0));

        let mut tampered = model.clone();
        tampered.bounds = ccineud_util::math::Rect {
            min: Vec2::new(-9.0, -9.0),
            max: Vec2::new(-8.0, -8.0),
        };
        let bytes = tampered.to_bytes().expect("model record encodes");
        let decoded = OneLineModelDef::from_bytes(&bytes).expect("model record decodes");
        assert_eq!(
            decoded.bounds,
            ccineud_util::math::Rect {
                min: Vec2::new(0.0, 0.0),
                max: Vec2::new(1.0, 0.0),
            }
        );
        assert_eq!(decoded, model);
    }

    #[test]
    fn one_line_model_record_decodes_without_an_l10n_provider_and_matches_the_file_value() {
        let l10n = l10n(&["l10n.glyph"]);
        let model = model_from_svg_with_l10n(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:ccineud="urn:ccineud">
  <ccineud:param name="ratio" type="f64"/>
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="value" x="0" y="0"><tspan data-l10n="l10n.glyph"/><tspan data-number="ratio * 2.0" data-decimals="1">0</tspan></text>
</svg>"#,
            &l10n,
        )
        .expect("model loads");
        assert!(matches!(model.labels[0].1.parts[0], TextPart::L10n(_)));
        let bytes = model.to_bytes().expect("model record encodes");
        let decoded =
            OneLineModelDef::from_bytes(&bytes).expect("record decodes with `()` context");
        assert_eq!(decoded, model);
    }

    #[test]
    fn svg_conditional_drawing_condition_must_name_a_port_group() {
        let model = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
</svg>"#,
        )
        .expect("model loads");
        let mut broken = model.clone();
        broken.drawing.draw_insts = vec![
            DrawInst::BrIf {
                condition: 1,
                target: 2,
            },
            DrawInst::Circle {
                centre: Vec2::ZERO,
                radius: 1.0,
                stroke: None,
                fill: None,
            },
            DrawInst::Circle {
                centre: Vec2::ZERO,
                radius: 2.0,
                stroke: None,
                fill: None,
            },
        ];
        let bytes = broken.to_bytes().expect("broken model record encodes");
        assert!(OneLineModelDef::from_bytes(&bytes).is_err());
    }

    #[test]
    fn svg_conversion_errors_carry_the_source_offset() {
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="value" x="0" y="0"><tspan data-number="1 +" data-decimals="0">0</tspan></text>
</svg>"#;
        let error = model_from_svg(source).expect_err("invalid expression is rejected");
        assert_eq!(
            error.offset,
            source.find("data-number=").expect("attribute occurs")
        );
        let undefined = r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
  <text id="value" x="0" y="0"><tspan data-number="merged(9) ? 1.0 : 0.0" data-decimals="0">0</tspan></text>
</svg>"#;
        let error = model_from_svg(undefined).expect_err("unknown group is rejected");
        assert_eq!(
            error.offset,
            undefined.find("data-number=").expect("attribute occurs")
        );
    }

    #[test]
    fn glb_model_embeds_geometry_params_and_derived_bounds() {
        let model = model_from_glb(TRIANGLE_JSON, &triangle_bin()).expect("model loads");
        assert_eq!(model.params.len(), 1);
        assert_eq!(model.params[0].name.as_str(), "closed");
        assert_eq!(model.params[0].typ, Type::Bool);
        assert_eq!(model.geometry.triangles.len(), 1);
        assert_eq!(
            model.geometry.triangles[0].corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]
        );
        assert_eq!(model.bounds.lower, Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(model.bounds.upper, Vec3::new(1.0, 0.0, 1.0));

        let mut tampered = model.clone();
        tampered.bounds = BoundingBox {
            lower: Vec3::new(-9.0, -9.0, -9.0),
            upper: Vec3::new(-8.0, -8.0, -8.0),
        };
        let bytes = tampered.to_bytes().expect("model record encodes");
        let decoded = Model3DDef::from_bytes(&bytes).expect("model record decodes");
        assert_eq!(decoded.bounds.lower, Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(decoded.bounds.upper, Vec3::new(1.0, 0.0, 1.0));
        assert_eq!(decoded, model);
    }

    #[test]
    fn glb_marker_nodes_define_model_ports_in_game_coordinates() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 3}]}],
  "nodes": [{"mesh": 0, "extras": {"port": 0}}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let bin = f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, -1.0]);
        let model = model_from_glb(json, &bin).expect("marker model loads");
        assert_eq!(model.port_defs.len(), 1);
        assert_eq!(model.external_ports, vec![ModelPortId::new(0)]);
        assert_eq!(model.port_defs[0].position, Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(model.port_defs[0].normal, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(model.port_defs[0].direction, Vec3::new(0.0, 1.0, 0.0));
        assert!(model.geometry.triangles.is_empty());
        let bytes = model.to_bytes().expect("model record encodes");
        let decoded = Model3DDef::from_bytes(&bytes).expect("model record decodes");
        assert_eq!(decoded, model);
    }

    #[test]
    fn glb_model_params_reject_unknown_fields_and_bad_types() {
        for (name, typ) in [("bad field", "bool"), ("closed", "f32")] {
            let json = format!(
                r#"{{
  "asset": {{"version": "2.0"}},
  "buffers": [{{"byteLength": 36}}],
  "bufferViews": [{{"buffer": 0, "byteOffset": 0, "byteLength": 36}}],
  "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}}}]}}],
  "nodes": [{{"mesh": 0}}],
  "scenes": [{{"nodes": [0], "extras": {{"params": [{{"name": "{name}", "typ": "{typ}"}}]}}}}],
  "scene": 0
}}"#
            );
            assert!(model_from_glb(&json, &triangle_bin()).is_err());
        }
        let duplicate = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0], "extras": {"params": [{"name": "closed", "typ": "bool"}, {"name": "closed", "typ": "bool"}]}}],
  "scene": 0
}"#;
        assert!(model_from_glb(duplicate, &triangle_bin()).is_err());
    }

    #[test]
    fn glb_conversion_errors_carry_the_source_offset() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0], "extras": {"params": [{"name": "closed", "typ": "f32"}]}}],
  "scene": 0
}"#;
        let error = model_from_glb(json, &triangle_bin()).expect_err("invalid type is rejected");
        let bytes = glb_bytes(json, &triangle_bin());
        assert!(error.offset < bytes.len());
        let needle = br#""f32""#;
        assert!(bytes[error.offset..].starts_with(needle));
    }
    #[test]
    fn model_records_reject_non_finite_coordinates_and_bad_port_structure() {
        let model = model_from_glb(TRIANGLE_JSON, &triangle_bin()).expect("model loads");
        let mut non_finite = model.clone();
        non_finite.geometry.triangles[0].corners[0][0] = f32::NAN;
        let bytes = non_finite.to_bytes().expect("model record encodes");
        assert!(Model3DDef::from_bytes(&bytes).is_err());

        let mut bad_port = model.clone();
        bad_port.external_ports = vec![ModelPortId::new(0)];
        let bytes = bad_port.to_bytes().expect("model record encodes");
        assert!(Model3DDef::from_bytes(&bytes).is_err());

        let symbol = model_from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0"/>
</svg>"#,
        )
        .expect("symbol loads");
        let mut non_finite = symbol.clone();
        let mut changed = false;
        for inst in &mut non_finite.drawing.draw_insts {
            if let DrawInst::MoveTo(point) = inst {
                point.x = f32::INFINITY;
                changed = true;
            }
        }
        assert!(changed, "drawing contains a move instruction");
        let bytes = non_finite.to_bytes().expect("symbol record encodes");
        assert!(OneLineModelDef::from_bytes(&bytes).is_err());

        let mut bad_group = symbol;
        bad_group.port_group = vec![0, 0];
        let bytes = bad_group.to_bytes().expect("symbol record encodes");
        assert!(OneLineModelDef::from_bytes(&bytes).is_err());
    }
}
