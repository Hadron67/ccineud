//! Allocation profile of the symbolic and numeric LU path.
//!
//! This is a reporting test, not a hot-path assertion: it prints allocation
//! counts/bytes for compilation, numeric build, one `SymbolicLu::factor` and one
//! `SparseLu` clone, so a structural copy can be distinguished from elimination
//! work. It is `#[ignore]` by default.
//!
//! A counting global allocator records how many heap allocations (and bytes)
//! each stage of the sparse solve performs: compilation (symbolic analysis),
//! the numeric product build, one `SymbolicLu::factor` call — the per-rebuild
//! cost — and one `SparseLu::clone`, which copies exactly the structure that
//! `factor` copies. Comparison of the last two isolates structure copying from
//! the numeric elimination.
//!
//! The access structure is stored in flat column tables (`linalg::columns`), so
//! `factor` copies a fixed handful of buffers instead of allocating one column
//! per elimination step. The two structure copies therefore assert a constant
//! bound, which fails again if a nested per-column container comes back.
//!
//! ```text
//! CCINEUD_GRID=80 cargo test -p ccineud-core --release --test alloc_profile \
//!     -- --ignored --nocapture
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use ccineud_core::model::{ElementData, Netlist, Node};
use ccineud_util::id::Id;

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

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

fn snapshot() -> (usize, usize) {
    (
        ALLOCS.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
    )
}

/// `(allocations, bytes, elapsed)` of `f`.
fn measure<T>(f: impl FnOnce() -> T) -> (T, usize, usize, std::time::Duration) {
    let before = snapshot();
    let start = std::time::Instant::now();
    let value = f();
    let elapsed = start.elapsed();
    let after = snapshot();
    (value, after.0 - before.0, after.1 - before.1, elapsed)
}

fn grid(nb: usize) -> (Netlist, Vec<Id<Node>>) {
    let mut netlist = Netlist::new();
    let mut nodes = Vec::with_capacity(nb * nb);
    for _ in 0..nb * nb {
        nodes.push(netlist.add_node());
    }
    netlist.set_preferred_reference(nodes[0], true);
    for row in 0..nb {
        for col in 0..nb {
            let index = row * nb + col;
            if col + 1 < nb {
                let resistor = netlist.add_element(ElementData::resistor(1.0));
                netlist.connect(resistor, 0, nodes[index]);
                netlist.connect(resistor, 1, nodes[index + 1]);
            }
            if row + 1 < nb {
                let resistor = netlist.add_element(ElementData::resistor(1.0));
                netlist.connect(resistor, 0, nodes[index]);
                netlist.connect(resistor, 1, nodes[index + nb]);
            }
        }
    }
    let source = netlist.add_element(ElementData::voltage_source(Some(10.0)));
    netlist.connect(source, 0, nodes[0]);
    netlist.connect(source, 1, nodes[nb * nb - 1]);
    (netlist, nodes)
}

fn report(label: &str, allocations: usize, bytes: usize, elapsed: std::time::Duration) {
    println!(
        "{label}: {elapsed:?}, {allocations} allocs, {} KiB",
        bytes / 1024
    );
}

#[test]
#[ignore = "profiling helper; run in release with --ignored --nocapture"]
fn allocation_profile() {
    use ccineud_core::compile::compile;
    use ccineud_core::solve::{BuildCtx, Numeric};

    let nb: usize = std::env::var("CCINEUD_GRID")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    let (netlist, _nodes) = grid(nb);

    let (compiled, allocations, bytes, elapsed) =
        measure(|| compile(&netlist, [false, false], 0).expect("compiles"));
    report("compile", allocations, bytes, elapsed);
    for (index, cluster) in compiled.clusters.iter().enumerate() {
        if let Some(symbolic) = &cluster.symbolic {
            let filled = symbolic.filled_pattern();
            let widest = (0..filled.cols())
                .map(|c| filled.column_rows(c).len())
                .max()
                .unwrap_or(0);
            println!(
                "cluster {index}: n={} fill_nnz={} max_col_len={widest} \
                 (dense padding would need {} MiB per array)",
                symbolic.n(),
                symbolic.fill_nnz(),
                widest * symbolic.n() as usize * 4 / (1024 * 1024)
            );
        }
    }

    let ctx = BuildCtx {
        dt: 1.0,
        scheme: ccineud_core::scheme::Scheme::Trapezoidal,
        omega: 0.0,
    };
    let (numeric, allocations, bytes, elapsed) =
        measure(|| Numeric::build(&compiled, &netlist, ctx).expect("factors"));
    report("numeric build", allocations, bytes, elapsed);

    let symbolic = compiled.clusters[0].symbolic.as_ref().expect("symbolic");
    let k = numeric.clusters[0].k_dc.as_ref().expect("k").clone();
    let n = symbolic.n() as usize;

    let (lu, allocations, bytes, elapsed) = measure(|| symbolic.factor(&k).expect("factor"));
    report("factor", allocations, bytes, elapsed);
    println!(
        "  {:.2} allocations per unknown (n = {n})",
        allocations as f64 / n as f64
    );
    // The structure copy is a fixed set of flat buffers: factor must not
    // allocate per elimination step any more.
    assert!(
        allocations <= 24,
        "factor must allocate a constant number of buffers, got {allocations} for n = {n}"
    );

    let (copied, allocations, bytes, elapsed) = measure(|| lu.clone());
    report("clone of the factors", allocations, bytes, elapsed);
    assert_eq!(copied.nnz(), lu.nnz());
    assert!(
        allocations <= 24,
        "cloning the factors must allocate a constant number of buffers, got {allocations} \
         for n = {n}"
    );

    let (_, allocations, bytes, elapsed) = measure(|| {
        let mut b = vec![1.0; n];
        let mut lu = lu;
        lu.solve(&mut b);
        b
    });
    report(
        "one solve (with rhs allocation)",
        allocations,
        bytes,
        elapsed,
    );
}
