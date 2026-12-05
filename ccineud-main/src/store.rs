//! The save file: `GameSession` ↔ bytes.
//!
//! The byte stream is `magic | version | proto | schema | content` followed by
//! `WorldModel`, the persistent part of `RunState`, the `Binding`, the core
//! `StateBlob`, the renderer UI blob and a `u64` FNV-1a digest over everything
//! before it. Every container is written in slot/index order, so saving the
//! same state twice produces the same bytes (neither `ObjId` nor `FileId` is in
//! the file).
//!
//! Arenas keep their slot indices: an entry is written as `(slot, payload)` and
//! restored with `Slab::insert_at`, so the model's internal handles stay valid
//! and no reference table is needed. Object ids are not stored; decoding
//! assigns them in arena order from the process-wide high-water mark.

use std::collections::BTreeMap;

use ccineud_common::codec::{Decode, Encode, Reader};
use ccineud_common::proto::{self, ObjId};
use ccineud_common::registry::{
    ChunkKey, ConductorType, DiagramPos, Dims, ElementDef, GeoPos, GeoPos3, GroupId, MapSpec,
    ParamSet, Registry, StateSet, Tile, TileRect,
};
use ccineud_core::diag::Code;
use ccineud_core::world::StateBlob;
use ccineud_util::Id;

use crate::assemble::{BindingDraft, LinePart, NodeKey, PartKey, UnitKey, UnitBinding};
use crate::error::{ErrorCode, SaveError};
use crate::game::{GameWorld, RunState};
use crate::id::{self, Arena, ObjSlot, Slot};
use crate::model::{
    Bundle, BundleMember, ChunkEdit, Element, Line, Pin, Placement, PortRef, Prop, RouteNode,
    RoutePort, TileMap, WorldModel,
};
use crate::session::GameSession;

/// Magic of a save file.
pub const MAGIC: [u8; 4] = *b"CCSV";
/// Magic of a map file (the scene editor is not implemented yet).
pub const MAGIC_MAP: [u8; 4] = *b"CCMV";
/// Save format version.
pub const VERSION: u16 = 1;

const HEADER_LEN: usize = 4 + 2 + 2 + 2 + 8;
const DIGEST_LEN: usize = 8;

/// The decoded fixed header.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// Save format version.
    pub version: u16,
    /// Protocol version.
    pub proto: u16,
    /// Registry schema version.
    pub schema: u16,
    /// Content hash.
    pub content: u64,
}

/// The sections decoded from a save file, before the core world and the
/// assembly are restored.
#[derive(Debug)]
pub struct ParsedSave {
    /// World model with freshly assigned object ids.
    pub model: WorldModel,
    /// Persistent run state.
    pub run: RunState,
    /// Binding table.
    pub binding: BindingDraft,
    /// Core state blob.
    pub core: StateBlob,
    /// Renderer UI blob.
    pub ui_blob: Vec<u8>,
}

impl GameSession {
    /// Encodes the session into a save file.
    pub fn to_bytes(&self) -> Result<Vec<u8>, SaveError> {
        encode(self)
    }
}

/// Encodes one session.
pub fn encode(session: &GameSession) -> Result<Vec<u8>, SaveError> {
    let world = &session.world;
    let core = world.sim.core.export_state().map_err(|diagnostics| {
        if diagnostics.iter().any(|diag| diag.code == Code::EditsPending) {
            SaveError::new(ErrorCode::EDITS_PENDING)
        } else {
            SaveError::new(ErrorCode::CORE_INVALID)
        }
    })?;
    Ok(encode_body(
        &world.model,
        &world.run,
        &world.sim.assembly.binding,
        core.as_bytes(),
        &world.ui_blob,
        &session.registry,
    ))
}

/// Re-encodes decoded sections. Used by save corruptors and future importers.
pub fn encode_parsed(parsed: &ParsedSave, registry: &Registry) -> Vec<u8> {
    encode_body(
        &parsed.model,
        &parsed.run,
        &parsed.binding,
        parsed.core.as_bytes(),
        &parsed.ui_blob,
        registry,
    )
}

