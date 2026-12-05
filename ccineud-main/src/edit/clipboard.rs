//! The clipboard and copy/paste.
//!
//! `CopySelection` snapshots the selected objects without object ids or slot
//! handles: elements keep their definition, preset, dimensions, parameters,
//! states, both placements, the single-line group and their taps; lines keep
//! their endpoints as *local* references (element index + port or tap ordinal)
//! and their route (waypoints and tower references as local element indices);
//! bundles keep their label, expansion state and members as local references.
//!
//! `Paste` translates the snapshot by the difference between the requested
//! anchors and the selection's bounding box, then creates the objects through
//! the same validation path as `Place` and `DrawLine`. Lines whose endpoints
//! (or towers) are not part of the selection are skipped, not failed. The
//! clipboard is session state and never enters a save.

use std::collections::BTreeMap;

use ccineud_common::proto::ObjRef;
use ccineud_common::registry::{
    DiagramPos, Dims, ElementDef, GeoPos, GroupId, ParamSet, StateSet, TileRect,
};
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::id::ObjSlot;
use crate::model::create;
use crate::model::{layout, BundleMember, Element, Line, Pin, PortRef, RouteNode};

use super::place;
use super::EditCtx;

/// A pin reference inside the clipboard: an element's port or tap ordinal.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClipPinRef {
    /// Fixed port of the element at local index `element`.
    Port {
        /// Local element index.
        element: u32,
        /// Port index.
        port: u16,
    },
    /// Tap ordinal of the element at local index `element`.
    Tap {
        /// Local element index.
        element: u32,
        /// Position inside `Element.taps`.
        tap: u32,
    },
}

/// One route node of a copied line.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ClipRoute {
    /// A bend without a structure.
    Waypoint(GeoPos),
    /// An anchor on a selected element, by local element index.
    Tower {
        /// Local element index.
        element: u32,
        /// Anchor index.
        route_port: u32,
    },
}

/// A tapped connection point of a copied element.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ClipTap {
    /// Network slot.
    pub net: u16,
    /// Diagram position.
    pub frame: DiagramPos,
}

/// A copied element.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipElement {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Player-given name.
    pub name: String,
    /// Dimensions.
    pub dims: Dims,
    /// Diagram placement.
    pub diagram: Option<(DiagramPos, u8)>,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Build parameters.
    pub params: ParamSet,
    /// Runtime states.
    pub states: StateSet,
    /// Single-line group.
    pub group: Option<GroupId>,
    /// Taps in `Element.taps` order.
    pub taps: Vec<ClipTap>,
}

/// A copied line.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipLine {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// Conductor type.
    pub conductor: ccineud_common::registry::ConductorType,
    /// Advanced parameters.
    pub params: ParamSet,
    /// First end.
    pub a: ClipPinRef,
    /// Second end.
    pub b: ClipPinRef,
    /// Route.
    pub route: Vec<ClipRoute>,
}

/// A copied map prop.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipProp {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Parameters.
    pub params: ParamSet,
}

/// A copied display bundle.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipBundle {
    /// Label.
    pub label: String,
    /// Expansion state.
    pub expanded: bool,
    /// Members as local references.
    pub members: Vec<ClipMember>,
}

/// A copied bundle member.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClipMember {
    /// Local element index.
    Element(u32),
    /// Local line index.
    Line(u32),
    /// A pin of a copied element.
    Pin(ClipPinRef),
}

/// One copied object.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipObject {
    /// Element.
    Element(ClipElement),
    /// Line.
    Line(ClipLine),
    /// Map prop.
    Prop(ClipProp),
    /// Display bundle.
    Bundle(ClipBundle),
}

/// The clipboard: owned snapshots, in selection order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clipboard {
    /// Copied objects.
    pub objects: Vec<ClipObject>,
}

