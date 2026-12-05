//! `IT-BND`: crate-boundary and static engineering gates.
//!
//! These are source-level checks that do not need a running harness: the
//! workspace shape, the direction of the test-only dependency and the banned
//! ownership/interior-mutability features.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn rust_sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("read dir {}: {error}", dir.display()));
        for entry in entries {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn it_bnd_002_testkit_is_a_dev_only_workspace_member() {
    let manifest = read(&root().join("Cargo.toml"));
    assert!(
        manifest.contains("\"ccineud-testkit\""),
        "ccineud-testkit is not a workspace member"
    );
    let main = read(&root().join("ccineud-main/Cargo.toml"));
    assert!(
        !main.contains("ccineud-testkit"),
        "ccineud-main must not depend on the test harness"
    );
    let common = read(&root().join("ccineud-common/Cargo.toml"));
    assert!(!common.contains("ccineud-testkit"));
    let testkit = read(&root().join("ccineud-testkit/Cargo.toml"));
    assert!(testkit.contains("publish = false"));
}

#[test]
fn it_bnd_004_banned_ownership_features_are_absent() {
    let banned = ["Rc<", "Arc<", "Cell<", "RefCell", "UnsafeCell", "unsafe {"];
    for crate_dir in ["ccineud-main", "ccineud-testkit"] {
        for file in rust_sources(&root().join(crate_dir).join("src")) {
            let source = read(&file);
            for token in banned {
                assert!(
                    !source.contains(token),
                    "{} contains banned token {token}",
                    file.display()
                );
            }
            for (index, line) in source.lines().enumerate() {
                if line.contains("unsafe") && !line.contains("unsafe_code") {
                    panic!(
                        "{}:{} uses unsafe outside the forbid attribute: {line}",
                        file.display(),
                        index + 1
                    );
                }
            }
        }
    }
}

#[test]
fn it_bnd_006_common_does_not_depend_on_main_or_render() {
    let common = read(&root().join("ccineud-common/Cargo.toml"));
    assert!(!common.contains("ccineud-main ="));
    assert!(!common.contains("ccineud-render ="));
    let lib = read(&root().join("ccineud-lib/Cargo.toml"));
    assert!(!lib.contains("ccineud-main ="));
    assert!(!lib.contains("ccineud-common ="));
    assert!(!lib.contains("ccineud-render ="));
}

#[test]
fn it_bnd_008_every_test_file_compiles_with_the_expected_prefix() {
    // A light structural check: test files use the documented `it_*` names and
    // every file has at least one test function.
    let tests = root().join("ccineud-testkit").join("tests");
    let mut seen = 0usize;
    let entries = std::fs::read_dir(&tests).expect("tests directory");
    for entry in entries {
        let path = entry.expect("test entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        assert!(
            name.starts_with("it_") || name.starts_with("e2e_"),
            "unexpected test file {name}"
        );
        let source = read(&path);
        assert!(
            source.contains("#[test]"),
            "{} has no test functions",
            path.display()
        );
        seen += 1;
    }
    assert!(seen > 0, "no integration test files found");
}
