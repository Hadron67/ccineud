//! Phased construction of a document.
//!
//! New files and opened files are built over several ticks so a large world
//! does not stall one tick: each tick advances one bounded piece of work and
//! reports progress. The construction output lives in the job until the last
//! phase succeeds; a failed or cancelled job never leaves half a session behind.
//!
//! This milestone implements the new-file path (generate the world, apply the
//! startup scene, assemble the netlist). The open-file path needs the binary
//! save decoder and joins in the save milestone.

use std::collections::BTreeMap;

use ccineud_common::proto::{BusyPhase, ErrorCode};
use ccineud_common::registry::{
    mapgen, MapPreset, Registry, SceneConnect, SceneLocalId, SceneObject, ScenePlacement,
    SceneRoute, StartupPlan,
};
use ccineud_util::Id;

use crate::assemble::AssembleError;
use crate::game::{default_core_config, GameWorld, RunState};
use crate::model::create::{self, ElementSpec, LineSpec, PropSpec};
use crate::model::{Placement, RouteNode, WorldModel};

/// The work of one loading document.
#[derive(Debug)]
enum Work {
    /// An existing save whose bytes were read from storage.
    OpenFile {
        /// Raw file bytes, once the read completed.
        bytes: Option<Vec<u8>>,
        /// Decoded sections, kept between phases.
        parsed: Option<Box<crate::store::ParsedSave>>,
        /// Restored world, kept between phases.
        world: Option<Box<GameWorld>>,
    },
    /// A new, unnamed save.
    NewFile {
        /// Scene preset.
        map: Id<MapPreset>,
        /// World seed.
        seed: u64,
        /// Session configuration template.
        config: Box<ccineud_core::config::Config>,
        /// Initial run state (load level, start of day).
        run: Box<RunState>,
        /// Generated model, kept between phases.
        model: Option<Box<WorldModel>>,
        /// Assembled world, kept between phases.
        world: Option<Box<GameWorld>>,
    },
}

/// A document under construction.
#[derive(Debug)]
pub struct LoadingJob {
    /// Current phase.
    pub phase: BusyPhase,
    /// Progress in `0..=1`, non-decreasing.
    pub progress: f32,
    /// The file request that created the document, answered on completion.
    pub request: Option<(u32, ccineud_common::proto::FileOp)>,
    work: Work,
}

/// What one construction step produced.
#[derive(Debug)]
pub enum LoadingStep {
    /// The phase advanced; the caller emits `Busy`.
    Working,
    /// The document is built.
    Done(Box<GameWorld>),
    /// Construction failed; the caller closes the tab and reports the error.
    Failed(ErrorCode),
}

impl LoadingJob {
    /// Starts building a new save from a scene preset.
    pub fn new_file(
        map: Id<MapPreset>,
        seed: u64,
        config: ccineud_core::config::Config,
        run: RunState,
        request: Option<(u32, ccineud_common::proto::FileOp)>,
        registry: &Registry,
    ) -> Result<LoadingJob, ErrorCode> {
        let preset = registry
            .map_preset(map)
            .ok_or(ErrorCode::UNKNOWN_MAP_PRESET)?;
        if preset.map.index() as usize >= registry.map_specs.len() {
            return Err(ErrorCode::UNKNOWN_MAP_PRESET);
        }
        Ok(LoadingJob {
            phase: BusyPhase::GenerateWorld,
            progress: 0.0,
            request,
            work: Work::NewFile {
                map,
                seed,
                config: Box::new(config),
                run: Box::new(run),
                model: None,
                world: None,
            },
        })
    }

    /// Starts opening an existing save; [`provide_bytes`](Self::provide_bytes)
    /// hands over the bytes once the storage read completed.
    pub fn open_file(request: Option<(u32, ccineud_common::proto::FileOp)>) -> LoadingJob {
        LoadingJob {
            phase: BusyPhase::GenerateWorld,
            progress: 0.0,
            request,
            work: Work::OpenFile {
                bytes: None,
                parsed: None,
                world: None,
            },
        }
    }

    /// Hands the decoded file bytes to an open job.
    pub fn provide_bytes(&mut self, bytes: Vec<u8>) {
        if let Work::OpenFile { bytes: slot, .. } = &mut self.work {
            *slot = Some(bytes);
        }
    }

    /// Whether the job already has its file bytes.
    pub fn has_bytes(&self) -> bool {
        match &self.work {
            Work::OpenFile { bytes, .. } => bytes.is_some(),
            Work::NewFile { .. } => true,
        }
    }

