//! Display-segment routing checks for the line-merge cache.

use std::collections::HashSet;

use ccineud_common::expression::Function;
use ccineud_common::expression::FunctionType;
use ccineud_common::expression::Type;
use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::{ElementDef, ElementMeta, InternalNet, PortDef};
use ccineud_common::registry::line::{Characteristics, LineDef};
use ccineud_common::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort};
use ccineud_common::registry::tag::TagSet;
use ccineud_common::registry::tile::TileRegistry;
use ccineud_common::registry::{
    BehaviorPack, ContentHash, RegistryKey, ResourcePack, SCHEMA_VERSION,
};
use ccineud_common::world::{ElementPortRef, Line, World};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use super::merge::{MergeView, SegmentKey};
use super::route::RouteOwner;
use super::SchematicRoutes;
use crate::resources::Resources;

fn constant(value: f64) -> Function {
    Function::new(
        FunctionType {
            formal_args: Vec::new(),
            outputs: vec![Type::F64],
        },
        vec![ccineud_common::expression::Inst::PushF64(value)],
    )
}

fn element_def() -> ElementDef {
    ElementDef {
        bounding_box: ccineud_common::math::BoundingBox {
            lower: Vec3::new(-0.05, -0.05, -0.05),
            upper: Vec3::new(0.05, 0.05, 0.05),
        },
        tags: TagSet::default(),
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

fn line_def() -> LineDef {
    LineDef {
        name: ccineud_common::registry::RegistryKey::from_lit("l10n.line.test"),
        desc: ccineud_common::registry::RegistryKey::from_lit("l10n.line.test.desc"),
        tags: TagSet::default(),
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

fn behavior_pack() -> BehaviorPack {
    let mut elements = RegistryBuilder::new();
    elements.add("test.two", element_def());
    let mut lines = RegistryBuilder::new();
    lines.add("test.line", line_def());
    BehaviorPack {
        schema: SCHEMA_VERSION,
        content_hash: ContentHash::ZERO,
        tag: Registry::default(),
        tiles: TileRegistry::default(),
        map_preset: Registry::default(),
        default_preset: None,
        element_def: elements.finish().expect("unique element key"),
        line_def: lines.finish().expect("unique line key"),
    }
}

fn resources() -> Resources {
    let mut models = RegistryBuilder::new();
    models.add(
        "test.two",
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
            bounds: Rect::from_corners(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)),
            params: Vec::new(),
            port_group: vec![0, 0],
            port_group_def: vec![PortGroupDef {
                merge_group: 0,
                main_port: 0,
            }],
        },
    );
    let mut metas = RegistryBuilder::new();
    metas.add(
        "test.two",
        ElementMeta {
            name: RegistryId::new(0),
            desc: RegistryId::new(0),
            one_line_model: Some(RegistryKey::from_str("test.two")),
            model: None,
        },
    );
    Resources::new(ResourcePack {
        l10n: Registry::default(),
        element_meta: metas.finish().expect("unique meta key"),
        one_line_model: models.finish().expect("unique model key"),
        model: Registry::default(),
        symbol_shape: Registry::default(),
        model_geometry: Registry::default(),
    })
}

fn bindings(world: &World, resources: &Resources) -> ResourceBindings {
    ResourceBindings::new(world.behavior_pack(), resources.pack())
}

fn placement(x: f32) -> SchematicPlacement {
    SchematicPlacement {
        pos: Vec2::new(x, 0.0),
        yaw: 0.0,
    }
}

fn port(element: Id<ccineud_common::world::Element>, index: u16) -> ElementPortRef {
    ElementPortRef {
        element,
        port: ccineud_common::registry::element::ElementPort::new(index),
    }
}

fn add_line(world: &mut World, from: ElementPortRef, to: ElementPortRef) -> Id<Line> {
    world
        .add_line(RegistryId::new(0), from, to, Vec::new(), Vec::new())
        .expect("valid line")
}

#[test]
fn merged_lines_collapse_to_one_display_segment_and_unfold_again() {
    let mut world = World::new(behavior_pack());
    let resources = resources();
    let left = world
        .add_element(
            RegistryId::new(0),
            Transform::at(Vec3::ZERO),
            placement(-5.0),
        )
        .expect("element");
    let right = world
        .add_element(
            RegistryId::new(0),
            Transform::at(Vec3::ZERO),
            placement(5.0),
        )
        .expect("element");
    let first = add_line(&mut world, port(left, 0), port(right, 0));
    let second = add_line(&mut world, port(left, 1), port(right, 1));
    world
        .set_line_merge_anchor(first, true)
        .expect("anchor applies");

    let mut merge = MergeView::new();
    let changes = merge.refresh(&world, &resources, &bindings(&world, &resources));
    assert!(!changes.segments.is_empty());
    let segment = merge
        .segment_for_line(first)
        .expect("first line has a segment");
    let key = segment.key;
    assert!(matches!(key, SegmentKey::Merged { .. }));
    assert_eq!(segment.members, vec![first, second]);
    assert_eq!(segment.representative, first);
    assert_eq!(merge.segment_for_line(second).unwrap().key, key);
    assert!(merge.segment(&SegmentKey::Line(second)).is_none());

    let mut routes = SchematicRoutes::new();
    routes.refresh(
        &world,
        &resources,
        &bindings(&world, &resources),
        &merge,
        None,
    );
    assert_eq!(routes.routed, vec![RouteOwner::Segment(key)]);
    assert!(routes.segments.len() == 1);
    let merged_route = routes
        .segment_route(key)
        .expect("the merged segment route exists")
        .to_vec();
    assert!(merged_route.len() >= 2);
    assert!(routes.segment_route(SegmentKey::Line(first)).is_none());
    assert!(routes.segment_route(SegmentKey::Line(second)).is_none());
    assert_eq!(
        routes.line_route(first, &merge),
        Some(merged_route.as_slice())
    );
    assert_eq!(
        routes.line_route(second, &merge),
        Some(merged_route.as_slice())
    );

    // Unmerge: both physical lines become independent constraints again.
    world
        .set_line_merge_anchor(first, false)
        .expect("anchor clears");
    merge.invalidate();
    let changes = merge.refresh(&world, &resources, &bindings(&world, &resources));
    assert!(!changes.segments.is_empty());
    routes.apply_merge_changes(&changes, &merge);
    routes.refresh(
        &world,
        &resources,
        &bindings(&world, &resources),
        &merge,
        None,
    );
    assert_eq!(
        routes.routed,
        vec![
            RouteOwner::Segment(SegmentKey::Line(first)),
            RouteOwner::Segment(SegmentKey::Line(second)),
        ]
    );
    assert_eq!(routes.segments.len(), 2);
    assert!(routes
        .segments
        .keys()
        .all(|key| matches!(key, SegmentKey::Line(_))));
}

#[test]
fn deleting_the_representative_reselects_another_member() {
    let mut world = World::new(behavior_pack());
    let resources = resources();
    let left = world
        .add_element(
            RegistryId::new(0),
            Transform::at(Vec3::ZERO),
            placement(-5.0),
        )
        .expect("element");
    let right = world
        .add_element(
            RegistryId::new(0),
            Transform::at(Vec3::ZERO),
            placement(5.0),
        )
        .expect("element");
    let first = add_line(&mut world, port(left, 0), port(right, 0));
    let second = add_line(&mut world, port(left, 1), port(right, 1));
    world
        .set_line_merge_anchor(second, true)
        .expect("anchor applies");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources, &bindings(&world, &resources));
    let key = merge.segment_for_line(first).unwrap().key;
    let mut routes = SchematicRoutes::new();
    routes.refresh(
        &world,
        &resources,
        &bindings(&world, &resources),
        &merge,
        None,
    );
    assert_eq!(merge.segment(&key).unwrap().representative, first);

    world.remove_line(first).expect("remove representative");
    merge.invalidate();
    let changes = merge.refresh(&world, &resources, &bindings(&world, &resources));
    assert!(!changes.segments.is_empty());
    routes.apply_merge_changes(&changes, &merge);
    routes.refresh(
        &world,
        &resources,
        &bindings(&world, &resources),
        &merge,
        None,
    );
    let segment = merge.segment(&key).expect("key remains the same pair");
    assert_eq!(segment.representative, second);
    assert_eq!(segment.members, vec![second]);
    let route = routes
        .segment_route(key)
        .expect("the re-represented segment keeps a route");
    assert!(route.len() >= 2);
    assert!(
        route
            .windows(2)
            .any(|pair| (pair[1] - pair[0]).length() > 1e-4),
        "the route stays non-degenerate after representative deletion"
    );
}
