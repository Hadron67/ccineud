use ccineud_codec::binary::{BinaryDecode, BinaryDecoder, BinaryEncode, BinaryEncoder};
use ccineud_codec::{Decode, Encode};
use ccineud_common::manifest::ResourceManifest;
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::symbol::{OneLineModelDef, TextPart};
use ccineud_common::registry::{L10nKey, ResourcePack};
use ccineud_resources::archive::{NodeCursor, NodeTree};
use ccineud_resources::error::{ErrorLocation, PackError};
use ccineud_resources::registry::{load_registry_records, Registry, RegistryBuilder, RegistryId};
use ccineud_resources::zip::write_stored;

fn tree(files: &[(&str, &[u8])]) -> Result<NodeTree, PackError> {
    let archive = write_stored(files).expect("test archive");
    NodeTree::load(&archive)
}

fn field<'a>(cursor: &NodeCursor<'a>, name: &str) -> NodeCursor<'a> {
    cursor
        .records()
        .expect("record")
        .into_iter()
        .find(|(key, _)| key.as_ref() == name)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("missing field `{name}`"))
}

fn load_pack(files: &[(&str, &[u8])]) -> Result<ResourcePack, PackError> {
    let tree = tree(files)?;
    let root = tree.root();
    let manifest = ResourceManifest::load(&root)?;
    ResourcePack::load(&manifest.record)
}

fn node_location(error: &PackError) -> (&str, u32, u32) {
    match error.location.as_ref().expect("location") {
        ErrorLocation::Node {
            file, line, column, ..
        }
        | ErrorLocation::File { file, line, column } => (file, *line, *column),
    }
}

fn glb_bytes(json: &str, bin: &[u8]) -> Vec<u8> {
    const JSON_CHUNK: u32 = 0x4E4F534A;
    const BIN_CHUNK: u32 = 0x004E4942;
    let mut json_bytes = json.as_bytes().to_vec();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&JSON_CHUNK.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    if !bin.is_empty() {
        let mut bin_bytes = bin.to_vec();
        while bin_bytes.len() % 4 != 0 {
            bin_bytes.push(0);
        }
        out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&BIN_CHUNK.to_le_bytes());
        out.extend_from_slice(&bin_bytes);
    }
    let length = (out.len() as u32).to_le_bytes();
    out[8..12].copy_from_slice(&length);
    out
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
    let mut bin = Vec::new();
    for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    glb_bytes(json, &bin)
}

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 1 0" fill="none"/>
</svg>
"#;

#[test]
fn model_records_and_file_nodes_produce_the_same_values() {
    // Build the archive inline; `record_source` above documents the fixture
    // shape for this test.
    let glb = triangle_glb();
    let pack_source = r#"format: 4
l10n:
  l10n.symbol.glyph: "G"
element_meta:
  element.sample:
    model: from_glb
    one_line_model: from_svg
    desc: l10n.symbol.glyph
    name: l10n.symbol.glyph
one_line_model:
  from_svg: "@file:model.svg"
  from_record:
    ports:
      - direction: {x: 1.0, y: 0.0}
        pos: {x: 1.0, y: 0.0}
    port_group: [0]
    port_group_def:
      - merge_group: 0
        main_port: 0
    params: []
    labels: []
    drawing:
      draw_insts:
        - {begin_path: {stroke: none, fill: none}}
        - {move_to: {x: 0.0, y: 0.0}}
        - {line_to: {x: 1.0, y: 0.0}}
        - end_path
  with_label:
    drawing:
      draw_insts:
        - {begin_path: {stroke: none, fill: none}}
        - {move_to: {x: 0.0, y: 0.0}}
        - {line_to: {x: 1.0, y: 0.0}}
        - end_path
        - {text: {pos: {x: 0.5, y: 0.5}, size: 0.5, align: center, id: {some: value}, text: "0", color: {r: 0, g: 0, b: 0, a: 255}}}
        - {begin_path: {stroke: none, fill: {some: {r: 0, g: 0, b: 0, a: 255}}}}
        - {circle: {centre: {x: 0.5, y: 0.5}, radius: 0.25, stroke: {some: {color: {r: 0, g: 0, b: 0, a: 255}, width: 0.125}}, fill: none}}
        - end_path
    params:
      - {name: ratio, typ: f64}
    labels:
      - [value, {parts: [{number: {expr: "ratio * 2.0", decimals: 1}}, {literal: "m"}, {l10n: l10n.symbol.glyph}]}]
    ports: []
    port_group: []
    port_group_def: []
model:
  from_glb: "@file:tri.glb"
  from_record:
    params: []
    waypoint_ports: []
    external_ports: []
    port_defs: []
    geometry:
      lines: []
      triangles:
        - color: {r: 255, g: 255, b: 255, a: 255}
          corners:
            - [0.0, 0.0, 0.0]
            - [1.0, 0.0, 0.0]
            - [0.0, 0.0, 1.0]
"#;
    let files: [(&str, &[u8]); 3] = [
        ("pack.yml", pack_source.as_bytes()),
        ("model.svg", SVG.as_bytes()),
        ("tri.glb", glb.as_slice()),
    ];
    let pack = load_pack(&files).expect("resource pack loads");

    let from_svg = pack.one_line_model.resolve("from_svg").expect("SVG model");
    let from_record = pack
        .one_line_model
        .resolve("from_record")
        .expect("record model");
    assert_eq!(from_record, from_svg);
    assert_eq!(from_svg.bounds.min.x, 0.0);
    assert_eq!(from_svg.bounds.max.x, 1.0);

    let from_glb = pack.model.resolve("from_glb").expect("GLB model");
    let from_record = pack.model.resolve("from_record").expect("record model");
    assert_eq!(from_record, from_glb);
    assert_eq!(from_glb.geometry.triangles.len(), 1);

    let with_label = pack
        .one_line_model
        .resolve("with_label")
        .expect("record label model");
    let (_, label) = &with_label.labels[0];
    let TextPart::Number { expr, decimals } = &label.parts[0] else {
        panic!("first part is a number expression");
    };
    assert_eq!(*decimals, 1);
    assert_eq!(
        expr.typ().formal_args[0].source,
        ccineud_common::expression::ParamSource::Param(0)
    );
    assert!(matches!(label.parts[1], TextPart::Literal(_)));
    assert!(matches!(label.parts[2], TextPart::L10n(_)));

    let meta = pack
        .element_meta
        .resolve("element.sample")
        .expect("element metadata");
    assert_eq!(
        meta.one_line_model.as_ref().map(|key| key.as_str()),
        Some("from_svg")
    );
    assert_eq!(
        meta.model.as_ref().map(|key| key.as_str()),
        Some("from_glb")
    );

    // ResourcePack binary codec carries the embedded models and recomputes
    // derived bounds; the decoded pack equals the loaded value.
    let bytes = pack.to_bytes().expect("resource pack encodes");
    let decoded = ResourcePack::from_bytes(&bytes).expect("resource pack decodes");
    assert_eq!(decoded, pack);
}

