//! Edit, undo and incremental-assembly tests through the public session API.

use std::collections::BTreeMap;

use ccineud_common::proto::{
    CmdOp, DocId, ErrorCode, ObjId, ObjKind, ObjRef, RouteNodeWire, RuntimeOp,
};
use ccineud_common::registry::{
    ConductorType, DiagramPos, Dims, ElementDef, Key, ParamSet, Registry, StateSet, StateValue,
    Tile, TileRect,
};
use ccineud_core::config::Config;
use ccineud_core::world::World;
use ccineud_main::assemble::assemble_all;
use ccineud_main::edit::undo::capture;
use ccineud_main::game::{default_core_config, GameWorld, RunState};
use ccineud_main::model::WorldModel;
use ccineud_main::session::GameSession;
use ccineud_util::Id;

fn registry() -> Registry {
    ccineud_common::content::build()
}

fn def_of(registry: &Registry, key: &str) -> Id<ElementDef> {
    *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn map_spec_of(registry: &Registry, preset: &str) -> ccineud_common::registry::MapSpec {
    let preset = registry
        .map_presets
        .iter()
        .find(|candidate| candidate.key == Key::new(preset))
        .unwrap_or_else(|| panic!("{preset}"));
    registry
        .map_spec(preset.map)
        .expect("map spec")
        .clone()
}

fn session(preset: &str) -> GameSession {
    let registry = registry();
    let spec = map_spec_of(&registry, preset);
    let mut model = WorldModel::new(7, spec);
    model.bump_version();
    let world = GameWorld::new(model, &registry, default_core_config(), RunState::default())
        .expect("a fresh world assembles");
    GameSession::with_doc(world, registry, DocId(1))
}

fn preset_of(registry: &Registry, def: Id<ElementDef>) -> ccineud_common::registry::Preset {
    registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .cloned()
        .expect("preset")
}

fn place_op(
    registry: &Registry,
    def: Id<ElementDef>,
    map: TileRect,
    rotation: u8,
    diagram: Option<(DiagramPos, u8)>,
) -> CmdOp {
    let preset = preset_of(registry, def);
    CmdOp::Place {
        def,
        preset: 0,
        diagram,
        map: (map, rotation),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

fn apply(session: &mut GameSession, ops: &[CmdOp]) -> ccineud_main::edit::EditOutcome {
    let outcome = session.apply_cmd_batch(ops);
    if let Some(error) = outcome.error {
        panic!(
            "command {} failed: {:?}",
            error.cmd_index, error.code
        );
    }
    outcome
}

fn place_apply(
    session: &mut GameSession,
    def: Id<ElementDef>,
    map: TileRect,
    rotation: u8,
    diagram: Option<(DiagramPos, u8)>,
) -> ccineud_main::edit::EditOutcome {
    let op = place_op(&session.registry, def, map, rotation, diagram);
    apply(session, &[op])
}

fn single_element(model: &WorldModel, def: Id<ElementDef>) -> Id<ccineud_main::model::Element> {
    let mut found = None;
    for (handle, element) in model.elements() {
        if element.def == def {
            assert!(found.is_none(), "more than one element of the definition");
            found = Some(handle);
        }
    }
    found.expect("element of the definition")
}

fn element_obj(model: &WorldModel, handle: Id<ccineud_main::model::Element>) -> ObjId {
    model.element_id(handle).expect("element id")
}

fn pin_obj(model: &WorldModel, element: Id<ccineud_main::model::Element>, port: usize) -> ObjId {
    let value = model.element(element).expect("element");
    model.pin_id(value.ports[port]).expect("pin id")
}

fn line_op(registry: &Registry, a: ObjId, b: ObjId, route: Vec<RouteNodeWire>) -> CmdOp {
    let def = def_of(registry, "element.line.overhead");
    CmdOp::DrawLine {
        a,
        b,
        def,
        conductor: ConductorType(0),
        route,
        params: ParamSet::default(),
    }
}

// ---------------------------------------------------------------------------
// model-level invariants used by the tests
// ---------------------------------------------------------------------------

/// A canonical signature of a core netlist: every element by its data and the
/// structural identity of the nodes it attaches to. Node identity comes from
/// the terminals attached to it, so two netlists built in different slot orders
/// compare equal. Unconnected terminals stay `None`.
fn netlist_signature(core: &World) -> Vec<(String, Vec<Option<String>>)> {
    let netlist = core.netlist();
    let mut element_labels: Vec<String> = Vec::new();
    let mut occurrences: BTreeMap<String, usize> = BTreeMap::new();
    for (_, element) in netlist.elements.iter() {
        let debug = format!("{:?}", element.data);
        let index = occurrences.entry(debug.clone()).or_insert(0);
        element_labels.push(format!("{debug}#{index}"));
        *occurrences.get_mut(&debug).expect("entry") += 1;
    }
    let mut node_keys: BTreeMap<u32, String> = BTreeMap::new();
    for (index, node) in netlist.nodes.iter() {
        let mut attachments: Vec<String> = Vec::new();
        for terminal in node.terminals.iter() {
            let label = &element_labels[terminal.element_id.index as usize];
            attachments.push(format!("{label}:{}", terminal.terminal_id));
        }
        attachments.sort();
        let mut key = attachments.join(",");
        if node.is_prefered_reference {
            key.push_str("|ref");
        }
        node_keys.insert(index, key);
    }
    let mut signatures = Vec::new();
    for (index, element) in netlist.elements.iter() {
        let terminals: Vec<Option<String>> = element
            .terminals
            .iter()
            .map(|slot| slot.map(|node| node_keys[&node.index].clone()))
            .collect();
        signatures.push((element_labels[index as usize].clone(), terminals));
    }
    signatures.sort();
    signatures
}

fn full_reassembly(session: &GameSession) -> Vec<(String, Vec<Option<String>>)> {
    let mut core = World::new(Config::default());
    assemble_all(&session.world.model, &session.registry, &mut core).expect("full assembly");
    netlist_signature(&core)
}

fn assert_incremental_equals_full(session: &GameSession) {
    let incremental = netlist_signature(&session.world.sim.core);
    let full = full_reassembly(session);
    assert_eq!(
        incremental, full,
        "incremental assembly must equal a full reassembly"
    );
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[test]
fn place_undo_redo_keeps_the_object_id() {
    let mut session = session("preset.empty");
    let bus = def_of(&session.registry, "element.bus");
    let op = place_op(
        &session.registry,
        bus,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    let outcome = apply(&mut session, std::slice::from_ref(&op));
    assert_eq!(outcome.changes.len(), 4, "bus plus three port pins");
    let created = outcome.created();
    assert_eq!(created.len(), 4);
    assert!(created.iter().any(|r| r.kind == ObjKind::Element));
    assert_eq!(created.iter().filter(|r| r.kind == ObjKind::Pin).count(), 3);
    assert_eq!(session.world.run.undo.depth(), 1);
    let version = session.world.model.version;
    assert!(version > 1);

    let handle = single_element(&session.world.model, bus);
    let obj = element_obj(&session.world.model, handle);
    let pin_objs: Vec<ObjId> = session
        .world
        .model
        .element(handle)
        .expect("element")
        .ports
        .iter()
        .map(|pin| session.world.model.pin_id(*pin).expect("pin"))
        .collect();
    assert_incremental_equals_full(&session);

    // Undo: the element and its pins disappear.
    let outcome = apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_eq!(outcome.changes.len(), 4);
    assert!(session.world.model.obj(obj).is_none());
    for pin in &pin_objs {
        assert!(session.world.model.obj(*pin).is_none());
    }
    assert_eq!(session.world.model.version, version + 1);
    assert_incremental_equals_full(&session);

    // Redo: the same ids come back, at the same slots.
    let outcome = apply(&mut session, &[CmdOp::Redo { count: 1 }]);
    assert!(outcome.changes.iter().all(|change| change.change == ccineud_main::edit::ChangeKind::Add));
    let restored = single_element(&session.world.model, bus);
    assert_eq!(element_obj(&session.world.model, restored), obj);
    let restored_pins: Vec<ObjId> = session
        .world
        .model
        .element(restored)
        .expect("element")
        .ports
        .iter()
        .map(|pin| session.world.model.pin_id(*pin).expect("pin"))
        .collect();
    assert_eq!(restored_pins, pin_objs);
    assert_incremental_equals_full(&session);
}

#[test]
fn remove_cascades_and_undo_restores_the_subgraph() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(&mut session, bus_def, TileRect::new(100, 100, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    place_apply(&mut session, breaker_def, TileRect::new(130, 100, 2, 2), 0, Some((DiagramPos::new(40, 0), 0)),);
    let bus = single_element(&session.world.model, bus_def);
    let breaker = single_element(&session.world.model, breaker_def);
    let op = line_op(
        &session.registry,
        pin_obj(&session.world.model, bus, 0),
        pin_obj(&session.world.model, breaker, 0),
        Vec::new(),
    );
    let outcome = apply(&mut session, &[op]);
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(session.world.model.counts().1, 1);
    let line = session.world.model.lines().next().expect("line").0;
    let line_obj = session.world.model.line_id(line).expect("line id");
    let breaker_obj = element_obj(&session.world.model, breaker);
    assert_incremental_equals_full(&session);

    // Removing the breaker deletes the line attached to its pin.
    apply(
        &mut session,
        &[CmdOp::Remove {
            obj: breaker_obj,
        }],
    );
    assert!(session.world.model.obj(breaker_obj).is_none());
    assert!(session.world.model.obj(line_obj).is_none());
    assert_eq!(session.world.model.counts().1, 0);
    assert_incremental_equals_full(&session);

    // Undo restores the breaker, its pins and the line with the same ids.
    let outcome = apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert!(outcome
        .changes
        .iter()
        .any(|change| change.obj == line_obj && change.change == ccineud_main::edit::ChangeKind::Add));
    assert!(session.world.model.obj(breaker_obj).is_some());
    assert!(session.world.model.obj(line_obj).is_some());
    assert_eq!(session.world.model.counts().1, 1);
    let line = session
        .world
        .model
        .line(session.world.model.obj(line_obj).map(|slot| match slot {
            ccineud_main::id::ObjSlot::Line(handle) => handle,
            other => panic!("line expected: {other:?}"),
        }).expect("line"))
        .expect("line value");
    assert!(line.length_km >= 0.0);
    assert_incremental_equals_full(&session);
}

#[test]
fn moving_a_tower_updates_the_line_length_and_undo_restores_it() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let tower_def = def_of(&session.registry, "element.tower");
    place_apply(&mut session, bus_def, TileRect::new(100, 100, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    place_apply(&mut session, bus_def, TileRect::new(260, 100, 8, 2), 0, Some((DiagramPos::new(400, 0), 0)),);
    place_apply(&mut session, tower_def, TileRect::new(180, 100, 2, 2), 0, None,);
    let mut buses: Vec<Id<ccineud_main::model::Element>> = session
        .world
        .model
        .elements()
        .filter(|(_, element)| element.def == bus_def)
        .map(|(handle, _)| handle)
        .collect();
    buses.sort();
    let tower = single_element(&session.world.model, tower_def);
    let tower_obj = element_obj(&session.world.model, tower);
    let op = line_op(
        &session.registry,
        pin_obj(&session.world.model, buses[0], 0),
        pin_obj(&session.world.model, buses[1], 0),
        vec![RouteNodeWire::Tower {
            tower: tower_obj,
            route_port: 0,
        }],
    );
    apply(&mut session, &[op]);
    let line_obj = session
        .world
        .model
        .line_id(session.world.model.lines().next().expect("line").0)
        .expect("line id");
    let before = session.world.model.lines().next().expect("line").1.length_km;
    assert!(before > 0.0);
    assert_incremental_equals_full(&session);

    // Moving the tower only changes the derived length and the group matrices:
    // the identification skeleton keeps the tower id, so the group is not
    // rebuilt structurally.
    let op = CmdOp::MoveMap {
        obj: tower_obj,
        tiles: TileRect::new(180, 140, 2, 2),
        rot: 0,
    };
    apply(&mut session, &[op]);
    let after = session
        .world
        .model
        .line(session.world.model.obj(line_obj).map(|slot| match slot {
            ccineud_main::id::ObjSlot::Line(handle) => handle,
            other => panic!("line expected: {other:?}"),
        }).expect("line"))
        .expect("line value")
        .length_km;
    assert!((after - before).abs() > 1e-6, "length changes with the tower");
    assert_incremental_equals_full(&session);

    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    let restored = session
        .world
        .model
        .line(session.world.model.obj(line_obj).map(|slot| match slot {
            ccineud_main::id::ObjSlot::Line(handle) => handle,
            other => panic!("line expected: {other:?}"),
        }).expect("line"))
        .expect("line value")
        .length_km;
    assert!((restored - before).abs() < 1e-9);
    assert_incremental_equals_full(&session);
}

#[test]
fn a_state_write_bumps_the_version_without_an_undo_entry() {
    let mut session = session("preset.empty");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(&mut session, breaker_def, TileRect::new(100, 100, 2, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    let breaker = single_element(&session.world.model, breaker_def);
    let obj = element_obj(&session.world.model, breaker);
    let version = session.world.model.version;
    let depth = session.world.run.undo.depth();

    let outcome = session.apply_ops(&[RuntimeOp::SetState {
        obj,
        slot: 0,
        value: StateValue::Bool(false),
    }]);
    assert!(outcome.error.is_none());
    assert!(outcome.state_changed);
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(session.world.model.version, version + 1);
    assert_eq!(session.world.run.undo.depth(), depth);
    let state = session
        .world
        .model
        .element(breaker)
        .expect("element")
        .states
        .values
        .first()
        .cloned();
    assert_eq!(state, Some(StateValue::Bool(false)));
    assert_incremental_equals_full(&session);

    // Writing the same value again is a no-op.
    let version = session.world.model.version;
    let outcome = session.apply_ops(&[RuntimeOp::SetState {
        obj,
        slot: 0,
        value: StateValue::Bool(false),
    }]);
    assert!(outcome.error.is_none());
    assert!(outcome.changes.is_empty());
    assert_eq!(session.world.model.version, version);
}

#[test]
fn rename_and_grouping_do_not_touch_the_assembly() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    place_apply(&mut session, bus_def, TileRect::new(100, 100, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    let bus = single_element(&session.world.model, bus_def);
    let obj = element_obj(&session.world.model, bus);
    let units = session.world.sim.assembly.binding.units.len();
    let parts: usize = session
        .world
        .sim
        .assembly
        .binding
        .units
        .iter()
        .map(|unit| unit.parts.len())
        .sum();
    let version = session.world.model.version;

    let outcome = apply(
        &mut session,
        &[
            CmdOp::Rename {
                obj,
                name: "母线一号".to_owned(),
            },
            CmdOp::SetGroup {
                members: vec![ObjRef {
                    kind: ObjKind::Element,
                    obj,
                }],
                group: Some(ccineud_common::registry::GroupId(3)),
            },
        ],
    );
    // Both commands touch the same element: one `Update` for the batch.
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(session.world.model.version, version + 1);
    assert_eq!(session.world.sim.assembly.binding.units.len(), units);
    assert_eq!(
        session
            .world
            .sim
            .assembly
            .binding
            .units
            .iter()
            .map(|unit| unit.parts.len())
            .sum::<usize>(),
        parts
    );
    assert_eq!(
        session
            .world
            .model
            .element(bus)
            .expect("element")
            .group,
        Some(ccineud_common::registry::GroupId(3))
    );

    // One undo entry per command.
    assert_eq!(session.world.run.undo.depth(), 3);
    apply(&mut session, &[CmdOp::Undo { count: 2 }]);
    assert_eq!(
        session.world.model.element(bus).expect("element").name,
        ""
    );
    assert_eq!(
        session
            .world
            .model
            .element(bus)
            .expect("element")
            .group,
        None
    );
}

#[test]
fn tile_patches_are_reversible_and_do_not_bump_the_model_version() {
    let mut session = session("preset.empty");
    let version = session.world.model.version;
    let grass = session
        .registry
        .tiles
        .iter()
        .position(|tile| tile.key == Key::new("tile.grass"))
        .expect("grass") as u32;
    let street = session
        .registry
        .tiles
        .iter()
        .position(|tile| tile.key == Key::new("tile.street"))
        .expect("street") as u32;
    let chunk = ccineud_common::registry::ChunkKey::new(0, 0);
    let outcome = apply(
        &mut session,
        &[
            CmdOp::SetMapEdit {
                chunk,
                set: vec![(5, Id::<Tile>::new(street))],
                clear: Vec::new(),
            },
            CmdOp::SetMapEdit {
                chunk,
                set: vec![(6, Id::<Tile>::new(street))],
                clear: vec![5],
            },
        ],
    );
    assert!(outcome.tiles_changed);
    assert_eq!(outcome.tile_chunks, vec![chunk]);
    assert_eq!(session.world.model.version, version);
    assert_eq!(session.world.model.map.edit_epoch, 2);
    let edit = session
        .world
        .model
        .map
        .edits
        .get(&chunk)
        .expect("chunk edit");
    assert_eq!(edit.tiles.get(&5), None);
    assert_eq!(edit.tiles.get(&6), Some(&Id::<Tile>::new(street)));
    assert!(session.world.model.obj(ObjId(0)).is_none());

    apply(&mut session, &[CmdOp::Undo { count: 2 }]);
    assert!(!session.world.model.map.edits.contains_key(&chunk));
    let _ = grass;
    let _ = version;
}

#[test]
fn bundle_lifecycle_is_reversible() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    place_apply(&mut session, bus_def, TileRect::new(100, 100, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    let bus = single_element(&session.world.model, bus_def);
    let bus_obj = element_obj(&session.world.model, bus);
    let outcome = apply(
        &mut session,
        &[CmdOp::MakeBundle {
            members: vec![ObjRef {
                kind: ObjKind::Element,
                obj: bus_obj,
            }],
            expanded: false,
        }],
    );
    assert_eq!(outcome.changes.len(), 2, "new bundle plus the element update");
    let bundle_obj = outcome
        .created()
        .into_iter()
        .find(|reference| reference.kind == ObjKind::Bundle)
        .expect("bundle created")
        .obj;
    assert!(session.world.model.obj(bundle_obj).is_some());
    assert!(session
        .world
        .model
        .element(bus)
        .expect("element")
        .bundle
        .is_some());

    apply(
        &mut session,
        &[CmdOp::SetBundleExpanded {
            bundle: bundle_obj,
            expanded: true,
        }],
    );
    let bundle = match session.world.model.obj(bundle_obj) {
        Some(ccineud_main::id::ObjSlot::Bundle(handle)) => {
            session.world.model.bundle(handle).expect("bundle").clone()
        }
        other => panic!("bundle expected: {other:?}"),
    };
    assert!(bundle.expanded);

    apply(
        &mut session,
        &[CmdOp::DissolveBundle {
            bundle: bundle_obj,
        }],
    );
    assert!(session.world.model.obj(bundle_obj).is_none());
    assert!(session
        .world
        .model
        .element(bus)
        .expect("element")
        .bundle
        .is_none());

    // Undo the dissolve, the expansion and the creation.
    apply(&mut session, &[CmdOp::Undo { count: 3 }]);
    assert!(session.world.model.obj(bundle_obj).is_none());
    assert!(session
        .world
        .model
        .element(bus)
        .expect("element")
        .bundle
        .is_none());
}

#[test]
fn a_failing_command_stops_the_batch_and_keeps_earlier_operations() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let outcome = session.apply_cmd_batch(&[
        place_op(
            &session.registry,
            bus_def,
            TileRect::new(100, 100, 8, 2),
            0,
            Some((DiagramPos::new(0, 0), 0)),
        ),
        CmdOp::Place {
            def: Id::new(9_999),
            preset: 0,
            diagram: None,
            map: (TileRect::new(0, 0, 1, 1), 0),
            dims: Dims::new(vec![]),
            params: ParamSet::default(),
            states: StateSet::default(),
            group: None,
            name: String::new(),
        },
    ]);
    let error = outcome.error.expect("the second command fails");
    assert_eq!(error.cmd_index, 1);
    assert_eq!(error.code, ErrorCode::UNKNOWN_ELEMENT_DEF);
    assert_eq!(outcome.changes.len(), 4);
    assert_eq!(session.world.model.counts().0, 1);
    assert_eq!(session.world.run.undo.depth(), 1);

    // Undo only rolls back the applied command.
    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_eq!(session.world.model.counts().0, 0);
}

#[test]
fn invalid_placements_are_rejected() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let tower_def = def_of(&session.registry, "element.tower");
    let tree_def = def_of(&session.registry, "prop.tree");

    // An electrical element needs a diagram position.
    let outcome = session.apply_cmd_batch(&[place_op(
        &session.registry,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        None,
    )]);
    assert_eq!(
        outcome.error.expect("missing diagram").code,
        ErrorCode::PLACEMENT_MISSING
    );

    // A structure element must not have one.
    let outcome = session.apply_cmd_batch(&[place_op(
        &session.registry,
        tower_def,
        TileRect::new(100, 100, 2, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    )]);
    assert_eq!(
        outcome.error.expect("forbidden diagram").code,
        ErrorCode::PLACEMENT_FORBIDDEN
    );

    // A prop has no diagram position either.
    let outcome = session.apply_cmd_batch(&[place_op(
        &session.registry,
        tree_def,
        TileRect::new(100, 100, 1, 1),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    )]);
    assert_eq!(
        outcome.error.expect("forbidden diagram").code,
        ErrorCode::PLACEMENT_FORBIDDEN
    );

    // A wrong footprint size does not match the definition.
    let outcome = session.apply_cmd_batch(&[place_op(
        &session.registry,
        bus_def,
        TileRect::new(100, 100, 2, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    )]);
    assert_eq!(
        outcome.error.expect("bad footprint").code,
        ErrorCode::FOOTPRINT_INVALID
    );

    // Overlap with an existing element.
    let op = place_op(
        &session.registry,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    apply(&mut session, std::slice::from_ref(&op));
    let outcome = session.apply_cmd_batch(&[place_op(
        &session.registry,
        bus_def,
        TileRect::new(102, 100, 8, 2),
        0,
        Some((DiagramPos::new(20, 0), 0)),
    )]);
    assert_eq!(
        outcome.error.expect("overlap").code,
        ErrorCode::FOOTPRINT_OVERLAP
    );
    assert_eq!(session.world.model.counts().0, 1);
}

#[test]
fn undo_after_slot_reuse_keeps_the_object_id() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let tree_def = def_of(&session.registry, "prop.tree");
    place_apply(&mut session, bus_def, TileRect::new(100, 100, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    let bus = single_element(&session.world.model, bus_def);
    let bus_obj = element_obj(&session.world.model, bus);
    let bus_slot = bus.index();
    apply(
        &mut session,
        &[CmdOp::Remove { obj: bus_obj }],
    );
    // A new object takes the freed slot.
    place_apply(&mut session, tree_def, TileRect::new(300, 300, 1, 1), 0, None,);
    let tree_obj = session
        .world
        .model
        .props()
        .next()
        .and_then(|(handle, _)| session.world.model.prop_id(handle))
        .expect("tree");
    let tree_slot = match session.world.model.obj(tree_obj) {
        Some(ccineud_main::id::ObjSlot::Prop(handle)) => handle.index(),
        other => panic!("prop expected: {other:?}"),
    };
    assert_eq!(tree_slot, bus_slot, "the freed slot is reused");

    // Undo the placement and then the removal: the intermediate element is
    // removed first, so the bus gets its original slot back, and its `ObjId`
    // never changes.
    let outcome = apply(&mut session, &[CmdOp::Undo { count: 2 }]);
    assert!(outcome.changes.iter().any(|change| change.obj == tree_obj));
    let restored = match session.world.model.obj(bus_obj) {
        Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
        other => panic!("element expected: {other:?}"),
    };
    assert_eq!(restored.index(), bus_slot);
    assert_eq!(element_obj(&session.world.model, restored), bus_obj);
    let capture = capture(&session.world.model, bus_obj).expect("snapshot");
    assert!(capture.value.is_some());
    assert_incremental_equals_full(&session);
}

#[test]
fn incremental_assembly_matches_a_full_reassembly_over_a_script() {
    let mut session = session("preset.example");
    assert_incremental_equals_full(&session);
    let bus_def = def_of(&session.registry, "element.bus");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(&mut session, bus_def, TileRect::new(200, 200, 8, 2), 0, Some((DiagramPos::new(0, 0), 0)),);
    assert_incremental_equals_full(&session);
    place_apply(&mut session, breaker_def, TileRect::new(220, 200, 2, 2), 0, Some((DiagramPos::new(40, 0), 0)),);
    let bus = single_element(&session.world.model, bus_def);
    let breaker = single_element(&session.world.model, breaker_def);
    let op = line_op(
        &session.registry,
        pin_obj(&session.world.model, bus, 0),
        pin_obj(&session.world.model, breaker, 0),
        vec![RouteNodeWire::Waypoint(
            ccineud_common::registry::GeoPos::new(3200.0, 3300.0),
        )],
    );
    apply(&mut session, &[op]);
    assert_incremental_equals_full(&session);
    let bus_obj = element_obj(&session.world.model, bus);
    apply(
        &mut session,
        &[CmdOp::MoveMap {
            obj: bus_obj,
            tiles: TileRect::new(200, 210, 8, 2),
            rot: 0,
        }],
    );
    assert_incremental_equals_full(&session);
    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_incremental_equals_full(&session);
    apply(&mut session, &[CmdOp::Redo { count: 1 }]);
    assert_incremental_equals_full(&session);
}

#[test]
fn clipboard_copy_is_cleared_on_empty_selection() {
    let mut session = session("preset.empty");
    let outcome = session.apply_cmd_batch(&[CmdOp::CopySelection {
        members: Vec::new(),
    }]);
    assert!(outcome.error.is_none());
    assert!(session.clipboard.is_empty());
    let outcome = session.apply_cmd_batch(&[CmdOp::Paste {
        at: DiagramPos::new(0, 0),
        at_map: (0, 0),
    }]);
    assert_eq!(
        outcome.error.expect("empty clipboard").code,
        ErrorCode::CLIPBOARD_EMPTY
    );
}

#[test]
fn copy_and_paste_rebuilds_the_local_topology() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(
        &mut session,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    place_apply(
        &mut session,
        breaker_def,
        TileRect::new(200, 100, 2, 2),
        0,
        Some((DiagramPos::new(60, 0), 0)),
    );
    let bus = single_element(&session.world.model, bus_def);
    let breaker = single_element(&session.world.model, breaker_def);
    let bus_obj = element_obj(&session.world.model, bus);
    let breaker_obj = element_obj(&session.world.model, breaker);
    // A tap on the bus, and a line from the tap to the breaker's first pole.
    apply(
        &mut session,
        &[CmdOp::AddTap {
            element: bus_obj,
            net: 0,
            pos: DiagramPos::new(0, 20),
        }],
    );
    let tap_pin = session
        .world
        .model
        .element(bus)
        .expect("bus")
        .taps
        .first()
        .copied()
        .expect("tap");
    let tap_obj = session.world.model.pin_id(tap_pin).expect("tap id");
    let op = line_op(
        &session.registry,
        tap_obj,
        pin_obj(&session.world.model, breaker, 0),
        Vec::new(),
    );
    apply(&mut session, &[op]);
    let line_obj = session
        .world
        .model
        .line_id(session.world.model.lines().next().expect("line").0)
        .expect("line");
    let before_length = session.world.model.lines().next().expect("line").1.length_km;
    let elements_before = session.world.model.counts().0;
    let lines_before = session.world.model.counts().1;
    let pins_before = session.world.model.counts().3;

    let selection = vec![
        ObjRef {
            kind: ObjKind::Element,
            obj: bus_obj,
        },
        ObjRef {
            kind: ObjKind::Element,
            obj: breaker_obj,
        },
        ObjRef {
            kind: ObjKind::Line,
            obj: line_obj,
        },
    ];
    apply(
        &mut session,
        &[CmdOp::CopySelection {
            members: selection.clone(),
        }],
    );
    let outcome = apply(
        &mut session,
        &[CmdOp::Paste {
            at: DiagramPos::new(1000, 1000),
            at_map: (500, 500),
        }],
    );
    let created = outcome.created();
    assert_eq!(
        created.iter().filter(|r| r.kind == ObjKind::Element).count(),
        2
    );
    assert_eq!(
        created.iter().filter(|r| r.kind == ObjKind::Line).count(),
        1
    );
    assert_eq!(session.world.model.counts().0, elements_before + 2);
    assert_eq!(session.world.model.counts().1, lines_before + 1);
    // The bus copy has three port pins and its tap, the breaker copy six poles.
    assert_eq!(session.world.model.counts().3, pins_before + 10);

    // The new line joins the new copies, and its first end is the new bus tap.
    let new_line_handle = session
        .world
        .model
        .lines()
        .filter(|(handle, _)| Some(*handle) != Some(session.world.model.obj(line_obj).and_then(|slot| match slot {
            ccineud_main::id::ObjSlot::Line(handle) => Some(handle),
            _ => None,
        }).unwrap_or(ccineud_util::Id::new(u32::MAX))))
        .map(|(handle, _)| handle)
        .next()
        .expect("new line");
    let new_line = session.world.model.line(new_line_handle).expect("line");
    let new_a_owner = session
        .world
        .model
        .pin(new_line.a)
        .expect("pin")
        .owner;
    let new_b_owner = session
        .world
        .model
        .pin(new_line.b)
        .expect("pin")
        .owner;
    assert_ne!(new_a_owner, bus, "the new line does not reuse the originals");
    assert_ne!(new_b_owner, breaker);
    assert!(matches!(
        session.world.model.pin(new_line.a).expect("pin").at,
        ccineud_main::model::PortRef::TapNet(0)
    ));
    assert!((new_line.length_km - before_length).abs() < 1e-9);
    // The diagram positions moved by the anchor difference.
    let new_bus = session
        .world
        .model
        .elements()
        .filter(|(handle, element)| {
            element.def == bus_def && *handle != bus
        })
        .map(|(handle, _)| handle)
        .next()
        .expect("new bus");
    let new_bus_value = session.world.model.element(new_bus).expect("bus");
    assert_eq!(
        new_bus_value.placement.diagram,
        Some((DiagramPos::new(1000, 1000), 0))
    );
    assert_eq!(new_bus_value.placement.map.0, TileRect::new(500, 500, 8, 2));
    assert_incremental_equals_full(&session);

    // Undo the paste: only the copies disappear.
    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_eq!(session.world.model.counts().0, elements_before);
    assert_eq!(session.world.model.counts().1, lines_before);
    assert_incremental_equals_full(&session);
}

#[test]
fn paste_after_copying_a_line_without_its_endpoints_is_empty() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(
        &mut session,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    place_apply(
        &mut session,
        breaker_def,
        TileRect::new(200, 100, 2, 2),
        0,
        Some((DiagramPos::new(60, 0), 0)),
    );
    let bus = single_element(&session.world.model, bus_def);
    let breaker = single_element(&session.world.model, breaker_def);
    let op = line_op(
        &session.registry,
        pin_obj(&session.world.model, bus, 0),
        pin_obj(&session.world.model, breaker, 0),
        Vec::new(),
    );
    apply(&mut session, &[op]);
    let line_obj = session
        .world
        .model
        .line_id(session.world.model.lines().next().expect("line").0)
        .expect("line");
    // The line alone cannot be copied: its endpoints are not in the selection.
    apply(
        &mut session,
        &[CmdOp::CopySelection {
            members: vec![ObjRef {
                kind: ObjKind::Line,
                obj: line_obj,
            }],
        }],
    );
    assert!(session.clipboard.is_empty());
    let outcome = session.apply_cmd_batch(&[CmdOp::Paste {
        at: DiagramPos::new(0, 0),
        at_map: (0, 0),
    }]);
    assert_eq!(
        outcome.error.expect("empty clipboard").code,
        ErrorCode::CLIPBOARD_EMPTY
    );
}

#[test]
fn moving_to_the_same_position_is_still_an_edit() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    place_apply(
        &mut session,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    let bus = single_element(&session.world.model, bus_def);
    let obj = element_obj(&session.world.model, bus);
    let version = session.world.model.version;
    let depth = session.world.run.undo.depth();
    let outcome = apply(
        &mut session,
        &[CmdOp::MoveMap {
            obj,
            tiles: TileRect::new(100, 100, 8, 2),
            rot: 0,
        }],
    );
    assert!(outcome.changes.is_empty(), "no field changed");
    assert!(outcome.model_changed);
    assert_eq!(session.world.model.version, version + 1);
    assert_eq!(session.world.run.undo.depth(), depth + 1);
    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_eq!(session.world.model.version, version + 2);
}

#[test]
fn a_failed_paste_keeps_what_it_already_created() {
    let mut session = session("preset.empty");
    let bus_def = def_of(&session.registry, "element.bus");
    let breaker_def = def_of(&session.registry, "element.breaker");
    place_apply(
        &mut session,
        bus_def,
        TileRect::new(100, 100, 8, 2),
        0,
        Some((DiagramPos::new(0, 0), 0)),
    );
    place_apply(
        &mut session,
        breaker_def,
        TileRect::new(200, 100, 2, 2),
        0,
        Some((DiagramPos::new(60, 0), 0)),
    );
    let bus = single_element(&session.world.model, bus_def);
    let breaker = single_element(&session.world.model, breaker_def);
    let selection = vec![
        ObjRef {
            kind: ObjKind::Element,
            obj: element_obj(&session.world.model, bus),
        },
        ObjRef {
            kind: ObjKind::Element,
            obj: element_obj(&session.world.model, breaker),
        },
    ];
    apply(
        &mut session,
        &[CmdOp::CopySelection { members: selection }],
    );
    // A blocker sits exactly where the pasted copy of the breaker would land.
    place_apply(
        &mut session,
        breaker_def,
        TileRect::new(600, 500, 2, 2),
        0,
        Some((DiagramPos::new(400, 0), 0)),
    );
    let elements_before = session.world.model.counts().0;
    let outcome = session.apply_cmd_batch(&[CmdOp::Paste {
        at: DiagramPos::new(1000, 1000),
        at_map: (500, 500),
    }]);
    assert_eq!(outcome.error.expect("overlap fails the paste").cmd_index, 0);
    assert_eq!(
        session.world.model.counts().0,
        elements_before + 1,
        "the bus copy stays"
    );
    apply(&mut session, &[CmdOp::Undo { count: 1 }]);
    assert_eq!(session.world.model.counts().0, elements_before);
    assert_incremental_equals_full(&session);
}
