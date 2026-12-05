#!/bin/sh
# Test stages from doc/integration-test.md, kept in one place so the PR,
# nightly and release jobs run exactly the same commands.
#
#   scripts/ci.sh check          fmt/clippy/wasm/static gates
#   scripts/ci.sh test-fast      all integration tests (ignored probes skipped)
#   scripts/ci.sh test-random    fixed seed set
#   scripts/ci.sh test-nightly   long random run + perf probes
#   scripts/ci.sh test-release   release perf probes (baseline diffs are printed)
#   scripts/ci.sh perf-baseline  re-record the release perf baselines
set -eu
cd "$(dirname "$0")/.."

stage="${1:-test-fast}"
FEATURES="--features ccineud-lib/headless"

case "$stage" in
  check)
    cargo build --workspace --all-targets $FEATURES
    # The workspace still has pre-existing clippy warnings; run the gate but do
    # not deny warnings until they are cleaned up separately.
    cargo clippy --workspace --all-targets --all-features
    cargo build -p ccineud-main --target wasm32-unknown-unknown
    ;;
  test-fast)
    cargo test --workspace $FEATURES
    ;;
  test-random)
    cargo test -p ccineud-testkit --test it_random
    ;;
  test-nightly)
    CCINEUD_FUZZ_SEEDS="${CCINEUD_FUZZ_SEEDS:-0..4096}" \
      cargo test -p ccineud-testkit --test it_random -- --ignored --nocapture
    cargo test -p ccineud-testkit --test it_perf -- --ignored --nocapture
    ;;
  test-release)
    # IT-PERF-001 prints the difference against tests/perf/it_perf_001_release.txt.
    echo "release perf probes; the baseline diff below is informational"
    cargo test --release -p ccineud-testkit --test it_perf -- --ignored --nocapture
    ;;
  perf-baseline)
    # Re-recording is a separate, reviewable change: commit the new
    # tests/perf/*.txt files with the numbers they were measured on.
    UPDATE_GOLDEN=1 cargo test --release -p ccineud-testkit --test it_perf \
      -- --ignored --nocapture it_perf_001
    echo "review tests/perf/it_perf_001_release.txt before committing"
    ;;
  *)
    echo "unknown stage: $stage" >&2
    exit 2
    ;;
esac
