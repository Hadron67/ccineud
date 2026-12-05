//! The registry adapter: re-exports plus the startup validation.
//!
//! The data lives in `ccineud-common`; `ccineud-main` validates it once at boot
//! and interprets it. Validation covers the eleven rules of the architecture
//! document; the first version implements every rule that can be checked
//! structurally from the registry alone, and reports unsupported primitives
//! (the converter variants) as content errors.

use std::collections::BTreeSet;

use ccineud_common::proto::RuleId;
use ccineud_common::registry::{
    AlarmSubject, ElementDef, Expr, ExprProgram, Instr, LimitKind, MatSpec, Metric, MetricSource,
    NetDef, Predicate, PrimDef, Registry, Role, TagFilter, TileGenerator, TILES_PER_CHUNK,
};
use ccineud_util::Id;

use crate::error::ContentErrorItem;

/// The schema version this implementation understands.
pub const SCHEMA: u16 = ccineud_common::registry::SCHEMA;

/// Validates a registry. An empty list means it is acceptable.
pub fn validate(registry: &Registry) -> Vec<ContentErrorItem> {
    let mut errors = Vec::new();
    let mut rule = |rule: u8, key: Option<&str>, detail: String, errors: &mut Vec<ContentErrorItem>| {
        errors.push(ContentErrorItem {
            rule: RuleId(rule),
            key: key.map(ccineud_common::registry::Key::new),
            detail,
        });
    };
    for def in &registry.element_defs {
        let key = def.key.as_str();
        validate_ports_nets(def, key, &mut errors, &mut rule);
        validate_states(def, key, &mut errors, &mut rule);
        validate_expressions(def, key, &mut errors, &mut rule);
        validate_placement(def, registry, key, &mut errors, &mut rule);
        validate_route_ports(def, key, &mut errors, &mut rule);
        validate_grounding(def, registry, key, &mut errors, &mut rule);
        validate_line(def, registry, key, &mut errors, &mut rule);
    }
    validate_tiles(registry, &mut errors, &mut rule);
    validate_map_specs(registry, &mut errors, &mut rule);
    validate_presets(registry, &mut errors, &mut rule);
    validate_symbols(registry, &mut errors, &mut rule);
    validate_metrics_and_rules(registry, &mut errors, &mut rule);
    errors
}

fn prim_nets(prim: &PrimDef) -> Vec<u16> {
    match prim {
        PrimDef::Resistor { a, b, .. } | PrimDef::Capacitor { a, b, .. } => vec![*a, *b],
        PrimDef::ResistorNetwork { ports, .. }
        | PrimDef::CapacitorNetwork { ports, .. }
        | PrimDef::MutualNetwork { ports, .. }
        | PrimDef::Generator { ports, .. }
        | PrimDef::Vsc { ports, .. }
        | PrimDef::Lcc { ports, .. } => ports.clone(),
        PrimDef::Source { a, b, .. } => vec![*a, *b],
    }
}

/// Validation rule 3: every state slot has a default whose type matches the
/// schema and whose value is representable (reals must be finite).
fn validate_states(
    def: &ElementDef,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    use ccineud_common::registry::{StateType, StateValue};
    for (index, slot) in def.states.iter().enumerate() {
        let valid = match (slot.ty, &slot.default) {
            (StateType::Bool, StateValue::Bool(_)) => true,
            (StateType::Int, StateValue::Int(_)) => true,
            (StateType::Enum, StateValue::Enum(_)) => true,
            (StateType::Real, StateValue::Real(value)) => value.is_finite(),
            _ => false,
        };
        if !valid {
            rule(
                3,
                Some(key),
                format!("state slot {index} default does not match its type"),
                errors,
            );
        }
    }
}

fn validate_ports_nets(
    def: &ElementDef,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    if def.build.port_binds.len() != def.ports.len() {
        rule(
            1,
            Some(key),
            format!(
                "{} port bindings for {} ports",
                def.build.port_binds.len(),
                def.ports.len()
            ),
            errors,
        );
    }
    let mut net_has_terminal = vec![false; def.build.nets.len()];
    for prim in &def.build.prims {
        for net in prim_nets(prim) {
            if (net as usize) < net_has_terminal.len() {
                net_has_terminal[net as usize] = true;
            } else {
                rule(
                    1,
                    Some(key),
                    "a primitive terminal refers to a missing net".to_owned(),
                    errors,
                );
            }
        }
    }
    for bind in &def.build.port_binds {
        if bind.net as usize >= def.build.nets.len() {
            rule(1, Some(key), "port bound to a missing net".to_owned(), errors);
            continue;
        }
        net_has_terminal[bind.net as usize] = true;
    }
    for (index, net) in def.build.nets.iter().enumerate() {
        match net {
            NetDef::Internal { conns } => {
                for conn in conns {
                    if conn.prim as usize >= def.build.prims.len() {
                        rule(1, Some(key), "net connects a missing primitive".to_owned(), errors);
                    }
                }
                if !net_has_terminal[index] {
                    rule(
                        1,
                        Some(key),
                        format!("internal net {index} has no terminal or port"),
                        errors,
                    );
                }
            }
            NetDef::WorldGround | NetDef::Earth => {}
        }
    }
    let mut worlds = 0;
    let mut earths = 0;
    for net in &def.build.nets {
        match net {
            NetDef::WorldGround => worlds += 1,
            NetDef::Earth => earths += 1,
            NetDef::Internal { .. } => {}
        }
    }
    if worlds > 1 || earths > 1 {
        rule(
            1,
            Some(key),
            "more than one global ground/earth net".to_owned(),
            errors,
        );
    }
    for tap in &def.taps {
        if *tap as usize >= def.build.nets.len() {
            rule(1, Some(key), "tap points at a missing net".to_owned(), errors);
        }
    }
}