fn encode_body(
    model: &WorldModel,
    run: &RunState,
    binding: &BindingDraft,
    core: &[u8],
    ui_blob: &[u8],
    registry: &Registry,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    VERSION.encode(&mut out);
    proto::PROTO.encode(&mut out);
    registry.schema.encode(&mut out);
    registry.content.encode(&mut out);
    encode_model(model, &mut out);
    encode_run(run, &mut out);
    encode_binding(binding, &mut out);
    (core.len() as u32).encode(&mut out);
    out.extend_from_slice(core);
    (ui_blob.len() as u32).encode(&mut out);
    out.extend_from_slice(ui_blob);
    let digest = fnv1a(&out);
    digest.encode(&mut out);
    out
}

/// Reads and validates the fixed header (digest first, then magic, version,
/// protocol, schema and content).
pub fn check_header(bytes: &[u8], proto: u16, registry: &Registry) -> Result<Header, ErrorCode> {
    if bytes.len() < HEADER_LEN + DIGEST_LEN {
        return Err(ErrorCode::SAVE_CORRUPT);
    }
    let body_len = bytes.len() - DIGEST_LEN;
    let mut reader = Reader::new(&bytes[body_len..]);
    let stored = u64::decode(&mut reader).map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    if fnv1a(&bytes[..body_len]) != stored {
        return Err(ErrorCode::SAVE_CORRUPT);
    }
    let mut reader = Reader::new(bytes);
    let mut magic = [0u8; 4];
    magic.copy_from_slice(reader.take(4).map_err(|_| ErrorCode::SAVE_CORRUPT)?);
    if magic != MAGIC {
        return Err(if magic == MAGIC_MAP {
            ErrorCode::SAVE_KIND_MISMATCH
        } else {
            ErrorCode::SAVE_CORRUPT
        });
    }
    let version = reader.u16().map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    if version != VERSION {
        return Err(ErrorCode::SAVE_INCOMPATIBLE);
    }
    let file_proto = reader.u16().map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    if file_proto != proto {
        return Err(ErrorCode::SAVE_CORRUPT);
    }
    let schema = reader.u16().map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    if schema != registry.schema {
        return Err(ErrorCode::SAVE_INCOMPATIBLE);
    }
    let content = reader.u64().map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    if content != registry.content {
        return Err(ErrorCode::SAVE_INCOMPATIBLE);
    }
    Ok(Header {
        version,
        proto: file_proto,
        schema,
        content,
    })
}

/// Decodes every section of a save file, assigning object ids from `first_obj`.
pub fn decode(
    bytes: &[u8],
    proto: u16,
    registry: &Registry,
    first_obj: u64,
) -> Result<ParsedSave, ErrorCode> {
    let _header = check_header(bytes, proto, registry)?;
    let body_len = bytes.len() - DIGEST_LEN;
    let mut reader = Reader::new(&bytes[..body_len]);
    reader.take(HEADER_LEN).map_err(|_| ErrorCode::SAVE_CORRUPT)?;
    let mut next_obj = first_obj;
    let mut objects = BTreeMap::new();
    let model = decode_model(&mut reader, &mut next_obj, &mut objects)?;
    let run = decode_run(&mut reader)?;
    let binding = decode_binding(&mut reader)?;
    let core_len = reader.u32().map_err(|_| ErrorCode::SAVE_CORRUPT)? as usize;
    let core = StateBlob::from_bytes(
        reader
            .take(core_len)
            .map_err(|_| ErrorCode::SAVE_CORRUPT)?
            .to_vec(),
    );
    let ui_len = reader.u32().map_err(|_| ErrorCode::SAVE_CORRUPT)? as usize;
    let ui_blob = reader
        .take(ui_len)
        .map_err(|_| ErrorCode::SAVE_CORRUPT)?
        .to_vec();
    if !reader.is_empty() {
        return Err(ErrorCode::SAVE_CORRUPT);
    }
    Ok(ParsedSave {
        model,
        run,
        binding,
        core,
        ui_blob,
    })
}

