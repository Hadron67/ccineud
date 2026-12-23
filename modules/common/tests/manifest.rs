use ccineud_common::manifest::{
    BehaviorManifest, ResourceManifest, BEHAVIOR_PACK_FORMAT, RESOURCE_PACK_FORMAT,
};
use ccineud_resources::archive::{NodeCursor, NodeTree};
use ccineud_resources::error::{ErrorLocation, PackError};
use ccineud_resources::node::NodeKind;
use ccineud_resources::zip::write_stored;

fn load_tree(files: &[(&str, &[u8])]) -> Result<NodeTree, PackError> {
    let archive = write_stored(files).expect("test archive");
    NodeTree::load(&archive)
}

fn node_tree(files: &[(&str, &[u8])]) -> NodeTree {
    load_tree(files).expect("archive loads")
}

fn field<'a>(cursor: &NodeCursor<'a>, name: &str) -> NodeCursor<'a> {
    cursor
        .records()
        .expect("record")
        .into_iter()
        .find(|(key, _)| key.as_ref() == name)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("field `{name}` is missing"))
}

fn node_location(error: &PackError) -> (&str, u32, u32) {
    match error.location.as_ref().expect("location") {
        ErrorLocation::Node {
            file, line, column, ..
        } => (file, *line, *column),
        ErrorLocation::File { file, .. } => panic!("expected node location, found `{file}`"),
    }
}

#[test]
fn behavior_manifest_reads_inline_metadata_and_hands_over_remaining_fields() {
    let tree = node_tree(&[(
        "pack.yml",
        b"format: 1\nname: demo\ndefault_preset: main\ntag:\n  a: 1\ntiles: []\n",
    )]);
    let root = tree.root();
    let manifest = BehaviorManifest::load(&root).expect("manifest loads");

    assert_eq!(manifest.name.as_ref(), "demo");
    assert_eq!(BEHAVIOR_PACK_FORMAT, 1);
    let keys: Vec<&str> = manifest
        .record
        .fields()
        .iter()
        .map(|(key, _)| key.as_ref())
        .collect();
    assert_eq!(keys, ["default_preset", "tag", "tiles"]);
    assert_eq!(manifest.record.node().id(), root.id());
    let tag = &manifest.record.fields()[1].1;
    assert_eq!(tag.kind(), NodeKind::Records);
    assert_eq!(field(tag, "a").u32().unwrap(), 1);
}

