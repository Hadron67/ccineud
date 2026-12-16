//! Pure calculation tests for the client-side line merge view.

use std::collections::HashSet;

use ccineud_common::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
use ccineud_common::math::{BoundingBox, SchematicPlacement, Transform, Vec3};
use ccineud_common::registry::element::{ElementDef, ElementPort, InternalNet, PortDef};
use ccineud_common::registry::line::{Characteristics, LineDef};
use ccineud_common::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort, SymbolVariant};
use ccineud_common::registry::tag::TagSet;
use ccineud_common::registry::tile::TileRegistry;
use ccineud_common::registry::{
    BehaviorPack, ContentHash, RegistryKey, ResourcePack, SCHEMA_VERSION,
};
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use super::merge::{
    select_variant, variant_matches_merge, MergeChanges, MergeView, PortGroupRef, SegmentKey,
};
use crate::resources::Resources;

fn constant_f64(value: f64) -> Function {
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
        name: RegistryKey::from_lit("l10n.line.test"),
        desc: RegistryKey::from_lit("l10n.line.test.desc"),
        tags: TagSet::default(),
        params: Vec::new(),
        outputs: Vec::new(),
        characteristics: Characteristics {
            resistance: constant_f64(0.0),
            l: constant_f64(0.0),
            shunt_capacitance: constant_f64(0.0),
            grounding_resistance: constant_f64(0.0),
        },
    }
}

fn test_element_def(ports: usize) -> ElementDef {
    let ports = (0..ports)
        .map(|index| PortDef {
            nets: HashSet::from([InternalNet::new(index as u16)]),
        })
        .collect();
    ElementDef {
        bounding_box: BoundingBox {
            lower: Vec3::new(-0.05, -0.05, -0.05),
            upper: Vec3::new(0.05, 0.05, 0.05),
        },
        tags: TagSet::default(),
        ports,
        waypoint_count: 0,
        primitives: Vec::new(),
        params: Vec::new(),
        outputs: Vec::new(),
    }
}

fn test_behavior_pack(entries: Vec<(&str, ElementDef)>) -> BehaviorPack {
    let mut elements: RegistryBuilder<ElementDef> = RegistryBuilder::new();
    for (key, definition) in entries {
        elements.add(key, definition);
    }
    let mut lines: RegistryBuilder<LineDef> = RegistryBuilder::new();
    lines.add("line.test", test_line_def());
    BehaviorPack {
        schema: SCHEMA_VERSION,
        content_hash: ContentHash::ZERO,
        tag: Registry::default(),
        tiles: TileRegistry::default(),
        map_preset: Registry::default(),
        element_def: elements.finish().expect("the test keys are unique"),
        line_def: lines.finish().expect("the test key is unique"),
    }
}

fn test_bounds() -> Rect {
    Rect::from_corners(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0))
}

fn anchor_at(x: f32, y: f32) -> SymbolPort {
    SymbolPort {
        pos: Vec2::new(x, y),
        direction: Vec2::new(1.0, 0.0),
    }
}

fn aligned_ports(port_groups: &[u16]) -> Vec<SymbolPort> {
    port_groups
        .iter()
        .map(|&group| anchor_at(group as f32, 0.0))
        .collect()
}

fn separate_ports(count: usize) -> Vec<SymbolPort> {
    (0..count)
        .map(|index| anchor_at(index as f32, 0.0))
        .collect()
}

fn fallback_variant(ports: Vec<SymbolPort>) -> SymbolVariant {
    SymbolVariant {
        predicate: None,
        drawing: RegistryId::new(0),
        labels: Vec::new(),
        ports,
        bounds: test_bounds(),
    }
}

fn test_model(
    port_group: Vec<u16>,
    merge_groups: Vec<u16>,
    variants: Vec<SymbolVariant>,
) -> OneLineModelDef {
    OneLineModelDef {
        name: RegistryId::new(0),
        variants,
        port_group,
        port_group_def: merge_groups
            .into_iter()
            .map(|merge_group| PortGroupDef { merge_group })
            .collect(),
    }
}

/// One fallback variant whose anchors align every port group.
fn aligned_model(port_group: &[u16], merge_groups: &[u16]) -> OneLineModelDef {
    test_model(
        port_group.to_vec(),
        merge_groups.to_vec(),
        vec![fallback_variant(aligned_ports(port_group))],
    )
}

fn port_group_merged_predicate(group: u32) -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::Bool,
                source: ParamSource::PortGroupMerged(group),
            }],
            outputs: vec![Type::Bool],
        },
        vec![Inst::Param(0)],
    )
}