/// Restores the core world and the assembly and builds the state root.
pub fn finish(parsed: ParsedSave, registry: &Registry) -> Result<GameWorld, ErrorCode> {
    let ParsedSave {
        model,
        run,
        binding,
        core,
        ui_blob,
    } = parsed;
    let core = ccineud_core::world::World::restore(core)
        .map_err(|_| ErrorCode::CORE_RESTORE_FAILED)?;
    GameWorld::restore(model, registry, run, core, binding, ui_blob)
}

/// Recomputes the trailing digest of a save file.
///
/// Test corruptors use it to reach the layers behind the digest check.
pub fn reseal(bytes: &mut [u8]) {
    if bytes.len() < DIGEST_LEN {
        return;
    }
    let body_len = bytes.len() - DIGEST_LEN;
    let digest = fnv1a(&bytes[..body_len]);
    bytes[body_len..].copy_from_slice(&digest.to_le_bytes());
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---- world model ----

fn encode_model(model: &WorldModel, out: &mut Vec<u8>) {
    model.seed.encode(out);
    model.map.map.encode(out);
    (model.map.edits.len() as u32).encode(out);
    for (key, edit) in &model.map.edits {
        key.encode(out);
        (edit.tiles.len() as u32).encode(out);
        for (index, tile) in &edit.tiles {
            index.encode(out);
            tile.encode(out);
        }
    }
    model.map.edit_epoch.encode(out);
    model.version.encode(out);
    encode_arena(&model.elements, out, |element, out| encode_element(element, out));
    encode_arena(&model.lines, out, |line, out| encode_line(line, out));
    encode_arena(&model.props, out, |prop, out| encode_prop(prop, out));
    encode_arena(&model.pins, out, |pin, out| encode_pin(pin, out));
    encode_arena(&model.bundles, out, |bundle, out| encode_bundle(bundle, out));
}

fn encode_arena<T>(arena: &Arena<T>, out: &mut Vec<u8>, mut encode: impl FnMut(&T, &mut Vec<u8>)) {
    (arena.len() as u32).encode(out);
    for (index, slot) in arena.iter() {
        index.encode(out);
        encode(&slot.value, out);
    }
}

fn decode_model(
    reader: &mut Reader<'_>,
    next_obj: &mut u64,
    objects: &mut BTreeMap<ObjId, ObjSlot>,
) -> Result<WorldModel, ErrorCode> {
    let seed = reader.u64().map_err(corrupt)?;
    let spec = MapSpec::decode(reader).map_err(corrupt)?;
    let edit_count = bounded_count(reader)?;
    let mut edits = BTreeMap::new();
    for _ in 0..edit_count {
        let key = ChunkKey::decode(reader).map_err(corrupt)?;
        let tile_count = bounded_count(reader)?;
        let mut tiles = BTreeMap::new();
        for _ in 0..tile_count {
            let index = reader.u32().map_err(corrupt)?;
            let tile = Id::<Tile>::decode(reader).map_err(corrupt)?;
            tiles.insert(index, tile);
        }
        edits.insert(key, ChunkEdit { tiles });
    }
    let edit_epoch = reader.u64().map_err(corrupt)?;
    let version = reader.u64().map_err(corrupt)?;
    let elements = decode_arena(reader, next_obj, objects, |handle| {
        ObjSlot::Element(handle)
    }, decode_element)?;
    let lines = decode_arena(reader, next_obj, objects, ObjSlot::Line, decode_line)?;
    let props = decode_arena(reader, next_obj, objects, ObjSlot::Prop, decode_prop)?;
    let pins = decode_arena(reader, next_obj, objects, ObjSlot::Pin, decode_pin)?;
    let bundles = decode_arena(reader, next_obj, objects, ObjSlot::Bundle, decode_bundle)?;
    let mut model = WorldModel::new(seed, spec.clone());
    model.map = TileMap {
        map: spec,
        edits,
        edit_epoch,
    };
    model.version = version;
    model.elements = elements;
    model.lines = lines;
    model.props = props;
    model.pins = pins;
    model.bundles = bundles;
    model.next_obj = *next_obj;
    model.objects = std::mem::take(objects);
    Ok(model)
}

fn decode_arena<T>(
    reader: &mut Reader<'_>,
    next_obj: &mut u64,
    objects: &mut BTreeMap<ObjId, ObjSlot>,
    to_slot: fn(Id<T>) -> ObjSlot,
    decode: impl Fn(&mut Reader<'_>) -> Result<T, ErrorCode>,
) -> Result<Arena<T>, ErrorCode> {
    let count = bounded_count(reader)?;
    let mut items: Vec<(u32, T)> = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let index = reader.u32().map_err(corrupt)?;
        let value = decode(reader)?;
        items.push((index, value));
    }
    let mut arena: Arena<T> = Arena::new();
    for (index, value) in items {
        arena.reserve_slots(index);
        let obj = id::alloc_obj(next_obj)?;
        arena
            .insert_at(index, Slot { obj, value })
            .map_err(|_| ErrorCode::SAVE_CORRUPT)?;
        objects.insert(obj, to_slot(Id::new(index)));
    }
    Ok(arena)
}

fn encode_element(element: &Element, out: &mut Vec<u8>) {
    element.def.encode(out);
    element.preset.encode(out);
    element.name.encode(out);
    element.dims.encode(out);
    encode_placement(&element.placement, out);
    element.params.encode(out);
    element.states.encode(out);
    element.ports.encode(out);
    element.taps.encode(out);
    (element.route_ports.len() as u32).encode(out);
    for port in &element.route_ports {
        encode_route_port(port, out);
    }
    element.group.encode(out);
    element.bundle.encode(out);
}

fn decode_element(reader: &mut Reader<'_>) -> Result<Element, ErrorCode> {
    let def = Id::<ElementDef>::decode(reader).map_err(corrupt)?;
    let preset = reader.u16().map_err(corrupt)?;
    let name = String::decode(reader).map_err(corrupt)?;
    let dims = Dims::decode(reader).map_err(corrupt)?;
    let placement = decode_placement(reader)?;
    let params = ParamSet::decode(reader).map_err(corrupt)?;
    let states = StateSet::decode(reader).map_err(corrupt)?;
    let ports = Vec::<Id<Pin>>::decode(reader).map_err(corrupt)?;
    let taps = Vec::<Id<Pin>>::decode(reader).map_err(corrupt)?;
    let route_count = bounded_count(reader)?;
    let mut route_ports = Vec::with_capacity(route_count.min(1 << 16));
    for _ in 0..route_count {
        route_ports.push(decode_route_port(reader)?);
    }
    let group = Option::<GroupId>::decode(reader).map_err(corrupt)?;
    let bundle = Option::<Id<Bundle>>::decode(reader).map_err(corrupt)?;
    Ok(Element {
        def,
        preset,
        name,
        dims,
        placement,
        params,
        states,
        ports,
        taps,
        route_ports,
        group,
        bundle,
    })
}

fn encode_placement(placement: &Placement, out: &mut Vec<u8>) {
    placement.diagram.encode(out);
    placement.map.encode(out);
}

fn decode_placement(reader: &mut Reader<'_>) -> Result<Placement, ErrorCode> {
    let diagram = Option::<(DiagramPos, u8)>::decode(reader).map_err(corrupt)?;
    let map = <(TileRect, u8)>::decode(reader).map_err(corrupt)?;
    Ok(Placement { diagram, map })
}

fn encode_route_port(port: &RoutePort, out: &mut Vec<u8>) {
    port.pos.encode(out);
    port.height.encode(out);
}

fn decode_route_port(reader: &mut Reader<'_>) -> Result<RoutePort, ErrorCode> {
    let pos = GeoPos::decode(reader).map_err(corrupt)?;
    let height = reader.f32().map_err(corrupt)?;
    Ok(RoutePort { pos, height })
}

fn encode_line(line: &Line, out: &mut Vec<u8>) {
    line.def.encode(out);
    line.name.encode(out);
    line.a.encode(out);
    line.b.encode(out);
    line.conductor.encode(out);
    (line.route.len() as u32).encode(out);
    for node in &line.route {
        encode_route_node(node, out);
    }
    line.params.encode(out);
    line.bundle.encode(out);
    line.length_km.encode(out);
}

fn decode_line(reader: &mut Reader<'_>) -> Result<Line, ErrorCode> {
    let def = Id::<ElementDef>::decode(reader).map_err(corrupt)?;
    let name = String::decode(reader).map_err(corrupt)?;
    let a = Id::<Pin>::decode(reader).map_err(corrupt)?;
    let b = Id::<Pin>::decode(reader).map_err(corrupt)?;
    let conductor = ConductorType::decode(reader).map_err(corrupt)?;
    let count = bounded_count(reader)?;
    let mut route = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        route.push(decode_route_node(reader)?);
    }
    let params = ParamSet::decode(reader).map_err(corrupt)?;
    let bundle = Option::<Id<Bundle>>::decode(reader).map_err(corrupt)?;
    let length_km = reader.f64().map_err(corrupt)?;
    Ok(Line {
        def,
        name,
        a,
        b,
        conductor,
        route,
        params,
        bundle,
        length_km,
    })
}

