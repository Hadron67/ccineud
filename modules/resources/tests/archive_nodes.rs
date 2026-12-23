use ccineud_resources::archive::{NodeCursor, NodeTree};
use ccineud_resources::error::{ErrorLocation, PackError, SourceSpan};
use ccineud_resources::node::NodeKind;
use ccineud_resources::zip::write_stored;

macro_rules! files {
    ($(($name:expr, $data:expr $(,)?)),* $(,)?) => {
        &[$(($name, &$data[..])),*] as &[(&str, &[u8])]
    };
}

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    write_stored(files).expect("test archive")
}

fn load(files: &[(&str, &[u8])]) -> Result<NodeTree, PackError> {
    NodeTree::load(&archive(files))
}

fn tree(files: &[(&str, &[u8])]) -> NodeTree {
    load(files).expect("archive loads")
}

fn reject(files: &[(&str, &[u8])]) -> PackError {
    load(files).expect_err("archive should be rejected")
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

fn item<'a>(cursor: &NodeCursor<'a>, index: usize) -> NodeCursor<'a> {
    cursor.sequence().expect("sequence").remove(index)
}

fn location(error: &PackError) -> &ErrorLocation {
    error.location.as_ref().expect("error has a location")
}

fn node_location(error: &PackError) -> (&str, u32, u32) {
    match location(error) {
        ErrorLocation::Node {
            file, line, column, ..
        } => (file, *line, *column),
        ErrorLocation::File { file, .. } => panic!("expected node location, found file `{file}`"),
    }
}

fn file_location(error: &PackError) -> (&str, u32, u32) {
    match location(error) {
        ErrorLocation::File { file, line, column } => (file, *line, *column),
        ErrorLocation::Node { file, .. } => {
            panic!("expected file location, found node in `{file}`")
        }
    }
}

fn chain(error: &PackError) -> Vec<&str> {
    error.chain.iter().map(|path| path.as_ref()).collect()
}

fn triangle_glb() -> Vec<u8> {
    let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
    let mut json = json.as_bytes().to_vec();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let mut bin = Vec::new();
    for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (kind, data) in [
        (0x4E4F534Au32, json.as_slice()),
        (0x004E4942, bin.as_slice()),
    ] {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(data);
    }
    let length = out.len() as u32;
    out[8..12].copy_from_slice(&length.to_le_bytes());
    out
}

const VALID_SVG: &[u8] = b"<svg><path d=\"M0 0 L1 1\"/></svg>";

#[test]
fn resolves_relative_rooted_and_extensionless_file_paths() {
    let glb = triangle_glb();
    let tree = tree(files![
        (
            "pack.yml",
            b"relative: \"@file:nested/part\"\nrooted: \"@file:/nested/part\"\ntop: \"@file:/top\"\nyaml: \"@file:nested/data.yaml\"\nbytes: \"@file:nested/blob.bin\"\n",
        ),
        (
            "nested/part.yml",
            b"value: \"@file:../top\"\nrooted: \"@file:/top\"\n",
        ),
        ("top.yml", b"42\n"),
        ("nested/data.yaml", b"text: hi\n"),
        ("nested/blob.bin", &[1, 2, 3]),
        ("unused.glb", glb),
    ]);
    let root = tree.root();
    let relative = field(&root, "relative");
    let rooted = field(&root, "rooted");
    assert_eq!(relative.id(), rooted.id(), "same resolved file is shared");
    assert_eq!(field(&relative, "value").u32().unwrap(), 42);
    let value = field(&relative, "value");
    let rooted_top = field(&relative, "rooted");
    assert_eq!(
        value.id(),
        rooted_top.id(),
        "relative and rooted names share the file"
    );
    assert_eq!(field(&root, "top").id(), value.id());
    assert_eq!(field(&root, "yaml").kind(), NodeKind::Records);
    assert_eq!(field(&field(&root, "yaml"), "text").string().unwrap(), "hi");
    let bytes = field(&root, "bytes");
    assert_eq!(bytes.kind(), NodeKind::Bytes);
    assert_eq!(bytes.bytes().unwrap(), &[1, 2, 3]);
}

