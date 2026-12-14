//! Mirrors the authoritative document world into one local replica.
//!
//! The client has no workspace type: the world and the identity tables of an
//! open document live in the `GameScreen` that shows it. Applying an update is a
//! pure structural change of that replica: no rendering, no input, no UI and no
//! allocation of wire identities. The ordered message stream is the only
//! synchronization mechanism; an update that does not resolve is a divergence
//! and stops the frame.

use ccineud_common::proto::element::{WaypointRef, WorldUpdate};
use ccineud_common::proto::{DocumentIds, ObjId, ObjRef};
use ccineud_common::registry::element::ElementPort;
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::{
    DocId, Element, ElementPortRef, Line, LineGroup, Net, WaypointPortRef, World, WorldError,
};
use ccineud_util::id::Id;

/// Failure to apply one authoritative message.
#[derive(Debug)]
pub enum ApplyError {
    /// The document was introduced twice.
    DuplicateDocument(DocId),
    /// The message names a document that is not open.
    UnknownDocument(DocId),
    /// The update names an object that does not resolve.
    UnknownObject(ObjRef),
    /// The update names an object whose identity is retired.
    StaleIdentity(ObjRef),
    /// The object model rejected the update.
    World(WorldError),
    /// The terrain model rejected the update.
    Terrain(TerrainError),
    /// A replica invariant no longer holds.
    Invariant,
}