fn encode_route_node(node: &RouteNode, out: &mut Vec<u8>) {
    match node {
        RouteNode::Waypoint(pos) => {
            out.push(0);
            pos.encode(out);
        }
        RouteNode::Tower { tower, route_port } => {
            out.push(1);
            tower.encode(out);
            route_port.encode(out);
        }
    }
}

fn decode_route_node(reader: &mut Reader<'_>) -> Result<RouteNode, ErrorCode> {
    match reader.tag().map_err(corrupt)? {
        0 => Ok(RouteNode::Waypoint(GeoPos::decode(reader).map_err(corrupt)?)),
        1 => Ok(RouteNode::Tower {
            tower: Id::<Element>::decode(reader).map_err(corrupt)?,
            route_port: reader.u32().map_err(corrupt)?,
        }),
        _ => Err(ErrorCode::SAVE_CORRUPT),
    }
}

fn encode_prop(prop: &Prop, out: &mut Vec<u8>) {
    prop.def.encode(out);
    prop.name.encode(out);
    prop.placement.encode(out);
    prop.params.encode(out);
}

fn decode_prop(reader: &mut Reader<'_>) -> Result<Prop, ErrorCode> {
    Ok(Prop {
        def: Id::<ElementDef>::decode(reader).map_err(corrupt)?,
        name: String::decode(reader).map_err(corrupt)?,
        placement: <(TileRect, u8)>::decode(reader).map_err(corrupt)?,
        params: ParamSet::decode(reader).map_err(corrupt)?,
    })
}