#[test]
fn escaped_references_stay_literal_text() {
    let tree = tree(files![(
        "pack.yml",
        b"file: \"@@file:x\"\ndir: \"@@dir:y\"\nnested:\n  file: \"@@file:a\"\n  list:\n    - \"@@dir:b\"\nplain: \"value \"\n",
    )]);
    let root = tree.root();
    assert_eq!(field(&root, "file").string().unwrap(), "@file:x");
    assert_eq!(field(&root, "dir").string().unwrap(), "@dir:y");
    let nested = field(&root, "nested");
    assert_eq!(field(&nested, "file").string().unwrap(), "@file:a");
    assert_eq!(item(&field(&nested, "list"), 0).string().unwrap(), "@dir:b");
    assert_eq!(field(&root, "plain").string().unwrap(), "value ");
}

#[test]
fn escaped_references_in_mapping_keys_stay_literal_text() {
    let tree = tree(files![(
        "pack.yml",
        b"@@file:x: 1\n@@dir:y: 2\nnested:\n  @@file:z: 3\nplain: 4\n",
    )]);
    let root = tree.root();
    let entries = root.records().unwrap();
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_ref()).collect();
    assert_eq!(keys, ["@file:x", "@dir:y", "nested", "plain"]);
    let nested = field(&root, "nested");
    assert_eq!(
        nested
            .records()
            .unwrap()
            .iter()
            .map(|(key, _)| key.as_ref())
            .collect::<Vec<_>>(),
        ["@file:z"]
    );
}

#[test]
fn unescaping_mapping_keys_rejects_duplicate_keys() {
    let error = reject(files![("pack.yml", b"@@file:x: 1\n@file:x: 2\n",)]);
    assert!(
        error.message.contains("duplicate key `@file:x`"),
        "{}",
        error.message
    );
    assert_eq!(node_location(&error).0, "pack.yml");
}

#[test]
fn file_extensions_select_node_kinds_and_only_reachable_files_load() {
    let glb = triangle_glb();
    let tree = tree(files![
        (
            "pack.yml",
            b"yml: \"@file:a.yml\"\nyaml: \"@file:b.yaml\"\nsvg: \"@file:shape.svg\"\nglb: \"@file:mesh.glb\"\ntext: \"@file:notes.txt\"\nbin: \"@file:data.raw\"\n",
        ),
        ("a.yml", b"kind: yml\n"),
        ("b.yaml", b"kind: yaml\n"),
        ("shape.svg", VALID_SVG),
        ("mesh.glb", glb),
        ("notes.txt", b"kind: yml\nvalue: [1, 2\n"),
        ("data.raw", &[0, 255, 7]),
        ("unreachable-bad.yml", b"broken: [\n"),
        ("unreachable-bad.svg", b"<svg><ellipse/></svg>"),
        ("unreachable-cycle.yml", b"loop: \"@file:unreachable-cycle\"\n"),
        ("unreachable.glb", b"not a glb"),
    ]);
    let root = tree.root();
    assert_eq!(field(&root, "yml").kind(), NodeKind::Records);
    assert_eq!(field(&field(&root, "yml"), "kind").string().unwrap(), "yml");
    assert_eq!(
        field(&field(&root, "yaml"), "kind").string().unwrap(),
        "yaml"
    );
    let svg = field(&root, "svg");
    assert_eq!(svg.kind(), NodeKind::Svg);
    assert!(!svg.svg().unwrap().elements.is_empty());
    let glb = field(&root, "glb");
    assert_eq!(glb.kind(), NodeKind::Glb);
    assert_eq!(glb.glb().unwrap().scenes.len(), 1);
    let text = field(&root, "text");
    assert_eq!(text.kind(), NodeKind::Bytes);
    assert_eq!(text.bytes().unwrap(), b"kind: yml\nvalue: [1, 2\n");
    assert_eq!(field(&root, "bin").bytes().unwrap(), &[0, 255, 7]);
}

