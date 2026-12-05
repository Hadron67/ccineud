//! The world-construction DSL.
//!
//! Every method expands to exactly one `CmdOp`/`RuntimeOp` message, sends it
//! through the harness and asserts the `Ack` succeeded. Methods return the new
//! object id so later steps can refer to it.

use ccineud_common::proto::{CmdOp, DocId, ObjId, ObjKind, ObjRef, RuntimeOp};
use ccineud_common::registry::{
    Behavior, ConductorType, DiagramPos, GroupId, ParamSet, ParamValue, StateSet, StateValue,
    TileRect,
};
use ccineud_util::Id;

use ccineud_main::id::ObjSlot;

use crate::harness::Harness;

/// A command builder bound to one document.
#[derive(Debug)]
pub struct Scenario<'a> {
    harness: &'a mut Harness,
    doc: DocId,
}

impl<'a> Scenario<'a> {
    /// Binds to a loaded document.
    pub fn new(harness: &'a mut Harness, doc: DocId) -> Scenario<'a> {
        Scenario { harness, doc }
    }

    /// The document this scenario edits.
    pub fn doc(&self) -> DocId {
        self.doc
    }

    fn send(&mut self, op: CmdOp) -> ObjId {
        let ack = self.harness.cmd(self.doc, &[op]);
        assert!(ack.error.is_none(), "command failed: {:?}", ack.error);
        ack.created
            .first()
            .map(|created| created.obj)
            .unwrap_or(ObjId(u64::MAX))
    }

    /// Places an element from its first preset.
    pub fn element(&mut self, key: &str, rect: TileRect, diagram: (DiagramPos, u8)) -> ObjId {
        self.place(key, rect, Some(diagram), None)
    }

    /// Places a structure element (no diagram position) from its first preset.
    pub fn structure(&mut self, key: &str, rect: TileRect) -> ObjId {
        self.place(key, rect, None, None)
    }

    /// Places a map prop from its first preset.
    pub fn prop(&mut self, key: &str, rect: TileRect) -> ObjId {
        self.place(key, rect, None, None)
    }

    /// Places an element from its first preset with a map rotation (quarter
    /// turns, `0..=3`).
    pub fn element_rotated(
        &mut self,
        key: &str,
        rect: TileRect,
        diagram: (DiagramPos, u8),
        rotation: u8,
    ) -> ObjId {
        self.place_rotated(key, rect, Some(diagram), None, rotation)
    }

    /// Places a structure element with a map rotation (quarter turns, `0..=3`).
    pub fn structure_rotated(&mut self, key: &str, rect: TileRect, rotation: u8) -> ObjId {
        self.place_rotated(key, rect, None, None, rotation)
    }

    /// Places an object with an explicit operation, returning its id.
    pub fn place(
        &mut self,
        key: &str,
        rect: TileRect,
        diagram: Option<(DiagramPos, u8)>,
        group: Option<GroupId>,
    ) -> ObjId {
        self.place_rotated(key, rect, diagram, group, 0)
    }

    /// Places an object with an explicit map rotation.
    pub fn place_rotated(
        &mut self,
        key: &str,
        rect: TileRect,
        diagram: Option<(DiagramPos, u8)>,
        group: Option<GroupId>,
        rotation: u8,
    ) -> ObjId {
        let registry = self.harness.registry().clone();
        let def = *registry
            .by_key
            .get(&ccineud_common::registry::Key::new(key))
            .unwrap_or_else(|| panic!("unknown definition {key}"));
        let preset = registry
            .element_def(def)
            .expect("definition")
            .presets
            .first()
            .cloned()
            .expect("preset");
        self.send(CmdOp::Place {
            def,
            preset: 0,
            diagram,
            map: (rect, rotation),
            dims: preset.dims,
            params: preset.params,
            states: preset.states,
            group,
            name: String::new(),
        })
    }

    /// Draws one line between port `a_port` of two elements.
    pub fn line(
        &mut self,
        a: ObjId,
        a_port: usize,
        b: ObjId,
        b_port: usize,
        line_key: &str,
        conductor: u16,
    ) -> ObjId {
        let (a_pin, b_pin) = self.pins(a, a_port, b, b_port);
        let registry = self.harness.registry().clone();
        let def = *registry
            .by_key
            .get(&ccineud_common::registry::Key::new(line_key))
            .unwrap_or_else(|| panic!("unknown line definition {line_key}"));
        self.send(CmdOp::DrawLine {
            a: a_pin,
            b: b_pin,
            def,
            conductor: ConductorType(conductor),
            route: Vec::new(),
            params: ParamSet::default(),
        })
    }

    /// The pin object ids of two element ports.
    pub fn pins(&self, a: ObjId, a_port: usize, b: ObjId, b_port: usize) -> (ObjId, ObjId) {
        let model = &self.harness.session(self.doc).world.model;
        let owner_a = match model.obj(a) {
            Some(ObjSlot::Element(handle)) => handle,
            other => panic!("{a:?} is not an element: {other:?}"),
        };
        let owner_b = match model.obj(b) {
            Some(ObjSlot::Element(handle)) => handle,
            other => panic!("{b:?} is not an element: {other:?}"),
        };
        let pin_a = model
            .element(owner_a)
            .and_then(|element| element.ports.get(a_port))
            .and_then(|pin| model.pin_id(*pin))
            .expect("first pin");
        let pin_b = model
            .element(owner_b)
            .and_then(|element| element.ports.get(b_port))
            .and_then(|pin| model.pin_id(*pin))
            .expect("second pin");
        (pin_a, pin_b)
    }

    /// Adds a tap on an internal network.
    pub fn tap(&mut self, element: ObjId, net: u16, pos: DiagramPos) -> ObjId {
        self.send(CmdOp::AddTap {
            element,
            net,
            pos,
        })
    }

    /// Writes one state slot.
    pub fn state(&mut self, element: ObjId, slot: u16, value: StateValue) {
        let ack = self.harness.ops(
            self.doc,
            &[RuntimeOp::SetState {
                obj: element,
                slot,
                value,
            }],
        );
        assert!(ack.error.is_none(), "state write failed: {:?}", ack.error);
    }

    /// Sets or clears the single-line group of elements.
    pub fn group(&mut self, members: &[ObjId], group: Option<GroupId>) {
        let members: Vec<ObjRef> = members
            .iter()
            .map(|obj| ObjRef {
                kind: ObjKind::Element,
                obj: *obj,
            })
            .collect();
        let ack = self.harness.cmd(self.doc, &[CmdOp::SetGroup { members, group }]);
        assert!(ack.error.is_none(), "group failed: {:?}", ack.error);
    }

    /// Undoes the given number of commands.
    pub fn undo(&mut self, count: u32) {
        let ack = self.harness.cmd(self.doc, &[CmdOp::Undo { count }]);
        assert!(ack.error.is_none(), "undo failed: {:?}", ack.error);
    }

    /// Redoes the given number of commands.
    pub fn redo(&mut self, count: u32) {
        let ack = self.harness.cmd(self.doc, &[CmdOp::Redo { count }]);
        assert!(ack.error.is_none(), "redo failed: {:?}", ack.error);
    }

    /// The upstream object kind of an id as the session sees it.
    pub fn kind(&self, obj: ObjId) -> Option<ObjKind> {
        self.harness
            .session(self.doc)
            .world
            .model
            .obj_kind(obj)
    }

    /// The session model, for assertions.
    pub fn model(&self) -> &ccineud_main::model::WorldModel {
        &self.harness.session(self.doc).world.model
    }

    /// An element handle from its object id.
    pub fn element_handle(&self, obj: ObjId) -> Option<Id<ccineud_main::model::Element>> {
        match self.harness.session(self.doc).world.model.obj(obj) {
            Some(ObjSlot::Element(handle)) => Some(handle),
            _ => None,
        }
    }
}

/// A world built by [`scale_world`]: the target-scale radial feeder.
#[derive(Clone, Debug, Default)]
pub struct ScaleWorld {
    /// The document.
    pub doc: DocId,
    /// Bus ids in chain order.
    pub buses: Vec<ObjId>,
    /// Residential load ids.
    pub loads: Vec<ObjId>,
    /// Number of lines drawn.
    pub lines: usize,
}

/// Active power of one scale-world dwelling, in kW.
///
/// The content preset is a 30 kW house; a thousand-bus chain of those puts
/// 60 MW behind one feeder and collapses the voltage, which makes the probe
/// measure the collapse rather than the scale. The scale world keeps the
/// element count and turns each house into a small, well-behaved load.
const SCALE_LOAD_KW: f64 = 0.5;

/// Reactive power of one scale-world dwelling, in kvar.
const SCALE_LOAD_KVAR: f64 = 0.1;

/// Builds a target-scale world through the direct edit path.
///
/// `elements` counts the buses and loads (`loads` residential loads, the rest
/// three-phase buses in a radial chain); one generator and one grounding
/// network are added on top of them. Every load is attached to a bus with one
/// line per phase, and adjacent buses are linked phase to phase.
///
/// Placement uses batched command batches (not one round trip per object), so
/// the fixture stays cheap enough for the `IT-PERF` probes; the semantics are
/// the ordinary `Place`/`DrawLine` ones.
pub fn scale_world(
    harness: &mut Harness,
    doc: DocId,
    elements: usize,
    loads: usize,
) -> ScaleWorld {
    let loads = loads.min(elements.saturating_sub(1));
    let buses = elements.saturating_sub(loads).max(1);
    let registry = harness.registry().clone();

    // ---- placement ----
    let mut bus_ops = Vec::with_capacity(buses);
    for index in 0..buses {
        bus_ops.push(place_op(
            &registry,
            "element.bus",
            TileRect::new(index as i32 * 12, 0, 8, 2),
            Some((DiagramPos::new(index as i32 * 80, 0), 0)),
        ));
    }
    let mut load_ops = Vec::with_capacity(loads);
    for index in 0..loads {
        let mut op = place_op(
            &registry,
            "element.load.residential",
            TileRect::new((index % 200) as i32 * 4, 40 + (index / 200) as i32 * 4, 2, 2),
            Some((
                DiagramPos::new(bus_of(index, loads, buses) as i32 * 80, 100),
                0,
            )),
        );
        if let CmdOp::Place { params, .. } = &mut op {
            *params = ParamSet::from_values(vec![
                ParamValue::Real(SCALE_LOAD_KW),
                ParamValue::Real(SCALE_LOAD_KVAR),
                ParamValue::Int(1),
            ]);
        }
        load_ops.push(op);
    }
    // The presets leave the machine idle; a scale world needs it excited and
    // its neutral tied to a grounding network, exactly like the example scene.
    let mut generator = place_op(
        &registry,
        "element.generator",
        TileRect::new(0, 400, 3, 3),
        Some((DiagramPos::new(0, 400), 0)),
    );
    if let CmdOp::Place {
        params, states, ..
    } = &mut generator
    {
        *params = ParamSet::from_values(vec![ParamValue::Real(0.8)]);
        *states = StateSet::from_values(vec![StateValue::Real(0.5)]);
    }
    let mut grounding = place_op(
        &registry,
        "element.grounding",
        TileRect::new(40, 400, 2, 2),
        Some((DiagramPos::new(120, 400), 0)),
    );
    if let CmdOp::Place { params, .. } = &mut grounding {
        *params = ParamSet::from_values(vec![ParamValue::Real(0.5)]);
    }
    let source_ops = vec![generator, grounding];

    {
        let mut sim = harness.sim(doc);
        let bus_ids = place_batches(&mut sim, &bus_ops);
        let load_ids = place_batches(&mut sim, &load_ops);
        let source_ids = place_batches(&mut sim, &source_ops);
        // Every line is drawn after all objects exist so pin ids can be read.
        let model = &sim.world().model;
        let mut lines: Vec<CmdOp> = Vec::new();
        let mut push_line = |a: ObjId, a_port: usize, b: ObjId, b_port: usize| {
            lines.push(CmdOp::DrawLine {
                a: pin_of(model, a, a_port),
                b: pin_of(model, b, b_port),
                def: *registry
                    .by_key
                    .get(&ccineud_common::registry::Key::new("element.line.overhead"))
                    .expect("line definition"),
                conductor: ConductorType(0),
                route: Vec::new(),
                params: ParamSet::default(),
            });
        };
        for index in 0..bus_ids.len().saturating_sub(1) {
            for phase in 0..3 {
                push_line(bus_ids[index], phase, bus_ids[index + 1], phase);
            }
        }
        let generator = source_ids[0];
        let grounding = source_ids[1];
        for phase in 0..3 {
            push_line(generator, phase, bus_ids[0], phase);
        }
        push_line(generator, 3, grounding, 0);
        push_line(bus_ids[0], 0, grounding, 0);
        for (index, load) in load_ids.iter().enumerate() {
            let bus = bus_ids[bus_of(index, load_ids.len(), bus_ids.len())];
            // Residential loads alternate phase and neutral ports.
            for phase in 0..3 {
                push_line(*load, phase * 2, bus, phase);
            }
            push_line(*load, 1, grounding, 0);
        }
        let drawn = lines.len();
        for chunk in lines.chunks(4096) {
            let outcome = sim.apply(chunk);
            assert!(
                outcome.error.is_none(),
                "scale world line batch failed: {:?}",
                outcome.error
            );
        }
        ScaleWorld {
            doc,
            buses: bus_ids,
            loads: load_ids,
            lines: drawn,
        }
    }
}

/// Whether the indices ascend in the rotation order: strictly increasing with
/// at most one wrap at the end of the list. Gaps are allowed (a source that is
/// already current is skipped).
pub fn is_cyclic_ascending(indices: &[usize], len: usize) -> bool {
    if indices.iter().any(|index| *index >= len) {
        return false;
    }
    let mut wraps = 0;
    for pair in indices.windows(2) {
        if pair[1] > pair[0] {
            continue;
        }
        wraps += 1;
        if wraps > 1 {
            return false;
        }
    }
    true
}

/// Every injection source of a document, in refresh order.
///
/// The order is `(Id<Element>, prim, sub)` ascending, which is what the
/// injection refresh walks inside one rotation window (see `sim::inject`).
pub fn injection_sources(harness: &Harness, doc: DocId) -> Vec<(u32, u16, u16)> {
    let session = harness.session(doc);
    let mut keys = Vec::new();
    for (handle, element) in session.world.model.elements() {
        let Some(def) = session.registry.element_def(element.def) else {
            continue;
        };
        for behavior in &def.behaviors {
            let Behavior::Injection { prim, .. } = behavior;
            keys.push((handle.index(), *prim, 0));
        }
    }
    keys.sort_unstable();
    keys
}

/// The bus a load is attached to: loads are spread evenly over the chain.
fn bus_of(load: usize, loads: usize, buses: usize) -> usize {
    if buses == 0 {
        return 0;
    }
    load.saturating_mul(buses) / loads.max(1)
}

fn place_batches(
    sim: &mut crate::sim::Sim<'_>,
    ops: &[CmdOp],
) -> Vec<ObjId> {
    let mut ids = Vec::with_capacity(ops.len());
    for chunk in ops.chunks(512) {
        let outcome = sim.apply(chunk);
        assert!(
            outcome.error.is_none(),
            "scale world placement failed: {:?}",
            outcome.error
        );
        ids.extend(
            outcome
                .created()
                .into_iter()
                .filter(|created| created.kind == ObjKind::Element)
                .map(|created| created.obj),
        );
    }
    ids
}

fn place_op(
    registry: &ccineud_common::registry::Registry,
    key: &str,
    map: TileRect,
    diagram: Option<(DiagramPos, u8)>,
) -> CmdOp {
    let def = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new(key))
        .unwrap_or_else(|| panic!("unknown definition {key}"));
    let preset = registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .cloned()
        .expect("preset");
    CmdOp::Place {
        def,
        preset: 0,
        diagram,
        map: (map, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

fn pin_of(model: &ccineud_main::model::WorldModel, obj: ObjId, port: usize) -> ObjId {
    let handle = match model.obj(obj) {
        Some(ObjSlot::Element(handle)) => handle,
        other => panic!("{obj:?} is not an element: {other:?}"),
    };
    model
        .element(handle)
        .and_then(|element| element.ports.get(port))
        .and_then(|pin| model.pin_id(*pin))
        .unwrap_or_else(|| panic!("{obj:?} has no port {port}"))
}