fn encode_pin(pin: &Pin, out: &mut Vec<u8>) {
    pin.owner.encode(out);
    encode_port_ref(pin.at, out);
    pin.frame.encode(out);
    pin.map.encode(out);
    pin.label.encode(out);
}

fn decode_pin(reader: &mut Reader<'_>) -> Result<Pin, ErrorCode> {
    Ok(Pin {
        owner: Id::<Element>::decode(reader).map_err(corrupt)?,
        at: decode_port_ref(reader)?,
        frame: DiagramPos::decode(reader).map_err(corrupt)?,
        map: Option::<GeoPos3>::decode(reader).map_err(corrupt)?,
        label: String::decode(reader).map_err(corrupt)?,
    })
}

fn encode_port_ref(at: PortRef, out: &mut Vec<u8>) {
    match at {
        PortRef::Port(index) => {
            out.push(0);
            index.encode(out);
        }
        PortRef::TapNet(net) => {
            out.push(1);
            net.encode(out);
        }
    }
}

fn decode_port_ref(reader: &mut Reader<'_>) -> Result<PortRef, ErrorCode> {
    match reader.tag().map_err(corrupt)? {
        0 => Ok(PortRef::Port(reader.u16().map_err(corrupt)?)),
        1 => Ok(PortRef::TapNet(reader.u16().map_err(corrupt)?)),
        _ => Err(ErrorCode::SAVE_CORRUPT),
    }
}