    /// The object-id high-water mark this job has consumed so far, if its
    /// generated world exists.
    pub fn high_water(&self) -> Option<u64> {
        match &self.work {
            Work::OpenFile { parsed, world, .. } => world
                .as_ref()
                .map(|world| world.model.next_obj)
                .or_else(|| parsed.as_ref().map(|parsed| parsed.model.next_obj)),
            Work::NewFile { model, world, .. } => world
                .as_ref()
                .map(|world| world.model.next_obj)
                .or_else(|| model.as_ref().map(|model| model.next_obj)),
        }
    }

    /// Advances one bounded piece of work. `next_obj` is the process-wide
    /// object-id high-water mark the generated world must continue from.
    pub fn step(&mut self, registry: &Registry, next_obj: u64) -> LoadingStep {
        match &mut self.work {
            Work::OpenFile {
                bytes,
                parsed,
                world,
            } => match self.phase {
                BusyPhase::GenerateWorld => {
                    let raw = match bytes.take() {
                        Some(raw) => raw,
                        None => return LoadingStep::Working,
                    };
                    match crate::store::decode(
                        &raw,
                        ccineud_common::proto::PROTO,
                        registry,
                        next_obj,
                    ) {
                        Ok(decoded) => {
                            *parsed = Some(Box::new(decoded));
                            self.phase = BusyPhase::Assemble;
                            self.progress = 0.5;
                            LoadingStep::Working
                        }
                        Err(code) => LoadingStep::Failed(code),
                    }
                }
                BusyPhase::Assemble => {
                    let decoded = match parsed.take() {
                        Some(decoded) => *decoded,
                        None => return LoadingStep::Failed(ErrorCode::BAD_REQUEST),
                    };
                    match crate::store::finish(decoded, registry) {
                        Ok(built) => {
                            *world = Some(Box::new(built));
                            self.phase = BusyPhase::Load;
                            self.progress = 0.9;
                            LoadingStep::Working
                        }
                        Err(code) => LoadingStep::Failed(code),
                    }
                }
                BusyPhase::Load => match world.take() {
                    Some(built) => {
                        self.progress = 1.0;
                        LoadingStep::Done(built)
                    }
                    None => LoadingStep::Failed(ErrorCode::BAD_REQUEST),
                },
            },
            Work::NewFile {
                map,
                seed,
                config,
                run,
                model,
                world,
            } => match self.phase {
                BusyPhase::GenerateWorld => {
                    let generated = match generate_world(*map, *seed, next_obj, registry) {
                        Ok(generated) => generated,
                        Err(code) => return LoadingStep::Failed(code),
                    };
                    *model = Some(Box::new(generated));
                    self.phase = BusyPhase::Assemble;
                    self.progress = 0.5;
                    LoadingStep::Working
                }
                BusyPhase::Assemble => {
                    let generated = match model.take() {
                        Some(generated) => *generated,
                        None => return LoadingStep::Failed(ErrorCode::BAD_REQUEST),
                    };
                    match GameWorld::new(generated, registry, (**config).clone(), (**run).clone()) {
                        Ok(built) => {
                            *world = Some(Box::new(built));
                            self.phase = BusyPhase::Load;
                            self.progress = 0.9;
                            LoadingStep::Working
                        }
                        Err(AssembleError::Code(code)) => LoadingStep::Failed(code),
                        Err(AssembleError::Core(_)) => LoadingStep::Failed(ErrorCode::CORE_INVALID),
                    }
                }
                BusyPhase::Load => match world.take() {
                    Some(built) => {
                        self.progress = 1.0;
                        LoadingStep::Done(built)
                    }
                    None => LoadingStep::Failed(ErrorCode::BAD_REQUEST),
                },
            },
        }
    }
}

/// The configuration a new document starts with.
pub fn new_file_config() -> ccineud_core::config::Config {
    default_core_config()
}

fn generate_world(
    map: Id<MapPreset>,
    seed: u64,
    first_obj: u64,
    registry: &Registry,
) -> Result<WorldModel, ErrorCode> {
    let preset = registry
        .map_preset(map)
        .ok_or(ErrorCode::UNKNOWN_MAP_PRESET)?;
    let spec = registry
        .map_spec(preset.map)
        .ok_or(ErrorCode::UNKNOWN_MAP_PRESET)?
        .clone();
    let mut model = WorldModel::new(seed, spec);
    // Object ids are process-wide: this document continues from the high-water
    // mark the game hands in.
    model.next_obj = first_obj;
    let plan = mapgen::build_startup_scene(map, seed, registry);
    apply_startup_scene(&mut model, registry, &plan)?;
    model.bump_version();
    Ok(model)
}