fn test_resource_pack(entries: Vec<(&str, OneLineModelDef)>) -> ResourcePack {
    let mut models: RegistryBuilder<OneLineModelDef> = RegistryBuilder::new();
    for (key, model) in entries {
        models.add(key, model);
    }
    ResourcePack {
        l10n: Registry::default(),
        element_meta: Registry::default(),
        one_line_model: models.finish().expect("the test keys are unique"),
        model: Registry::default(),
        symbol_shape: Registry::default(),
        model_geometry: Registry::default(),
    }
}

fn add_element(world: &mut World, key: &str) -> Id<Element> {
    let proto = world
        .behavior_pack()
        .element_def
        .find(key)
        .expect("the test element key is registered");
    world
        .add_element(
            proto,
            Transform::at(Vec3::ZERO),
            SchematicPlacement {
                pos: Vec2::new(0.0, 0.0),
                yaw: 0.0,
            },
        )
        .expect("the test element is valid")
}

fn add_line(world: &mut World, from: ElementPortRef, to: ElementPortRef) -> Id<Line> {
    let proto = world
        .behavior_pack()
        .line_def
        .find("line.test")
        .expect("the test line key is registered");
    world
        .add_line(proto, from, to, Vec::new(), Vec::new())
        .expect("the test line is valid")
}

fn port(element: Id<Element>, index: u16) -> ElementPortRef {
    ElementPortRef {
        element,
        port: ElementPort::new(index),
    }
}

fn group_ref(element: Id<Element>, group: u16) -> PortGroupRef {
    PortGroupRef { element, group }
}

fn merged_key(a: PortGroupRef, b: PortGroupRef) -> SegmentKey {
    if a <= b {
        SegmentKey::Merged { from: a, to: b }
    } else {
        SegmentKey::Merged { from: b, to: a }
    }
}

fn refresh_after_edit(merge: &mut MergeView, world: &World, resources: &Resources) -> MergeChanges {
    merge.invalidate();
    merge.refresh(world, resources)
}

fn assert_closure(
    merge: &MergeView,
    line: Id<Line>,
    active: bool,
    foldable: bool,
    lines: &[Id<Line>],
) {
    let closure = merge.line_closure(line).expect("the line is in the view");
    assert_eq!(closure.active, active, "active state of {line:?}");
    assert_eq!(closure.foldable, foldable, "foldable state of {line:?}");
    assert_eq!(
        closure.effective(),
        active && foldable,
        "effective state of {line:?}"
    );
    assert_eq!(closure.lines.as_slice(), lines, "members of {line:?}");
}

fn assert_merged_segment(
    merge: &MergeView,
    line: Id<Line>,
    members: &[Id<Line>],
    representative: Id<Line>,
    a: PortGroupRef,
    b: PortGroupRef,
) {
    let expected = merged_key(a, b);
    let segment = merge
        .segment_for_line(line)
        .expect("the line has a display segment");
    assert_eq!(segment.key, expected);
    assert_eq!(segment.representative, representative);
    assert_eq!(segment.members.as_slice(), members);
    if let SegmentKey::Merged { from, to } = expected {
        assert_eq!(segment.from, Some(from));
        assert_eq!(segment.to, Some(to));
    }
    assert_eq!(
        merge
            .segment(&expected)
            .map(|segment| segment.representative),
        Some(representative)
    );
    assert_eq!(merge.representative(&expected), Some(representative));
}

fn assert_line_segment(merge: &MergeView, line: Id<Line>) {
    let segment = merge
        .segment_for_line(line)
        .expect("the line has a display segment");
    assert_eq!(segment.key, SegmentKey::Line(line));
    assert_eq!(segment.representative, line);
    assert_eq!(segment.members.as_slice(), &[line]);
    assert_eq!(segment.from, None);
    assert_eq!(segment.to, None);
}

fn assert_line_anchor(world: &World, line: Id<Line>, anchored: bool) {
    let instance = world
        .data
        .lines
        .get(line.index())
        .expect("the line exists in the world");
    assert_eq!(instance.merge_anchor, anchored);
}

#[test]
fn single_line_closure_activates_after_anchor() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert!(merge.element_model_valid(a));
    assert_eq!(merge.port_group_of(port(a, 0)), Some(0));
    assert_closure(&merge, l0, false, true, &[l0]);
    assert!(!merge.port_group_merged(a, 0));
    assert!(!merge.port_group_merged(b, 0));
    assert_line_segment(&merge, l0);
    assert_eq!(merge.segments().count(), 1);
    assert!(merge.errors().is_empty());

    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");
    let changes = refresh_after_edit(&mut merge, &world, &resources);
    assert!(!changes.is_empty());
    assert!(changes.lines.contains(&l0));

    assert_closure(&merge, l0, true, true, &[l0]);
    assert_merged_segment(&merge, l0, &[l0], l0, group_ref(a, 0), group_ref(b, 0));
    assert!(merge.segment(&SegmentKey::Line(l0)).is_none());
    assert!(merge.port_group_merged(a, 0));
    assert!(merge.port_group_merged(b, 0));
    assert!(merge.errors().is_empty());
}

