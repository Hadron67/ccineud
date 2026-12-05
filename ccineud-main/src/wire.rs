//! Model objects to protocol wire structures.
//!
//! The protocol never carries slot handles: every reference is translated to an
//! `ObjId` here. This module is shared by the composition root (`WorldFull`,
//! `WorldDelta`) and by the session (batch deltas), so there is exactly one
//! translation per object.

use ccineud_common::proto::{
    self, BundleWire, DocId, ElementWire, LineWire, MainMsg, ModelOp, ObjPayload, Op, PinWire,
    PortRefWire, PropWire, RouteNodeWire, RoutePortWire,
};

use crate::edit::undo::ObjBlob;
use crate::edit::EditOutcome;
use crate::model::{
    Bundle, BundleMember as ModelBundleMember, Element, Line, Pin, PortRef, RouteNode, WorldModel,
};

/// The wire form of an element.
pub fn element(model: &WorldModel, element: &Element) -> ElementWire {
    ElementWire {
        def: element.def,
        preset: element.preset,
        name: element.name.clone(),
        dims: element.dims.clone(),
        diagram: element.placement.diagram,
        map: element.placement.map,
        params: element.params.clone(),
        states: element.states.clone(),
        ports: element
            .ports
            .iter()
            .filter_map(|pin| model.pin_id(*pin))
            .collect(),
        taps: element
            .taps
            .iter()
            .filter_map(|pin| model.pin_id(*pin))
            .collect(),
        route_ports: element
            .route_ports
            .iter()
            .map(|port| RoutePortWire {
                pos: port.pos,
                height: port.height,
            })
            .collect(),
        group: element.group,
        bundle: element.bundle.and_then(|bundle| model.bundle_id(bundle)),
    }
}

/// The wire form of a line.
pub fn line(model: &WorldModel, line: &Line) -> Option<LineWire> {
    let a = model.pin_id(line.a)?;
    let b = model.pin_id(line.b)?;
    let mut route = Vec::with_capacity(line.route.len());
    for node in &line.route {
        match node {
            RouteNode::Waypoint(pos) => route.push(RouteNodeWire::Waypoint(*pos)),
            RouteNode::Tower { tower, route_port } => {
                let tower = model.element_id(*tower)?;
                route.push(RouteNodeWire::Tower {
                    tower,
                    route_port: *route_port,
                });
            }
        }
    }
    Some(LineWire {
        def: line.def,
        name: line.name.clone(),
        a,
        b,
        conductor: line.conductor,
        route,
        params: line.params.clone(),
        bundle: line.bundle.and_then(|bundle| model.bundle_id(bundle)),
        length_km: line.length_km as f32,
    })
}

/// The wire form of a prop.
pub fn prop(prop: &crate::model::Prop) -> PropWire {
    PropWire {
        def: prop.def,
        name: prop.name.clone(),
        map: prop.placement,
        params: prop.params.clone(),
    }
}

/// The wire form of a pin.
pub fn pin(model: &WorldModel, pin: &Pin) -> Option<PinWire> {
    let owner = model.element_id(pin.owner)?;
    Some(PinWire {
        owner,
        at: match pin.at {
            PortRef::Port(index) => PortRefWire::Port(index),
            PortRef::TapNet(index) => PortRefWire::TapNet(index),
        },
        frame: pin.frame,
        map: pin.map,
        label: pin.label.clone(),
    })
}

/// The wire form of a display bundle.
pub fn bundle(model: &WorldModel, bundle: &Bundle) -> Option<BundleWire> {
    let mut members = Vec::with_capacity(bundle.members.len());
    for member in &bundle.members {
        let reference = match member {
            ModelBundleMember::Element(handle) => model.element_id(*handle).map(|obj| {
                proto::ObjRef {
                    kind: proto::ObjKind::Element,
                    obj,
                }
            }),
            ModelBundleMember::Line(handle) => model.line_id(*handle).map(|obj| proto::ObjRef {
                kind: proto::ObjKind::Line,
                obj,
            }),
            ModelBundleMember::Pin(handle) => model.pin_id(*handle).map(|obj| proto::ObjRef {
                kind: proto::ObjKind::Pin,
                obj,
            }),
        };
        members.push(reference?);
    }
    Some(BundleWire {
        label: bundle.label.clone(),
        expanded: bundle.expanded,
        members,
    })
}

/// The wire payload of an object snapshot.
pub fn payload(model: &WorldModel, blob: &ObjBlob) -> Option<ObjPayload> {
    match blob {
        ObjBlob::Element(element) => Some(ObjPayload::Element(self::element(model, element))),
        ObjBlob::Line(line) => self::line(model, line).map(ObjPayload::Line),
        ObjBlob::Prop(prop) => Some(ObjPayload::Prop(self::prop(prop))),
        ObjBlob::Pin(pin) => self::pin(model, pin).map(ObjPayload::Pin),
        ObjBlob::Bundle(bundle) => self::bundle(model, bundle).map(ObjPayload::Bundle),
    }
}

/// The `WorldFull` message of a document.
pub fn world_full(doc: DocId, model: &WorldModel) -> MainMsg {
    let elements = model
        .elements()
        .map(|(_, element)| self::element(model, element))
        .collect();
    let lines = model
        .lines()
        .filter_map(|(_, line)| self::line(model, line))
        .collect();
    let props = model.props().map(|(_, prop)| self::prop(prop)).collect();
    let pins = model
        .pins()
        .filter_map(|(_, pin)| self::pin(model, pin))
        .collect();
    let bundles = model
        .bundles()
        .filter_map(|(_, bundle)| self::bundle(model, bundle))
        .collect();
    let chunk_edits = model
        .map
        .edits
        .iter()
        .map(|(key, edit)| {
            (
                *key,
                edit.tiles.iter().map(|(index, tile)| (*index, *tile)).collect(),
            )
        })
        .collect();
    MainMsg::WorldFull {
        doc,
        world_version: model.version,
        seed: model.seed,
        map: model.map.map.clone(),
        edit_epoch: model.map.edit_epoch,
        chunk_edits,
        elements,
        lines,
        props,
        pins,
        bundles,
    }
}

/// The `WorldDelta` message of one committed batch, if it changed objects.
pub fn world_delta(doc: DocId, model: &WorldModel, outcome: &EditOutcome) -> Option<MainMsg> {
    if outcome.changes.is_empty() {
        return None;
    }
    let mut ops = Vec::with_capacity(outcome.changes.len());
    for change in &outcome.changes {
        ops.push(ModelOp {
            doc,
            kind: change.kind,
            obj: change.obj,
            op: match change.change {
                crate::edit::ChangeKind::Add => Op::Add,
                crate::edit::ChangeKind::Remove => Op::Remove,
                crate::edit::ChangeKind::Update => Op::Update,
            },
            payload: change
                .blob
                .as_ref()
                .and_then(|blob| payload(model, blob)),
        });
    }
    Some(MainMsg::WorldDelta {
        doc,
        world_version: outcome.version,
        ops,
    })
}