/// Applies an authored startup plan to a fresh model.
///
/// The order is fixed: fixture placements first, then the programmatic
/// placements, then the fixture connections, so exact grids claim their plot
/// before the town rules scan and every pin exists before a line is drawn.
pub fn apply_startup_scene(
    model: &mut WorldModel,
    registry: &Registry,
    plan: &StartupPlan,
) -> Result<(), ErrorCode> {
    let mut local: BTreeMap<SceneLocalId, Id<crate::model::Element>> = BTreeMap::new();
    for object in &plan.fixture_places {
        let def = registry
            .element_def(object.def)
            .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
        match def.role {
            ccineud_common::registry::Role::Element => {
                let handle = create::place_element(model, registry, element_spec(object))?;
                local.insert(object.id, handle);
            }
            ccineud_common::registry::Role::Prop => {
                create::place_prop(model, registry, prop_spec(object))?;
            }
            ccineud_common::registry::Role::Line => {
                return Err(ErrorCode::ROLE_MISMATCH);
            }
        }
    }
    for placement in &plan.rule_placements {
        let def = registry
            .element_def(placement.def)
            .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
        match def.role {
            ccineud_common::registry::Role::Element => {
                create::place_element(model, registry, placement_spec(placement))?;
            }
            ccineud_common::registry::Role::Prop => {
                create::place_prop(
                    model,
                    registry,
                    PropSpec {
                        def: placement.def,
                        name: String::new(),
                        placement: placement.map,
                        params: placement.params.clone(),
                    },
                )?;
            }
            ccineud_common::registry::Role::Line => return Err(ErrorCode::ROLE_MISMATCH),
        }
    }
    for connect in &plan.fixture_connects {
        apply_connect(model, registry, connect, &local)?;
    }
    Ok(())
}

fn element_spec(object: &SceneObject) -> ElementSpec {
    ElementSpec {
        def: object.def,
        preset: object.preset,
        name: String::new(),
        dims: object.dims.clone(),
        params: object.params.clone(),
        states: object.states.clone(),
        placement: Placement {
            diagram: object.diagram,
            map: object.map,
        },
        group: object.group,
    }
}

fn prop_spec(object: &SceneObject) -> PropSpec {
    PropSpec {
        def: object.def,
        name: String::new(),
        placement: object.map,
        params: object.params.clone(),
    }
}

fn placement_spec(placement: &ScenePlacement) -> ElementSpec {
    ElementSpec {
        def: placement.def,
        preset: placement.preset,
        name: String::new(),
        dims: placement.dims.clone(),
        params: placement.params.clone(),
        states: placement.states.clone(),
        placement: Placement {
            diagram: placement.diagram,
            map: placement.map,
        },
        group: None,
    }
}

fn apply_connect(
    model: &mut WorldModel,
    registry: &Registry,
    connect: &SceneConnect,
    local: &BTreeMap<SceneLocalId, Id<crate::model::Element>>,
) -> Result<(), ErrorCode> {
    let a = endpoint_pin(model, local, connect.a.obj, connect.a.port)?;
    let b = endpoint_pin(model, local, connect.b.obj, connect.b.port)?;
    let mut route = Vec::with_capacity(connect.route.len());
    for node in &connect.route {
        match node {
            SceneRoute::Waypoint(pos) => route.push(RouteNode::Waypoint(*pos)),
            SceneRoute::Tower { obj, route_port } => {
                let tower = *local.get(obj).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
                route.push(RouteNode::Tower {
                    tower,
                    route_port: u32::from(*route_port),
                });
            }
        }
    }
    create::draw_line(
        model,
        registry,
        LineSpec {
            def: connect.line,
            name: String::new(),
            a,
            b,
            conductor: connect.conductor,
            route,
            params: connect.params.clone(),
        },
    )?;
    Ok(())
}

fn endpoint_pin(
    model: &WorldModel,
    local: &BTreeMap<SceneLocalId, Id<crate::model::Element>>,
    obj: SceneLocalId,
    port: u16,
) -> Result<Id<crate::model::Pin>, ErrorCode> {
    let element = *local.get(&obj).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
    let element = model.element(element).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
    element
        .ports
        .get(port as usize)
        .copied()
        .ok_or(ErrorCode::UNKNOWN_OBJECT)
}