#[test]
fn switch_links_input_and_output_groups_into_two_segments() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(6)),
        ("element.phase", test_element_def(3)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        (
            "element.switch",
            aligned_model(&[0, 0, 0, 1, 1, 1], &[0, 0]),
        ),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let source = add_element(&mut world, "element.phase");
    let load = add_element(&mut world, "element.phase");
    let l0 = add_line(&mut world, port(switch, 0), port(source, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(source, 1));
    let l2 = add_line(&mut world, port(switch, 2), port(source, 2));
    let l3 = add_line(&mut world, port(switch, 3), port(load, 0));
    let l4 = add_line(&mut world, port(switch, 4), port(load, 1));
    let l5 = add_line(&mut world, port(switch, 5), port(load, 2));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    let all = [l0, l1, l2, l3, l4, l5];
    assert_closure(&merge, l0, true, true, &all);
    assert_closure(&merge, l3, true, true, &all);
    assert_eq!(merge.port_group_of(port(switch, 0)), Some(0));
    assert_eq!(merge.port_group_of(port(switch, 3)), Some(1));
    assert!(merge.port_group_merged(switch, 0));
    assert!(merge.port_group_merged(switch, 1));
    assert!(merge.port_group_merged(source, 0));
    assert!(merge.port_group_merged(load, 0));

    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1, l2],
        l0,
        group_ref(switch, 0),
        group_ref(source, 0),
    );
    assert_merged_segment(
        &merge,
        l3,
        &[l3, l4, l5],
        l3,
        group_ref(switch, 1),
        group_ref(load, 0),
    );
    assert_ne!(
        merge.segment_for_line(l0).expect("input segment").key,
        merge.segment_for_line(l3).expect("output segment").key
    );
    assert_eq!(merge.segments().count(), 2);
    assert!(merge.errors().is_empty());
}

#[test]
fn parallel_lines_fold_to_smallest_representative() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(a, 0), port(b, 0));
    let l2 = add_line(&mut world, port(a, 0), port(b, 0));
    world
        .set_line_merge_anchor(l2, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert_merged_segment(
        &merge,
        l1,
        &[l0, l1, l2],
        l0,
        group_ref(a, 0),
        group_ref(b, 0),
    );
    assert_eq!(merge.segments().count(), 1);
}

