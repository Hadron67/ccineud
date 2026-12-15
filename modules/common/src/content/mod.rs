//! The first behavior pack, gated behind the `content` Cargo feature.
//!
//! Only `ccineud-main` enables this feature. Render depends on the same crate
//! with the feature off and therefore compiles without any of this module: the
//! behavior pack is not part of the render binary and cannot be reached from it.
//!
//! A [`ContentSource`] constructs the complete [`BehaviorPack`] when a document
//! needs content: element and line definitions, tile types and their state
//! ranges, and terrain presets. The pack is installed into the document's world
//! and is never patched afterwards.
//!
//! Resource data (localization strings, element metadata, single-line symbols and
//! 3D models) belongs to the client's global resource pack and is not built here.
//! Behavior definitions that still reference localization entries use stable
//! [`crate::registry::RegistryKey`] strings; the server does not resolve them.
//!
//! Construction contract (the determinism the content hash depends on):
//! * one builder per behavior table, filled in a fixed phase order: tags, tiles,
//!   terrain presets, then definitions that reference them;
//! * references within the pack are resolved by stable key (`Registry::find`),
//!   never by insertion order;
//! * every table is sealed by [`crate::registry::RegistryBuilder`] or
//!   [`crate::registry::tile::TileRegistryBuilder`], which sort by stable key;
//! * the hash is computed last, from the sealed tables.
//!
//! The module is a scaffold: the builder shapes are fixed and a small
//! structural skeleton is present. The full first-version device list, real
//! electrical parameters and art are tracked in `doc/todo.md`.

#![allow(dead_code)]
#![allow(unused_mut)]
#![allow(unused_variables)]

mod elements;
mod lines;
mod maps;
mod tags;
mod tiles;

use std::fmt;

use crate::registry::{BehaviorPack, ContentHash, RegistryBuildError, SCHEMA_VERSION};

/// Content assembly failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentError {
    /// A table could not be sealed (duplicate or empty key).
    Build(RegistryBuildError),
    /// A behavior definition references a key that no built table contains.
    MissingReference(Box<str>),
    /// A definition is internally inconsistent (wrong bounds, empty variants,
    /// mismatched port counts).
    Invalid(Box<str>),
}

impl From<RegistryBuildError> for ContentError {
    /// Wraps a table construction failure.
    fn from(error: RegistryBuildError) -> ContentError {
        ContentError::Build(error)
    }
}

impl fmt::Display for ContentError {
    /// Human-readable description for startup diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContentError::Build(error) => write!(f, "table construction failed: {error}"),
            ContentError::MissingReference(key) => write!(f, "missing reference `{key}`"),
            ContentError::Invalid(reason) => write!(f, "invalid content: {reason}"),
        }
    }
}

/// A source of behavior content: the seam that keeps the engine independent of
/// the content format.
///
/// The first implementation is a Rust constructor ([`BuiltinContent`]); a data
/// file or an external behavior pack can implement the same trait later without
/// touching main or render. Whatever the source, the schema version and content
/// hash contract does not change. A resource pack is client-owned and is not
/// produced by this trait.
pub trait ContentSource {
    /// Behavior-pack schema version this source produces.
    fn schema(&self) -> u16 {
        SCHEMA_VERSION
    }

    /// Builds the full behavior pack. Must be deterministic: two calls return
    /// the same tables with the same content hash.
    fn build(&self) -> Result<BehaviorPack, ContentError>;
}

/// The first behavior pack: the definitions that ship with the game.
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinContent;

impl BuiltinContent {
    /// The singleton content source.
    pub const fn new() -> BuiltinContent {
        BuiltinContent
    }
}

impl ContentSource for BuiltinContent {
    /// Builds the built-in behavior pack through the phase-ordered assembly
    /// below.
    fn build(&self) -> Result<BehaviorPack, ContentError> {
        assemble()
    }
}

/// Builds the built-in behavior pack.
///
/// The main-side content provider calls this to obtain the pack for a new
/// document; validating the result is the caller's responsibility. A failure is
/// a content build defect.
pub fn build_builtin() -> Result<BehaviorPack, ContentError> {
    assemble()
}