/// Applies one authoritative object update to the replica of one document.
///
/// `world` and `ids` belong to the `GameScreen` of that document; both are
/// updated in place. Every update resolves its identities first, mutates the
/// world, and only then binds or retires the identity of a new or removed
/// object, exactly like main. A rejected world call has not changed anything, so
/// the identity keeps its previous binding. The update order is authoritative,
/// so a failed update is not retried.
pub fn apply_world_update(
    world: &mut World,
    ids: &mut DocumentIds,
    update: WorldUpdate,
) -> Result<(), ApplyError> {
    match update {
        WorldUpdate::NewElement {
            proto,
            transform,
            schematic,
            element,
        } => {
            if !ids.elements.is_fresh(element) {
                return Err(ApplyError::StaleIdentity(ObjRef::Element(element)));
            }
            let handle = world
                .add_element(proto, transform, schematic)
                .map_err(world_failure)?;
            ids.elements.bind(handle, element);
            Ok(())
        }
        WorldUpdate::ElementName { element, name } => {
            let handle = resolve_element(ids, element)?;
            world.set_element_name(handle, name).map_err(world_failure)
        }
        WorldUpdate::ElementParam {
            element,
            index,
            value,
        } => {
            let handle = resolve_element(ids, element)?;
            world
                .set_element_param_at(handle, index, value)
                .map_err(world_failure)?;
            Ok(())
        }
        WorldUpdate::ElementMoved { element, transform } => {
            let handle = resolve_element(ids, element)?;
            world.move_element(handle, transform).map_err(world_failure)
        }
        WorldUpdate::ElementSchematic { element, placement } => {
            let handle = resolve_element(ids, element)?;
            world
                .set_element_schematic(handle, placement)
                .map_err(world_failure)
        }
        WorldUpdate::LineSchematic { line, bends } => {
            let handle = resolve_line(ids, line)?;
            world
                .set_line_schematic(handle, bends)
                .map_err(world_failure)
        }
        WorldUpdate::LineName { line, name } => {
            let handle = resolve_line(ids, line)?;
            world.set_line_name(handle, name).map_err(world_failure)
        }
        WorldUpdate::NewLineGroup { group, name } => {
            if !ids.line_groups.is_fresh(group) {
                return Err(ApplyError::StaleIdentity(ObjRef::LineGroup(group)));
            }
            let handle = world.add_line_group();
            ids.line_groups.bind(handle, group);
            world
                .set_line_group_name(handle, name)
                .map_err(world_failure)
        }
        WorldUpdate::LineGroupRemoved { group } => {
            let handle = resolve_group(ids, group)?;
            world.remove_line_group(handle).map_err(world_failure)?;
            ids.line_groups.remove(handle);
            Ok(())
        }
        WorldUpdate::LineGroupName { group, name } => {
            let handle = resolve_group(ids, group)?;
            world
                .set_line_group_name(handle, name)
                .map_err(world_failure)
        }
        WorldUpdate::LineGroupSet { line, group } => {
            let line = resolve_line(ids, line)?;
            let group = match group {
                Some(group) => Some(resolve_group(ids, group)?),
                None => None,
            };
            world.set_line_group(line, group).map_err(world_failure)
        }
        WorldUpdate::ElementRemoved { element } => {
            let handle = resolve_element(ids, element)?;
            world.remove_element(handle).map_err(world_failure)?;
            ids.elements.remove(handle);
            Ok(())
        }
        WorldUpdate::NewLine {
            proto,
            from_element,
            from_port,
            to_element,
            to_port,
            waypoints,
            params,
            name,
            schematic,
            group,
            line,
        } => {
            if !ids.lines.is_fresh(line) {
                return Err(ApplyError::StaleIdentity(ObjRef::Line(line)));
            }
            let from = ElementPortRef {
                element: resolve_element(ids, from_element)?,
                port: element_port(from_port)?,
            };
            let to = ElementPortRef {
                element: resolve_element(ids, to_element)?,
                port: element_port(to_port)?,
            };
            let mut world_waypoints = Vec::with_capacity(waypoints.len());
            for waypoint in waypoints {
                world_waypoints.push(resolve_waypoint(ids, waypoint)?);
            }
            let group = match group {
                Some(group) => Some(resolve_group(ids, group)?),
                None => None,
            };
            if let Some(group) = group {
                if world.data.line_groups.get(group.index()).is_none() {
                    return Err(ApplyError::World(WorldError::Vacant));
                }
            }
            let handle = world
                .add_line(proto, from, to, world_waypoints, params, schematic)
                .map_err(world_failure)?;
            ids.lines.bind(handle, line);
            world.set_line_name(handle, name).map_err(world_failure)?;
            world.set_line_group(handle, group).map_err(world_failure)
        }
        WorldUpdate::LineParam { line, index, value } => {
            let handle = resolve_line(ids, line)?;
            world
                .set_line_param_at(handle, index, value)
                .map_err(world_failure)?;
            Ok(())
        }
        WorldUpdate::LineAttachStart {
            line,
            element,
            port,
        } => {
            let handle = resolve_line(ids, line)?;
            let terminal = ElementPortRef {
                element: resolve_element(ids, element)?,
                port: element_port(port)?,
            };
            world
                .attach_line_start(handle, terminal)
                .map_err(world_failure)
        }
        WorldUpdate::LineAttachEnd {
            line,
            element,
            port,
        } => {
            let handle = resolve_line(ids, line)?;
            let terminal = ElementPortRef {
                element: resolve_element(ids, element)?,
                port: element_port(port)?,
            };
            world
                .attach_line_end(handle, terminal)
                .map_err(world_failure)
        }
        WorldUpdate::LineInsertWaypoint {
            line,
            waypoint,
            prev,
            next,
        } => {
            let handle = resolve_line(ids, line)?;
            let waypoint = resolve_waypoint(ids, waypoint)?;
            let prev = match prev {
                Some(prev) => Some(resolve_waypoint(ids, prev)?),
                None => None,
            };
            let next = match next {
                Some(next) => Some(resolve_waypoint(ids, next)?),
                None => None,
            };
            world
                .insert_line_waypoint(handle, waypoint, prev, next)
                .map_err(world_failure)
        }
        WorldUpdate::LineDeleteWaypoint { line, waypoint } => {
            let handle = resolve_line(ids, line)?;
            let waypoint = resolve_waypoint(ids, waypoint)?;
            world
                .delete_line_waypoint(handle, waypoint)
                .map_err(world_failure)
        }
        WorldUpdate::LineRemoved { line } => {
            let handle = resolve_line(ids, line)?;
            world.remove_line(handle).map_err(world_failure)?;
            ids.lines.remove(handle);
            Ok(())
        }
        WorldUpdate::NewTerrainRegion { region } => {
            world.add_terrain_region(region).map_err(world_failure)
        }
        WorldUpdate::TerrainRegionRemoved { origin } => {
            world.remove_terrain_region(origin).map_err(world_failure)?;
            Ok(())
        }
        WorldUpdate::SetTiles { tiles } => world.set_tiles(&tiles).map_err(world_failure),
        WorldUpdate::NewNet { net } => {
            if !ids.nets.is_fresh(net) {
                return Err(ApplyError::StaleIdentity(ObjRef::Net(net)));
            }
            let handle = world.add_net();
            ids.nets.bind(handle, net);
            Ok(())
        }
        WorldUpdate::DeleteNet { net } => {
            let handle = resolve_net(ids, net)?;
            world.remove_net(handle).map_err(world_failure)?;
            ids.nets.remove(handle);
            Ok(())
        }
        WorldUpdate::Connect { element, port, net } => {
            let element = resolve_element(ids, element)?;
            let net = resolve_net(ids, net)?;
            let terminal = ElementPortRef {
                element,
                port: element_port(port)?,
            };
            world.attach_terminal(terminal, net).map_err(world_failure)
        }
        WorldUpdate::Disconnect { element, port } => {
            let terminal = ElementPortRef {
                element: resolve_element(ids, element)?,
                port: element_port(port)?,
            };
            world.detach_terminal(terminal).map_err(world_failure)
        }
    }
}