#[test]
fn group_with_two_opposite_groups_is_not_foldable() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
        ("element.c", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
        ("element.c", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let c = add_element(&mut world, "element.c");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(a, 0), port(c, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert_closure(&merge, l0, true, false, &[l0, l1]);
    assert_closure(&merge, l1, true, false, &[l0, l1]);
    assert_line_segment(&merge, l0);
    assert_line_segment(&merge, l1);
    assert_eq!(merge.segments().count(), 2);
    assert!(!merge.port_group_merged(a, 0));
    assert!(!merge.port_group_merged(b, 0));
    assert!(!merge.port_group_merged(c, 0));
}

#[test]
fn linked_group_with_branching_opposite_blocks_the_closure() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(6)),
        ("element.phase", test_element_def(3)),
        ("element.single", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        (
            "element.switch",
            aligned_model(&[0, 0, 0, 1, 1, 1], &[0, 0]),
        ),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
        ("element.single", aligned_model(&[0], &[0])),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let phase = add_element(&mut world, "element.phase");
    let x = add_element(&mut world, "element.single");
    let y = add_element(&mut world, "element.single");
    let l0 = add_line(&mut world, port(switch, 0), port(phase, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(phase, 1));
    let l2 = add_line(&mut world, port(switch, 2), port(phase, 2));
    let l3 = add_line(&mut world, port(switch, 3), port(x, 0));
    let l4 = add_line(&mut world, port(switch, 4), port(y, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    // Group 1 is pulled into the component by the shared merge group even
    // though only the input group is wired to the anchored input line.
    assert_closure(&merge, l0, true, false, &[l0, l1, l2, l3, l4]);
    assert_closure(&merge, l3, true, false, &[l0, l1, l2, l3, l4]);
    for line in [l0, l1, l2, l3, l4] {
        assert_line_segment(&merge, line);
    }
    assert_eq!(merge.segments().count(), 5);
    assert!(!merge.port_group_merged(switch, 0));
    assert!(!merge.port_group_merged(switch, 1));
    assert!(!merge.port_group_merged(phase, 0));
}

#[test]
fn star_generator_neutral_group_is_independent() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.star", test_element_def(4)),
        ("element.phase", test_element_def(3)),
        ("element.single", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.star", aligned_model(&[0, 0, 0, 1], &[0, 1])),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
        ("element.single", aligned_model(&[0], &[0])),
    ]));
    let star = add_element(&mut world, "element.star");
    let phase = add_element(&mut world, "element.phase");
    let neutral = add_element(&mut world, "element.single");
    let l0 = add_line(&mut world, port(star, 0), port(phase, 0));
    let l1 = add_line(&mut world, port(star, 1), port(phase, 1));
    let l2 = add_line(&mut world, port(star, 2), port(phase, 2));
    let l3 = add_line(&mut world, port(star, 3), port(neutral, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert_closure(&merge, l3, false, true, &[l3]);
    assert!(merge.port_group_merged(star, 0));
    assert!(!merge.port_group_merged(star, 1));
    assert!(merge.port_group_merged(phase, 0));
    assert!(!merge.port_group_merged(neutral, 0));
    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1, l2],
        l0,
        group_ref(star, 0),
        group_ref(phase, 0),
    );
    assert_line_segment(&merge, l3);

    world
        .set_line_merge_anchor(l3, true)
        .expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert_closure(&merge, l3, true, true, &[l3]);
    assert!(merge.port_group_merged(star, 1));
    assert!(merge.port_group_merged(neutral, 0));
    assert_merged_segment(
        &merge,
        l3,
        &[l3],
        l3,
        group_ref(star, 1),
        group_ref(neutral, 0),
    );
}

#[test]
fn dyn11_links_high_and_low_but_not_neutral() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.transformer", test_element_def(7)),
        ("element.phase", test_element_def(3)),
        ("element.single", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        (
            "element.transformer",
            aligned_model(&[0, 0, 0, 1, 1, 1, 2], &[0, 0, 1]),
        ),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
        ("element.single", aligned_model(&[0], &[0])),
    ]));
    let transformer = add_element(&mut world, "element.transformer");
    let high = add_element(&mut world, "element.phase");
    let low = add_element(&mut world, "element.phase");
    let neutral = add_element(&mut world, "element.single");
    let l0 = add_line(&mut world, port(transformer, 0), port(high, 0));
    let l1 = add_line(&mut world, port(transformer, 1), port(high, 1));
    let l2 = add_line(&mut world, port(transformer, 2), port(high, 2));
    let l3 = add_line(&mut world, port(transformer, 3), port(low, 0));
    let l4 = add_line(&mut world, port(transformer, 4), port(low, 1));
    let l5 = add_line(&mut world, port(transformer, 5), port(low, 2));
    let l6 = add_line(&mut world, port(transformer, 6), port(neutral, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert_closure(&merge, l0, true, true, &[l0, l1, l2, l3, l4, l5]);
    assert_closure(&merge, l3, true, true, &[l0, l1, l2, l3, l4, l5]);
    assert_closure(&merge, l6, false, true, &[l6]);
    assert!(merge.port_group_merged(transformer, 0));
    assert!(merge.port_group_merged(transformer, 1));
    assert!(!merge.port_group_merged(transformer, 2));
    assert!(merge.port_group_merged(high, 0));
    assert!(merge.port_group_merged(low, 0));
    assert!(!merge.port_group_merged(neutral, 0));
    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1, l2],
        l0,
        group_ref(transformer, 0),
        group_ref(high, 0),
    );
    assert_merged_segment(
        &merge,
        l3,
        &[l3, l4, l5],
        l3,
        group_ref(transformer, 1),
        group_ref(low, 0),
    );
    assert_line_segment(&merge, l6);
    assert_eq!(merge.segments().count(), 3);
}

#[test]
fn single_phase_ports_do_not_propagate_merge() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.multi", test_element_def(2)),
        ("element.single", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.multi", aligned_model(&[0, 1], &[0, 1])),
        ("element.single", aligned_model(&[0], &[0])),
    ]));
    let multi = add_element(&mut world, "element.multi");
    let a = add_element(&mut world, "element.single");
    let b = add_element(&mut world, "element.single");
    let l0 = add_line(&mut world, port(a, 0), port(multi, 0));
    let l1 = add_line(&mut world, port(multi, 1), port(b, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert_closure(&merge, l0, true, true, &[l0]);
    assert_closure(&merge, l1, false, true, &[l1]);
    assert!(merge.port_group_merged(a, 0));
    assert!(merge.port_group_merged(multi, 0));
    assert!(!merge.port_group_merged(multi, 1));
    assert!(!merge.port_group_merged(b, 0));
    assert_merged_segment(&merge, l0, &[l0], l0, group_ref(a, 0), group_ref(multi, 0));
    assert_line_segment(&merge, l1);

    world
        .set_line_merge_anchor(l1, true)
        .expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, true, true, &[l0]);
    assert_closure(&merge, l1, true, true, &[l1]);
    assert!(merge.port_group_merged(multi, 1));
    assert!(merge.port_group_merged(b, 0));
    assert_merged_segment(&merge, l1, &[l1], l1, group_ref(multi, 1), group_ref(b, 0));
    assert_ne!(
        merge.segment_for_line(l0).expect("first segment").key,
        merge.segment_for_line(l1).expect("second segment").key
    );
}