/// Phase-ordered assembly of every behavior table.
///
/// The order is the dependency order documented in the module comment; each
/// builder receives the already sealed tables it references. Resource data is
/// not assembled here.
fn assemble() -> Result<BehaviorPack, ContentError> {
    let tag = tags::build()?;
    let tiles = tiles::build()?;
    let map_preset = maps::presets(&tiles)?;
    let element_def = elements::build(&tag)?;
    let line_def = lines::build(&tag)?;

    let mut pack = BehaviorPack {
        schema: SCHEMA_VERSION,
        content_hash: ContentHash::ZERO,
        tag,
        tiles,
        map_preset,
        element_def,
        line_def,
    };
    pack.content_hash = pack.recompute_hash();
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::build_builtin;
    use crate::expression::{EvalScope, Function, ParamSource, Type, Value};
    use crate::registry::element::ElementDef;
    use crate::registry::element::ElementPrimitive;
    use crate::registry::BehaviorPack;

    fn element<'a>(pack: &'a BehaviorPack, key: &str) -> &'a ElementDef {
        let id = pack
            .element_def
            .find(key)
            .unwrap_or_else(|| panic!("missing element `{key}`"));
        pack.element_def
            .get(id)
            .unwrap_or_else(|| panic!("element `{key}` is absent"))
    }

    fn port_nets(def: &ElementDef) -> Vec<Vec<u16>> {
        def.ports
            .iter()
            .map(|port| {
                port.sorted_nets()
                    .iter()
                    .map(|net| net.index())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn generator_pairs(def: &ElementDef) -> Vec<(u16, u16)> {
        let [ElementPrimitive::Generator { ports, .. }] = &def.primitives[..] else {
            panic!("expected exactly one generator primitive");
        };
        ports
            .iter()
            .map(|(first, second)| (first.index(), second.index()))
            .collect()
    }

    fn default_formals(function: &Function, def: &ElementDef) -> Vec<Value> {
        function
            .typ()
            .formal_args
            .iter()
            .map(|argument| match &argument.source {
                ParamSource::Param(index) => def.params[*index as usize].default.clone(),
                other => panic!("unexpected formal argument source {other:?}"),
            })
            .collect()
    }

    struct Scope(Vec<Value>);

    impl EvalScope for Scope {
        fn param(&self, index: u32) -> Option<Value> {
            self.0.get(index as usize).cloned()
        }
    }

    fn matrix_rank(data: &[f64], size: usize) -> usize {
        let mut matrix = data.to_vec();
        let mut rank = 0;
        for column in 0..size {
            let Some(pivot) = (rank..size).find(|row| matrix[row * size + column].abs() > 1e-9)
            else {
                continue;
            };
            if pivot != rank {
                for offset in 0..size {
                    matrix.swap(rank * size + offset, pivot * size + offset);
                }
            }
            let pivot_value = matrix[rank * size + column];
            for row in rank + 1..size {
                let factor = matrix[row * size + column] / pivot_value;
                for offset in column..size {
                    matrix[row * size + offset] -= factor * matrix[rank * size + offset];
                }
            }
            rank += 1;
        }
        rank
    }

    #[test]
    fn builtin_pack_validates_and_declares_new_elements() {
        let pack = build_builtin().expect("built-in content builds");
        assert_eq!(pack.validate(), Ok(()));
        for (key, port_count, param_count) in [
            ("element.generator.star", 4, 9),
            ("element.generator.delta", 3, 9),
            ("element.breaker.3p", 6, 1),
            ("element.grounding", 1, 1),
            ("element.transformer.dyn11", 7, 3),
        ] {
            let def = element(&pack, key);
            assert_eq!(def.ports.len(), port_count, "{key}: port count");
            assert_eq!(def.params.len(), param_count, "{key}: parameter count");
        }
    }

    #[test]
    fn multiphase_generators_wire_star_and_delta() {
        let pack = build_builtin().expect("built-in content builds");
        let star = element(&pack, "element.generator.star");
        assert_eq!(port_nets(star), vec![vec![0], vec![1], vec![2], vec![3]]);
        assert_eq!(generator_pairs(star), vec![(0, 3), (1, 3), (2, 3)]);

        let delta = element(&pack, "element.generator.delta");
        assert_eq!(port_nets(delta), vec![vec![0], vec![1], vec![2]]);
        assert_eq!(generator_pairs(delta), vec![(0, 1), (1, 2), (2, 0)]);
    }

    #[test]
    fn three_phase_breaker_uses_three_resistors_with_one_closed_parameter() {
        let pack = build_builtin().expect("built-in content builds");
        let def = element(&pack, "element.breaker.3p");
        assert_eq!(
            port_nets(def),
            vec![vec![0], vec![2], vec![4], vec![1], vec![3], vec![5]]
        );
        let mut windings = Vec::new();
        for primitive in &def.primitives {
            let ElementPrimitive::Resistor {
                r,
                in_port,
                out_port,
            } = primitive
            else {
                panic!("the three-phase breaker contains only resistors");
            };
            let formal_args = &r.typ().formal_args;
            assert_eq!(formal_args.len(), 1);
            assert_eq!(formal_args[0].source, ParamSource::Param(0));
            windings.push((in_port.index(), out_port.index()));
        }
        assert_eq!(windings, vec![(0, 1), (2, 3), (4, 5)]);
        assert_eq!(def.params.len(), 1);
        assert_eq!(def.params[0].name.as_str(), "closed");
        assert_eq!(def.params[0].default, Value::Bool(true));
    }

    #[test]
    fn grounding_element_grounds_its_port_through_the_resistance_parameter() {
        let pack = build_builtin().expect("built-in content builds");
        let def = element(&pack, "element.grounding");
        assert_eq!(port_nets(def), vec![vec![0]]);
        assert_eq!(def.params.len(), 1);
        assert_eq!(def.params[0].name.as_str(), "resistance");
        assert_eq!(def.params[0].typ, Type::F64);
        assert_eq!(def.params[0].default, Value::F64(0.0));
        assert_eq!(def.params[0].min, Some(Value::F64(0.0)));
        let [ElementPrimitive::Ground { resistance, net }] = &def.primitives[..] else {
            panic!("expected exactly one ground primitive");
        };
        assert_eq!(net.index(), 0);
        assert_eq!(
            resistance.typ().formal_args[0].source,
            ParamSource::Param(0)
        );
    }

    #[test]
    fn dyn11_transformer_builds_a_six_winding_full_rank_matrix() {
        let pack = build_builtin().expect("built-in content builds");
        let def = element(&pack, "element.transformer.dyn11");
        assert_eq!(
            port_nets(def),
            vec![
                vec![0],
                vec![1],
                vec![2],
                vec![3],
                vec![4],
                vec![5],
                vec![6],
            ]
        );
        let names: Vec<&str> = def.params.iter().map(|param| param.name.as_str()).collect();
        assert_eq!(names, vec!["ratio", "leakage", "magnetizing"]);
        assert_eq!(def.params[0].default, Value::F64(10.0));
        assert_eq!(def.params[0].min, Some(Value::F64(0.001)));
        assert_eq!(def.params[1].default, Value::F64(0.05));
        assert_eq!(def.params[1].min, Some(Value::F64(0.0)));
        assert_eq!(def.params[2].default, Value::F64(1.0));
        assert_eq!(def.params[2].min, Some(Value::F64(0.0001)));

        let [ElementPrimitive::MutualNetwork { ports, l0, l0_mat }] = &def.primitives[..] else {
            panic!("expected exactly one mutual network primitive");
        };
        let winding_nets: Vec<(u16, u16)> = ports
            .iter()
            .map(|(first, second)| (first.index(), second.index()))
            .collect();
        assert_eq!(
            winding_nets,
            vec![(0, 1), (1, 2), (2, 0), (3, 6), (4, 6), (5, 6)]
        );
        assert_eq!(l0.typ().formal_args[0].source, ParamSource::Param(2));
        assert_eq!(
            l0_mat
                .typ()
                .formal_args
                .iter()
                .map(|argument| argument.source.clone())
                .collect::<Vec<_>>(),
            vec![ParamSource::Param(0), ParamSource::Param(1)]
        );

        let magnetizing = l0
            .eval(&Scope(default_formals(l0, def)))
            .expect("l0 evaluates");
        assert_eq!(magnetizing, Value::F64(1.0));

        let matrix = l0_mat
            .eval(&Scope(default_formals(l0_mat, def)))
            .expect("l0 matrix evaluates");
        let Value::Matrix { rows, cols, data } = matrix else {
            panic!("l0 matrix is not a matrix");
        };
        assert_eq!((rows, cols), (6, 6));

        let ratio = 10.0;
        let leakage = 0.05;
        let turns_ratio = ratio * 3.0f64.sqrt();
        let hv_diagonal = turns_ratio * turns_ratio * (1.0 + leakage);
        let lv_diagonal = 1.0 + leakage;
        let mut expected = vec![0.0; 36];
        for phase in 0..3 {
            expected[phase * 6 + phase] = hv_diagonal;
            expected[(phase + 3) * 6 + phase + 3] = lv_diagonal;
            expected[phase * 6 + phase + 3] = turns_ratio;
            expected[(phase + 3) * 6 + phase] = turns_ratio;
        }
        for (index, (actual, expected)) in data.iter().zip(&expected).enumerate() {
            assert!(
                (actual - expected).abs() < 1e-9,
                "matrix entry {index}: {actual} != {expected}"
            );
        }
        assert_eq!(matrix_rank(&data, 6), 6);
    }
}
