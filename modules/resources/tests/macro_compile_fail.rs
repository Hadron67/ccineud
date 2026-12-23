use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn newest(deps: &Path, prefix: &str, extension: &str) -> PathBuf {
    let entries = fs::read_dir(deps).expect("deps directory");
    let mut matches: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with(prefix) && name.ends_with(extension) {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            } else {
                None
            }
        })
        .collect();
    matches.sort_by_key(|(time, _)| *time);
    matches.pop().expect("compiled dependency artifact").1
}

#[test]
fn rejected_types_and_attributes_fail_to_compile() {
    let exe = std::env::current_exe().expect("test executable");
    let deps = exe.parent().expect("deps directory");
    let codec = newest(deps, "libccineud_codec-", ".rlib");
    let macros = newest(
        deps,
        "libccineud_codec_macros-",
        if cfg!(target_os = "macos") {
            ".dylib"
        } else {
            ".so"
        },
    );
    let cases = [
        (
            "unit_struct.rs",
            "unit structs have no unambiguous structure",
        ),
        (
            "empty_tuple.rs",
            "empty tuple structs have no unambiguous structure",
        ),
        ("union.rs", "do not support unions"),
        ("duplicate_ctx.rs", "duplicate `codec(encode_ctx)` option"),
        ("ctx_conflict.rs", "conflicting `codec(ctx)`"),
        (
            "transparent_multiple.rs",
            "transparent struct requires exactly one non-skipped field",
        ),
        ("skip_without_default.rs", "Default"),
        ("check_not_result.rs", "mismatched types"),
        ("duplicate_check.rs", "duplicate `codec(check)` option"),
        (
            "computed_other_field.rs",
            "cannot find value `first` in this scope",
        ),
        (
            "computed_binding_decode.rs",
            "must implement `Decode` manually",
        ),
    ];
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, expected) in cases {
        let source = manifest.join("tests/macro_compile_fail").join(name);
        let output = Command::new("rustc")
            .arg("--edition=2021")
            .arg("--crate-type=lib")
            .arg("--emit=metadata")
            .arg("--extern")
            .arg(format!("ccineud_codec={}", codec.display()))
            .arg("--extern")
            .arg(format!("ccineud_codec_macros={}", macros.display()))
            .arg("-L")
            .arg(format!("dependency={}", deps.display()))
            .arg("-o")
            .arg(std::env::temp_dir().join(format!("ccineud_codec_fail_{name}.rmeta")))
            .arg(&source)
            .output()
            .expect("rustc runs");
        assert!(
            !output.status.success(),
            "fixture {name} unexpectedly compiled"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "fixture {name} stderr did not mention `{expected}`:\n{stderr}"
        );
    }
}
