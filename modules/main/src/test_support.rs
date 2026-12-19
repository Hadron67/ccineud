//! Test-only helpers for packing the repository content directories.

use std::fs;
use std::path::{Path, PathBuf};

use ccineud_common::load::BehaviorContext;
use ccineud_common::registry::BehaviorPack;
use ccineud_resources::loader::Loader;
use ccineud_resources::zip::write_stored;
use ccineud_resources::zip::Limits;

/// Packs one source directory into a stored ZIP archive.
pub(crate) fn pack_directory(root: &Path) -> Box<[u8]> {
    fn collect(root: &Path, current: &Path, entries: &mut Vec<(String, Vec<u8>)>) {
        let dir = root.join(current);
        let read = fs::read_dir(&dir).expect("content directory is readable");
        let mut children: Vec<PathBuf> = read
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

/// Archive bytes of the built-in behavior pack source directory.
pub(crate) fn builtin_behavior_zip() -> Box<[u8]> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
    pack_directory(&root)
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
    let root = loader.pack_root().expect("built-in manifest exists");
    let mut ctx = BehaviorContext::new();
    let file = crate::content::load_behavior_pack_file(&mut loader, root, &mut ctx)
        .expect("built-in behavior pack loads");
    file.behavior
}