const MINIMAL_PACK: &str = "format: 4
l10n:
  l10n.key: \"text\"
element_meta:
  element.sample:
    name: l10n.key
    desc: l10n.key
one_line_model: {}
model: {}
";

fn encode_unit(pack: &ResourcePack) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    pack.encode(&mut encoder, &mut ()).expect("unit encode");
    bytes
}

fn encode_stable(pack: &ResourcePack, ctx: &mut ResourcePack) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    pack.encode(&mut encoder, ctx).expect("stable encode");
    bytes
}

fn decode_unit(bytes: &[u8]) -> ResourcePack {
    let mut source = bytes;
    let mut decoder = BinaryDecoder::new(&mut source);
    ResourcePack::decode(&mut decoder, &mut ()).expect("unit decode")
}

fn decode_stable(bytes: &[u8], ctx: &mut ResourcePack) -> ResourcePack {
    let mut source = bytes;
    let mut decoder = BinaryDecoder::new(&mut source);
    ResourcePack::decode(&mut decoder, ctx).expect("stable decode")
}

#[test]
fn resource_pack_round_trips_under_unit_and_stable_contexts() {
    let pack = load_pack(&[("pack.yml", MINIMAL_PACK.as_bytes())]).expect("pack loads");
    let mut outer = pack.clone();
    let mut l10n = RegistryBuilder::new();
    l10n.add("aaa.key", L10nKey::from_lit("other"));
    l10n.add("l10n.key", L10nKey::from_lit("text"));
    outer.l10n = l10n.finish().expect("unique l10n keys");
    assert_eq!(pack.l10n.find("l10n.key"), Some(RegistryId::new(0)));
    assert_eq!(outer.l10n.find("l10n.key"), Some(RegistryId::new(1)));

    let unit = encode_unit(&pack);
    let mut stable_ctx = pack.clone();
    let stable = encode_stable(&pack, &mut stable_ctx);
    assert_ne!(
        unit, stable,
        "unit and stable contexts use different representations"
    );

    assert_eq!(decode_unit(&unit), pack);
    let mut stable_ctx = pack.clone();
    assert_eq!(decode_stable(&stable, &mut stable_ctx), pack);

    // A stable outer pack whose key-to-slot mapping differs must not redirect
    // the decoded references to the wrong entries.
    let mut outer_ctx = outer.clone();
    assert_eq!(decode_stable(&stable, &mut outer_ctx), pack);
    let mut outer_ctx = outer.clone();
    let encoded_with_outer = encode_stable(&pack, &mut outer_ctx);
    assert_eq!(encoded_with_outer, stable);
    let mut outer_ctx = outer;
    assert_eq!(decode_stable(&encoded_with_outer, &mut outer_ctx), pack);
}