fn validate_expressions(
    def: &ElementDef,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    for dim in &def.dims {
        if dim.default == 0 {
            rule(2, Some(key), "dimension default is zero".to_owned(), errors);
        }
    }
    for preset in &def.presets {
        if preset.dims.len() != def.dims.len() || preset.dims.0.iter().any(|d| *d == 0) {
            rule(2, Some(key), "preset dims do not match the schema".to_owned(), errors);
        }
        if preset.params.len() != def.params.len() {
            rule(2, Some(key), "preset params do not match the schema".to_owned(), errors);
        }
        if preset.states.len() != def.states.len() {
            rule(2, Some(key), "preset states do not match the schema".to_owned(), errors);
        }
    }
    // Compiling every numeric field catches type errors and missing references.
    for prim in &def.build.prims {
        let compile = |expr: &ccineud_common::registry::Expr| {
            crate::prim::compile_expr(Some(def), expr, crate::prim::Ty::Real)
        };
        let mut failed = false;
        match prim {
            PrimDef::Resistor { r, .. } => failed |= compile(r).is_err(),
            PrimDef::Capacitor { c, .. } => failed |= compile(c).is_err(),
            PrimDef::MutualNetwork { r, l0, l0_mat, ports, .. } => {
                for expr in r {
                    failed |= compile(expr).is_err();
                }
                failed |= compile(l0).is_err();
                // A mutual network has `ports.len() / 2` ports: input and return
                // terminal per port, and the inductance matrix is square.
                if ports.is_empty() || ports.len() % 2 != 0 {
                    failed = true;
                }
                failed |= matrix_arity_ok(l0_mat, (ports.len() / 2) as usize).is_err();
            }
            PrimDef::ResistorNetwork { r, ports } | PrimDef::CapacitorNetwork { c: r, ports } => {
                // `ports.len() - 1` ports plus the common reference terminal.
                let n = ports.len().saturating_sub(1);
                if n == 0 {
                    failed = true;
                }
                failed |= matrix_arity_ok(r, n).is_err();
            }
            PrimDef::Source { .. } => {}
            PrimDef::Generator {
                phi,
                pm,
                p,
                j,
                d,
                kg,
                t_max,
                freq_w,
                ..
            } => {
                for expr in [phi, pm, p, j, d, kg, t_max, freq_w] {
                    failed |= compile(expr).is_err();
                }
            }
            PrimDef::Vsc { .. } | PrimDef::Lcc { .. } => {
                rule(
                    2,
                    Some(key),
                    "converter primitives are not supported by this build".to_owned(),
                    errors,
                );
            }
        }
        if failed {
            rule(
                2,
                Some(key),
                "a primitive expression failed to compile".to_owned(),
                errors,
            );
        }
    }
    for behavior in &def.behaviors {
        match behavior {
            ccineud_common::registry::Behavior::Injection { prim, p, q } => {
                if *prim as usize >= def.build.prims.len() {
                    rule(2, Some(key), "behavior points at a missing primitive".to_owned(), errors);
                }
                if crate::prim::compile_expr(Some(def), p, crate::prim::Ty::Real).is_err()
                    || crate::prim::compile_expr(Some(def), q, crate::prim::Ty::Real).is_err()
                {
                    rule(2, Some(key), "behavior expression failed to compile".to_owned(), errors);
                }
            }
        }
    }
}

fn matrix_arity_ok(spec: &MatSpec, n: usize) -> Result<(), ()> {
    if n == 0 {
        return Err(());
    }
    match spec {
        MatSpec::Explicit(entries) => {
            if entries.len() == n * n {
                Ok(())
            } else {
                Err(())
            }
        }
        MatSpec::Symmetric(entries) => {
            if entries.len() == n * (n + 1) / 2 {
                Ok(())
            } else {
                Err(())
            }
        }
    }
}

fn validate_placement(
    def: &ElementDef,
    registry: &Registry,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    if def.place.footprint.0 == 0 || def.place.footprint.1 == 0 {
        rule(5, Some(key), "empty footprint".to_owned(), errors);
    }
    if matches!(def.role, Role::Element | Role::Prop) && def.visuals.map.is_none() {
        rule(5, Some(key), "missing map model".to_owned(), errors);
    }
    if def.visuals.map_ports.len() != def.ports.len() {
        rule(
            5,
            Some(key),
            format!(
                "{} map anchors for {} ports",
                def.visuals.map_ports.len(),
                def.ports.len()
            ),
            errors,
        );
    }
    for (index, mark) in def.visuals.map_ports.iter().enumerate() {
        for expr in [&mark.x, &mark.y, &mark.z] {
            if !expr_uses_only_params(expr)
                || crate::prim::compile_expr(Some(def), expr, crate::prim::Ty::Real).is_err()
            {
                rule(
                    5,
                    Some(key),
                    format!("map anchor {index} expression is invalid"),
                    errors,
                );
            }
        }
    }
    if let Some(symbol) = registry.symbols.get(def.visuals.symbol.index() as usize) {
        if symbol.owner != def.key {
            rule(6, Some(key), "symbol owner mismatch".to_owned(), errors);
        }
    } else if !def.visuals.map.is_some() || def.role != Role::Prop {
        rule(6, Some(key), "symbol index out of range".to_owned(), errors);
    }
    check_predicate(&def.place.predicate, registry, key, 5, errors, rule);
}