#[test]
fn directories_become_records_sorted_by_file_name_with_sorted_stems() {
    let glb = triangle_glb();
    let tree = tree(files![
        (
            "pack.yml",
            b"first: \"@dir:models\"\nsecond: \"@dir:models\"\n",
        ),
        ("models/a.b.raw", &[9]),
        ("models/a.svg", VALID_SVG),
        ("models/b.yaml", b"kind: b\n"),
        ("models/plain", b"raw"),
        ("models/c.glb", glb),
    ]);
    let root = tree.root();
    let first = field(&root, "first");
    let second = field(&root, "second");
    assert_eq!(first.kind(), NodeKind::Records);
    assert_eq!(first.id(), second.id(), "same directory node is shared");
    let entries = first.records().unwrap();
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_ref()).collect();
    assert_eq!(keys, ["a.b", "a", "b", "c", "plain"]);
    let kinds: Vec<NodeKind> = entries.iter().map(|(_, value)| value.kind()).collect();
    assert_eq!(
        kinds,
        [
            NodeKind::Bytes,
            NodeKind::Svg,
            NodeKind::Records,
            NodeKind::Glb,
            NodeKind::Bytes
        ]
    );
    assert_eq!(field(&entries[2].1, "kind").string().unwrap(), "b");
    let second_entries = second.records().unwrap();
    for (first_entry, second_entry) in entries.iter().zip(second_entries.iter()) {
        assert_eq!(first_entry.0, second_entry.0);
        assert_eq!(first_entry.1.id(), second_entry.1.id());
    }
}

#[test]
fn directory_paths_follow_file_reference_path_rules_and_share_cached_files() {
    let tree = tree(files![
        (
            "pack.yml",
            b"loader: \"@file:nested/loader\"\ndirect: \"@file:d/a\"\n",
        ),
        (
            "nested/loader.yml",
            b"rooted: \"@dir:/d\"\nrelative: \"@dir:n1\"\nup: \"@dir:../shared\"\n",
        ),
        ("d/a.yml", b"value: 1\n"),
        ("nested/n1/x.yml", b"value: 2\n"),
        ("shared/y.yml", b"value: 3\n"),
    ]);
    let root = tree.root();
    let loader = field(&root, "loader");
    let rooted = field(&loader, "rooted");
    assert_eq!(field(&field(&rooted, "a"), "value").u32().unwrap(), 1);
    assert_eq!(
        field(&rooted, "a").id(),
        field(&root, "direct").id(),
        "directory entry and direct file reference share a node"
    );
    let relative = field(&loader, "relative");
    assert_eq!(field(&field(&relative, "x"), "value").u32().unwrap(), 2);
    let up = field(&loader, "up");
    assert_eq!(field(&field(&up, "y"), "value").u32().unwrap(), 3);
}

#[test]
fn inline_references_work_for_record_values_and_sequence_items() {
    let tree = tree(files![
        (
            "pack.yml",
            b"nested:\n  ref: \"@file:item\"\nlist:\n  - \"@file:item\"\n  - 2\n",
        ),
        ("item.yml", b"name: shared\n"),
    ]);
    let root = tree.root();
    let nested = field(&root, "nested");
    let record_ref = field(&nested, "ref");
    let list = field(&root, "list");
    let item_ref = item(&list, 0);
    assert_eq!(record_ref.id(), item_ref.id());
    assert_eq!(field(&record_ref, "name").string().unwrap(), "shared");
    assert_eq!(item(&list, 1).u32().unwrap(), 2);
}

#[test]
fn root_and_nested_file_aliases_keep_the_full_reference_chain() {
    let alias_tree = tree(files![
        ("pack.yml", b"\"@file:entry\""),
        ("entry.yml", b"\"@file:real\""),
        ("real.yml", b"value: 7\n"),
    ]);
    let root = alias_tree.root();
    assert_eq!(root.kind(), NodeKind::Records);
    assert_eq!(field(&root, "value").u32().unwrap(), 7);
    let error = root.error("probe");
    assert_eq!(chain(&error), ["entry.yml", "real.yml"]);

    let alias_tree = tree(files![
        ("pack.yml", b"\"@file:entry\""),
        ("entry.yml", b"value: 1\n")
    ]);
    let error = alias_tree.root().error("probe");
    assert_eq!(chain(&error), ["entry.yml"]);

    let alias_tree = tree(files![
        ("pack.yml", b"\"@dir:d\""),
        ("d/a.yml", b"value: 1\n"),
    ]);
    let root = alias_tree.root();
    assert_eq!(root.kind(), NodeKind::Records);
    assert_eq!(
        field(&root, "a").error("probe").chain,
        vec![Box::from("d"), Box::from("d/a.yml")]
    );
}