#[test]
fn public_handwritten_type_loaders_read_individual_nodes() {
    let glb = triangle_glb();
    let source = r#"format: 4
l10n:
  l10n.key: "text"
element_meta:
  element.sample:
    name: l10n.key
    desc: l10n.key
one_line_model:
  model: "@file:model.svg"
model:
  model: "@file:tri.glb"
"#;
    let files: [(&str, &[u8]); 3] = [
        ("pack.yml", source.as_bytes()),
        ("model.svg", SVG.as_bytes()),
        ("tri.glb", glb.as_slice()),
    ];
    let tree = tree(&files).expect("archive loads");
    let root = tree.root();
    let l10n: Registry<L10nKey> = load_registry_records(&field(&root, "l10n"), |key, value| {
        L10nKey::load(&value, &format!("l10n.{key}"))
    })
    .expect("l10n table");
    let one_line_models: Registry<OneLineModelDef> =
        load_registry_records(&field(&root, "one_line_model"), |key, value| {
            OneLineModelDef::load(&value, &format!("one_line_model.{key}"), &l10n)
        })
        .expect("one line models");
    let models: Registry<Model3DDef> =
        load_registry_records(&field(&root, "model"), |key, value| {
            Model3DDef::load(&value, &format!("model.{key}"))
        })
        .expect("models");
    let meta_entries: Vec<(Box<str>, NodeCursor<'_>)> = field(&root, "element_meta")
        .records()
        .expect("meta records");
    let (key, node) = meta_entries.first().expect("meta entry");
    assert!(one_line_models.resolve("model").is_some());
    assert!(models.resolve("model").is_some());
    let meta = ElementMeta::load(node, "element_meta", &l10n).expect("meta loads");
    assert_eq!(key.as_ref(), "element.sample");
    assert!(meta.one_line_model.is_none());
    assert!(meta.model.is_none());
    assert_eq!(l10n.resolve("l10n.key").map(L10nKey::as_str), Some("text"));
}

#[test]
fn record_fields_report_paths_and_locations() {
    let manifest =
        b"format: 4\nl10n: {}\nelement_meta: {}\none_line_model: \"@file:models.yml\"\nmodel: {}\n";
    let unknown = b"broken:\n  drawing:\n    draw_insts: []\n  params: []\n  labels: []\n  ports: []\n  port_group: [0]\n  port_group_def: []\n  bogus: 1\n";
    let files: [(&str, &[u8]); 2] = [("pack.yml", manifest), ("models.yml", unknown)];
    let error = load_pack(&files).expect_err("unknown record field is rejected");
    assert!(
        error.message.contains("one_line_model.broken"),
        "{}",
        error.message
    );
    assert!(error.message.contains("bogus"), "{}", error.message);
    assert!(error.message.contains("unknown field"), "{}", error.message);
    assert_eq!(node_location(&error), ("models.yml", 9, 10));
    assert!(!error.chain.is_empty());

    let missing = b"broken:\n  params: []\n  labels: []\n  ports: []\n  port_group: []\n  port_group_def: []\n";
    let files: [(&str, &[u8]); 2] = [("pack.yml", manifest), ("models.yml", missing)];
    let error = load_pack(&files).expect_err("missing record field is rejected");
    assert!(
        error.message.contains("one_line_model.broken"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("missing field `drawing`"),
        "{}",
        error.message
    );
    assert_eq!(node_location(&error).0, "models.yml");
    assert!(!error.chain.is_empty());

    let structure = b"broken:\n  drawing:\n    draw_insts:\n      - {br_if: {condition: 0, target: 2}}\n      - {move_to: {x: 0.0, y: 0.0}}\n      - end_path\n  params: []\n  labels: []\n  ports: []\n  port_group: []\n  port_group_def: []\n";
    let files: [(&str, &[u8]); 2] = [("pack.yml", manifest), ("models.yml", structure)];
    let error = load_pack(&files).expect_err("model structure is checked");
    assert!(
        error.message.contains("one_line_model.broken"),
        "{}",
        error.message
    );
    assert!(error.message.contains("port group"), "{}", error.message);
    assert_eq!(node_location(&error).0, "models.yml");
    assert!(!error.chain.is_empty());

    let label = b"broken:\n  drawing:\n    draw_insts:\n      - {begin_path: {stroke: none, fill: none}}\n      - {text: {pos: {x: 0.0, y: 0.0}, size: 1.0, align: left, id: {some: value}, text: \"0\", color: {r: 0, g: 0, b: 0, a: 255}}}\n      - end_path\n  params: []\n  labels:\n    - [value, {parts: [{l10n: missing.key}]}]\n  ports: []\n  port_group: []\n  port_group_def: []\n";
    let files: [(&str, &[u8]); 2] = [("pack.yml", manifest), ("models.yml", label)];
    let error = load_pack(&files).expect_err("missing label l10n key is checked");
    assert!(
        error.message.contains("one_line_model.broken"),
        "{}",
        error.message
    );
    assert!(error.message.contains("missing.key"), "{}", error.message);
    assert!(error.message.contains("l10n"), "{}", error.message);
    assert_eq!(node_location(&error).0, "models.yml");
    assert!(!error.chain.is_empty());
}