impl Clipboard {
    /// Whether the clipboard is empty.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

impl EditCtx<'_> {
    /// Snapshots a selection. An empty selection clears the clipboard and
    /// succeeds.
    pub(super) fn copy_selection(&mut self, members: &[ObjRef]) -> Result<(), ErrorCode> {
        let mut selected: Vec<ObjRef> = Vec::new();
        for member in members {
            self.resolve_ref(member)?;
            match self.model.obj(member.obj) {
                Some(ObjSlot::Element(_))
                | Some(ObjSlot::Line(_))
                | Some(ObjSlot::Prop(_))
                | Some(ObjSlot::Bundle(_)) => {}
                Some(ObjSlot::Pin(_)) => return Err(ErrorCode::ROLE_MISMATCH),
                None => return Err(ErrorCode::UNKNOWN_OBJECT),
            }
            if !selected.contains(member) {
                selected.push(*member);
            }
        }
        if selected.is_empty() {
            self.clipboard.objects.clear();
            return Ok(());
        }

        // Local indices, assigned in selection order and only for objects that
        // can actually be copied.
        let mut element_index: BTreeMap<u32, u32> = BTreeMap::new();
        let mut prop_index: BTreeMap<u32, u32> = BTreeMap::new();
        let mut bundle_index: BTreeMap<u32, u32> = BTreeMap::new();
        let mut line_index: BTreeMap<u32, u32> = BTreeMap::new();
        for member in &selected {
            match self.model.obj(member.obj) {
                Some(ObjSlot::Element(handle)) => {
                    let next = element_index.len() as u32;
                    element_index.entry(handle.index()).or_insert(next);
                }
                Some(ObjSlot::Prop(handle)) => {
                    let next = prop_index.len() as u32;
                    prop_index.entry(handle.index()).or_insert(next);
                }
                Some(ObjSlot::Bundle(handle)) => {
                    let next = bundle_index.len() as u32;
                    bundle_index.entry(handle.index()).or_insert(next);
                }
                _ => {}
            }
        }
        // A line is copied only when both endpoints and every tower are part of
        // the selection; otherwise it is skipped (not the whole command).
        for member in &selected {
            let handle = match self.model.obj(member.obj) {
                Some(ObjSlot::Line(handle)) => handle,
                _ => continue,
            };
            let line = match self.model.line(handle) {
                Some(line) => line,
                None => continue,
            };
            if self.pin_ref(line.a, &element_index).is_none()
                || self.pin_ref(line.b, &element_index).is_none()
            {
                continue;
            }
            let towers_ok = line.route.iter().all(|node| match node {
                RouteNode::Waypoint(_) => true,
                RouteNode::Tower { tower, .. } => element_index.contains_key(&tower.index()),
            });
            if !towers_ok {
                continue;
            }
            let next = line_index.len() as u32;
            line_index.entry(handle.index()).or_insert(next);
        }

        let mut objects = Vec::new();
        for member in &selected {
            match self.model.obj(member.obj) {
                Some(ObjSlot::Element(handle)) => {
                    if let Some(object) = self.clip_element(handle) {
                        objects.push(object);
                    }
                }
                Some(ObjSlot::Line(handle)) => {
                    if line_index.contains_key(&handle.index()) {
                        if let Some(object) = self.clip_line(handle, &element_index) {
                            objects.push(object);
                        }
                    }
                }
                Some(ObjSlot::Prop(handle)) => {
                    if let Some(object) = self.clip_prop(handle) {
                        objects.push(object);
                    }
                }
                Some(ObjSlot::Bundle(handle)) => {
                    if let Some(object) = self.clip_bundle(handle, &element_index, &line_index) {
                        objects.push(object);
                    }
                }
                _ => {}
            }
        }
        self.clipboard.objects = objects;
        Ok(())
    }