fn check_predicate(
    predicate: &Predicate,
    registry: &Registry,
    key: &str,
    rule_id: u8,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    match predicate {
        Predicate::LayerCmp { .. } => {
            // Layer ids are validated against their owning map spec; placement
            // predicates cannot name a spec here.
        }
        Predicate::CellHasTag(tag) => {
            if tag.index() as usize >= registry.tags.len() {
                rule(rule_id, Some(key), "predicate references a missing tag".to_owned(), errors);
            }
        }
        Predicate::NearTile { tile, .. } | Predicate::TileHasTag { tile, .. } => {
            if tile.index() as usize >= registry.tiles.len() {
                rule(rule_id, Some(key), "predicate references a missing tile".to_owned(), errors);
            }
        }
        Predicate::All(items) | Predicate::Any(items) => {
            for item in items {
                check_predicate(item, registry, key, rule_id, errors, rule);
            }
        }
        Predicate::Not(inner) => check_predicate(inner, registry, key, rule_id, errors, rule),
        Predicate::Elevation { .. } | Predicate::Slope { .. } | Predicate::Free => {}
    }
}

fn validate_route_ports(
    def: &ElementDef,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let structural = def.build.prims.is_empty() && def.ports.is_empty() && def.taps.is_empty();
    if !def.route_ports.is_empty() && !structural {
        rule(
            9,
            Some(key),
            "route ports on an electrical element".to_owned(),
            errors,
        );
    }
    if structural && def.route_ports.is_empty() && def.role == Role::Element {
        rule(9, Some(key), "structure element without route ports".to_owned(), errors);
    }
    let mut keys = BTreeSet::new();
    for (index, port) in def.route_ports.iter().enumerate() {
        if !keys.insert(port.key.as_str()) {
            rule(9, Some(key), "duplicate route port key".to_owned(), errors);
        }
        for expr in [&port.pos_x, &port.pos_y, &port.height] {
            if !expr_uses_only_params(expr)
                || crate::prim::compile_expr(Some(def), expr, crate::prim::Ty::Real).is_err()
            {
                rule(
                    9,
                    Some(key),
                    format!("route port {index} anchor expression is invalid"),
                    errors,
                );
            }
        }
    }
}