#[test]
fn shared_nodes_keep_their_node_id_and_report_the_current_chain() {
    let tree = tree(files![
        (
            "pack.yml",
            b"left: \"@file:left\"\nright: \"@file:right\"\n",
        ),
        ("left.yml", b"shared: \"@file:shared\"\n"),
        ("right.yml", b"shared: \"@file:shared\"\n"),
        ("shared.yml", b"amount: 1\n"),
    ]);
    let root = tree.root();
    let left = field(&root, "left");
    let right = field(&root, "right");
    let via_left = field(&left, "shared");
    let via_right = field(&right, "shared");
    assert_eq!(via_left.id(), via_right.id(), "shared node is reused");
    let left_error = via_left.bool().expect_err("record is not a boolean");
    let right_error = via_right.bool().expect_err("record is not a boolean");
    for (error, expected) in [
        (&left_error, vec!["left.yml", "shared.yml"]),
        (&right_error, vec!["right.yml", "shared.yml"]),
    ] {
        match location(error) {
            ErrorLocation::Node { node, file, .. } => {
                assert_eq!(*node, via_left.id());
                assert_eq!(file.as_ref(), "shared.yml");
            }
            ErrorLocation::File { .. } => panic!("expected node location"),
        }
        assert_eq!(chain(error), expected);
    }
    let amount_left = field(&via_left, "amount");
    assert_eq!(amount_left.id(), field(&via_right, "amount").id());
    let error = amount_left.string().expect_err("integer is not a string");
    assert_eq!(node_location(&error), ("shared.yml", 1, 9));
    assert_eq!(chain(&error), ["left.yml", "shared.yml"]);
}

#[test]
fn shared_directories_and_their_members_report_the_current_chain() {
    let tree = tree(files![
        (
            "pack.yml",
            b"left: \"@file:left\"\nright: \"@file:right\"\n",
        ),
        ("left.yml", b"models: \"@dir:models\"\n"),
        ("right.yml", b"models: \"@dir:models\"\n"),
        ("models/a.yml", b"value: 1\n"),
    ]);
    let root = tree.root();
    let left = field(&field(&root, "left"), "models");
    let right = field(&field(&root, "right"), "models");
    assert_eq!(left.id(), right.id(), "shared directory node");
    let left_entry = field(&left, "a");
    let right_entry = field(&right, "a");
    assert_eq!(left_entry.id(), right_entry.id(), "shared member node");
    let left_error = left_entry.bool().expect_err("record is not a boolean");
    let right_error = right_entry.bool().expect_err("record is not a boolean");
    assert_eq!(chain(&left_error), ["left.yml", "models", "models/a.yml"]);
    assert_eq!(chain(&right_error), ["right.yml", "models", "models/a.yml"]);
    assert_eq!(
        node_location(&left_error),
        node_location(&right_error),
        "the shared node keeps one source location"
    );
    assert_eq!(node_location(&left_error).0, "models/a.yml");
}

#[test]
fn cursor_errors_carry_node_span_file_line_column_chain_and_custom_offsets() {
    let svg = b"<svg>\n<path d=\"M0 0 L1 1\"/>\n</svg>";
    let tree = tree(files![
        (
            "pack.yml",
            b"left: \"@file:left\"\nright: \"@file:right\"\n",
        ),
        ("left.yml", b"shape: \"@file:shape.svg\"\n"),
        ("right.yml", b"shape: \"@file:shape.svg\"\n"),
        ("shape.svg", svg),
    ]);
    let root = tree.root();
    let via_left = field(&field(&root, "left"), "shape");
    let via_right = field(&field(&root, "right"), "shape");
    assert_eq!(via_left.id(), via_right.id());
    assert_eq!(via_left.kind(), NodeKind::Svg);
    let error = via_left.string().expect_err("SVG node is not a string");
    match location(&error) {
        ErrorLocation::Node {
            node,
            span,
            file,
            line,
            column,
        } => {
            assert_eq!(*node, via_left.id());
            assert_eq!(
                *span,
                SourceSpan {
                    start: 0,
                    length: svg.len()
                }
            );
            assert_eq!(file.as_ref(), "shape.svg");
            assert_eq!((*line, *column), (1, 1));
        }
        ErrorLocation::File { .. } => panic!("expected node location"),
    }
    assert_eq!(chain(&error), ["left.yml", "shape.svg"]);

    let path_offset = String::from_utf8_lossy(svg)
        .find("<path")
        .expect("path element");
    let error = via_right.error_at(
        SourceSpan {
            start: path_offset,
            length: 6,
        },
        "unsupported path",
    );
    match location(&error) {
        ErrorLocation::Node {
            node,
            span,
            file,
            line,
            column,
        } => {
            assert_eq!(*node, via_right.id());
            assert_eq!(
                *span,
                SourceSpan {
                    start: path_offset,
                    length: 6
                }
            );
            assert_eq!(file.as_ref(), "shape.svg");
            assert_eq!((*line, *column), (2, 1));
        }
        ErrorLocation::File { .. } => panic!("expected node location"),
    }
    assert_eq!(chain(&error), ["right.yml", "shape.svg"]);
    assert_eq!(error.message.as_ref(), "unsupported path");
}

