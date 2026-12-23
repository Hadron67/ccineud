//! Screen-space hit testing of both views.
//!
//! The map tests projected element bounds, ports and line segments; the
//! single-line view tests `SymbolVariant::bounds` and segment distance.
//! Selection, box selection and snap targets all go through this module. Hit
//! testing always uses the same camera matrix as drawing and must run after
//! layout of the viewport.
//!
//! Hit order is fixed: external ports, then element bodies, then lines, then
//! terrain. Ports win at any zoom because their pass runs first and uses a
//! screen-space radius. Element bodies use the projected bounding-box rectangle
//! of the transformed model (map) or of the selected symbol variant
//! (single-line view); lines use the distance from the pointer to their
//! projected screen segments; the map reports the terrain tile under the
//! pointer when that position has a tile. Every missing resource, anchor or
//! projection is skipped, so a hit test never panics.

use ccineud_common::math::Vec3;
use ccineud_common::registry::element::ElementPort;
use ccineud_common::world::geometry::{element_port_anchor, line_route, world_to_tile};
use ccineud_common::world::ElementPortRef;
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use crate::gfx::Mat4;
use crate::resources::Resources;
use crate::schematic::geometry::{
    element_symbol, schematic_port_anchor, transform_schematic, visible_port_index,
};
use crate::view::line_curve::overhead_curve;
use crate::view::{
    ground_under, grow_rect, project, rect_is_finite, transform_world_point, valid_pane,
    view_projection, Hit, ViewDocument, ViewKind, ViewState,
};

/// Screen-space radius of an external port hit, in logical pixels.
const PORT_HIT_RADIUS: f32 = 7.0;
/// Screen-space distance of a line hit, in logical pixels.
const LINE_HIT_DISTANCE: f32 = 6.0;
/// Half extent of the fallback hit box of an object without art, in logical
/// pixels.
const FALLBACK_HALF_EXTENT: f32 = 12.0;

/// Object under the pointer, if any.
///
/// `viewport` is the pane rectangle the view is drawn in; a degenerate pane has
/// no hit. The projection is built once with [`view_projection`] and shared by
/// every projection and unprojection of this call, so hit testing agrees with
/// drawing. The single-line view never reports terrain.
pub(crate) fn pick(
    view: &ViewState,
    viewport: Rect,
    document: ViewDocument<'_>,
    resources: &Resources,
    pos: Vec2<f32>,
) -> Option<Hit> {
    if !valid_pane(viewport) {
        return None;
    }
    let projection = view_projection(view, viewport, document, resources);
    match view.kind {
        ViewKind::Map => pick_map(&projection, viewport, document, resources, pos),
        ViewKind::Schematic => pick_schematic(&projection, viewport, document, resources, pos),
    }
}

