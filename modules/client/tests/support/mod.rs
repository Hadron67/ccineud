//! Shared helpers of the client integration suites.

use std::fs;
use std::path::{Path, PathBuf};

use ccineud_client::Client;
use ccineud_common::manifest::BehaviorManifest;
use ccineud_common::registry::BehaviorPack;
use ccineud_resources::archive::NodeTree;
use ccineud_resources::zip::write_stored;

fn pack_directory(root: &Path) -> Box<[u8]> {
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
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    write_stored(&borrowed)
        .expect("test archive is valid")
        .into_boxed_slice()
}

pub fn builtin_behavior_zip() -> Box<[u8]> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
    pack_directory(&root)
}

pub fn builtin_behavior_pack() -> BehaviorPack {
    let bytes = builtin_behavior_zip();
    let tree = NodeTree::load(&bytes).expect("built-in archive is valid");
    let manifest = BehaviorManifest::load(&tree.root()).expect("built-in manifest loads");
    BehaviorPack::load(&manifest.record).expect("built-in behavior pack loads")
}

pub fn builtin_resource_zip() -> Box<[u8]> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
    pack_directory(&root)
}

pub fn builtin_client() -> Client {
    Client::from_archive(&builtin_resource_zip()).expect("built-in resource pack loads")
}