#[test]
fn filtered_record_hands_package_fields_to_the_pack_loader() {
    let tree = node_tree(&[(
        "pack.yml",
        b"format: 1\nname: demo\ndefault_preset: main\ntag: []\nmystery: 1\n",
    )]);
    let manifest = BehaviorManifest::load(&tree.root()).expect("manifest loads");
    let record = &manifest.record;

    let load_package = |record: &ccineud_common::manifest::FilteredRecord<'_>| {
        let mut has_tag = false;
        let mut has_preset = false;
        for (key, value) in record.fields() {
            match key.as_ref() {
                "default_preset" => has_preset = true,
                "tag" => has_tag = true,
                other => return Err(value.error(format!("unknown field `{other}`"))),
            }
        }
        if !has_tag {
            return Err(record.node().error("missing field `tag`"));
        }
        assert!(has_preset);
        Ok(())
    };
    let error = load_package(record).expect_err("unknown package field is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 5, 10));
    assert!(error.message.contains("mystery"));

    let tree = node_tree(&[("pack.yml", b"format: 1\nname: demo\n")]);
    let manifest = BehaviorManifest::load(&tree.root()).expect("manifest loads");
    let error = load_package(&manifest.record).expect_err("missing package field is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 1, 1));
    assert!(error.message.contains("tag"));
}

#[test]
fn behavior_manifest_accepts_metadata_from_file_references() {
    let tree = node_tree(&[
        (
            "pack.yml",
            b"format: \"@file:meta/format.yml\"\nname: \"@file:meta/name.yml\"\nline_def: []\n",
        ),
        ("meta/format.yml", b"1\n"),
        ("meta/name.yml", b"pack\n"),
    ]);
    let manifest = BehaviorManifest::load(&tree.root()).expect("manifest loads");
    assert_eq!(manifest.name.as_ref(), "pack");
    let keys: Vec<&str> = manifest
        .record
        .fields()
        .iter()
        .map(|(key, _)| key.as_ref())
        .collect();
    assert_eq!(keys, ["line_def"]);

    let bad = node_tree(&[
        (
            "pack.yml",
            b"format: \"@file:meta/format.yml\"\nname: pack\n",
        ),
        ("meta/format.yml", b"2\n" as &[u8]),
    ]);
    let error = BehaviorManifest::load(&bad.root()).expect_err("format 2 is rejected");
    assert_eq!(node_location(&error), ("meta/format.yml", 1, 1));
    assert_eq!(error.chain, vec![Box::<str>::from("meta/format.yml")]);
    assert!(error.message.contains("format"));
    assert!(error.message.contains("expected 1"));
}

#[test]
fn behavior_manifest_reports_missing_required_metadata_at_the_record() {
    for (source, missing) in [
        (&b"name: pack\n"[..], "format"),
        (&b"format: 1\n"[..], "name"),
    ] {
        let tree = node_tree(&[("pack.yml", source)]);
        let error = BehaviorManifest::load(&tree.root()).expect_err("metadata is required");
        assert_eq!(node_location(&error), ("pack.yml", 1, 1));
        assert!(
            error.message.contains(missing),
            "message: {}",
            error.message
        );
    }
}

#[test]
fn behavior_manifest_rejects_bad_format_and_name_at_their_fields() {
    let tree = node_tree(&[("pack.yml", b"format: 2\nname: pack\n")]);
    let error = BehaviorManifest::load(&tree.root()).expect_err("format 2 is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 1, 9));
    assert!(error.message.contains("format"));
    assert!(error.message.contains("expected 1"));

    let tree = node_tree(&[("pack.yml", b"format: \"1\"\nname: pack\n")]);
    let error = BehaviorManifest::load(&tree.root()).expect_err("string format is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 1, 9));
    assert!(error.message.contains("format"));

    let tree = node_tree(&[("pack.yml", b"format: 1\nname: 2\n")]);
    let error = BehaviorManifest::load(&tree.root()).expect_err("numeric name is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 2, 7));
    assert!(error.message.contains("name"));

    let tree = node_tree(&[("pack.yml", b"format: 1\nname: \"\"\n")]);
    let error = BehaviorManifest::load(&tree.root()).expect_err("empty name is rejected");
    assert_eq!(node_location(&error), ("pack.yml", 2, 7));
    assert!(error.message.contains("name"));
}

#[test]
fn resource_manifest_accepts_format_four_and_keeps_name_as_pack_field() {
    let tree = node_tree(&[(
        "pack.yml",
        b"format: 4\nname: not-metadata\nl10n: {}\nelement_meta: {}\none_line_model: {}\nmodel: {}\n",
    )]);
    let root = tree.root();
    let manifest = ResourceManifest::load(&root).expect("resource manifest loads");
    let record = &manifest.record;
    let keys: Vec<&str> = record
        .fields()
        .iter()
        .map(|(key, _)| key.as_ref())
        .collect();
    assert_eq!(
        keys,
        ["name", "l10n", "element_meta", "one_line_model", "model"]
    );
    assert_eq!(record.node().id(), root.id());
    assert_eq!(RESOURCE_PACK_FORMAT, 4);

    for format in [1, 3, 5] {
        let source = format!("format: {format}\nl10n: {{}}\n");
        let tree = node_tree(&[("pack.yml", source.as_bytes())]);
        let error = ResourceManifest::load(&tree.root()).expect_err("other formats are rejected");
        assert!(error.message.contains("format"));
        assert!(error.message.contains("expected 4"));
    }

    let tree = node_tree(&[("pack.yml", b"l10n: {}\n")]);
    let error = ResourceManifest::load(&tree.root()).expect_err("format is required");
    assert!(error.message.contains("format"));
    assert_eq!(node_location(&error), ("pack.yml", 1, 1));
}

#[test]
fn duplicate_metadata_fields_are_rejected_with_the_field_location() {
    for key in ["format", "name"] {
        let source = format!(
            "format: 1\nname: pack\n{key}: {}\n",
            if key == "name" { "pack" } else { "1" }
        );
        let error = load_tree(&[("pack.yml", source.as_bytes())])
            .expect_err("duplicate metadata field is rejected");
        match error.location.as_ref().expect("location") {
            ErrorLocation::File { file, line, column } => {
                assert_eq!(file.as_ref(), "pack.yml");
                assert_eq!(*line, 3);
                assert_eq!(*column, 1);
            }
            ErrorLocation::Node { .. } => panic!("expected file location"),
        }
        assert!(error.message.contains("duplicate"));
        assert!(error.message.contains(key), "message: {}", error.message);
    }
}