#[test]
fn rejects_invalid_reference_paths_at_the_reference_node() {
    let cases: &[(&str, &str)] = &[
        ("@file:a*", "wildcard"),
        ("@file:a?", "question"),
        ("@file:a#frag", "fragment"),
        ("@file:a\\\\b", "backslash"),
        ("@file:", "empty"),
        ("@file:../escape", "escape"),
        ("@file:nested//a", "empty component"),
        ("@dir:../escape", "directory escape"),
        ("@dir:d*", "directory wildcard"),
        ("@dir:d#frag", "directory fragment"),
        ("@dir:", "empty directory"),
    ];
    for (reference, why) in cases {
        let source = format!("value: \"{reference}\"\n");
        let error = reject(files![("pack.yml", source.as_bytes())]);
        assert_eq!(
            node_location(&error),
            ("pack.yml", 1, 8),
            "{why}: location should point at the reference scalar"
        );
        let error_chain = chain(&error);
        assert!(error_chain.is_empty(), "{why}: chain was {error_chain:?}");
        assert!(
            error.message.contains("path"),
            "{why}: unexpected message `{}`",
            error.message
        );
    }
    let error = reject(files![
        ("pack.yml", b"a: \"@file:nested/b\"\n"),
        ("nested/b.yml", b"value: \"@file:../../outside\"\n"),
    ]);
    assert_eq!(node_location(&error), ("nested/b.yml", 1, 8));
    assert_eq!(chain(&error), ["nested/b.yml"]);
}

#[test]
fn rejects_cycles_and_reports_the_referencing_node_and_chain() {
    let error = reject(files![("pack.yml", b"self: \"@file:pack\"\n")]);
    match location(&error) {
        ErrorLocation::Node { file, .. } => assert_eq!(file.as_ref(), "pack.yml"),
        ErrorLocation::File { .. } => panic!("expected node location"),
    }
    assert_eq!(chain(&error), ["pack.yml"]);
    assert!(error.message.contains("cycle"), "{}", error.message);

    let error = reject(files![
        ("pack.yml", b"a: \"@file:b\"\n"),
        ("b.yml", b"c: \"@file:c\"\n"),
        ("c.yml", b"b: \"@file:b\"\n"),
    ]);
    assert_eq!(node_location(&error), ("c.yml", 1, 4));
    assert_eq!(chain(&error), ["b.yml", "c.yml", "b.yml"]);
    assert!(error.message.contains("cycle"), "{}", error.message);
}

#[test]
fn rejects_directory_cycles() {
    let error = reject(files![
        ("pack.yml", b"d: \"@dir:d\"\n"),
        ("d/a.yml", b"loop: \"@dir:/d\"\n"),
    ]);
    assert_eq!(node_location(&error), ("d/a.yml", 1, 7));
    assert_eq!(chain(&error), ["d", "d/a.yml", "d"]);
    assert!(error.message.contains("cycle"), "{}", error.message);
}