/// Hit test of the map view through an already built projection.
///
/// Ports are tested for every element before any body, so a port wins even when
/// the pointer is inside the element rectangle. Lines are tested after the
/// bodies, in slab order; the first line within [`LINE_HIT_DISTANCE`] wins.
/// Terrain is the last resort and only reports a tile that exists.
fn pick_map(
    projection: &Mat4,
    viewport: Rect,
    document: ViewDocument<'_>,
    resources: &Resources,
    pos: Vec2<f32>,
) -> Option<Hit> {
    let world = document.world;
    for (index, element) in world.data.elements.iter() {
        let Some(definition) = world.behavior_pack().element_def.get(element.proto) else {
            continue;
        };
        for port_index in 0..definition.ports.len() {
            let Ok(port_index) = u16::try_from(port_index) else {
                continue;
            };
            let port = ElementPortRef {
                element: Id::new(index),
                port: ElementPort::new(port_index),
            };
            // A missing model anchor falls back to the element origin, which
            // keeps the port pickable instead of making the element unusable.
            let position = element_port_anchor(world, document.bindings, resources.pack(), port)
                .map(|anchor| anchor.pos)
                .unwrap_or(element.transform.pos);
            let Some(screen) = project(projection, viewport, position) else {
                continue;
            };
            if (screen - pos).length() <= PORT_HIT_RADIUS {
                return Some(Hit::ElementPort(port));
            }
        }
    }

    for (index, element) in world.data.elements.iter() {
        let rect = document
            .bindings
            .element(element.proto)
            .filter(|binding| binding.model_error.is_none())
            .and_then(|binding| binding.model)
            .and_then(|id| resources.model_at(id))
            .map_or_else(
                || fallback_box(projection, viewport, element.transform.pos),
                |model| {
                    let mut rect = Rect::EMPTY;
                    for corner in 0..8 {
                        let x = if corner & 1 == 0 {
                            model.bounds.lower.x
                        } else {
                            model.bounds.upper.x
                        };
                        let y = if corner & 2 == 0 {
                            model.bounds.lower.y
                        } else {
                            model.bounds.upper.y
                        };
                        let z = if corner & 4 == 0 {
                            model.bounds.lower.z
                        } else {
                            model.bounds.upper.z
                        };
                        let point = transform_world_point(element.transform, Vec3::new(x, y, z));
                        if let Some(screen) = project(projection, viewport, point) {
                            grow_rect(&mut rect, screen);
                        }
                    }
                    rect_is_finite(rect).then_some(rect)
                },
            );
        if rect.is_some_and(|rect| rect.contains(pos)) {
            return Some(Hit::Element(Id::new(index)));
        }
    }

    for (index, _) in world.data.lines.iter() {
        let line = Id::new(index);
        let Some(route) = line_route(world, document.bindings, resources.pack(), line) else {
            continue;
        };
        let curve = overhead_curve(&route);
        for pair in curve.windows(2) {
            if segment_hit(projection, viewport, pos, pair[0], pair[1]) {
                return Some(Hit::Line(line));
            }
        }
    }

    let ground = ground_under(projection, viewport, pos)?;
    let tile = world_to_tile(&world.data.terrain, Vec2::new(ground.x, ground.y));
    world
        .data
        .terrain
        .state_at(tile)
        .map(|_| Hit::Terrain(tile))
}

/// Hit test of the single-line view through an already built projection.
///
/// Ports are tested before bodies exactly as on the map. A body without a
/// symbol uses a small screen box around its placement; lines test the derived
/// route of their own `Line` table entry. There is no terrain in this view.
fn pick_schematic(
    projection: &Mat4,
    viewport: Rect,
    document: ViewDocument<'_>,
    resources: &Resources,
    pos: Vec2<f32>,
) -> Option<Hit> {
    let world = document.world;
    for (index, element) in world.data.elements.iter() {
        let Some(definition) = world.behavior_pack().element_def.get(element.proto) else {
            continue;
        };
        for port_index in 0..definition.ports.len() {
            let Ok(port_index) = u16::try_from(port_index) else {
                continue;
            };
            let port = ElementPortRef {
                element: Id::new(index),
                port: ElementPort::new(port_index),
            };
            let Some(model) = element_symbol(world, resources, document.bindings, Id::new(index))
            else {
                continue;
            };
            if visible_port_index(model, document.merge, Id::new(index), port_index).is_none() {
                continue;
            }
            let Some(anchor) =
                schematic_port_anchor(world, resources, document.bindings, document.merge, port)
            else {
                continue;
            };
            let Some(screen) = project(projection, viewport, schematic_point(anchor)) else {
                continue;
            };
            if (screen - pos).length() <= PORT_HIT_RADIUS {
                return Some(Hit::ElementPort(port));
            }
        }
    }

    for (index, element) in world.data.elements.iter() {
        let rect = match element_symbol(world, resources, document.bindings, Id::new(index)) {
            Some(model) => {
                let bounds = model.bounds;
                let mut rect = Rect::EMPTY;
                for corner in [
                    bounds.min,
                    Vec2::new(bounds.min.x, bounds.max.y),
                    Vec2::new(bounds.max.x, bounds.min.y),
                    bounds.max,
                ] {
                    let point = transform_schematic(element.schematic, corner);
                    if let Some(screen) = project(projection, viewport, schematic_point(point)) {
                        grow_rect(&mut rect, screen);
                    }
                }
                rect_is_finite(rect).then_some(rect)
            }
            None => fallback_box(projection, viewport, schematic_point(element.schematic.pos)),
        };
        if rect.is_some_and(|rect| rect.contains(pos)) {
            return Some(Hit::Element(Id::new(index)));
        }
    }

    for segment in document.merge.segments() {
        let Some(route) = document.routes.segment_route(segment.key) else {
            continue;
        };
        for pair in route.windows(2) {
            if segment_hit(
                projection,
                viewport,
                pos,
                schematic_point(pair[0]),
                schematic_point(pair[1]),
            ) {
                return Some(Hit::Line(segment.representative));
            }
        }
    }

    None
}