    fn pin_ref(&self, pin: Id<Pin>, elements: &BTreeMap<u32, u32>) -> Option<ClipPinRef> {
        let value = self.model.pin(pin)?;
        let element = *elements.get(&value.owner.index())?;
        match value.at {
            PortRef::Port(port) => Some(ClipPinRef::Port { element, port }),
            PortRef::TapNet(_) => {
                let owner = self.model.element(value.owner)?;
                let tap = owner
                    .taps
                    .iter()
                    .position(|candidate| *candidate == pin)? as u32;
                Some(ClipPinRef::Tap { element, tap })
            }
        }
    }

    fn clip_element(&self, handle: Id<Element>) -> Option<ClipObject> {
        let element = self.model.element(handle)?.clone();
        let mut taps = Vec::with_capacity(element.taps.len());
        for tap in &element.taps {
            let pin = self.model.pin(*tap)?;
            match pin.at {
                PortRef::TapNet(net) => taps.push(ClipTap {
                    net,
                    frame: pin.frame,
                }),
                PortRef::Port(_) => return None,
            }
        }
        Some(ClipObject::Element(ClipElement {
            def: element.def,
            preset: element.preset,
            name: element.name,
            dims: element.dims,
            diagram: element.placement.diagram,
            map: element.placement.map,
            params: element.params,
            states: element.states,
            group: element.group,
            taps,
        }))
    }

    fn clip_line(&self, handle: Id<Line>, elements: &BTreeMap<u32, u32>) -> Option<ClipObject> {
        let line = self.model.line(handle)?.clone();
        let a = self.pin_ref(line.a, elements)?;
        let b = self.pin_ref(line.b, elements)?;
        let mut route = Vec::with_capacity(line.route.len());
        for node in &line.route {
            match node {
                RouteNode::Waypoint(pos) => route.push(ClipRoute::Waypoint(*pos)),
                RouteNode::Tower { tower, route_port } => route.push(ClipRoute::Tower {
                    element: *elements.get(&tower.index())?,
                    route_port: *route_port,
                }),
            }
        }
        Some(ClipObject::Line(ClipLine {
            def: line.def,
            name: line.name,
            conductor: line.conductor,
            params: line.params,
            a,
            b,
            route,
        }))
    }

    fn clip_prop(&self, handle: Id<crate::model::Prop>) -> Option<ClipObject> {
        let prop = self.model.prop(handle)?.clone();
        Some(ClipObject::Prop(ClipProp {
            def: prop.def,
            name: prop.name,
            map: prop.placement,
            params: prop.params,
        }))
    }

    fn clip_bundle(
        &self,
        handle: Id<crate::model::Bundle>,
        elements: &BTreeMap<u32, u32>,
        lines: &BTreeMap<u32, u32>,
    ) -> Option<ClipObject> {
        let bundle = self.model.bundle(handle)?.clone();
        let mut members = Vec::with_capacity(bundle.members.len());
        for member in &bundle.members {
            match member {
                BundleMember::Element(handle) => {
                    if let Some(index) = elements.get(&handle.index()) {
                        members.push(ClipMember::Element(*index));
                    }
                }
                BundleMember::Line(handle) => {
                    if let Some(index) = lines.get(&handle.index()) {
                        members.push(ClipMember::Line(*index));
                    }
                }
                BundleMember::Pin(handle) => {
                    if let Some(reference) = self.pin_ref(*handle, elements) {
                        members.push(ClipMember::Pin(reference));
                    }
                }
            }
        }
        Some(ClipObject::Bundle(ClipBundle {
            label: bundle.label,
            expanded: bundle.expanded,
            members,
        }))
    }

