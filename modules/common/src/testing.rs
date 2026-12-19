//! Test-only helpers for packing repository content directories.

use std::fs;
use std::path::{Path, PathBuf};

use ccineud_resources::loader::Loader;
use ccineud_resources::zip::{write_stored, Limits};

use crate::load::{decode_behavior_pack, BehaviorContext};
use crate::registry::BehaviorPack;

fn pack_directory(root: &Path, pack_manifest: Option<&str>) -> Box<[u8]> {
    fn collect(root: &Path, current: &Path, entries: &mut Vec<(String, Vec<u8>)>) {
        let mut children: Vec<PathBuf> = fs::read_dir(root.join(current))
            .expect("content directory is readable")
            .map(|entry| entry.expect("directory entry is readable").path())
            .collect();
        children.sort();
        for path in children {
            let relative = path
                .strip_prefix(root)
                .expect("entry lies under the root")
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                collect(root, Path::new(&relative), entries);
            } else {
                entries.push((relative, fs::read(&path).expect("content file is readable")));
            }
        }
    }
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect(root, Path::new(""), &mut entries);
    if let Some(manifest) = pack_manifest {
        entries.retain(|(name, _)| name != "pack.yml");
        entries.push(("pack.yml".to_owned(), manifest.as_bytes().to_vec()));
    }
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    write_stored(&borrowed)
        .expect("test archive is valid")
        .into_boxed_slice()
}

/// Behavior-pack archive with a table-only manifest root.
pub(crate) fn builtin_behavior_zip() -> Box<[u8]> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
    let manifest = "tag: \"@file:tags.yml\"\ntiles: \"@file:tiles.yml\"\nmap_preset: \"@file:presets.yml\"\nelement_def: \"@file:elements.yml\"\nline_def: \"@file:lines.yml\"\n";
    pack_directory(&root, Some(manifest))
}

/// The built-in behavior pack loaded from its source directory.
pub(crate) fn builtin_behavior_pack() -> BehaviorPack {
    let bytes = builtin_behavior_zip();
    let mut loader = Loader::new(
        &bytes,
        Limits {
            max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
            max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
        },
    )
    .expect("built-in archive is valid");
    let root = loader.pack_root().expect("manifest exists");
    let mut ctx = BehaviorContext::new();
    decode_behavior_pack(&mut loader, root, &mut ctx).expect("built-in behavior pack loads")
}