/// World point of one single-line position on the `z = 0` plane.
fn schematic_point(point: Vec2<f32>) -> Vec3<f32> {
    Vec3::new(point.x, point.y, 0.0)
}

/// Whether the screen segment between two world points comes within
/// [`LINE_HIT_DISTANCE`] of `pos`.
///
/// A point that does not project is skipped, so a partially visible segment
/// simply does not hit.
fn segment_hit(
    projection: &Mat4,
    viewport: Rect,
    pos: Vec2<f32>,
    from: Vec3<f32>,
    to: Vec3<f32>,
) -> bool {
    let (Some(from), Some(to)) = (
        project(projection, viewport, from),
        project(projection, viewport, to),
    ) else {
        return false;
    };
    distance_to_segment(pos, from, to) <= LINE_HIT_DISTANCE
}

/// Distance from `pos` to the screen segment `from`–`to`.
fn distance_to_segment(pos: Vec2<f32>, from: Vec2<f32>, to: Vec2<f32>) -> f32 {
    let delta = to - from;
    let length_sq = delta.dot(delta);
    if !length_sq.is_finite() || length_sq <= 0.0 {
        return (pos - from).length();
    }
    let t = (pos - from).dot(delta) / length_sq;
    let closest = from + delta.scale(t.clamp(0.0, 1.0));
    (pos - closest).length()
}

