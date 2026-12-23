//! Assembly of single-line models and 3D models from parsed model files.
//!
//! This module implements the content-layer semantics of the model file
//! formats. The resource layer (`ccineud_resources::svg` and
//! `ccineud_resources::glb`) parses syntax and generic IR in the file's own
//! coordinate system: SVG files become their complete XML element tree plus
//! source-coordinate drawing instructions, while GLB files retain marker
//! nodes and raw JSON parameter declarations. Here those parse results are
//! validated and converted into [`OneLineModelDef`] and [`Model3DDef`] values:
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
//! * GLB: default-scene `extras.params` declares the model parameter list;
//!   marker nodes provide the model ports in default-scene traversal order and
//!   map roles to external ports and waypoints.
//!
//! Model expressions are compiled once at resource-pack load time. Parameter
//! compatibility with a concrete behavior element definition is checked later
//! by [`crate::registry::bindings::ResourceBindings`].

use std::collections::{BTreeMap, HashSet};

use ccineud_resources::annotation::{GlbAnnotation, GlbMarker, GlbRole, RawJson, RawJsonKind};
use ccineud_resources::asset::ResourceAsset;
use ccineud_resources::error::{Location, PackError};
use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_resources::svg::{Svg, SvgAttribute, SvgContent, SvgElement};
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::compile;
use crate::expression::{Expected, ScopeView, Variable};
use crate::expression::{Function, ParamSource, Type};
use crate::load::{model_bounds, parse_type, symbol_bounds, validate_identifier};
use crate::math::{BoundingBox, Vec3};
use crate::registry::model::{Model3DDef, ModelParam, ModelPort, ModelPortId};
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
    let scope = ScopeView {
        variables,
        line_length: false,
        merged: true,
    };
    compile::compile(source, scope, Expected::Value(expected))
        .map_err(|error| at(location, error.message))
}

fn params_to_variables(params: &[ModelParam]) -> Vec<Variable> {
    params
        .iter()
        .enumerate()
        .map(|(index, param)| Variable {
            name: Box::from(param.name.as_str()),
            typ: param.typ,
            source: ParamSource::Param(index as u32),
        })
        .collect()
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

pub(crate) fn build_models(
    annotations: &[(Box<str>, GlbAnnotation)],
    geometries: &Registry<ModelGeometry>,
) -> Result<Registry<Model3DDef>, PackError> {
    let mut builder = RegistryBuilder::with_capacity(annotations.len());
    for (key, annotation) in annotations {
        let geometry = geometries.find(key).ok_or_else(|| {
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
            geometries.get(geometry).expect("geometry slot resolves"),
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
    use ccineud_resources::annotation::RawJsonField;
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

    fn marker(port: u32) -> ccineud_resources::annotation::GlbMarker {
        ccineud_resources::annotation::GlbMarker {
            location: location(1),
            position: [1.0, 2.0, 3.0],
            normal: [1.0, 0.0, 0.0],
            direction: [0.0, 1.0, 0.0],
            roles: vec![(GlbRole::Port, port)],
        }
    }

    fn build_model_from_annotation(
        annotation: ccineud_resources::annotation::GlbAnnotation,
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
        let model = build_model_from_annotation(ccineud_resources::annotation::GlbAnnotation {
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
            assert!(
                build_model_from_annotation(ccineud_resources::annotation::GlbAnnotation {
                    markers: Vec::new(),
                    params: Some(params),
                })
                .is_err()
            );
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
        assert!(
            build_model_from_annotation(ccineud_resources::annotation::GlbAnnotation {
                markers: Vec::new(),
                params: Some(duplicate),
            })
            .is_err()
        );
    }
}
