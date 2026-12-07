//! The step hot path does not allocate.
//!
//! The architecture document promises "热路径零分配": all work buffers are
//! sized from the compiled product and reused, so a step produces no temporary
//! containers. This test warms the world up (the first step builds `Numeric`
//! and grows every scratch buffer), then counts the allocations of a plain
//! `Circuit::advance` over a span of constant step size and asserts zero.
//!
//! The measured span uses an exactly representable step so that `t` stays a
//! multiple of the ladder level; otherwise float rounding changes `dt` and the
//! numeric product is legitimately rebuilt.
//!
//! Run it in release:
//!
//! ```text
//! cargo test -p ccineud-core --release --test alloc_hot_path
//! ```
//!
//! The debug build is skipped: its per-step KCL check allocates on its own.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use ccineud_core::config::{InitTarget, InitialPlan, InitialValue, Segment};
use ccineud_core::model::{Channel, ElementData, Vsc, Waveform};
use ccineud_core::world::Circuit;

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

// The counting allocator is the only way to observe allocations from a test;
// it is confined to this test binary.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn counted() -> usize {
    ALLOCS.load(Ordering::Relaxed)
}

/// A converter station on a stiff AC grid with a pre-charged DC bus: the
/// interface Newton of this circuit runs several iterations per step.
fn vsc_world() -> Circuit {
    let mut circuit = common::CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let grid = circuit.element(ElementData::voltage_source(
        None,
        Some(Waveform::Const(1000.0)),
    ));
    circuit.connect(grid, 0, ac_bus);
    circuit.connect(grid, 1, g);
    let vsc = circuit.element(ElementData::vsc(Vsc {
        n: 1,
        beta: 1.0e3,
        k_i: 2.0e3,
        tau_i: 2.0e-3,
        p_max: 1.0e6,
        i_max: 1.0e3,
        p_loss: 0.0,
        u_dc_ref: 1000.0,
        q_ref: 200.0,
        k_aw: 1.0,
    }));
    circuit.connect(vsc, 0, ac_bus);
    circuit.connect(vsc, 1, g);
    circuit.connect(vsc, 2, dc_bus);
    circuit.connect(vsc, 3, g);
    circuit.capacitor(0.01, dc_bus, g);
    circuit.resistor(1000.0, dc_bus, g);

    let mut config = common::config_at(STEP, common::OMEGA_50);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(dc_bus),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 1000.0,
        }],
    };
    common::loaded(circuit.netlist, config)
}

/// A step that is an exact binary fraction, so `t` stays an exact multiple.
const STEP: f64 = 1.0 / 4096.0;

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "the debug KCL check allocates; run in release"
)]
fn an_accepted_step_does_not_allocate() {
    let mut world = vsc_world();

    // Warm up: compile, build `Numeric`, grow the interface scratch and let the
    // controller settle on `STEP`.
    world.advance(16.0 * STEP).expect("warm up");
    assert_eq!(world.state().dt, STEP, "the ladder level must be constant");

    let refactorizations = world.state().refactorizations;
    let until = world.state().t + 32.0 * STEP;
    let allocations = counted();
    let bytes = BYTES.load(Ordering::Relaxed);
    world.advance(until).expect("steady state advance");
    let allocations = counted() - allocations;
    let bytes = BYTES.load(Ordering::Relaxed) - bytes;
    assert_eq!(
        world.state().refactorizations,
        refactorizations,
        "the measured span must not rebuild the numeric product"
    );
    assert_eq!(world.state().t, until, "the span must be covered exactly");
    assert_eq!(
        allocations, 0,
        "a step allocated {allocations} times ({bytes} bytes) after warm-up"
    );
}