/// Screen box around the projected origin of an object without art, if that
/// origin is visible.
fn fallback_box(projection: &Mat4, viewport: Rect, center: Vec3<f32>) -> Option<Rect> {
    let center = project(projection, viewport, center)?;
    let offset = Vec2::new(FALLBACK_HALF_EXTENT, FALLBACK_HALF_EXTENT);
    Some(Rect::from_corners(center - offset, center + offset))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::view::line_curve::overhead_curve;
    use ccineud_common::expression::{Function, FunctionType, Inst, Type};
    use ccineud_common::math::{BoundingBox, SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::DocumentIds;
    use ccineud_common::registry::bindings::ResourceBindings;
    use ccineud_common::registry::element::{
        ElementDef, ElementMeta, ElementPort, InternalNet, PortDef,
    };
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::model::{Model3DDef, ModelPort, ModelPortId};
    use ccineud_common::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort};
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::{TileDef, TileRegistry, TileRegistryBuilder, TileStateId};
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::geometry::{element_port_anchor, line_route};
    use ccineud_common::world::terrain::{TerrainRegion, TilePos};
    use ccineud_common::world::{Element, ElementPortRef, Line, World};
    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_util::id::Id;
    use ccineud_util::math::{Rect, Rgba, Vec2};
    use ccineud_util::palette::PalettedContainer;

    use super::{pick, schematic_point};
    use crate::resources::Resources;
    use crate::schematic::geometry::transform_schematic;
    use crate::schematic::merge::MergeView;
    use crate::schematic::SchematicRoutes;
    use crate::view::{
        grow_rect, project, view_projection, Hit, ViewCamera, ViewDocument, ViewKind, ViewState,
    };

    fn pane(width: f32, height: f32) -> Rect {
        Rect::from_corners(Vec2::ZERO, Vec2::new(width, height))
    }

    struct TestMerge {
        view: MergeView,
        bindings: ResourceBindings,
    }

    impl std::ops::Deref for TestMerge {
        type Target = MergeView;

        fn deref(&self) -> &MergeView {
            &self.view
        }
    }

    fn test_merge(world: &World, resources: &Resources) -> TestMerge {
        let bindings = ResourceBindings::new(world.behavior_pack(), resources.pack());
        let mut merge = MergeView::new();
        merge.refresh(world, resources, &bindings);
        TestMerge {
            view: merge,
            bindings,
        }
    }

    fn document<'a>(
        world: &'a World,
        ids: &'a DocumentIds,
        merge: &'a TestMerge,
    ) -> ViewDocument<'a> {
        ViewDocument {
            world,
            ids,
            frame: None,
            diagnostics: &[],
            routes: crate::schematic::empty_test_routes(),
            merge: &merge.view,
            bindings: &merge.bindings,
        }
    }

    fn empty_behavior_pack() -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: Registry::default(),
            line_def: Registry::default(),
        }
    }

    fn empty_resources() -> Resources {
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            one_line_model: Registry::default(),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    fn resources_with(model: Model3DDef, symbol: OneLineModelDef) -> Resources {
        let mut models = RegistryBuilder::new();
        models.add("test.element", model);
        let mut symbols = RegistryBuilder::new();
        symbols.add("test.element", symbol);
        let mut metas = RegistryBuilder::new();
        metas.add(
            "test.element",
            ElementMeta {
                name: RegistryId::new(0),
                desc: RegistryId::new(0),
                one_line_model: Some(RegistryKey::from_str("test.element")),
                model: Some(RegistryKey::from_str("test.element")),
            },
        );
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: metas.finish().expect("the test meta key is unique"),
            one_line_model: symbols.finish().expect("the test symbol key is unique"),
            model: models.finish().expect("the test model key is unique"),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    /// Two external ports and no primitives; the internal nets are declared by
    /// the port groups only.
    fn test_element_def() -> ElementDef {
        ElementDef {
            bounding_box: ccineud_common::math::BoundingBox {
                lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
            },
            tags: TagSet::new(),
            ports: vec![
                PortDef {
                    nets: HashSet::from([InternalNet::new(0)]),
                },
                PortDef {
                    nets: HashSet::from([InternalNet::new(1)]),
                },
            ],
            waypoint_count: 0,
            primitives: Vec::new(),
            params: Vec::new(),
            outputs: Vec::new(),
        }
    }

    /// A constant expression program, enough to satisfy a [`LineDef`].
    fn constant(value: f64) -> Function {
        Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(value)],
        )
    }

    fn test_line_def() -> LineDef {
        LineDef {
            name: RegistryKey::from_lit("l10n.test.line.name"),
            desc: RegistryKey::from_lit("l10n.test.line.desc"),
            tags: TagSet::new(),
            params: Vec::new(),
            outputs: Vec::new(),
            characteristics: Characteristics {
                resistance: constant(0.0),
                l: constant(0.0),
                shunt_capacitance: constant(0.0),
                grounding_resistance: constant(0.0),
            },
        }
    }

    /// Bounding box of [`test_model`] around the element origin.
    fn test_model_bounds() -> BoundingBox {
        BoundingBox {
            lower: Vec3::new(-2.0, -2.0, -1.0),
            upper: Vec3::new(2.0, 2.0, 2.0),
        }
    }

    /// Two external ports within 0.2 m of the element centre, so the projected
    /// ports sit inside the projected body rectangle.
    fn test_model() -> Model3DDef {
        Model3DDef {
            geometry: ccineud_resources::geometry::ModelGeometry::default(),
            port_defs: vec![
                ModelPort {
                    position: Vec3::new(0.2, 0.0, 0.0),
                    normal: Vec3::new(1.0, 0.0, 0.0),
                    direction: Vec3::new(1.0, 0.0, 0.0),
                },
                ModelPort {
                    position: Vec3::new(-0.2, 0.0, 0.0),
                    normal: Vec3::new(-1.0, 0.0, 0.0),
                    direction: Vec3::new(-1.0, 0.0, 0.0),
                },
            ],
            external_ports: vec![ModelPortId::new(0), ModelPortId::new(1)],
            waypoint_ports: Vec::new(),
            params: Vec::new(),
            bounds: test_model_bounds(),
        }
    }

    fn test_symbol_bounds() -> Rect {
        Rect::from_corners(Vec2::new(-1.0, -2.0), Vec2::new(3.0, 1.0))
    }

    /// One unconditional symbol variant with two anchors and a hand-written
    /// bounds rectangle.
    fn test_symbol() -> OneLineModelDef {
        OneLineModelDef {
            drawing: ccineud_resources::shape::SymbolShape::default(),
            labels: Vec::new(),
            ports: vec![
                SymbolPort {
                    pos: Vec2::new(-1.0, 0.0),
                    direction: Vec2::new(-1.0, 0.0),
                },
                SymbolPort {
                    pos: Vec2::new(1.0, 0.0),
                    direction: Vec2::new(1.0, 0.0),
                },
            ],
            bounds: test_symbol_bounds(),
            params: Vec::new(),
            port_group: vec![0, 1],
            port_group_def: vec![
                PortGroupDef {
                    merge_group: 0,
                    main_port: 0,
                },
                PortGroupDef {
                    merge_group: 1,
                    main_port: 1,
                },
            ],
        }
    }

    fn behavior_pack() -> BehaviorPack {
        let mut elements = RegistryBuilder::new();
        elements.add("test.element", test_element_def());
        let mut lines = RegistryBuilder::new();
        lines.add("test.line", test_line_def());
        let mut tiles = TileRegistryBuilder::new();
        tiles.add(
            "tile.test",
            TileDef {
                display_name: RegistryKey::from_lit("l10n.test.tile.name"),
                color: Rgba::rgb(10, 20, 30),
                tile_states: 1,
                tags: TagSet::new(),
            },
        );
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: tiles.finish().expect("the test tile key is unique"),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: elements.finish().expect("the test element key is unique"),
            line_def: lines.finish().expect("the test line key is unique"),
        }
    }

    /// A world with one element at the origin, carrying a model and a symbol
    /// with hand-written ports and bounds.
    fn element_world() -> (World, Resources, Id<Element>) {
        let mut world = World::new(behavior_pack());
        let proto = world
            .behavior_pack()
            .element_def
            .find("test.element")
            .expect("the test element definition exists");
        let element = world
            .add_element(
                proto,
                Transform::at(Vec3::ZERO),
                SchematicPlacement::IDENTITY,
            )
            .expect("the test element is valid");
        let resources = resources_with(test_model(), test_symbol());
        (world, resources, element)
    }

    /// A world with two elements far apart and one straight line between their
    /// first ports.
    fn line_world() -> (World, Resources, Id<Line>) {
        let mut world = World::new(behavior_pack());
        let (element_proto, line_proto) = {
            let pack = world.behavior_pack();
            (
                pack.element_def
                    .find("test.element")
                    .expect("the test element definition exists"),
                pack.line_def
                    .find("test.line")
                    .expect("the test line definition exists"),
            )
        };
        let from = world
            .add_element(
                element_proto,
                Transform::at(Vec3::ZERO),
                SchematicPlacement::IDENTITY,
            )
            .expect("the test element is valid");
        let to = world
            .add_element(
                element_proto,
                Transform::at(Vec3::new(10.0, 0.0, 0.0)),
                SchematicPlacement::IDENTITY,
            )
            .expect("the test element is valid");
        let from_port = ElementPortRef {
            element: from,
            port: ElementPort::new(0),
        };
        let to_port = ElementPortRef {
            element: to,
            port: ElementPort::new(0),
        };
        let line = world
            .add_line(line_proto, from_port, to_port, Vec::new(), Vec::new())
            .expect("the test line is valid");
        let resources = resources_with(test_model(), test_symbol());
        (world, resources, line)
    }

    #[test]
    fn an_empty_document_picks_nothing_in_both_views() {
        let world = World::new(empty_behavior_pack());
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let mut view = ViewState::new();
        for kind in [ViewKind::Map, ViewKind::Schematic] {
            view.kind = kind;
            for pos in [
                Vec2::ZERO,
                Vec2::new(400.0, 300.0),
                Vec2::new(800.0, 600.0),
                Vec2::new(-20.0, 50.0),
            ] {
                assert_eq!(pick(&view, viewport, document, &resources, pos), None);
            }
        }
        assert_eq!(
            pick(&view, Rect::EMPTY, document, &resources, Vec2::ZERO),
            None
        );
    }

    #[test]
    fn a_port_wins_over_the_element_body() {
        let (world, resources, element) = element_world();
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let mut view = ViewState::new();
        view.map_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 20.0,
        };
        let projection = view_projection(&view, viewport, document, &resources);

        let port = ElementPortRef {
            element,
            port: ElementPort::new(0),
        };
        let anchor = element_port_anchor(&world, &merge.bindings, resources.pack(), port)
            .expect("the model declares the port anchor");
        let screen = project(&projection, viewport, anchor.pos).expect("the port is visible");
        assert_eq!(
            pick(&view, viewport, document, &resources, screen),
            Some(Hit::ElementPort(port))
        );

        let body = project(&projection, viewport, Vec3::new(1.9, 1.9, 1.9))
            .expect("the body corner is visible");
        assert_eq!(
            pick(&view, viewport, document, &resources, body),
            Some(Hit::Element(element))
        );
    }

    #[test]
    fn a_line_is_picked_only_within_the_threshold() {
        let (world, resources, line) = line_world();
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let mut view = ViewState::new();
        view.map_camera = ViewCamera {
            center: Vec2::new(5.0, 0.0),
            zoom: 20.0,
        };
        let projection = view_projection(&view, viewport, document, &resources);

        let route = line_route(&world, &merge.bindings, resources.pack(), line)
            .expect("the line route resolves");
        let curve = overhead_curve(&route);
        let midpoint = curve[curve.len() / 2];
        let screen = project(&projection, viewport, midpoint).expect("the line is visible");
        assert_eq!(
            pick(&view, viewport, document, &resources, screen),
            Some(Hit::Line(line))
        );

        let chord_midpoint = (route[0] + route[route.len() - 1]).scale(0.5);
        let chord =
            project(&projection, viewport, chord_midpoint).expect("the chord midpoint is visible");
        assert_ne!(
            pick(&view, viewport, document, &resources, chord),
            Some(Hit::Line(line)),
            "the picked line follows the catenary, not the straight chord"
        );

        let start = project(&projection, viewport, route[0]).expect("the line start is visible");
        let end = project(&projection, viewport, route[route.len() - 1])
            .expect("the line end is visible");
        let offset = (end - start)
            .normalize_or_zero()
            .perpendicular()
            .scale(20.0);
        let outside = screen + offset;
        assert_eq!(pick(&view, viewport, document, &resources, outside), None);
    }

    #[test]
    fn a_schematic_line_is_picked_on_its_derived_route() {
        let mut world = World::new(behavior_pack());
        let (element_proto, line_proto) = {
            let pack = world.behavior_pack();
            (
                pack.element_def.find("test.element").unwrap(),
                pack.line_def.find("test.line").unwrap(),
            )
        };
        let from = world
            .add_element(
                element_proto,
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::new(-5.0, 0.0),
                    yaw: 0.0,
                },
            )
            .expect("the test element is valid");
        let to = world
            .add_element(
                element_proto,
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::new(5.0, 0.0),
                    yaw: 0.0,
                },
            )
            .expect("the test element is valid");
        let line = world
            .add_line(
                line_proto,
                ElementPortRef {
                    element: from,
                    port: ElementPort::new(0),
                },
                ElementPortRef {
                    element: to,
                    port: ElementPort::new(0),
                },
                Vec::new(),
                Vec::new(),
            )
            .expect("the test line is valid");
        let resources = resources_with(test_model(), test_symbol());
        let ids = DocumentIds::new();
        let mut routes = SchematicRoutes::new();
        let merge = test_merge(&world, &resources);
        routes.refresh(&world, &resources, &merge.bindings, &merge.view, None);
        let route = routes
            .line_route(line, &merge)
            .expect("the line has a derived route")
            .to_vec();
        let document = ViewDocument {
            world: &world,
            ids: &ids,
            frame: None,
            diagnostics: &[],
            routes: &routes,
            merge: &merge.view,
            bindings: &merge.bindings,
        };
        let viewport = pane(800.0, 600.0);
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        let longest = route
            .windows(2)
            .max_by(|a, b| (a[1] - a[0]).length().total_cmp(&(b[1] - b[0]).length()))
            .expect("the route has segments");
        let midpoint = (longest[0] + longest[1]).scale(0.5);
        view.schematic_camera = ViewCamera {
            center: midpoint,
            zoom: 20.0,
        };
        let projection = view_projection(&view, viewport, document, &resources);
        let screen = project(&projection, viewport, schematic_point(midpoint))
            .expect("the route midpoint is visible");
        assert_eq!(
            pick(&view, viewport, document, &resources, screen),
            Some(Hit::Line(line))
        );

        // A point on an empty part of the canvas selects nothing.
        assert_eq!(
            pick(&view, viewport, document, &resources, Vec2::new(1.0, 1.0)),
            None
        );
    }

    #[test]
    fn a_terrain_tile_is_picked_only_inside_a_region() {
        let mut world = World::new(behavior_pack());
        world
            .add_terrain_region(TerrainRegion {
                origin: TilePos::new(0, 0),
                size: Vec2::new(4, 4),
                tiles: PalettedContainer::new(16, TileStateId::new(0)),
            })
            .expect("the test terrain region is valid");
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let mut view = ViewState::new();
        view.map_camera = ViewCamera {
            center: Vec2::new(2.0, 2.0),
            zoom: 20.0,
        };
        let projection = view_projection(&view, viewport, document, &resources);

        let inside = project(&projection, viewport, Vec3::new(2.5, 2.5, 0.0))
            .expect("the region is visible");
        assert_eq!(
            pick(&view, viewport, document, &resources, inside),
            Some(Hit::Terrain(TilePos::new(2, 2)))
        );

        let outside = project(&projection, viewport, Vec3::new(8.5, 8.5, 0.0))
            .expect("the region is visible");
        assert_eq!(pick(&view, viewport, document, &resources, outside), None);
    }

    #[test]
    fn a_schematic_symbol_is_picked_from_its_bounds() {
        let (mut world, resources, element) = element_world();
        let placement = SchematicPlacement {
            pos: Vec2::new(3.0, 4.0),
            yaw: 0.4,
        };
        world
            .set_element_schematic(element, placement)
            .expect("the element is present");
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::new(3.0, 4.0),
            zoom: 50.0,
        };
        let projection = view_projection(&view, viewport, document, &resources);

        let bounds = test_symbol_bounds();
        let mut rect = Rect::EMPTY;
        for corner in [
            bounds.min,
            Vec2::new(bounds.min.x, bounds.max.y),
            Vec2::new(bounds.max.x, bounds.min.y),
            bounds.max,
        ] {
            let point = transform_schematic(placement, corner);
            let screen = project(&projection, viewport, Vec3::new(point.x, point.y, 0.0))
                .expect("the symbol is visible");
            grow_rect(&mut rect, screen);
        }

        // The local point is inside the symbol bounds and more than 7 px away
        // from every anchor at this zoom, so the body is what is picked.
        let local = transform_schematic(placement, Vec2::new(2.0, 0.5));
        let inside = project(&projection, viewport, Vec3::new(local.x, local.y, 0.0))
            .expect("the symbol is visible");
        assert!(rect.contains(inside));
        assert_eq!(
            pick(&view, viewport, document, &resources, inside),
            Some(Hit::Element(element))
        );

        let outside = Vec2::new(rect.max.x + 30.0, rect.max.y + 30.0);
        assert_eq!(pick(&view, viewport, document, &resources, outside), None);
    }

    #[test]
    fn hit_priority_does_not_depend_on_zoom() {
        let (world, resources, element) = element_world();
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let port = ElementPortRef {
            element,
            port: ElementPort::new(0),
        };
        let anchor = element_port_anchor(&world, &merge.bindings, resources.pack(), port)
            .expect("the model declares the port anchor");

        for zoom in [5.0, 100.0] {
            let mut view = ViewState::new();
            view.map_camera = ViewCamera {
                center: Vec2::ZERO,
                zoom,
            };
            let projection = view_projection(&view, viewport, document, &resources);

            let screen = project(&projection, viewport, anchor.pos).expect("the port is visible");
            assert_eq!(
                pick(&view, viewport, document, &resources, screen),
                Some(Hit::ElementPort(port)),
                "the port wins at zoom {zoom}"
            );

            let body = project(&projection, viewport, Vec3::new(1.9, 1.9, 1.9))
                .expect("the body is visible");
            assert_eq!(
                pick(&view, viewport, document, &resources, body),
                Some(Hit::Element(element)),
                "the body is picked away from the port at zoom {zoom}"
            );
        }
    }
}