#[test]
fn reconnecting_line_toggles_foldability_and_keeps_anchor() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(6)),
        ("element.phase", test_element_def(3)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        (
            "element.switch",
            aligned_model(&[0, 0, 0, 1, 1, 1], &[0, 0]),
        ),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let load = add_element(&mut world, "element.phase");
    let l0 = add_line(&mut world, port(switch, 0), port(load, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(load, 1));
    let l2 = add_line(&mut world, port(switch, 2), port(load, 2));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1, l2],
        l0,
        group_ref(switch, 0),
        group_ref(load, 0),
    );

    // Move one line from the input group to the output group. The load group
    // now sees both switch groups as its opposite, so the whole closure is
    // unfoldable although the anchors stay in place.
    world
        .attach_line_start(l1, port(switch, 3))
        .expect("the endpoint can be moved");
    let changes = refresh_after_edit(&mut merge, &world, &resources);
    assert!(!changes.is_empty());
    assert!(changes.lines.contains(&l1));
    assert_closure(&merge, l0, true, false, &[l0, l1, l2]);
    assert_closure(&merge, l1, true, false, &[l0, l1, l2]);
    for line in [l0, l1, l2] {
        assert_line_segment(&merge, line);
    }
    assert!(!merge.port_group_merged(switch, 0));
    assert!(!merge.port_group_merged(switch, 1));
    assert_line_anchor(&world, l0, true);

    // Moving it back restores the foldable closure without touching anchors.
    world
        .attach_line_start(l1, port(switch, 1))
        .expect("the endpoint can be moved back");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1, l2],
        l0,
        group_ref(switch, 0),
        group_ref(load, 0),
    );
    assert!(merge.port_group_merged(switch, 0));
    assert!(merge.port_group_merged(switch, 1));
    assert_line_anchor(&world, l0, true);
}

#[test]
fn deleting_branching_line_restores_foldable_merge() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
        ("element.c", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
        ("element.c", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let c = add_element(&mut world, "element.c");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(b, 0), port(c, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    // The middle group has two different opposite groups.
    assert_closure(&merge, l0, true, false, &[l0, l1]);
    assert_closure(&merge, l1, true, false, &[l0, l1]);
    assert_line_segment(&merge, l0);
    assert_line_segment(&merge, l1);

    world.remove_line(l1).expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);

    assert!(merge.line_closure(l1).is_none());
    assert_closure(&merge, l0, true, true, &[l0]);
    assert_merged_segment(&merge, l0, &[l0], l0, group_ref(a, 0), group_ref(b, 0));
    assert!(merge.port_group_merged(a, 0));
    assert!(merge.port_group_merged(b, 0));
    assert!(!merge.port_group_merged(c, 0));
    assert_line_anchor(&world, l0, true);
}

#[test]
fn deleting_anchored_line_deactivates_remaining_parallel_line() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(a, 0), port(b, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1]);
    assert_merged_segment(&merge, l0, &[l0, l1], l0, group_ref(a, 0), group_ref(b, 0));

    world.remove_line(l0).expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);

    assert!(merge.line_closure(l0).is_none());
    assert_closure(&merge, l1, false, true, &[l1]);
    assert_line_segment(&merge, l1);
    assert!(!merge.port_group_merged(a, 0));
    assert!(!merge.port_group_merged(b, 0));
}

#[test]
fn multiple_anchors_share_one_effective_state() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(a, 0), port(b, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");
    world
        .set_line_merge_anchor(l1, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1]);
    assert_merged_segment(&merge, l0, &[l0, l1], l0, group_ref(a, 0), group_ref(b, 0));

    world
        .set_line_merge_anchor(l0, false)
        .expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1]);

    // Clearing the whole component makes it inactive and visible as raw lines.
    world
        .set_line_merge_anchor(l1, false)
        .expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, false, true, &[l0, l1]);
    assert_line_segment(&merge, l0);
    assert_line_segment(&merge, l1);
    assert!(!merge.port_group_merged(a, 0));
    assert!(!merge.port_group_merged(b, 0));
}