/// Classifies a world failure into the replica error that reports it.
///
/// Terrain has its own variant because a terrain divergence is reported by the
/// terrain layer; every other rejection stays a world failure.
fn world_failure(error: WorldError) -> ApplyError {
    match error {
        WorldError::Terrain(error) => ApplyError::Terrain(error),
        error => ApplyError::World(error),
    }
}

/// Resolves an element identity of the replica.
///
/// An identity below the freshness mark was bound once and is retired, which is
/// a stale reference; an unresolved fresh identity was never bound at all.
fn resolve_element(ids: &DocumentIds, object: ObjId<Element>) -> Result<Id<Element>, ApplyError> {
    match ids.resolve_element(object) {
        Some(handle) => Ok(handle),
        None if ids.elements.is_fresh(object) => {
            Err(ApplyError::UnknownObject(ObjRef::Element(object)))
        }
        None => Err(ApplyError::StaleIdentity(ObjRef::Element(object))),
    }
}

/// Resolves a line identity of the replica; see [`resolve_element`].
fn resolve_line(ids: &DocumentIds, object: ObjId<Line>) -> Result<Id<Line>, ApplyError> {
    match ids.resolve_line(object) {
        Some(handle) => Ok(handle),
        None if ids.lines.is_fresh(object) => Err(ApplyError::UnknownObject(ObjRef::Line(object))),
        None => Err(ApplyError::StaleIdentity(ObjRef::Line(object))),
    }
}

/// Resolves a line-group identity of the replica; see [`resolve_element`].
fn resolve_group(ids: &DocumentIds, object: ObjId<LineGroup>) -> Result<Id<LineGroup>, ApplyError> {
    match ids.resolve_line_group(object) {
        Some(handle) => Ok(handle),
        None if ids.line_groups.is_fresh(object) => {
            Err(ApplyError::UnknownObject(ObjRef::LineGroup(object)))
        }
        None => Err(ApplyError::StaleIdentity(ObjRef::LineGroup(object))),
    }
}

/// Resolves a net identity of the replica; see [`resolve_element`].
fn resolve_net(ids: &DocumentIds, object: ObjId<Net>) -> Result<Id<Net>, ApplyError> {
    match ids.resolve_net(object) {
        Some(handle) => Ok(handle),
        None if ids.nets.is_fresh(object) => Err(ApplyError::UnknownObject(ObjRef::Net(object))),
        None => Err(ApplyError::StaleIdentity(ObjRef::Net(object))),
    }
}

/// Resolves a wire waypoint reference into a replica waypoint reference.
fn resolve_waypoint(
    ids: &DocumentIds,
    waypoint: WaypointRef,
) -> Result<WaypointPortRef, ApplyError> {
    Ok(WaypointPortRef {
        element: resolve_element(ids, waypoint.element)?,
        waypoint: waypoint.waypoint,
    })
}

