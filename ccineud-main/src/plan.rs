//! Compiling an element definition plus its dimensions into a build plan.
//!
//! A plan is the flat, deterministic expansion the assembler executes: network
//! slots, port bindings, tap-capable slots and one entry per electrical
//! primitive with its numeric fields compiled to stack programs. Plans are
//! cached in the assembly by `(Id<ElementDef>, Dims)`.

use std::collections::BTreeMap;

use ccineud_common::registry::{
    ElementDef, Expr, Instr, MatSpec, NetDef, PartKind, PartMeta, PrimDef, SourceForm, Waveform,
};
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::prim::program::{compile_expr, Ty};

/// Kind of a network slot.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NetKind {
    /// An ordinary internal network.
    Internal,
    /// The global grounding node.
    WorldGround,
    /// The global earth node.
    Earth,
}

/// A primitive to create, with its compiled numeric fields.
#[derive(Clone, Debug)]
pub struct PrimPlan {
    /// Primitive index inside the definition.
    pub prim: u16,
    /// Part kind.
    pub kind: PartKind,
    /// Terminals, as network-slot indices.
    pub ports: Vec<u16>,
    /// Source form and waveforms (literal data).
    pub source: Option<(SourceForm, Option<Waveform>, Option<Waveform>)>,
    /// Generator phase-count dimension index.
    pub generator_dim: Option<u16>,
    /// Compiled numeric fields, in primitive declaration order.
    pub values: Vec<Vec<Instr>>,
    /// Matrix field entry count per matrix (row-major, after expansion).
    pub matrices: Vec<(u32, u32)>,
}

/// The compiled plan of one `(definition, dims)` pair.
#[derive(Clone, Debug)]
pub struct BuildPlan {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Dimensions.
    pub dims: Vec<u32>,
    /// Network slots.
    pub nets: Vec<NetKind>,
    /// Port index to network slot.
    pub ports: Vec<u16>,
    /// Tap-capable network slots.
    pub taps: Vec<u16>,
    /// Primitives in declaration order.
    pub prims: Vec<PrimPlan>,
    /// Stable part metadata.
    pub parts: Vec<PartMeta>,
}

impl BuildPlan {
    /// Number of primitives.
    pub fn prim_count(&self) -> usize {
        self.prims.len()
    }
}

/// Compiles a plan. Unsupported content (the converter primitives) fails with
/// `FieldNotSupported`; structural errors fail with a command error code.
pub fn compile(
    def_id: Id<ElementDef>,
    def: &ElementDef,
    dims: &[u32],
) -> Result<BuildPlan, ErrorCode> {
    if dims.len() != def.dims.len() || dims.iter().any(|d| *d == 0) {
        return Err(ErrorCode::DIMS_INVALID);
    }
    let mut nets = Vec::with_capacity(def.build.nets.len());
    for net in &def.build.nets {
        nets.push(match net {
            NetDef::Internal { .. } => NetKind::Internal,
            NetDef::WorldGround => NetKind::WorldGround,
            NetDef::Earth => NetKind::Earth,
        });
    }
    let mut ports: Vec<u16> = Vec::with_capacity(def.ports.len());
    for bind in &def.build.port_binds {
        if bind.net as usize >= nets.len() || bind.port as usize >= def.ports.len() {
            return Err(ErrorCode::FIELD_NOT_SUPPORTED);
        }
        ports.push(bind.net);
    }
    if ports.len() != def.ports.len() {
        return Err(ErrorCode::FIELD_NOT_SUPPORTED);
    }
    let mut prims = Vec::with_capacity(def.build.prims.len());
    let mut parts = Vec::with_capacity(def.build.prims.len());
    for (index, prim) in def.build.prims.iter().enumerate() {
        let plan = compile_prim(def, prim, index as u16)?;
        if plan.ports.iter().any(|net| *net as usize >= nets.len()) {
            return Err(ErrorCode::FIELD_NOT_SUPPORTED);
        }
        parts.push(PartMeta {
            prim: index as u16,
            sub: 0,
            kind: plan.kind,
        });
        prims.push(plan);
    }
    Ok(BuildPlan {
        def: def_id,
        dims: dims.to_vec(),
        nets,
        ports,
        taps: def.taps.clone(),
        prims,
        parts,
    })
}