fn encode_bundle(bundle: &Bundle, out: &mut Vec<u8>) {
    bundle.label.encode(out);
    bundle.expanded.encode(out);
    (bundle.members.len() as u32).encode(out);
    for member in &bundle.members {
        match member {
            BundleMember::Element(handle) => {
                out.push(0);
                handle.encode(out);
            }
            BundleMember::Line(handle) => {
                out.push(1);
                handle.encode(out);
            }
            BundleMember::Pin(handle) => {
                out.push(2);
                handle.encode(out);
            }
        }
    }
}

fn decode_bundle(reader: &mut Reader<'_>) -> Result<Bundle, ErrorCode> {
    let label = String::decode(reader).map_err(corrupt)?;
    let expanded = reader.bool().map_err(corrupt)?;
    let count = bounded_count(reader)?;
    let mut members = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        members.push(match reader.tag().map_err(corrupt)? {
            0 => BundleMember::Element(Id::<Element>::decode(reader).map_err(corrupt)?),
            1 => BundleMember::Line(Id::<Line>::decode(reader).map_err(corrupt)?),
            2 => BundleMember::Pin(Id::<Pin>::decode(reader).map_err(corrupt)?),
            _ => return Err(ErrorCode::SAVE_CORRUPT),
        });
    }
    Ok(Bundle {
        label,
        expanded,
        members,
    })
}

// ---- run state ----

fn encode_run(run: &RunState, out: &mut Vec<u8>) {
    run.start_of_day.encode(out);
    run.sim_time.encode(out);
    run.speed.encode(out);
    run.paused.encode(out);
    run.load_level.encode(out);
    run.objectives.encode(out);
}

fn decode_run(reader: &mut Reader<'_>) -> Result<RunState, ErrorCode> {
    let start_of_day = reader.f64().map_err(corrupt)?;
    let sim_time = reader.f64().map_err(corrupt)?;
    let speed = reader.u16().map_err(corrupt)?;
    let paused = reader.bool().map_err(corrupt)?;
    let load_level = reader.f32().map_err(corrupt)?;
    let objectives = Vec::<u16>::decode(reader).map_err(corrupt)?;
    Ok(RunState {
        start_of_day,
        sim_time,
        speed,
        paused,
        load_level,
        objectives,
        ..RunState::default()
    })
}

// ---- binding ----

fn encode_binding(binding: &BindingDraft, out: &mut Vec<u8>) {
    binding.world_version.encode(out);
    binding.earth.encode(out);
    binding.ground.encode(out);
    (binding.units.len() as u32).encode(out);
    for unit in &binding.units {
        encode_unit(&unit.unit, out);
        (unit.nodes.len() as u32).encode(out);
        for (key, node) in &unit.nodes {
            let NodeKey::ElementDefNet { element, net } = key;
            element.encode(out);
            net.encode(out);
            node.index().encode(out);
        }
        (unit.parts.len() as u32).encode(out);
        for (key, part) in &unit.parts {
            match key {
                PartKey::Prim {
                    element,
                    prim,
                    sub,
                } => {
                    out.push(0);
                    element.encode(out);
                    prim.encode(out);
                    sub.encode(out);
                }
                PartKey::LineGroupPart { group, part } => {
                    out.push(1);
                    group.encode(out);
                    encode_line_part(*part, out);
                }
            }
            part.index().encode(out);
        }
    }
}