    /// Pastes the clipboard: elements and props first, then taps, then lines,
    /// then bundles. The selection's bounding-box minimum corner moves to the
    /// requested anchors.
    pub(super) fn paste(&mut self, at: DiagramPos, at_map: (i32, i32)) -> Result<(), ErrorCode> {
        if self.clipboard.objects.is_empty() {
            return Err(ErrorCode::CLIPBOARD_EMPTY);
        }
        let objects = self.clipboard.objects.clone();

        let mut diagram_min: Option<(i32, i32)> = None;
        let mut map_min: Option<(i32, i32)> = None;
        for object in &objects {
            match object {
                ClipObject::Element(element) => {
                    if let Some((pos, _)) = element.diagram {
                        update_min(&mut diagram_min, pos.x, pos.y);
                    }
                    update_min(&mut map_min, element.map.0.x, element.map.0.y);
                }
                ClipObject::Prop(prop) => update_min(&mut map_min, prop.map.0.x, prop.map.0.y),
                ClipObject::Line(_) | ClipObject::Bundle(_) => {}
            }
        }
        let diagram_shift = match diagram_min {
            Some((x, y)) => (at.x - x, at.y - y),
            None => (0, 0),
        };
        let map_shift = match map_min {
            Some((x, y)) => (at_map.0 - x, at_map.1 - y),
            None => (0, 0),
        };

        let mut element_handles: Vec<Option<Id<Element>>> = Vec::new();
        let mut element_taps: Vec<Vec<Id<Pin>>> = Vec::new();
        let mut line_handles: Vec<Option<Id<Line>>> = Vec::new();

        // Pass 1: elements, their pins and their taps.
        for object in &objects {
            match object {
                ClipObject::Element(spec) => {
                    let definition = self
                        .registry
                        .element_def(spec.def)
                        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
                    let diagram = spec.diagram.map(|(pos, rot)| {
                        (
                            DiagramPos::new(pos.x + diagram_shift.0, pos.y + diagram_shift.1),
                            rot,
                        )
                    });
                    let rect = TileRect::new(
                        spec.map.0.x + map_shift.0,
                        spec.map.0.y + map_shift.1,
                        spec.map.0.w,
                        spec.map.0.h,
                    );
                    let map = (rect, spec.map.1);
                    place::check_placement(
                        self.model,
                        self.registry,
                        definition,
                        rect,
                        spec.map.1,
                        None,
                    )?;
                    let handle = create::place_element(
                        self.model,
                        self.registry,
                        create::ElementSpec {
                            def: spec.def,
                            preset: spec.preset,
                            name: spec.name.clone(),
                            dims: spec.dims.clone(),
                            params: spec.params.clone(),
                            states: spec.states.clone(),
                            placement: crate::model::Placement { diagram, map },
                            group: spec.group,
                        },
                    )?;
                    if let Some(obj) = self.model.element_id(handle) {
                        self.created.push(obj);
                    }
                    let pins: Vec<Id<Pin>> = self
                        .model
                        .element(handle)
                        .map(|element| element.ports.clone())
                        .unwrap_or_default();
                    for pin in &pins {
                        if let Some(obj) = self.model.pin_id(*pin) {
                            self.created.push(obj);
                        }
                    }
                    let mut taps = Vec::with_capacity(spec.taps.len());
                    for tap in &spec.taps {
                        let pin = layout::create_tap(self.model, handle, tap.net, tap.frame)?;
                        if let Some(obj) = self.model.pin_id(pin) {
                            self.created.push(obj);
                        }
                        taps.push(pin);
                    }
                    element_handles.push(Some(handle));
                    element_taps.push(taps);
                }
                _ => {}
            }
        }

        // Pass 2: props.
        for object in &objects {
            if let ClipObject::Prop(spec) = object {
                let rect = TileRect::new(
                    spec.map.0.x + map_shift.0,
                    spec.map.0.y + map_shift.1,
                    spec.map.0.w,
                    spec.map.0.h,
                );
                let map = (rect, spec.map.1);
                let definition = self
                    .registry
                    .element_def(spec.def)
                    .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
                place::check_placement(self.model, self.registry, definition, rect, map.1, None)?;
                let handle = create::place_prop(
                    self.model,
                    self.registry,
                    create::PropSpec {
                        def: spec.def,
                        name: spec.name.clone(),
                        placement: map,
                        params: spec.params.clone(),
                    },
                )?;
                if let Some(obj) = self.model.prop_id(handle) {
                    self.created.push(obj);
                }
            }
        }

        // Pass 3: lines.
        for object in &objects {
            if let ClipObject::Line(spec) = object {
                let a = self.resolve_clip_pin(&spec.a, &element_handles, &element_taps);
                let b = self.resolve_clip_pin(&spec.b, &element_handles, &element_taps);
                let mut route = Vec::with_capacity(spec.route.len());
                let mut ok = a.is_some() && b.is_some();
                for node in &spec.route {
                    match node {
                        ClipRoute::Waypoint(pos) => route.push(RouteNode::Waypoint(*pos)),
                        ClipRoute::Tower {
                            element,
                            route_port,
                        } => match element_handles
                            .get(*element as usize)
                            .copied()
                            .flatten()
                        {
                            Some(tower) => route.push(RouteNode::Tower {
                                tower,
                                route_port: *route_port,
                            }),
                            None => ok = false,
                        },
                    }
                }
                if !ok {
                    line_handles.push(None);
                    continue;
                }
                let handle = create::draw_line(
                    self.model,
                    self.registry,
                    create::LineSpec {
                        def: spec.def,
                        name: spec.name.clone(),
                        a: a.expect("checked"),
                        b: b.expect("checked"),
                        conductor: spec.conductor,
                        route,
                        params: spec.params.clone(),
                    },
                )?;
                if let Some(obj) = self.model.line_id(handle) {
                    self.created.push(obj);
                }
                line_handles.push(Some(handle));
            }
        }

        // Pass 4: bundles over the objects created above.
        for object in &objects {
            if let ClipObject::Bundle(spec) = object {
                let mut members = Vec::new();
                for member in &spec.members {
                    match member {
                        ClipMember::Element(index) => {
                            if let Some(Some(handle)) = element_handles.get(*index as usize) {
                                members.push(BundleMember::Element(*handle));
                            }
                        }
                        ClipMember::Line(index) => {
                            if let Some(Some(handle)) = line_handles.get(*index as usize) {
                                members.push(BundleMember::Line(*handle));
                            }
                        }
                        ClipMember::Pin(reference) => {
                            if let Some(pin) =
                                self.resolve_clip_pin(reference, &element_handles, &element_taps)
                            {
                                members.push(BundleMember::Pin(pin));
                            }
                        }
                    }
                }
                if members.is_empty() {
                    continue;
                }
                let obj = self.model.alloc_obj()?;
                self.created.push(obj);
                let handle = self.model.insert_bundle(
                    obj,
                    crate::model::Bundle {
                        label: spec.label.clone(),
                        expanded: spec.expanded,
                        members: members.clone(),
                    },
                );
                for member in &members {
                    match member {
                        BundleMember::Element(member_handle) => {
                            if let Some(element) = self.model.element_mut(*member_handle) {
                                element.bundle = Some(handle);
                            }
                        }
                        BundleMember::Line(member_handle) => {
                            if let Some(line) = self.model.line_mut(*member_handle) {
                                line.bundle = Some(handle);
                            }
                        }
                        BundleMember::Pin(_) => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn resolve_clip_pin(
        &self,
        reference: &ClipPinRef,
        elements: &[Option<Id<Element>>],
        taps: &[Vec<Id<Pin>>],
    ) -> Option<Id<Pin>> {
        match reference {
            ClipPinRef::Port { element, port } => {
                let handle = (*elements.get(*element as usize)?)?;
                self.model
                    .element(handle)?
                    .ports
                    .get(*port as usize)
                    .copied()
            }
            ClipPinRef::Tap { element, tap } => {
                taps.get(*element as usize)?.get(*tap as usize).copied()
            }
        }
    }
}

fn update_min(min: &mut Option<(i32, i32)>, x: i32, y: i32) {
    match min {
        Some((mx, my)) => {
            *mx = (*mx).min(x);
            *my = (*my).min(y);
        }
        None => *min = Some((x, y)),
    }
}
