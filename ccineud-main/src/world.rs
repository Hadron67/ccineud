use std::collections::BTreeMap;

use ccineud_common::world::terrain::ServerChunkMap;
use ccineud_common::world::{Element, Line};
use ccineud_core::model::Element as CoreElement;
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;

/// SCAFFOLDING ITEM
///
/// Correspondence between the shared object world and the compiled circuit.
///
/// The shared world addresses electrical objects by its own slot handles, the
/// core netlist addresses the mirrored element by [`Id<CoreElement>`]. Main builds both
/// from the same [`ccineud_common::world::World`], so it owns this map; render
/// never sees it. A core element with no entry here has no world counterpart (for
/// example a ground element the compiler injects).
///
/// The map is rebuilt together with the circuit whenever the shared world
/// changes; a stale binding must not outlive a recompilation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CircuitBindings {
    /// Core element of every world element the circuit models.
    pub elements: BTreeMap<Id<Element>, Id<CoreElement>>,
    /// Core element of every world line.
    pub lines: BTreeMap<Id<Line>, Id<CoreElement>>,
}

/// SCAFFOLDING ITEM
///
/// Main-side extra data of one open document: everything main keeps that is not
/// part of the shared [`ccineud_common::world::SharedDocumentPart`].
///
/// This is the concrete `E` of main's [`ccineud_common::world::Document`], and
/// therefore of the authoritative workspace in [`crate::game::Game`]. It is
/// derived from the document's shared part and never crosses the wire: the
/// authoritative terrain (generator, loading tickets and the loaded chunk
/// window), the compiled circuit and the bindings between the two.
///
/// Invariants:
/// * `terrain.info()` equals the owning document's `shared.terrain`;
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * the extra data is rebuilt whenever the shared world is reloaded, never
///   edited independently of it.
#[derive(Debug)]
pub struct DocumentRuntime {
    /// Authoritative terrain of the document.
    pub terrain: ServerChunkMap,
    /// Compiled simulation circuit.
    pub circuit: Circuit,
    /// Bindings between the circuit and the world electrical elements.
    pub bindings: CircuitBindings,
}