#[test]
fn parse_errors_without_nodes_use_file_locations_and_include_the_target() {
    let error = reject(files![
        ("pack.yml", b"bad: \"@file:nested/bad\"\n"),
        ("nested/bad.yml", b"ok: 1\nbroken: [1, 2\n"),
    ]);
    let (file, line, column) = file_location(&error);
    assert_eq!(file, "nested/bad.yml");
    assert_eq!(line, 2);
    assert!(column >= 1);
    assert_eq!(chain(&error), ["nested/bad.yml"]);

    let error = reject(files![("pack.yml", b"value: [1, 2\n")]);
    assert_eq!(file_location(&error), ("pack.yml", 1, 8));
    assert!(chain(&error).is_empty());

    let error = reject(files![
        ("pack.yml", b"bad: \"@file:bad.svg\"\n"),
        ("bad.svg", b"<svg>\n<path d=\"M0 0\"/>\n"),
    ]);
    let (file, _line, _column) = file_location(&error);
    assert_eq!(file, "bad.svg");
    assert_eq!(chain(&error), ["bad.svg"]);

    let error = reject(files![
        ("pack.yml", b"bad: \"@file:bad.glb\"\n"),
        ("bad.glb", b"not a glb"),
    ]);
    assert_eq!(file_location(&error), ("bad.glb", 1, 1));
    assert_eq!(chain(&error), ["bad.glb"]);

    let error = reject(files![
        ("pack.yml", b"bad: \"@file:bad\"\n"),
        ("bad.yml", &[0xFF, 0xFE]),
    ]);
    assert_eq!(file_location(&error), ("bad.yml", 1, 1));
    assert_eq!(chain(&error), ["bad.yml"]);
}

#[test]
fn reference_and_directory_errors_report_reference_locations_and_chains() {
    let error = reject(files![("pack.yml", b"missing: \"@file:gone\"\n")]);
    assert_eq!(node_location(&error), ("pack.yml", 1, 10));
    assert_eq!(chain(&error), ["gone.yml"]);
    assert!(error.message.contains("not found"), "{}", error.message);

    let error = reject(files![
        ("pack.yml", b"nested: \"@file:nested/a\"\n"),
        ("nested/a.yml", b"missing: \"@file:gone\"\n"),
    ]);
    assert_eq!(node_location(&error), ("nested/a.yml", 1, 10));
    assert_eq!(chain(&error), ["nested/a.yml", "nested/gone.yml"]);

    let error = reject(files![("pack.yml", b"d: \"@dir:missing\"\n")]);
    assert_eq!(node_location(&error), ("pack.yml", 1, 4));
    assert_eq!(chain(&error), ["missing"]);
    assert!(error.message.contains("missing"), "{}", error.message);

    let error = reject(files![
        ("pack.yml", b"d: \"@dir:d\"\n"),
        ("d/sub/file.yml", b"value: 1\n"),
    ]);
    assert_eq!(node_location(&error), ("pack.yml", 1, 4));
    assert_eq!(chain(&error), ["d"]);
    assert!(error.message.contains("subdirectory"), "{}", error.message);

    let error = reject(files![
        ("pack.yml", b"d: \"@dir:d\"\n"),
        ("d/.yml", b"value: 1\n")
    ]);
    assert_eq!(node_location(&error), ("pack.yml", 1, 4));
    assert!(error.message.contains("empty stem"), "{}", error.message);

    let error = reject(files![
        ("pack.yml", b"d: \"@dir:d\"\n"),
        ("d/a.yml", b"value: 1\n"),
        ("d/a.svg", VALID_SVG),
    ]);
    assert_eq!(node_location(&error), ("pack.yml", 1, 4));
    assert_eq!(chain(&error), ["d"]);
    assert!(
        error.message.contains("duplicate stem"),
        "{}",
        error.message
    );
}

#[test]
fn missing_manifest_and_malformed_archives_have_no_location() {
    let error = load(files![("other.yml", b"value: 1\n")]).expect_err("manifest is missing");
    assert_eq!(error.message.as_ref(), "missing `pack.yml`");
    assert!(error.location.is_none());
    assert!(error.chain.is_empty());

    let bytes = b"not a zip archive";
    let error = NodeTree::load(bytes).expect_err("archive is malformed");
    assert!(error.location.is_none());
    assert!(error.chain.is_empty());
    assert!(!error.message.is_empty());
}