/// Whether an expression is built from constants, parameters, arithmetic,
/// comparisons and tables only. Route anchors and map anchors may not read
/// state slots, dimensions or globals.
fn expr_uses_only_params(expr: &Expr) -> bool {
    let mut stack = vec![expr];
    while let Some(expr) = stack.pop() {
        match expr {
            Expr::Lit(_)
            | Expr::Int(_)
            | Expr::Bool(_)
            | Expr::Param(_) => {}
            Expr::State(_) | Expr::Dim(_) | Expr::Global(_) => return false,
            Expr::Add(a, b)
            | Expr::Sub(a, b)
            | Expr::Mul(a, b)
            | Expr::Div(a, b)
            | Expr::Min(a, b)
            | Expr::Max(a, b)
            | Expr::Cmp(_, a, b)
            | Expr::And(a, b)
            | Expr::Or(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            Expr::Neg(a) | Expr::Not(a) => stack.push(a),
            Expr::Select(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            Expr::Table { row, .. } => stack.push(row),
        }
    }
    true
}

fn validate_grounding(
    def: &ElementDef,
    registry: &Registry,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let has_earth = def.build.nets.iter().any(|n| matches!(n, NetDef::Earth));
    if has_earth {
        let has_ground = def.build.nets.iter().any(|n| matches!(n, NetDef::WorldGround));
        if !has_ground {
            rule(10, Some(key), "Earth net without a WorldGround net".to_owned(), errors);
        }
        let grounding = registry.tag_id("grounding");
        let tagged = grounding.map(|tag| def.tags.contains(tag)).unwrap_or(false);
        if !tagged {
            rule(10, Some(key), "Earth net without the grounding tag".to_owned(), errors);
        }
        let _ = errors;
    }
}

fn validate_line(
    def: &ElementDef,
    registry: &Registry,
    key: &str,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    if def.role != Role::Line {
        return;
    }
    if !def.build.prims.is_empty() || !def.ports.is_empty() || !def.taps.is_empty() {
        rule(11, Some(key), "line definition declares electrical ports".to_owned(), errors);
    }
    if !def.dims.is_empty() || !def.route_ports.is_empty() {
        rule(11, Some(key), "line definition declares dims or route ports".to_owned(), errors);
    }
    match def.conductor_table {
        Some(table) => {
            let table = match registry.table(table) {
                Some(table) => table,
                None => {
                    rule(11, Some(key), "missing conductor table".to_owned(), errors);
                    return;
                }
            };
            for (row_index, row) in table.rows.iter().enumerate() {
                if row.len() < 8 {
                    rule(11, Some(key), format!("conductor row {row_index} is short"), errors);
                    continue;
                }
                let (r0, x0, c0, kx, kc, _amp, _sag, min) = (
                    row[0], row[1], row[2], row[3], row[4], row[5], row[6], row[7],
                );
                if r0 < 0.0 || x0 < 0.0 || c0 < 0.0 {
                    rule(11, Some(key), format!("conductor row {row_index} has negative units"), errors);
                }
                if r0 == 0.0 && x0 == 0.0 {
                    rule(11, Some(key), format!("conductor row {row_index} is lossless"), errors);
                }
                if !(0.0..1.0).contains(&kx) || !(0.0..1.0).contains(&kc) {
                    rule(11, Some(key), format!("conductor row {row_index} has bad coupling"), errors);
                }
                if min <= 0.0 {
                    rule(11, Some(key), format!("conductor row {row_index} has bad threshold"), errors);
                }
            }
        }
        None => rule(11, Some(key), "line definition without a conductor table".to_owned(), errors),
    }
}

fn validate_tiles(
    registry: &Registry,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let mut keys = BTreeSet::new();
    for tile in &registry.tiles {
        if !keys.insert(tile.key.as_str()) {
            rule(8, Some(tile.key.as_str()), "duplicate tile key".to_owned(), errors);
        }
        for tag in tile.tags.iter() {
            if tag.index() as usize >= registry.tags.len() {
                rule(8, Some(tile.key.as_str()), "tile references a missing tag".to_owned(), errors);
            }
        }
        for tag in tile.place.deny.iter() {
            if tag.index() as usize >= registry.tags.len() {
                rule(8, Some(tile.key.as_str()), "tile gate references a missing tag".to_owned(), errors);
            }
        }
        if let Some(allow) = &tile.place.allow {
            for tag in allow.iter() {
                if tag.index() as usize >= registry.tags.len() {
                    rule(8, Some(tile.key.as_str()), "tile gate references a missing tag".to_owned(), errors);
                }
            }
        }
    }
    let _ = TILES_PER_CHUNK;
}

fn validate_map_specs(
    registry: &Registry,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let mut keys = BTreeSet::new();
    for spec in &registry.map_specs {
        if !keys.insert(spec.key.as_str()) {
            rule(8, Some(spec.key.as_str()), "duplicate map spec key".to_owned(), errors);
        }
        match &spec.generator {
            TileGenerator::Uniform(tile) => {
                if tile.index() as usize >= registry.tiles.len() {
                    rule(8, Some(spec.key.as_str()), "uniform generator references a missing tile".to_owned(), errors);
                }
                if spec.elevation.is_some() || !spec.layers.is_empty() || !spec.tiles.is_empty() {
                    rule(8, Some(spec.key.as_str()), "uniform spec has generation layers".to_owned(), errors);
                }
            }
            TileGenerator::Seed(_) => {
                if spec.elevation.is_none() {
                    rule(8, Some(spec.key.as_str()), "seeded spec without elevation layer".to_owned(), errors);
                }
                for tile_rule in &spec.tiles {
                    if tile_rule.tile.index() as usize >= registry.tiles.len() {
                        rule(8, Some(spec.key.as_str()), "tile rule references a missing tile".to_owned(), errors);
                    }
                }
                if let Some(fallback) = spec.fallback {
                    if fallback.index() as usize >= registry.tiles.len() {
                        rule(8, Some(spec.key.as_str()), "fallback references a missing tile".to_owned(), errors);
                    }
                }
                for layer in &spec.layers {
                    if let ccineud_common::registry::LayerDef::Distance { tile, .. } = layer {
                        if tile.index() as usize >= registry.tiles.len() {
                            rule(8, Some(spec.key.as_str()), "layer references a missing tile".to_owned(), errors);
                        }
                    }
                }
                if spec.elevation.map(|id| id.index() as usize).unwrap_or(0) >= spec.layers.len() {
                    rule(8, Some(spec.key.as_str()), "elevation layer out of range".to_owned(), errors);
                }
            }
        }
    }
}

fn validate_presets(
    registry: &Registry,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let mut keys = BTreeSet::new();
    for preset in &registry.map_presets {
        if !keys.insert(preset.key.as_str()) {
            rule(8, Some(preset.key.as_str()), "duplicate preset key".to_owned(), errors);
        }
        if preset.map.index() as usize >= registry.map_specs.len() {
            rule(8, Some(preset.key.as_str()), "preset references a missing map spec".to_owned(), errors);
        }
        for scene_rule in &preset.startup.rules {
            let def = match registry.element_def(scene_rule.def) {
                Some(def) => def,
                None => {
                    rule(8, Some(preset.key.as_str()), "scene rule references a missing definition".to_owned(), errors);
                    continue;
                }
            };
            if !matches!(def.role, Role::Element | Role::Prop) {
                rule(8, Some(preset.key.as_str()), "scene rule places a non-placeable role".to_owned(), errors);
            }
            if scene_rule.preset as usize >= def.presets.len() {
                rule(8, Some(preset.key.as_str()), "scene rule preset out of range".to_owned(), errors);
            }
            if !(0.0..=1.0).contains(&scene_rule.density) {
                rule(8, Some(preset.key.as_str()), "scene rule density out of range".to_owned(), errors);
            }
            let electrical = !def.ports.is_empty() || !def.build.prims.is_empty();
            if electrical != scene_rule.diagram.is_some() {
                rule(8, Some(preset.key.as_str()), "scene rule diagram mismatch".to_owned(), errors);
            }
        }
        for op in &preset.startup.fixture {
            match op {
                ccineud_common::registry::SceneOp::Place(obj) => {
                    if registry.element_def(obj.def).is_none() {
                        rule(8, Some(preset.key.as_str()), "fixture place references a missing definition".to_owned(), errors);
                    }
                }
                ccineud_common::registry::SceneOp::Connect(connect) => {
                    match registry.element_def(connect.line) {
                        Some(def) if def.role == Role::Line => {}
                        _ => rule(8, Some(preset.key.as_str()), "fixture connect uses a non-line definition".to_owned(), errors),
                    }
                }
            }
        }
    }
}

fn validate_symbols(
    registry: &Registry,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let mut owners = BTreeSet::new();
    for symbol in &registry.symbols {
        if !owners.insert(symbol.owner.as_str()) {
            rule(6, Some(symbol.owner.as_str()), "duplicate symbol owner".to_owned(), errors);
        }
        if registry.by_key.get(&symbol.owner).is_none() {
            rule(6, Some(symbol.owner.as_str()), "symbol owner is not a definition".to_owned(), errors);
        }
    }
    for def in &registry.element_defs {
        if def.visuals.symbol.index() as usize >= registry.symbols.len() {
            rule(6, Some(def.key.as_str()), "symbol index out of range".to_owned(), errors);
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ProgramKind {
    /// A rule program: returns `bool`, reads only `Arg`/`Stat`/`Limit`.
    Rule,
    /// A derived metric program: returns a real, reads only `Arg`.
    Derived,
}

fn tags_exist(filter: &TagFilter, registry: &Registry) -> bool {
    let count = registry.tags.len() as u32;
    filter
        .all
        .iter()
        .chain(filter.any.iter())
        .chain(filter.none.iter())
        .all(|tag| tag.index() < count)
}

fn metric_refs(registry: &Registry, metric: &Metric) -> Vec<usize> {
    match &metric.source {
        MetricSource::Derived { args, .. } => args
            .iter()
            .map(|arg| arg.index() as usize)
            .filter(|index| *index < registry.metrics.len())
            .collect(),
        MetricSource::Aggregate { metric, .. } => {
            let index = metric.index() as usize;
            if index < registry.metrics.len() {
                vec![index]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// Validates metric sources, derived/aggregate acyclicity, the display rules and
/// every rule's arguments and program (validation rule 4).
fn validate_metrics_and_rules(
    registry: &Registry,
    errors: &mut Vec<ContentErrorItem>,
    rule: &mut impl FnMut(u8, Option<&str>, String, &mut Vec<ContentErrorItem>),
) {
    let metric_count = registry.metrics.len();
    for (index, metric) in registry.metrics.iter().enumerate() {
        let key = metric.key.as_str();
        let metric_id = Id::<Metric>::new(index as u32);
        if registry.unit(metric.unit).is_none() {
            rule(4, Some(key), "metric references a missing unit".to_owned(), errors);
        }
        match &metric.source {
            MetricSource::Param { .. } | MetricSource::State { .. } => {
                if metric.display {
                    rule(
                        4,
                        Some(key),
                        "a Param/State metric must not produce display rows".to_owned(),
                        errors,
                    );
                }
            }
            MetricSource::Derived { program, args } => {
                match registry.program(*program) {
                    Some(program) => {
                        if let Err(detail) =
                            program_types_ok(program, registry, ProgramKind::Derived, args.len(), 0)
                        {
                            rule(4, Some(key), format!("derived metric: {detail}"), errors);
                        }
                    }
                    None => rule(
                        4,
                        Some(key),
                        "derived metric program index out of range".to_owned(),
                        errors,
                    ),
                }
                for arg in args {
                    if arg.index() as usize >= metric_count {
                        rule(
                            4,
                            Some(key),
                            "derived metric argument references a missing metric".to_owned(),
                            errors,
                        );
                    }
                }
            }
            MetricSource::Aggregate {
                filter,
                metric: inner,
                ..
            } => {
                if !tags_exist(filter, registry) {
                    rule(
                        4,
                        Some(key),
                        "aggregate filter references a missing tag".to_owned(),
                        errors,
                    );
                }
                if inner.index() as usize >= metric_count {
                    rule(
                        4,
                        Some(key),
                        "aggregate references a missing metric".to_owned(),
                        errors,
                    );
                } else {
                    // An aggregate projects over elements; a metric declared by
                    // both roles has no single answer.
                    let mut in_elements = false;
                    let mut in_lines = false;
                    for def in &registry.element_defs {
                        if !def.metrics.contains(inner) {
                            continue;
                        }
                        match def.role {
                            Role::Element => in_elements = true,
                            Role::Line => in_lines = true,
                            _ => {}
                        }
                    }
                    if in_elements && in_lines {
                        rule(
                            4,
                            Some(key),
                            "aggregate crosses roles".to_owned(),
                            errors,
                        );
                    }
                }
            }
            MetricSource::ObjectCount { filter, .. } => {
                if !tags_exist(filter, registry) {
                    rule(
                        4,
                        Some(key),
                        "object count filter references a missing tag".to_owned(),
                        errors,
                    );
                }
            }
            _ => {}
        }
        let _ = metric_id;
    }

    // No metric may (transitively) be defined in terms of itself.
    let mut color = vec![0u8; metric_count];
    for start in 0..metric_count {
        if color[start] != 0 {
            continue;
        }
        color[start] = 1;
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((node, cursor)) = stack.last_mut() {
            let refs = metric_refs(registry, &registry.metrics[*node]);
            if *cursor < refs.len() {
                let next = refs[*cursor];
                *cursor += 1;
                match color[next] {
                    0 => {
                        color[next] = 1;
                        stack.push((next, 0));
                    }
                    1 => {
                        rule(
                            4,
                            Some(registry.metrics[next].key.as_str()),
                            "a metric reference cycle".to_owned(),
                            errors,
                        );
                        color[next] = 2;
                    }
                    _ => {}
                }
            } else {
                color[*node] = 2;
                stack.pop();
            }
        }
    }

    // Definitions declare their metrics; bounds are checked against the owning
    // definition.
    for def in &registry.element_defs {
        let key = def.key.as_str();
        for metric in &def.metrics {
            let metric = match registry.metric(*metric) {
                Some(metric) => metric,
                None => {
                    rule(4, Some(key), "definition references a missing metric".to_owned(), errors);
                    continue;
                }
            };
            match &metric.source {
                MetricSource::NodeVoltage { net, .. } => {
                    if net.net as usize >= def.build.nets.len() {
                        rule(4, Some(key), "metric references a missing network".to_owned(), errors);
                    }
                }
                MetricSource::BranchCurrent { part, .. }
                | MetricSource::CoreColumn { part, .. } => {
                    if part.prim as usize >= def.build.prims.len() {
                        rule(4, Some(key), "metric references a missing primitive".to_owned(), errors);
                    }
                }
                MetricSource::Param { param } => {
                    if param.index() as usize >= def.params.len() {
                        rule(4, Some(key), "metric references a missing parameter".to_owned(), errors);
                    }
                }
                MetricSource::State { slot } => {
                    if slot.index() as usize >= def.states.len() {
                        rule(4, Some(key), "metric references a missing state slot".to_owned(), errors);
                    }
                }
                MetricSource::ObjectCount { .. }
                | MetricSource::System { .. }
                | MetricSource::Aggregate { .. } => {
                    rule(
                        4,
                        Some(key),
                        "ObjectCount/System/Aggregate metrics belong in system metrics".to_owned(),
                        errors,
                    );
                }
                _ => {}
            }
        }
    }

    // Port metrics are resolved against the port itself.
    for metric in &registry.port_metrics {
        let metric = match registry.metric(*metric) {
            Some(metric) => metric,
            None => {
                rule(4, None, "port metrics reference a missing metric".to_owned(), errors);
                continue;
            }
        };
        match &metric.source {
            MetricSource::PinVoltage { .. }
            | MetricSource::PinCurrent
            | MetricSource::PinConnected
            | MetricSource::AlarmLevel
            | MetricSource::Derived { .. } => {}
            _ => rule(
                4,
                Some(metric.key.as_str()),
                "port metrics must be pin quantities".to_owned(),
                errors,
            ),
        }
    }

    // System metrics are resolved against the whole world.
    for metric in &registry.system_metrics {
        let metric = match registry.metric(*metric) {
            Some(metric) => metric,
            None => {
                rule(4, None, "system metrics reference a missing metric".to_owned(), errors);
                continue;
            }
        };
        match &metric.source {
            MetricSource::System { .. }
            | MetricSource::ObjectCount { .. }
            | MetricSource::Aggregate { .. }
            | MetricSource::Derived { .. } => {}
            _ => rule(
                4,
                Some(metric.key.as_str()),
                "system metrics must be system-wide quantities".to_owned(),
                errors,
            ),
        }
    }

    let arg_in = |args: &[Id<Metric>], list: &[Id<Metric>]| {
        args.iter().all(|arg| list.contains(arg))
    };

    for alarm in &registry.rules.alarms {
        let program = match registry.program(alarm.program) {
            Some(program) => program,
            None => {
                rule(4, None, "alarm program index out of range".to_owned(), errors);
                continue;
            }
        };
        if let Err(detail) = program_types_ok(
            program,
            registry,
            ProgramKind::Rule,
            alarm.args.len(),
            registry.rules.stats.len(),
        ) {
            rule(
                4,
                None,
                format!("alarm {}: {detail}", alarm.code),
                errors,
            );
        }
        for arg in &alarm.args {
            if arg.index() as usize >= metric_count {
                rule(
                    4,
                    None,
                    format!("alarm {}: argument references a missing metric", alarm.code),
                    errors,
                );
            }
        }
        match alarm.subject {
            AlarmSubject::System => {
                if !arg_in(&alarm.args, &registry.system_metrics) {
                    rule(
                        4,
                        None,
                        format!("alarm {}: system arguments must be system metrics", alarm.code),
                        errors,
                    );
                }
            }
            AlarmSubject::Element | AlarmSubject::Line => {
                let role = if alarm.subject == AlarmSubject::Element {
                    Role::Element
                } else {
                    Role::Line
                };
                for def in &registry.element_defs {
                    if def.role != role || !alarm.filter.matches(&def.tags) {
                        continue;
                    }
                    if !arg_in(&alarm.args, &def.metrics) {
                        rule(
                            4,
                            Some(def.key.as_str()),
                            format!(
                                "alarm {}: argument is not declared by this definition",
                                alarm.code
                            ),
                            errors,
                        );
                    }
                }
            }
            AlarmSubject::Pin => {
                if !arg_in(&alarm.args, &registry.port_metrics) {
                    rule(
                        4,
                        None,
                        format!("alarm {}: pin arguments must be port metrics", alarm.code),
                        errors,
                    );
                }
            }
        }
    }

    for stat in &registry.rules.stats {
        if stat.metric.index() as usize >= metric_count {
            rule(4, None, "stat rule references a missing metric".to_owned(), errors);
        }
        if !tags_exist(&stat.filter, registry) {
            rule(4, None, "stat filter references a missing tag".to_owned(), errors);
        }
    }

    for objective in &registry.rules.objectives {
        match registry.program(objective.program) {
            Some(program) => {
                if let Err(detail) = program_types_ok(
                    program,
                    registry,
                    ProgramKind::Rule,
                    objective.args.len(),
                    registry.rules.stats.len(),
                ) {
                    rule(
                        4,
                        None,
                        format!("objective {}: {detail}", objective.code),
                        errors,
                    );
                }
            }
            None => rule(
                4,
                None,
                format!("objective {}: program index out of range", objective.code),
                errors,
            ),
        }
        if !arg_in(&objective.args, &registry.system_metrics) {
            rule(
                4,
                None,
                format!("objective {}: arguments must be system metrics", objective.code),
                errors,
            );
        }
        match objective.duration {
            Some(duration) if !duration.is_finite() || duration < 0.0 => rule(
                4,
                None,
                format!("objective {}: duration must be finite and non-negative", objective.code),
                errors,
            ),
            _ => {}
        }
    }
}

/// Checks one stack program's instruction set, argument/statistic/table indices
/// and stack shape.
fn program_types_ok(
    program: &ExprProgram,
    registry: &Registry,
    kind: ProgramKind,
    arg_count: usize,
    stat_count: usize,
) -> Result<(), String> {
    let mut stack: Vec<crate::prim::Ty> = Vec::new();
    let pop = |stack: &mut Vec<crate::prim::Ty>| {
        stack
            .pop()
            .ok_or_else(|| "the program stack underflows".to_owned())
    };
    for (index, instr) in program.instrs.iter().enumerate() {
        match instr {
            Instr::Push(_) => stack.push(crate::prim::Ty::Real),
            Instr::PushInt(_) => stack.push(crate::prim::Ty::Int),
            Instr::PushBool(_) => stack.push(crate::prim::Ty::Bool),
            Instr::Arg(arg) => {
                if *arg as usize >= arg_count {
                    return Err(format!("instruction {index} reads a missing argument"));
                }
                stack.push(crate::prim::Ty::Real);
            }
            Instr::Stat(stat) => {
                if kind != ProgramKind::Rule {
                    return Err("a derived metric program cannot read statistics".to_owned());
                }
                if *stat as usize >= stat_count {
                    return Err(format!("instruction {index} reads a missing statistic"));
                }
                stack.push(crate::prim::Ty::Real);
            }
            Instr::Limit(limit) => {
                if kind != ProgramKind::Rule {
                    return Err("a derived metric program cannot read thresholds".to_owned());
                }
                if matches!(limit, LimitKind::VoltagePlus | LimitKind::VoltageMinus) {
                    pop(&mut stack)?;
                }
                stack.push(crate::prim::Ty::Real);
            }
            Instr::Param(_) | Instr::State(_) | Instr::Dim(_) | Instr::Global(_) => {
                return Err(format!(
                    "instruction {index} is a plan instruction, not allowed here"
                ));
            }
            Instr::ToReal => {
                pop(&mut stack)?;
                stack.push(crate::prim::Ty::Real);
            }
            Instr::Neg => {
                let value = pop(&mut stack)?;
                stack.push(if value == crate::prim::Ty::Int {
                    crate::prim::Ty::Int
                } else {
                    crate::prim::Ty::Real
                });
            }
            Instr::Add | Instr::Sub | Instr::Mul | Instr::Div | Instr::Min | Instr::Max => {
                let b = pop(&mut stack)?;
                let a = pop(&mut stack)?;
                stack.push(if a == crate::prim::Ty::Int && b == crate::prim::Ty::Int {
                    crate::prim::Ty::Int
                } else {
                    crate::prim::Ty::Real
                });
            }
            Instr::Cmp(_) | Instr::And | Instr::Or => {
                pop(&mut stack)?;
                pop(&mut stack)?;
                stack.push(crate::prim::Ty::Bool);
            }
            Instr::Not => {
                pop(&mut stack)?;
                stack.push(crate::prim::Ty::Bool);
            }
            Instr::Select => {
                pop(&mut stack)?;
                let yes = pop(&mut stack)?;
                pop(&mut stack)?;
                stack.push(yes);
            }
            Instr::Table { table, column } => {
                match registry.table(*table) {
                    Some(table) => {
                        if *column as usize >= table.columns.len() {
                            return Err(format!("instruction {index} reads a missing column"));
                        }
                    }
                    None => {
                        return Err(format!("instruction {index} reads a missing data table"));
                    }
                }
                pop(&mut stack)?;
                stack.push(crate::prim::Ty::Real);
            }
            Instr::Agg(_) => stack.push(crate::prim::Ty::Real),
        }
    }
    let expected = match kind {
        ProgramKind::Rule => crate::prim::Ty::Bool,
        ProgramKind::Derived => crate::prim::Ty::Real,
    };
    match stack.as_slice() {
        [only] if *only == expected => Ok(()),
        [] => Err("the program leaves the stack empty".to_owned()),
        [_] => Err("the program returns the wrong type".to_owned()),
        _ => Err("the program leaves more than one value on the stack".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccineud_util::Id;

    #[test]
    fn the_baseline_content_pack_validates() {
        let registry = ccineud_common::content::build();
        let errors = validate(&registry);
        assert!(
            errors.is_empty(),
            "baseline content failed validation: {errors:#?}"
        );
    }

    fn rule4(registry: &Registry) -> Vec<ContentErrorItem> {
        validate(registry)
            .into_iter()
            .filter(|item| item.rule.0 == 4)
            .collect()
    }

    fn metric_id(registry: &Registry, key: &str) -> Id<Metric> {
        registry
            .metrics
            .iter()
            .position(|metric| metric.key.as_str() == key)
            .map(|index| Id::new(index as u32))
            .expect("the metric exists")
    }

    fn def_index(registry: &Registry, key: &str) -> usize {
        registry
            .element_defs
            .iter()
            .position(|def| def.key.as_str() == key)
            .expect("the definition exists")
    }

    #[test]
    fn param_metrics_must_not_be_displayed() {
        let mut registry = ccineud_common::content::build();
        let metric = metric_id(&registry, "metric.element.load");
        registry.metrics[metric.index() as usize].display = true;
        let errors = rule4(&registry);
        assert_eq!(errors.len(), 1, "{errors:#?}");
        assert!(errors[0].detail.contains("Param/State"));
    }

    #[test]
    fn a_rule_argument_must_be_declared_by_every_matching_definition() {
        use ccineud_common::registry::{AlarmLevel, AlarmRule, CmpOp, L10nKey, TagFilter, TagSet};
        let mut registry = ccineud_common::content::build();
        let load_metric = metric_id(&registry, "metric.element.load");
        registry.programs.push(ExprProgram::new(vec![
            Instr::Arg(0),
            Instr::Push(10.0),
            Instr::Cmp(CmpOp::Gt),
        ]));
        let program = Id::new((registry.programs.len() - 1) as u32);
        let mut tags = TagSet::new();
        tags.insert(registry.tag_id("load").expect("the load tag exists"));
        registry.rules.alarms.push(AlarmRule {
            code: 7,
            level: AlarmLevel::Warning,
            subject: AlarmSubject::Element,
            filter: TagFilter {
                all: tags,
                ..TagFilter::default()
            },
            program,
            args: vec![load_metric],
            group: None,
            text_key: L10nKey::new("alarm.load"),
        });
        let errors = rule4(&registry);
        assert!(
            errors.iter().any(|item| {
                item.key.as_ref().map(|key| key.as_str()) == Some("element.load.residential")
                    && item.detail.contains("not declared")
            }),
            "{errors:#?}"
        );
    }

    #[test]
    fn a_rule_program_must_return_a_bool() {
        use ccineud_common::registry::{AlarmLevel, AlarmRule, L10nKey, TagFilter};
        let mut registry = ccineud_common::content::build();
        registry.programs.push(ExprProgram::new(vec![Instr::Push(1.0)]));
        let program = Id::new((registry.programs.len() - 1) as u32);
        registry.rules.alarms.push(AlarmRule {
            code: 8,
            level: AlarmLevel::Error,
            subject: AlarmSubject::System,
            filter: TagFilter::default(),
            program,
            args: Vec::new(),
            group: None,
            text_key: L10nKey::new("alarm.bad"),
        });
        let errors = rule4(&registry);
        assert!(
            errors.iter().any(|item| item.detail.contains("wrong type")),
            "{errors:#?}"
        );
    }

    #[test]
    fn derived_metrics_must_not_cycle() {
        let mut registry = ccineud_common::content::build();
        registry.programs.push(ExprProgram::new(vec![Instr::Arg(0)]));
        let program = Id::new((registry.programs.len() - 1) as u32);
        let index = registry.metrics.len() as u32;
        let unit = registry.metrics[0].unit;
        registry.metrics.push(Metric {
            key: ccineud_common::registry::Key::new("metric.cycle"),
            name_key: ccineud_common::registry::L10nKey::new("metric.cycle"),
            unit,
            decimals: 0,
            source: MetricSource::Derived {
                program,
                args: vec![Id::new(index)],
            },
            display: false,
        });
        let errors = rule4(&registry);
        assert!(
            errors.iter().any(|item| item.detail.contains("cycle")),
            "{errors:#?}"
        );
    }

    #[test]
    fn object_count_metrics_belong_in_system_metrics() {
        let mut registry = ccineud_common::content::build();
        let metric = metric_id(&registry, "metric.bus.nodes");
        let bus = def_index(&registry, "element.bus");
        registry.element_defs[bus].metrics.push(metric);
        let errors = rule4(&registry);
        assert!(
            errors.iter().any(|item| item.detail.contains("ObjectCount")),
            "{errors:#?}"
        );
    }

    #[test]
    fn objective_durations_must_be_finite_and_non_negative() {
        use ccineud_common::registry::{L10nKey, ObjectiveRule};
        let mut registry = ccineud_common::content::build();
        let program = registry
            .rules
            .objectives
            .first()
            .map(|objective| objective.program)
            .expect("the baseline declares an objective");
        registry.rules.objectives.push(ObjectiveRule {
            code: 99,
            program,
            args: Vec::new(),
            duration: Some(-1.0),
            text_key: L10nKey::new("objective.bad"),
        });
        let errors = rule4(&registry);
        assert!(
            errors.iter().any(|item| item.detail.contains("duration")),
            "{errors:#?}"
        );
    }

    #[test]
    fn schema_is_known() {
        let registry = ccineud_common::content::build();
        assert_eq!(registry.schema, SCHEMA);
    }

    #[test]
    fn every_definition_and_preset_compiles_a_plan() {
        let registry = ccineud_common::content::build();
        for (index, def) in registry.element_defs.iter().enumerate() {
            let id = Id::new(index as u32);
            let dims: Vec<Vec<u32>> = if def.presets.is_empty() {
                vec![def.default_dims().0]
            } else {
                def.presets.iter().map(|p| p.dims.0.clone()).collect()
            };
            for dim in dims {
                let plan = crate::plan::compile(id, def, &dim).unwrap_or_else(|code| {
                    panic!(
                        "{} with dims {:?} does not compile: {code:?}",
                        def.key.as_str(),
                        dim
                    )
                });
                assert_eq!(plan.def, id);
            }
        }
    }
}