/// Converts a wire port index without truncating it.
///
/// Main rejects an out-of-range port while validating the request, so an index
/// that does not fit the wire port on the replica is a divergence, not a world
/// failure.
fn element_port(index: u32) -> Result<ElementPort, ApplyError> {
    u16::try_from(index)
        .map(ElementPort::new)
        .map_err(|_| ApplyError::Invariant)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ccineud_common::expression::{Function, FunctionType, Inst, Type, Value};
    use ccineud_common::math::{SchematicPlacement, Transform};
    use ccineud_common::proto::element::{WaypointRef, WorldUpdate};
    use ccineud_common::proto::{DocumentIds, ObjId, ObjRef};
    use ccineud_common::registry::element::{ElementDef, ElementPort, InternalNet, PortDef};
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::param::ParamDef;
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::{TileDef, TileRegistryBuilder, TileStateId};
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, L10nKey, Registry, RegistryBuilder, RegistryId, RegistryKey,
        SCHEMA_VERSION,
    };
    use ccineud_common::world::terrain::{TerrainError, TerrainRegion, TileEdit, TilePos};
    use ccineud_common::world::{
        Element, ElementPortRef, Line, LineGroup, Net, WaypointNodeRef, WaypointPortRef, World,
        WorldError,
    };
    use ccineud_util::id::Id;
    use ccineud_util::math::{Rgba, Vec2};
    use ccineud_util::palette::PalettedContainer;
    use ccineud_util::str::Str;

    use super::{apply_world_update, ApplyError};

    /// Builds a hand-written behavior pack with two elements and one line, plus
    /// two tile types.
    fn test_world() -> (
        World,
        RegistryId<ElementDef>,
        RegistryId<ElementDef>,
        RegistryId<LineDef>,
    ) {
        let mut elements = RegistryBuilder::new();
        elements.add(
            "test.gen",
            ElementDef {
                tags: TagSet::new(),
                ports: vec![port(0), port(1)],
                waypoint_count: 2,
                primitives: Vec::new(),
                params: vec![ParamDef {
                    name: Str::Static("power"),
                    display_name: RegistryKey::<L10nKey>::from_lit("l10n.test.gen.power"),
                    typ: Type::F64,
                    default: Value::F64(1.0),
                    min: None,
                    max: None,
                    unit: None,
                }],
                outputs: Vec::new(),
            },
        );
        elements.add(
            "test.load",
            ElementDef {
                tags: TagSet::new(),
                ports: vec![port(0)],
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        let element_def = elements.finish().unwrap();

        let mut lines = RegistryBuilder::new();
        lines.add(
            "test.line",
            LineDef {
                name: RegistryKey::<L10nKey>::from_lit("l10n.test.line.name"),
                desc: RegistryKey::<L10nKey>::from_lit("l10n.test.line.desc"),
                tags: TagSet::new(),
                params: vec![ParamDef {
                    name: Str::Static("length"),
                    display_name: RegistryKey::<L10nKey>::from_lit("l10n.test.line.length"),
                    typ: Type::F64,
                    default: Value::F64(2.0),
                    min: None,
                    max: None,
                    unit: None,
                }],
                outputs: Vec::new(),
                characteristics: Characteristics {
                    resistance: constant(0.1),
                    l: constant(1.0),
                    shunt_capacitance: constant(0.0),
                    grounding_resistance: constant(0.0),
                },
            },
        );
        let line_def = lines.finish().unwrap();

        let mut tiles = TileRegistryBuilder::new();
        tiles.add(
            "tile.grass",
            TileDef {
                display_name: RegistryKey::<L10nKey>::from_lit("l10n.tile.grass.name"),
                color: Rgba::rgb(0, 255, 0),
                tile_states: 1,
                tags: TagSet::new(),
            },
        );
        tiles.add(
            "tile.water",
            TileDef {
                display_name: RegistryKey::<L10nKey>::from_lit("l10n.tile.water.name"),
                color: Rgba::rgb(0, 0, 255),
                tile_states: 1,
                tags: TagSet::new(),
            },
        );
        let tiles = tiles.finish().unwrap();

        let gen = element_def.find("test.gen").unwrap();
        let load = element_def.find("test.load").unwrap();
        let line = line_def.find("test.line").unwrap();
        let pack = BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles,
            map_preset: Registry::default(),
            element_def,
            line_def,
        };
        (World::new(pack), gen, load, line)
    }

    fn port(net: u16) -> PortDef {
        PortDef {
            nets: HashSet::from([InternalNet::new(net)]),
        }
    }

    fn constant(value: f64) -> Function {
        Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(value)],
        )
    }

    fn text(value: &str) -> Str {
        Str::Dynamic(value.into())
    }

    fn new_element(proto: RegistryId<ElementDef>, element: ObjId<Element>) -> WorldUpdate {
        WorldUpdate::NewElement {
            proto,
            transform: Transform::IDENTITY,
            schematic: SchematicPlacement::IDENTITY,
            element,
        }
    }

    /// A minimal line from port 0 of `from` to port 0 of `to`.
    fn new_line(
        proto: RegistryId<LineDef>,
        from: ObjId<Element>,
        to: ObjId<Element>,
        line: ObjId<Line>,
    ) -> WorldUpdate {
        WorldUpdate::NewLine {
            proto,
            from_element: from,
            from_port: 0,
            to_element: to,
            to_port: 0,
            waypoints: Vec::new(),
            params: Vec::new(),
            name: text(""),
            schematic: vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0)],
            group: None,
            line,
        }
    }

    #[test]
    fn elements_are_created_named_and_edited() {
        let (mut world, gen, load, _) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let load_id = ObjId::<Element>::new(1);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();
        apply_world_update(&mut world, &mut ids, new_element(load, load_id)).unwrap();

        let handle = ids.resolve_element(gen_id).unwrap();
        assert_eq!(handle, Id::new(0));
        assert_eq!(ids.identity_element(handle), Some(gen_id));
        assert_eq!(ids.resolve_element(load_id), Some(Id::new(1)));
        let instance = world.data.elements.get(handle.index()).unwrap();
        assert_eq!(instance.proto, gen);
        assert_eq!(instance.params, vec![Value::F64(1.0)]);

        assert!(matches!(
            apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)),
            Err(ApplyError::StaleIdentity(ObjRef::Element(element))) if element == gen_id
        ));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::ElementName {
                element: gen_id,
                name: text("gen"),
            },
        )
        .unwrap();
        assert_eq!(
            world
                .data
                .elements
                .get(handle.index())
                .unwrap()
                .display_name
                .as_ref(),
            "gen"
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::ElementParam {
                element: gen_id,
                index: 0,
                value: Value::F64(7.0),
            },
        )
        .unwrap();
        assert_eq!(
            world.data.elements.get(handle.index()).unwrap().params[0],
            Value::F64(7.0)
        );
        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::ElementParam {
                    element: gen_id,
                    index: 1,
                    value: Value::F64(7.0),
                },
            ),
            Err(ApplyError::World(WorldError::ParamOutOfRange))
        ));

        let moved = Transform {
            yaw: 0.5,
            ..Transform::IDENTITY
        };
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::ElementMoved {
                element: gen_id,
                transform: moved,
            },
        )
        .unwrap();
        assert_eq!(
            world.data.elements.get(handle.index()).unwrap().transform,
            moved
        );

        let placement = SchematicPlacement {
            pos: Vec2::new(3.0, 4.0),
            yaw: 0.5,
        };
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::ElementSchematic {
                element: gen_id,
                placement,
            },
        )
        .unwrap();
        assert_eq!(
            world.data.elements.get(handle.index()).unwrap().schematic,
            placement
        );
    }

    #[test]
    fn a_removed_element_retires_its_identity() {
        let (mut world, gen, load, line_def) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let load_id = ObjId::<Element>::new(1);
        let line_id = ObjId::<Line>::new(0);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();
        apply_world_update(&mut world, &mut ids, new_element(load, load_id)).unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            new_line(line_def, gen_id, load_id, line_id),
        )
        .unwrap();
        let gen_handle = ids.resolve_element(gen_id).unwrap();

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::ElementRemoved { element: gen_id },
            ),
            Err(ApplyError::World(WorldError::ElementInUse))
        ));
        assert_eq!(ids.resolve_element(gen_id), Some(gen_handle));
        assert!(world.data.elements.get(gen_handle.index()).is_some());

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineRemoved { line: line_id },
        )
        .unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::ElementRemoved { element: gen_id },
        )
        .unwrap();
        assert!(world.data.elements.get(gen_handle.index()).is_none());
        assert_eq!(ids.resolve_element(gen_id), None);
        assert_eq!(ids.identity_element(gen_handle), None);

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::ElementName {
                    element: gen_id,
                    name: text("late"),
                },
            ),
            Err(ApplyError::StaleIdentity(ObjRef::Element(element))) if element == gen_id
        ));
    }

    #[test]
    fn new_line_binds_the_line_and_its_waypoints() {
        let (mut world, gen, load, line_def) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let load_id = ObjId::<Element>::new(1);
        let group_id = ObjId::<LineGroup>::new(0);
        let line_id = ObjId::<Line>::new(0);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();
        apply_world_update(&mut world, &mut ids, new_element(load, load_id)).unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::NewLineGroup {
                group: group_id,
                name: text("feeder"),
            },
        )
        .unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::NewLine {
                proto: line_def,
                from_element: gen_id,
                from_port: 0,
                to_element: load_id,
                to_port: 0,
                waypoints: vec![WaypointRef {
                    element: gen_id,
                    waypoint: 1,
                }],
                params: Vec::new(),
                name: text("main"),
                schematic: vec![Vec2::new(0.0, 0.0), Vec2::new(2.0, 0.0)],
                group: Some(group_id),
                line: line_id,
            },
        )
        .unwrap();

        let line_handle = ids.resolve_line(line_id).unwrap();
        assert_eq!(ids.identity_line(line_handle), Some(line_id));
        let line = world.data.lines.get(line_handle.index()).unwrap();
        assert_eq!(line.proto, line_def);
        assert_eq!(
            line.from_port,
            ElementPortRef {
                element: Id::new(0),
                port: ElementPort::new(0),
            }
        );
        assert_eq!(
            line.to_port,
            ElementPortRef {
                element: Id::new(1),
                port: ElementPort::new(0),
            }
        );
        assert_eq!(
            line.waypoints,
            vec![WaypointPortRef {
                element: Id::new(0),
                waypoint: 1,
            }]
        );
        assert_eq!(line.params, vec![Value::F64(2.0)]);
        assert_eq!(line.display_name.as_ref(), "main");
        assert_eq!(
            line.schematic,
            vec![Vec2::new(0.0, 0.0), Vec2::new(2.0, 0.0)]
        );
        let group_handle = ids.resolve_line_group(group_id).unwrap();
        assert_eq!(line.group, Some(group_handle));
        assert_eq!(
            world
                .data
                .line_groups
                .get(group_handle.index())
                .unwrap()
                .display_name
                .as_ref(),
            "feeder"
        );
        assert_eq!(
            world.data.elements.get(0).unwrap().waypoints_lines[1],
            Some(WaypointNodeRef {
                line: line_handle,
                waypoint: 0,
            })
        );

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                new_line(line_def, gen_id, load_id, line_id)
            ),
            Err(ApplyError::StaleIdentity(ObjRef::Line(line))) if line == line_id
        ));

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::NewLine {
                    proto: line_def,
                    from_element: gen_id,
                    from_port: u32::from(u16::MAX) + 1,
                    to_element: load_id,
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: text(""),
                    schematic: vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0)],
                    group: None,
                    line: ObjId::new(1),
                },
            ),
            Err(ApplyError::Invariant)
        ));
        assert_eq!(world.data.lines.iter().count(), 1);
    }

    #[test]
    fn line_edits_reach_the_world() {
        let (mut world, gen, load, line_def) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let load_id = ObjId::<Element>::new(1);
        let line_id = ObjId::<Line>::new(0);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();
        apply_world_update(&mut world, &mut ids, new_element(load, load_id)).unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            new_line(line_def, gen_id, load_id, line_id),
        )
        .unwrap();
        let line_handle = ids.resolve_line(line_id).unwrap();

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineParam {
                line: line_id,
                index: 0,
                value: Value::F64(5.0),
            },
        )
        .unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().params[0],
            Value::F64(5.0)
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineName {
                line: line_id,
                name: text("l1"),
            },
        )
        .unwrap();
        assert_eq!(
            world
                .data
                .lines
                .get(line_handle.index())
                .unwrap()
                .display_name
                .as_ref(),
            "l1"
        );

        let route = vec![Vec2::new(0.0, 0.0), Vec2::new(4.0, 4.0)];
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineSchematic {
                line: line_id,
                bends: route.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().schematic,
            route
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineAttachStart {
                line: line_id,
                element: gen_id,
                port: 1,
            },
        )
        .unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().from_port,
            ElementPortRef {
                element: Id::new(0),
                port: ElementPort::new(1),
            }
        );
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineAttachEnd {
                line: line_id,
                element: load_id,
                port: 0,
            },
        )
        .unwrap();

        let first = WaypointRef {
            element: gen_id,
            waypoint: 0,
        };
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineInsertWaypoint {
                line: line_id,
                waypoint: first,
                prev: None,
                next: None,
            },
        )
        .unwrap();
        let second = WaypointRef {
            element: gen_id,
            waypoint: 1,
        };
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineInsertWaypoint {
                line: line_id,
                waypoint: second,
                prev: Some(first),
                next: None,
            },
        )
        .unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().waypoints,
            vec![
                WaypointPortRef {
                    element: Id::new(0),
                    waypoint: 0,
                },
                WaypointPortRef {
                    element: Id::new(0),
                    waypoint: 1,
                },
            ]
        );
        assert_eq!(
            world.data.elements.get(0).unwrap().waypoints_lines,
            vec![
                Some(WaypointNodeRef {
                    line: line_handle,
                    waypoint: 0,
                }),
                Some(WaypointNodeRef {
                    line: line_handle,
                    waypoint: 1,
                }),
            ]
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineDeleteWaypoint {
                line: line_id,
                waypoint: first,
            },
        )
        .unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().waypoints,
            vec![WaypointPortRef {
                element: Id::new(0),
                waypoint: 1,
            }]
        );
        assert_eq!(
            world.data.elements.get(0).unwrap().waypoints_lines,
            vec![
                None,
                Some(WaypointNodeRef {
                    line: line_handle,
                    waypoint: 0,
                }),
            ]
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineRemoved { line: line_id },
        )
        .unwrap();
        assert!(world.data.lines.get(line_handle.index()).is_none());
        assert_eq!(ids.resolve_line(line_id), None);
        assert_eq!(
            world.data.elements.get(0).unwrap().waypoints_lines,
            vec![None, None]
        );

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::LineName {
                    line: line_id,
                    name: text("late"),
                },
            ),
            Err(ApplyError::StaleIdentity(ObjRef::Line(stale))) if stale == line_id
        ));
    }

    #[test]
    fn line_groups_are_created_renamed_assigned_and_removed() {
        let (mut world, gen, load, line_def) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let load_id = ObjId::<Element>::new(1);
        let line_id = ObjId::<Line>::new(0);
        let group_id = ObjId::<LineGroup>::new(0);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();
        apply_world_update(&mut world, &mut ids, new_element(load, load_id)).unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            new_line(line_def, gen_id, load_id, line_id),
        )
        .unwrap();
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::NewLineGroup {
                group: group_id,
                name: text("a"),
            },
        )
        .unwrap();
        let group_handle = ids.resolve_line_group(group_id).unwrap();
        assert_eq!(ids.identity_line_group(group_handle), Some(group_id));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineGroupName {
                group: group_id,
                name: text("b"),
            },
        )
        .unwrap();
        assert_eq!(
            world
                .data
                .line_groups
                .get(group_handle.index())
                .unwrap()
                .display_name
                .as_ref(),
            "b"
        );

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::NewLineGroup {
                    group: group_id,
                    name: text("again"),
                },
            ),
            Err(ApplyError::StaleIdentity(ObjRef::LineGroup(group))) if group == group_id
        ));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineGroupSet {
                line: line_id,
                group: Some(group_id),
            },
        )
        .unwrap();
        let line_handle = ids.resolve_line(line_id).unwrap();
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().group,
            Some(group_handle)
        );

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::LineGroupRemoved { group: group_id },
        )
        .unwrap();
        assert!(world.data.line_groups.get(group_handle.index()).is_none());
        assert_eq!(ids.resolve_line_group(group_id), None);
        assert_eq!(
            world.data.lines.get(line_handle.index()).unwrap().group,
            None
        );

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::LineGroupSet {
                    line: line_id,
                    group: Some(group_id),
                },
            ),
            Err(ApplyError::StaleIdentity(ObjRef::LineGroup(group))) if group == group_id
        ));
    }

    #[test]
    fn nets_and_terminals_are_mirrored() {
        let (mut world, gen, _, _) = test_world();
        let mut ids = DocumentIds::new();
        let gen_id = ObjId::<Element>::new(0);
        let net_id = ObjId::<Net>::new(0);
        apply_world_update(&mut world, &mut ids, new_element(gen, gen_id)).unwrap();

        apply_world_update(&mut world, &mut ids, WorldUpdate::NewNet { net: net_id }).unwrap();
        let net_handle = ids.resolve_net(net_id).unwrap();
        assert_eq!(ids.identity_net(net_handle), Some(net_id));

        assert!(matches!(
            apply_world_update(&mut world, &mut ids, WorldUpdate::NewNet { net: net_id }),
            Err(ApplyError::StaleIdentity(ObjRef::Net(net))) if net == net_id
        ));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::Connect {
                element: gen_id,
                port: 0,
                net: net_id,
            },
        )
        .unwrap();
        let terminal = ElementPortRef {
            element: Id::new(0),
            port: ElementPort::new(0),
        };
        assert_eq!(
            world.data.elements.get(0).unwrap().nets,
            vec![Some(net_handle), None]
        );
        assert_eq!(
            world.data.nets.get(net_handle.index()).unwrap().terminals,
            vec![terminal]
        );

        assert!(matches!(
            apply_world_update(&mut world, &mut ids, WorldUpdate::DeleteNet { net: net_id }),
            Err(ApplyError::World(WorldError::NetNotEmpty))
        ));
        assert_eq!(ids.resolve_net(net_id), Some(net_handle));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::Disconnect {
                element: gen_id,
                port: 0,
            },
        )
        .unwrap();
        assert_eq!(world.data.elements.get(0).unwrap().nets, vec![None, None]);
        apply_world_update(&mut world, &mut ids, WorldUpdate::DeleteNet { net: net_id }).unwrap();
        assert!(world.data.nets.get(net_handle.index()).is_none());
        assert_eq!(ids.resolve_net(net_id), None);

        assert!(matches!(
            apply_world_update(&mut world, &mut ids, WorldUpdate::DeleteNet { net: net_id }),
            Err(ApplyError::StaleIdentity(ObjRef::Net(net))) if net == net_id
        ));

        let second = ObjId::<Net>::new(1);
        apply_world_update(&mut world, &mut ids, WorldUpdate::NewNet { net: second }).unwrap();
        assert_eq!(ids.resolve_net(second), Some(net_handle));
    }

    #[test]
    fn terrain_updates_replace_tiles_and_regions() {
        let (mut world, _, _, _) = test_world();
        let mut ids = DocumentIds::new();
        let origin = TilePos::new(0, 0);
        let region = TerrainRegion {
            origin,
            size: Vec2::new(2, 2),
            tiles: PalettedContainer::new(4, TileStateId::new(0)),
        };
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::NewTerrainRegion { region },
        )
        .unwrap();
        assert!(world.data.terrain.region_at(origin).is_some());
        assert_eq!(
            world.data.terrain.state_at(TilePos::new(1, 1)),
            Some(TileStateId::new(0))
        );

        let water = TileStateId::new(1);
        let pos = TilePos::new(1, 1);
        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::SetTiles {
                tiles: vec![TileEdit { pos, state: water }],
            },
        )
        .unwrap();
        assert_eq!(world.data.terrain.state_at(pos), Some(water));

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::SetTiles {
                    tiles: vec![TileEdit {
                        pos: TilePos::new(100, 100),
                        state: water,
                    }],
                },
            ),
            Err(ApplyError::Terrain(TerrainError::NoTerrain))
        ));
        assert_eq!(world.data.terrain.state_at(pos), Some(water));

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::SetTiles {
                    tiles: vec![TileEdit {
                        pos,
                        state: TileStateId::new(9),
                    }],
                },
            ),
            Err(ApplyError::Terrain(TerrainError::UnknownTile))
        ));

        apply_world_update(
            &mut world,
            &mut ids,
            WorldUpdate::TerrainRegionRemoved { origin },
        )
        .unwrap();
        assert!(world.data.terrain.region_at(origin).is_none());
        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::TerrainRegionRemoved { origin },
            ),
            Err(ApplyError::Terrain(TerrainError::NoTerrain))
        ));
    }

    #[test]
    fn unresolved_and_retired_identities_are_rejected() {
        let (mut world, _, _, _) = test_world();
        let mut ids = DocumentIds::new();
        let element = ObjId::<Element>::new(9);
        let line = ObjId::<Line>::new(9);
        let group = ObjId::<LineGroup>::new(9);
        let net = ObjId::<Net>::new(9);

        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::ElementName {
                    element,
                    name: text("x"),
                },
            ),
            Err(ApplyError::UnknownObject(ObjRef::Element(stale))) if stale == element
        ));
        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::LineName {
                    line,
                    name: text("x"),
                },
            ),
            Err(ApplyError::UnknownObject(ObjRef::Line(stale))) if stale == line
        ));
        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                WorldUpdate::LineGroupName {
                    group,
                    name: text("x"),
                },
            ),
            Err(ApplyError::UnknownObject(ObjRef::LineGroup(stale))) if stale == group
        ));
        assert!(matches!(
            apply_world_update(&mut world, &mut ids, WorldUpdate::DeleteNet { net }),
            Err(ApplyError::UnknownObject(ObjRef::Net(stale))) if stale == net
        ));

        let element = ObjId::<Element>::new(0);
        assert!(matches!(
            apply_world_update(
                &mut world,
                &mut ids,
                new_element(RegistryId::<ElementDef>::new(99), element),
            ),
            Err(ApplyError::World(WorldError::UnknownProto))
        ));
        assert_eq!(ids.resolve_element(element), None);
    }
}