fn compile_prim(def: &ElementDef, prim: &PrimDef, index: u16) -> Result<PrimPlan, ErrorCode> {
    let mut values = Vec::new();
    let mut matrices = Vec::new();
    let mut source = None;
    let mut generator_dim = None;
    let (kind, ports) = match prim {
        PrimDef::Resistor { r, a, b } => {
            values.push(compile_expr(Some(def), r, Ty::Real)?);
            (PartKind::Resistor, vec![*a, *b])
        }
        PrimDef::Capacitor { c, a, b } => {
            values.push(compile_expr(Some(def), c, Ty::Real)?);
            (PartKind::Capacitor, vec![*a, *b])
        }
        PrimDef::ResistorNetwork { r, ports } => {
            let n = ports.len().saturating_sub(1) as u32;
            push_matrix(def, r, n, &mut values, &mut matrices)?;
            (PartKind::ResistorNetwork, ports.clone())
        }
        PrimDef::CapacitorNetwork { c, ports } => {
            let n = ports.len().saturating_sub(1) as u32;
            push_matrix(def, c, n, &mut values, &mut matrices)?;
            (PartKind::CapacitorNetwork, ports.clone())
        }
        PrimDef::MutualNetwork {
            r,
            l0,
            l0_mat,
            ports,
        } => {
            let n = (ports.len() / 2) as u32;
            for expr in r {
                values.push(compile_expr(Some(def), expr, Ty::Real)?);
            }
            values.push(compile_expr(Some(def), l0, Ty::Real)?);
            push_matrix(def, l0_mat, n, &mut values, &mut matrices)?;
            (PartKind::MutualNetwork, ports.clone())
        }
        PrimDef::Source {
            form,
            dc,
            ac,
            a,
            b,
        } => {
            source = Some((*form, dc.clone(), ac.clone()));
            (PartKind::Source, vec![*a, *b])
        }
        PrimDef::Generator {
            n,
            phi,
            pm,
            p,
            j,
            d,
            kg,
            t_max,
            freq_w,
            ports,
        } => {
            generator_dim = Some(n.index() as u16);
            for expr in [phi, pm, p, j, d, kg, t_max, freq_w] {
                values.push(compile_expr(Some(def), expr, Ty::Real)?);
            }
            (PartKind::Generator, ports.clone())
        }
        PrimDef::Vsc { .. } | PrimDef::Lcc { .. } => {
            // Converter primitives are part of the closed set but are not used
            // by the first-version content; they are reported as unsupported
            // content instead of silently assembled.
            return Err(ErrorCode::FIELD_NOT_SUPPORTED);
        }
    };
    Ok(PrimPlan {
        prim: index,
        kind,
        ports,
        source,
        generator_dim,
        values,
        matrices,
    })
}

fn push_matrix(
    def: &ElementDef,
    spec: &MatSpec,
    n: u32,
    values: &mut Vec<Vec<Instr>>,
    matrices: &mut Vec<(u32, u32)>,
) -> Result<(), ErrorCode> {
    let expected_full = (n as usize) * (n as usize);
    match spec {
        MatSpec::Explicit(entries) => {
            if entries.len() != expected_full {
                return Err(ErrorCode::FIELD_NOT_SUPPORTED);
            }
            for entry in entries {
                values.push(compile_expr(Some(def), entry, Ty::Real)?);
            }
            matrices.push((n, n));
        }
        MatSpec::Symmetric(entries) => {
            let expected = (n as usize) * (n as usize + 1) / 2;
            if entries.len() != expected {
                return Err(ErrorCode::FIELD_NOT_SUPPORTED);
            }
            for entry in entries {
                values.push(compile_expr(Some(def), entry, Ty::Real)?);
            }
            matrices.push((n, n));
        }
    }
    Ok(())
}

/// Expands a symmetric upper-triangle list into a dense row-major matrix.
pub fn expand_symmetric(entries: &[f64], n: usize) -> Vec<f64> {
    let mut out = vec![0.0; n * n];
    let mut index = 0;
    for row in 0..n {
        for col in row..n {
            let value = entries.get(index).copied().unwrap_or(0.0);
            out[row * n + col] = value;
            out[col * n + row] = value;
            index += 1;
        }
    }
    out
}

/// A local cache keyed by `(definition, dims)`.
#[derive(Clone, Debug, Default)]
pub struct PlanCache {
    plans: BTreeMap<(u32, Vec<u32>), BuildPlan>,
}

impl PlanCache {
    /// An empty cache.
    pub fn new() -> PlanCache {
        PlanCache::default()
    }

    /// Number of cached plans.
    pub fn len(&self) -> usize {
        self.plans.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    /// Looks up or compiles a plan.
    pub fn get(
        &mut self,
        def_id: Id<ElementDef>,
        def: &ElementDef,
        dims: &[u32],
    ) -> Result<&BuildPlan, ErrorCode> {
        let key = (def_id.index(), dims.to_vec());
        if !self.plans.contains_key(&key) {
            let plan = compile(def_id, def, dims)?;
            self.plans.insert(key.clone(), plan);
        }
        self.plans
            .get(&key)
            .ok_or(ErrorCode::FIELD_NOT_SUPPORTED)
    }

    /// Drops every plan (used on content reload).
    pub fn clear(&mut self) {
        self.plans.clear();
    }
}

/// Keeps `Expr` referenced for downstream users that build plans themselves.
#[allow(dead_code)]
fn _expr(_: &Expr) {}