fn assert_invalid_model_then_repaired(bad_model: Option<OneLineModelDef>) {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.bad", test_element_def(1)),
        ("element.good", test_element_def(1)),
    ]));
    let mut entries = vec![("element.good", aligned_model(&[0], &[0]))];
    if let Some(model) = bad_model {
        entries.push(("element.bad", model));
    }
    let mut resources = Resources::new(test_resource_pack(entries));
    let bad = add_element(&mut world, "element.bad");
    let good = add_element(&mut world, "element.good");
    let l0 = add_line(&mut world, port(bad, 0), port(good, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert!(!merge.element_model_valid(bad));
    assert!(merge.element_model_valid(good));
    assert_eq!(merge.port_group_of(port(bad, 0)), None);
    assert_eq!(merge.port_group_of(port(good, 0)), Some(0));
    assert_closure(&merge, l0, true, false, &[l0]);
    assert!(!merge.port_group_merged(bad, 0));
    assert!(!merge.port_group_merged(good, 0));
    assert_line_segment(&merge, l0);
    assert_eq!(merge.segments().count(), 1);
    assert!(merge.errors().iter().any(|error| error.element == bad));

    let fixed = aligned_model(&[0], &[0]);
    resources.replace(test_resource_pack(vec![
        ("element.bad", fixed.clone()),
        ("element.good", fixed),
    ]));
    let changes = merge.refresh(&world, &resources);

    assert!(!changes.is_empty());
    assert!(changes.lines.contains(&l0));
    assert!(changes.segments.contains(&SegmentKey::Line(l0)));
    assert!(changes
        .segments
        .contains(&merged_key(group_ref(bad, 0), group_ref(good, 0))));
    assert!(changes.elements.contains(&bad));
    assert!(changes.elements.contains(&good));

    assert!(merge.element_model_valid(bad));
    assert_eq!(merge.port_group_of(port(bad, 0)), Some(0));
    assert_closure(&merge, l0, true, true, &[l0]);
    assert!(merge.port_group_merged(bad, 0));
    assert!(merge.port_group_merged(good, 0));
    assert_merged_segment(&merge, l0, &[l0], l0, group_ref(bad, 0), group_ref(good, 0));
    assert!(merge.errors().is_empty());
}

#[test]
fn missing_model_is_invalid_then_recovers() {
    assert_invalid_model_then_repaired(None);
}

#[test]
fn mismatched_port_group_mapping_is_invalid_then_recovers() {
    let bad = test_model(
        Vec::new(),
        Vec::new(),
        vec![fallback_variant(separate_ports(1))],
    );
    assert_invalid_model_then_repaired(Some(bad));
}

#[test]
fn unused_port_group_mapping_is_invalid_then_recovers() {
    let bad = test_model(
        vec![0],
        vec![0, 1],
        vec![fallback_variant(separate_ports(1))],
    );
    assert_invalid_model_then_repaired(Some(bad));
}

#[test]
fn mismatched_variant_port_anchor_count_is_invalid_then_recovers() {
    let bad = test_model(vec![0], vec![0], vec![fallback_variant(Vec::new())]);
    assert_invalid_model_then_repaired(Some(bad));
}

#[test]
fn empty_port_group_and_portless_model_are_valid() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(6)),
        ("element.phase", test_element_def(3)),
        ("element.portless", test_element_def(0)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        (
            "element.switch",
            aligned_model(&[0, 0, 0, 1, 1, 1], &[0, 0]),
        ),
        ("element.phase", aligned_model(&[0, 0, 0], &[0])),
        ("element.portless", aligned_model(&[], &[])),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let phase = add_element(&mut world, "element.phase");
    let portless = add_element(&mut world, "element.portless");
    let l0 = add_line(&mut world, port(switch, 0), port(phase, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(phase, 1));
    let l2 = add_line(&mut world, port(switch, 2), port(phase, 2));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert!(merge.element_model_valid(switch));
    assert!(merge.element_model_valid(phase));
    assert!(merge.element_model_valid(portless));
    assert!(merge.errors().is_empty());
    // The output group has no lines at all but is still merged as a unit with
    // the anchored input group.
    assert_closure(&merge, l0, true, true, &[l0, l1, l2]);
    assert!(merge.port_group_merged(switch, 0));
    assert!(merge.port_group_merged(switch, 1));
    assert!(merge.port_group_merged(phase, 0));
    assert!(!merge.port_group_merged(portless, 0));
}

#[test]
fn symbol_predicate_selects_variant_from_merge_state() {
    let groups = [0u16, 0];
    let switch_model = test_model(
        groups.to_vec(),
        vec![0],
        vec![
            SymbolVariant {
                predicate: Some(port_group_merged_predicate(0)),
                drawing: RegistryId::new(0),
                labels: Vec::new(),
                ports: aligned_ports(&groups),
                bounds: test_bounds(),
            },
            fallback_variant(separate_ports(2)),
        ],
    );
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(2)),
        ("element.load", test_element_def(2)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.switch", switch_model),
        ("element.load", aligned_model(&[0, 0], &[0])),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let load = add_element(&mut world, "element.load");
    let l0 = add_line(&mut world, port(switch, 0), port(load, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(load, 1));

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_closure(&merge, l0, false, true, &[l0, l1]);
    assert!(merge.errors().is_empty());

    let model = resources
        .one_line_model("element.switch")
        .expect("the switch model exists");
    let fallback = select_variant(&resources, "element.switch", &[], |_| false)
        .expect("the unconditional fallback is always selectable");
    assert!(fallback.predicate.is_none());
    assert_eq!(fallback.ports, separate_ports(2));
    let selected = select_variant(&resources, "element.switch", &[], |group| group == 0)
        .expect("the predicate variant is selectable");
    assert!(selected.predicate.is_some());
    assert_eq!(selected.ports, aligned_ports(&groups));
    assert!(variant_matches_merge(model, &model.variants[0], |group| {
        group == 0
    }));
    assert!(!variant_matches_merge(model, &model.variants[1], |group| {
        group == 0
    }));
    assert!(variant_matches_merge(model, &model.variants[1], |_| false));

    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");
    refresh_after_edit(&mut merge, &world, &resources);
    assert_closure(&merge, l0, true, true, &[l0, l1]);
    assert!(merge.port_group_merged(switch, 0));
    // The predicate picked the aligned variant for the merged group.
    assert!(merge.errors().is_empty());
}

#[test]
fn selected_unaligned_variant_reports_symbol_error() {
    let groups = [0u16, 0];
    let bad_model = test_model(
        groups.to_vec(),
        vec![0],
        vec![
            SymbolVariant {
                predicate: Some(port_group_merged_predicate(0)),
                drawing: RegistryId::new(0),
                labels: Vec::new(),
                ports: separate_ports(2),
                bounds: test_bounds(),
            },
            fallback_variant(aligned_ports(&groups)),
        ],
    );
    let mut world = World::new(test_behavior_pack(vec![
        ("element.bad", test_element_def(2)),
        ("element.load", test_element_def(2)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.bad", bad_model),
        ("element.load", aligned_model(&[0, 0], &[0])),
    ]));
    let bad = add_element(&mut world, "element.bad");
    let load = add_element(&mut world, "element.load");
    let l0 = add_line(&mut world, port(bad, 0), port(load, 0));
    let l1 = add_line(&mut world, port(bad, 1), port(load, 1));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    assert!(merge.element_model_valid(bad));
    assert_closure(&merge, l0, true, true, &[l0, l1]);
    assert!(merge.port_group_merged(bad, 0));
    let model = resources
        .one_line_model("element.bad")
        .expect("the model exists");
    assert!(model.variants[0].predicate.is_some());
    assert!(!variant_matches_merge(model, &model.variants[0], |group| {
        group == 0
    }));
    let selected = select_variant(&resources, "element.bad", &[], |group| group == 0)
        .expect("the predicate variant is selectable");
    assert!(selected.predicate.is_some());
    assert!(merge.errors().iter().any(|error| error.element == bad));
    assert!(merge
        .errors()
        .iter()
        .any(|error| error.message.contains("align")));
}

#[test]
fn resource_replacement_recomputes_closures_and_keeps_anchor() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.switch", test_element_def(4)),
        ("element.phase", test_element_def(2)),
    ]));
    let phase_model = aligned_model(&[0, 0], &[0]);
    let mut resources = Resources::new(test_resource_pack(vec![
        ("element.switch", aligned_model(&[0, 0, 1, 1], &[0, 1])),
        ("element.phase", phase_model.clone()),
    ]));
    let switch = add_element(&mut world, "element.switch");
    let left = add_element(&mut world, "element.phase");
    let right = add_element(&mut world, "element.phase");
    let l0 = add_line(&mut world, port(switch, 0), port(left, 0));
    let l1 = add_line(&mut world, port(switch, 1), port(left, 1));
    let l2 = add_line(&mut world, port(switch, 2), port(right, 0));
    let l3 = add_line(&mut world, port(switch, 3), port(right, 1));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_line_anchor(&world, l0, true);
    assert_closure(&merge, l0, true, true, &[l0, l1]);
    assert_closure(&merge, l2, false, true, &[l2, l3]);
    assert!(merge.port_group_merged(switch, 0));
    assert!(!merge.port_group_merged(switch, 1));
    assert_merged_segment(
        &merge,
        l0,
        &[l0, l1],
        l0,
        group_ref(switch, 0),
        group_ref(left, 0),
    );
    assert_line_segment(&merge, l2);
    assert_line_segment(&merge, l3);

    // Give both switch port groups the same merge group so the anchored input
    // closure pulls the output side in.
    resources.replace(test_resource_pack(vec![
        ("element.switch", aligned_model(&[0, 0, 1, 1], &[0, 0])),
        ("element.phase", phase_model.clone()),
    ]));
    let changes = merge.refresh(&world, &resources);
    assert!(!changes.is_empty());
    assert!(changes.lines.contains(&l2));
    assert!(changes.lines.contains(&l3));
    assert!(changes.segments.contains(&SegmentKey::Line(l2)));
    assert!(changes.elements.contains(&switch));
    assert!(changes.elements.contains(&right));
    assert_line_anchor(&world, l0, true);

    assert_closure(&merge, l0, true, true, &[l0, l1, l2, l3]);
    assert_closure(&merge, l2, true, true, &[l0, l1, l2, l3]);
    assert!(merge.port_group_merged(switch, 0));
    assert!(merge.port_group_merged(switch, 1));
    assert!(merge.port_group_merged(right, 0));
    assert_merged_segment(
        &merge,
        l2,
        &[l2, l3],
        l2,
        group_ref(switch, 1),
        group_ref(right, 0),
    );

    // Replacing the port mapping makes both groups branch to both opposite
    // groups, so the same anchors no longer fold.
    resources.replace(test_resource_pack(vec![
        ("element.switch", aligned_model(&[0, 1, 0, 1], &[0, 1])),
        ("element.phase", phase_model),
    ]));
    let changes = merge.refresh(&world, &resources);
    assert!(!changes.is_empty());
    assert!(changes.lines.contains(&l0));
    assert!(changes.elements.contains(&switch));
    assert!(changes.elements.contains(&left));
    assert!(changes.elements.contains(&right));
    assert_line_anchor(&world, l0, true);

    assert_closure(&merge, l0, true, false, &[l0, l1, l2, l3]);
    assert_closure(&merge, l2, true, false, &[l0, l1, l2, l3]);
    assert!(!merge.port_group_merged(switch, 0));
    assert!(!merge.port_group_merged(switch, 1));
    assert_line_segment(&merge, l0);
    assert_line_segment(&merge, l1);
    assert_line_segment(&merge, l2);
    assert_line_segment(&merge, l3);
    assert_eq!(merge.segments().count(), 4);
}