fn decode_binding(reader: &mut Reader<'_>) -> Result<BindingDraft, ErrorCode> {
    let world_version = reader.u64().map_err(corrupt)?;
    let earth = reader.u32().map_err(corrupt)?;
    let ground = reader.u32().map_err(corrupt)?;
    let count = bounded_count(reader)?;
    let mut units = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let unit = decode_unit(reader)?;
        let node_count = bounded_count(reader)?;
        let mut nodes = Vec::with_capacity(node_count.min(1 << 16));
        for _ in 0..node_count {
            nodes.push((
                NodeKey::ElementDefNet {
                    element: Id::<Element>::decode(reader).map_err(corrupt)?,
                    net: reader.u16().map_err(corrupt)?,
                },
                ccineud_core::ids::NodeId::new(reader.u32().map_err(corrupt)?),
            ));
        }
        let part_count = bounded_count(reader)?;
        let mut parts = Vec::with_capacity(part_count.min(1 << 16));
        for _ in 0..part_count {
            let key = match reader.tag().map_err(corrupt)? {
                0 => PartKey::Prim {
                    element: Id::<Element>::decode(reader).map_err(corrupt)?,
                    prim: reader.u16().map_err(corrupt)?,
                    sub: reader.u16().map_err(corrupt)?,
                },
                1 => PartKey::LineGroupPart {
                    group: Id::<Line>::decode(reader).map_err(corrupt)?,
                    part: decode_line_part(reader)?,
                },
                _ => return Err(ErrorCode::SAVE_CORRUPT),
            };
            let handle = ccineud_core::ids::ElementId::new(reader.u32().map_err(corrupt)?);
            parts.push((key, handle));
        }
        units.push(UnitBinding { unit, nodes, parts });
    }
    Ok(BindingDraft {
        world_version,
        earth,
        ground,
        units,
    })
}

fn encode_unit(unit: &UnitKey, out: &mut Vec<u8>) {
    match unit {
        UnitKey::Element(handle) => {
            out.push(0);
            handle.encode(out);
        }
        UnitKey::LineGroup(handle) => {
            out.push(1);
            handle.encode(out);
        }
    }
}

fn decode_unit(reader: &mut Reader<'_>) -> Result<UnitKey, ErrorCode> {
    match reader.tag().map_err(corrupt)? {
        0 => Ok(UnitKey::Element(Id::<Element>::decode(reader).map_err(corrupt)?)),
        1 => Ok(UnitKey::LineGroup(Id::<Line>::decode(reader).map_err(corrupt)?)),
        _ => Err(ErrorCode::SAVE_CORRUPT),
    }
}

fn encode_line_part(part: LinePart, out: &mut Vec<u8>) {
    match part {
        LinePart::Series => out.push(0),
        LinePart::CapFrom => out.push(1),
        LinePart::CapTo => out.push(2),
        LinePart::Resistor(index) => {
            out.push(3);
            index.encode(out);
        }
    }
}

fn decode_line_part(reader: &mut Reader<'_>) -> Result<LinePart, ErrorCode> {
    match reader.tag().map_err(corrupt)? {
        0 => Ok(LinePart::Series),
        1 => Ok(LinePart::CapFrom),
        2 => Ok(LinePart::CapTo),
        3 => Ok(LinePart::Resistor(reader.u16().map_err(corrupt)?)),
        _ => Err(ErrorCode::SAVE_CORRUPT),
    }
}

// ---- helpers ----

fn corrupt(_: ccineud_common::codec::DecodeError) -> ErrorCode {
    ErrorCode::SAVE_CORRUPT
}

fn bounded_count(reader: &mut Reader<'_>) -> Result<usize, ErrorCode> {
    let count = reader.u32().map_err(corrupt)? as usize;
    // Every list entry is at least one byte, so a count beyond the remaining
    // input is corrupt and must not drive a huge allocation.
    if count > reader.remaining() {
        return Err(ErrorCode::SAVE_CORRUPT);
    }
    Ok(count)
}
