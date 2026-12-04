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
    ElementDef, MatSpec, NetDef, Predicate, PrimDef, Registry, Role, TileGenerator,
    TILES_PER_CHUNK,
};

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
    for port in &def.route_ports {
        if !keys.insert(port.key.as_str()) {
            rule(9, Some(key), "duplicate route port key".to_owned(), errors);
        }
    }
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
    for rule_item in &registry.rules.alarms {
        for arg in &rule_item.args {
            if arg.index() as usize >= registry.metrics.len() {
                rule(4, None, "alarm argument references a missing metric".to_owned(), errors);
            }
        }
        if rule_item.program.index() as usize >= registry.programs.len() {
            rule(4, None, "alarm program index out of range".to_owned(), errors);
        }
    }
    for stat in &registry.rules.stats {
        if stat.metric.index() as usize >= registry.metrics.len() {
            rule(4, None, "stat metric index out of range".to_owned(), errors);
        }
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