#[test]
fn refresh_reports_anchor_change_and_noop_is_empty() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(1)),
        ("element.b", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0], &[0])),
        ("element.b", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);

    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");
    let changes = refresh_after_edit(&mut merge, &world, &resources);
    assert!(changes.lines.contains(&l0));
    assert!(changes.elements.contains(&a));
    assert!(changes.elements.contains(&b));
    assert!(changes.segments.contains(&SegmentKey::Line(l0)));
    assert!(changes
        .segments
        .contains(&merged_key(group_ref(a, 0), group_ref(b, 0))));

    let noop = merge.refresh(&world, &resources);
    assert!(noop.is_empty());
    assert!(noop.segments.is_empty());
    assert!(noop.lines.is_empty());
    assert!(noop.elements.is_empty());
}

#[test]
fn refresh_reports_endpoint_change() {
    let mut world = World::new(test_behavior_pack(vec![
        ("element.a", test_element_def(2)),
        ("element.b", test_element_def(1)),
        ("element.c", test_element_def(1)),
    ]));
    let resources = Resources::new(test_resource_pack(vec![
        ("element.a", aligned_model(&[0, 1], &[0, 1])),
        ("element.b", aligned_model(&[0], &[0])),
        ("element.c", aligned_model(&[0], &[0])),
    ]));
    let a = add_element(&mut world, "element.a");
    let b = add_element(&mut world, "element.b");
    let c = add_element(&mut world, "element.c");
    let l0 = add_line(&mut world, port(a, 0), port(b, 0));
    let l1 = add_line(&mut world, port(a, 1), port(c, 0));
    world
        .set_line_merge_anchor(l0, true)
        .expect("the line exists");

    let mut merge = MergeView::new();
    merge.refresh(&world, &resources);
    assert_closure(&merge, l0, true, true, &[l0]);
    assert_closure(&merge, l1, false, true, &[l1]);

    world
        .attach_line_end(l1, port(b, 0))
        .expect("the endpoint can be moved");
    let changes = refresh_after_edit(&mut merge, &world, &resources);

    assert!(changes.lines.contains(&l0));
    assert!(changes.lines.contains(&l1));
    assert!(!changes.segments.is_empty());
    assert!(changes.segments.contains(&SegmentKey::Line(l0)));
    assert!(changes.elements.contains(&a));
    assert!(changes.elements.contains(&b));

    assert_closure(&merge, l0, true, false, &[l0, l1]);
    assert_closure(&merge, l1, true, false, &[l0, l1]);
    assert_line_segment(&merge, l0);
    assert_line_segment(&merge, l1);
}
