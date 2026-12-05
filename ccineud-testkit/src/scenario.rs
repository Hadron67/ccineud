//! The world-construction DSL.
//!
//! Every method expands to exactly one `CmdOp`/`RuntimeOp` message, sends it
//! through the harness and asserts the `Ack` succeeded. Methods return the new
//! object id so later steps can refer to it.

use ccineud_common::proto::{CmdOp, DocId, ObjId, ObjKind, ObjRef, RuntimeOp};
use ccineud_common::registry::StateValue;
use ccineud_common::registry::{
    ConductorType, DiagramPos, GroupId, ParamSet, TileRect,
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

    /// Places an object with an explicit operation, returning its id.
    pub fn place(
        &mut self,
        key: &str,
        rect: TileRect,
        diagram: Option<(DiagramPos, u8)>,
        group: Option<GroupId>,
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
            map: (rect, 0),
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

    fn pins(&self, a: ObjId, a_port: usize, b: ObjId, b_port: usize) -> (ObjId, ObjId) {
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

