use ccineud_codec::binary::{BinaryDecoder, BinaryEncoder};
use ccineud_codec::{Decode, Encode, SemanticHash};
use ccineud_common::manifest::BehaviorManifest;
use ccineud_common::registry::tag::TagDef;
use ccineud_common::registry::tile::{TileDef, TileRegistryBuilder};
use ccineud_common::registry::{BehaviorPack, ContentHash, L10nKey, RegistryKey};
use ccineud_resources::archive::{NodeCursor, NodeTree};
use ccineud_resources::error::{ErrorLocation, PackError};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_resources::zip::write_stored;

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    write_stored(files).expect("test archive")
}

fn load_tree(files: &[(&str, &[u8])]) -> Result<NodeTree, PackError> {
    NodeTree::load(&archive(files))
}

fn load_pack_yaml(pack: &str) -> Result<BehaviorPack, PackError> {
    let tree = load_tree(&[("pack.yml", pack.as_bytes())])?;
    let manifest = BehaviorManifest::load(&tree.root())?;
    BehaviorPack::load(&manifest.record)
}

fn field<'a>(cursor: &NodeCursor<'a>, name: &str) -> NodeCursor<'a> {
    cursor
        .records()
        .expect("record")
        .into_iter()
        .find(|(key, _)| key.as_ref() == name)
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| panic!("field `{name}` is missing"))
}

fn node_location(error: &PackError) -> (&str, u32, u32) {
    match error.location.as_ref().expect("location") {
        ErrorLocation::Node {
            file, line, column, ..
        } => (file, *line, *column),
        ErrorLocation::File { file, line, column } => (file, *line, *column),
    }
}

const PACK: &str = "format: 1
name: demo
default_preset: p
tag:
  tag.a:
    desc: l10n.tag.a
tiles:
  defs:
    tile.a:
      display_name: l10n.tile.a
      color: {r: 1, g: 2, b: 3, a: 4}
      tile_states: 2
      tags: [tag.a]
map_preset:
  p:
    name: l10n.preset.p
    tile_size_m: 2.0
    regions:
      - origin: {x: 0, y: 0}
        size: {x: 2, y: 2}
        source:
          fixed:
            key: tile.a
            variant: 1
element_def:
  element.a:
    bounding_box:
      lower: {x: 0.0, y: 0.0, z: 0.0}
      upper: {x: 1.0, y: 1.0, z: 1.0}
    tags: [tag.a]
    ports:
      - nets: [0]
    waypoint_count: 0
    params:
      - name: x
        display_name: l10n.param.x
        typ: f64
        default: {f64: 1.0}
    primitives:
      - resistor:
          r: \"(1.0 + 2.0)\"
          in_port: 0
          out_port: 0
    outputs:
      - name: out
        typ: f64
        expr: \"(x * 2.0)\"
line_def:
  line.a:
    name: l10n.line.a
    desc: l10n.line.a.desc
    tags: [tag.a]
    params: []
    outputs: []
    characteristics:
      resistance: \"(length * 0.1)\"
      l: \"0.0\"
      shunt_capacitance: \"0.0\"
      grounding_resistance: \"0.0\"
";

const PACK_REORDERED: &str = "line_def:
  line.a:
    characteristics:
      grounding_resistance: \"0.0\"
      shunt_capacitance: \"0.0\"
      l: \"0.0\"
      resistance: \"(length * 0.1)\"
    outputs: []
    params: []
    tags: [tag.a]
    desc: l10n.line.a.desc
    name: l10n.line.a
element_def:
  element.a:
    outputs:
      - expr: \"(x * 2.0)\"
        typ: f64
        name: out
    primitives:
      - resistor:
          out_port: 0
          in_port: 0
          r: \"(1.0 + 2.0)\"
    params:
      - default: {f64: 1.0}
        typ: f64
        display_name: l10n.param.x
        name: x
    waypoint_count: 0
    ports:
      - nets: [0]
    tags: [tag.a]
    bounding_box:
      upper: {x: 1.0, y: 1.0, z: 1.0}
      lower: {x: 0.0, y: 0.0, z: 0.0}
map_preset:
  p:
    regions:
      - source:
          fixed:
            variant: 1
            key: tile.a
        size: {x: 2, y: 2}
        origin: {x: 0, y: 0}
    tile_size_m: 2.0
    name: l10n.preset.p
default_preset: p
tiles:
  defs:
    tile.a:
      tags: [tag.a]
      tile_states: 2
      color: {r: 1, g: 2, b: 3, a: 4}
      display_name: l10n.tile.a
tag:
  tag.a:
    desc: l10n.tag.a
name: demo
format: 1
";

#[test]
fn handwritten_loading_is_independent_of_written_field_order() {
    let first = load_pack_yaml(PACK).expect("pack loads");
    let second = load_pack_yaml(PACK_REORDERED).expect("reordered pack loads");
    assert_eq!(first, second);
    assert_eq!(first.content_hash, second.content_hash);
    assert_eq!(first.content_hash, first.recompute_hash());
    assert_eq!(first.default_preset, Some(RegistryId::new(0)));
    assert_eq!(first.tiles.state_count(), 2);
    assert!(first.tiles.state_by_key_variant("tile.a", 1).is_some());
}

#[test]
fn yaml_loading_and_binary_decoding_share_the_same_value_and_hash() {
    let loaded = load_pack_yaml(PACK).expect("pack loads");
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    loaded.encode(&mut encoder, &mut ()).expect("pack encodes");
    let mut source = bytes.as_slice();
    let mut decoder = BinaryDecoder::new(&mut source);
    let decoded = BehaviorPack::decode(&mut decoder, &mut ()).expect("pack decodes");
    decoder.finish().expect("all bytes consumed");
    assert_eq!(decoded, loaded);
    assert_eq!(decoded.content_hash, loaded.recompute_hash());
    assert_eq!(decoded.content_hash, decoded.recompute_hash());
    assert_eq!(decoded.validate(), Ok(()));
}

#[test]
fn content_hash_is_derived_and_not_written() {
    let loaded = load_pack_yaml(PACK).expect("pack loads");
    let mut first = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut first);
    loaded.encode(&mut encoder, &mut ()).expect("pack encodes");

    let mut altered = loaded.clone();
    altered.content_hash = ContentHash::ZERO;
    let mut second = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut second);
    altered.encode(&mut encoder, &mut ()).expect("pack encodes");
    assert_eq!(first, second);
}

#[test]
fn content_hash_is_sensitive_to_loaded_values_and_contexts() {
    let loaded = load_pack_yaml(PACK).expect("pack loads");
    let original_hash = loaded.recompute_hash();

    let mut changed_tags = RegistryBuilder::new();
    for (id, tag) in loaded.tag.iter() {
        let key = loaded.tag.key_of(id).expect("tag key");
        let mut tag = tag.clone();
        if key == "tag.a" {
            tag.desc = RegistryKey::<L10nKey>::from_lit("l10n.tag.changed");
        }
        changed_tags.add(key, tag);
    }
    let mut changed = loaded.clone();
    changed.tag = changed_tags.finish().expect("tags");
    assert_ne!(changed.recompute_hash(), original_hash);

    let mut stable_bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut stable_bytes);
    let mut context = loaded.clone();
    loaded
        .encode(&mut encoder, &mut context)
        .expect("stable pack encodes");
    let mut source = stable_bytes.as_slice();
    let mut decoder = BinaryDecoder::new(&mut source);
    let mut context = loaded.clone();
    let decoded = BehaviorPack::decode(&mut decoder, &mut context).expect("stable pack decodes");
    decoder.finish().expect("all bytes consumed");
    assert_eq!(decoded, loaded);
    assert_eq!(decoded.content_hash, original_hash);
}

#[test]
fn unit_context_uses_slots_and_pack_context_uses_stable_keys() {
    let loaded = load_pack_yaml(PACK).expect("pack loads");

    let mut slot_bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut slot_bytes);
    loaded.encode(&mut encoder, &mut ()).expect("slot encode");

    let mut stable_bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut stable_bytes);
    let mut context = loaded.clone();
    loaded
        .encode(&mut encoder, &mut context)
        .expect("stable encode");

    assert_ne!(slot_bytes, stable_bytes);

    let mut source = slot_bytes.as_slice();
    let mut decoder = BinaryDecoder::new(&mut source);
    let decoded = BehaviorPack::decode(&mut decoder, &mut ()).expect("slot decode");
    assert_eq!(decoded, loaded);
}

#[test]
fn missing_default_preset_loads_as_none() {
    let pack = PACK.replace("default_preset: p\n", "");
    let loaded = load_pack_yaml(&pack).expect("pack without default preset loads");
    assert_eq!(loaded.default_preset, None);
}

#[test]
fn plain_strings_are_typed_by_target_fields_without_key_prefix() {
    let pack = PACK.replace("desc: l10n.tag.a", "desc: \"@key:l10n.tag.a\"");
    let loaded = load_pack_yaml(&pack).expect("literal key text loads");
    assert_eq!(
        loaded.tag.resolve("tag.a").expect("tag").desc.as_str(),
        "@key:l10n.tag.a"
    );

    let bad = PACK.replace("default_preset: p", "default_preset: \"@key:p\"");
    let error = load_pack_yaml(&bad).expect_err("prefix is not stripped");
    assert!(error.message.contains("@key:p"), "{}", error.message);
    assert!(error.message.contains("not an entry"), "{}", error.message);
}

#[test]
fn id_references_require_their_target_table_while_keys_do_not() {
    let tree = load_tree(&[(
        "pack.yml",
        b"tile.a:\n  display_name: \"@key:l10n.tile\"\n  color: {r: 1, g: 2, b: 3, a: 4}\n  tile_states: 1\n  tags: [tag.a]\n",
    )])
    .expect("node tree loads");
    let root = tree.root();
    let tile = field(&root, "tile.a");

    let error = TileDef::load(&tile, "tile.a", None).expect_err("tag table is missing");
    assert!(error.message.contains("not loaded"), "{}", error.message);
    assert!(error.message.contains("tags[0]"), "{}", error.message);

    let tag_node = load_tree(&[("pack.yml", b"desc: l10n.tag\n")]).expect("tag tree");
    let tag = TagDef::load(&tag_node.root(), "tag.a").expect("key reference needs no table");
    assert_eq!(tag.desc.as_str(), "l10n.tag");
}

#[test]
fn record_field_errors_carry_field_paths_and_positions() {
    let unknown = PACK.replace(
        "    waypoint_count: 0",
        "    waypoint_count: 0\n    mystery: 1",
    );
    let error = load_pack_yaml(&unknown).expect_err("unknown field");
    assert!(
        error.message.contains("element.a: unknown field `mystery`"),
        "{}",
        error.message
    );
    let (file, line, column) = node_location(&error);
    assert_eq!(file, "pack.yml");
    assert_eq!(line, 34);
    assert_eq!(column, 14);

    let missing = PACK.replace("      tile_states: 2\n", "");
    let error = load_pack_yaml(&missing).expect_err("missing field");
    assert!(
        error.message.contains("missing field `tile_states`"),
        "{}",
        error.message
    );
    assert!(error.message.contains("tile.a"), "{}", error.message);
    assert_eq!(node_location(&error).0, "pack.yml");

    let nested = PACK.replace(
        "          out_port: 0",
        "          out_port: 0\n          bogus: 0",
    );
    let error = load_pack_yaml(&nested).expect_err("nested unknown field");
    assert!(
        error
            .message
            .contains("element.a.primitives[0].resistor: unknown field `bogus`"),
        "{}",
        error.message
    );

    let duplicate = PACK.replace(
        "    waypoint_count: 0",
        "    waypoint_count: 0\n    waypoint_count: 0",
    );
    let error = load_tree(&[("pack.yml", duplicate.as_bytes())]).expect_err("duplicate field");
    assert!(error.message.contains("duplicate"), "{}", error.message);
    assert!(error.location.is_some());
}

#[test]
fn builtin_behavior_content_loads_and_validates() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    fn collect(
        root: &std::path::Path,
        current: &std::path::Path,
        files: &mut Vec<(String, Vec<u8>)>,
    ) {
        let mut children: Vec<std::path::PathBuf> = std::fs::read_dir(root.join(current))
            .expect("content directory")
            .map(|entry| entry.expect("entry").path())
            .collect();
        children.sort();
        for path in children {
            let relative = path
                .strip_prefix(root)
                .expect("under root")
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                collect(root, std::path::Path::new(&relative), files);
            } else {
                files.push((relative, std::fs::read(&path).expect("content file")));
            }
        }
    }
    collect(&root, std::path::Path::new(""), &mut files);
    let borrowed: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    let loaded = {
        let archive = archive(&borrowed);
        let tree = NodeTree::load(&archive).expect("archive");
        let manifest = BehaviorManifest::load(&tree.root()).expect("manifest");
        BehaviorPack::load(&manifest.record).expect("builtin pack")
    };
    assert!(!loaded.tag.is_empty());
    assert!(loaded.tiles.len() > 0);
    assert!(!loaded.map_preset.is_empty());
    assert!(!loaded.element_def.is_empty());
    assert!(!loaded.line_def.is_empty());
    assert_eq!(
        loaded.default_preset,
        Some(loaded.map_preset.find("preset.flat").expect("preset"))
    );
    assert_eq!(loaded.content_hash, loaded.recompute_hash());
    let mut hasher = ccineud_common::registry::ContentHasher::new();
    loaded.semantic_hash(&mut hasher);
    assert_eq!(hasher.finish(), loaded.content_hash);
    assert_eq!(loaded.validate(), Ok(()));
}

#[test]
fn table_forms_load_the_same_pack() {
    let inline = load_pack_yaml(PACK).expect("inline pack");
    let files = archive(&[
        ("pack.yml", b"format: 1\nname: demo\ndefault_preset: p\ntag: \"@dir:tags\"\ntiles: \"@file:tiles.yml\"\nmap_preset: \"@file:presets.yml\"\nelement_def: \"@file:elements.yml\"\nline_def: \"@file:lines.yml\"\n"),
        ("tags/tag.a.yml", b"desc: l10n.tag.a\n"),
        ("tiles.yml", b"defs:\n  tile.a:\n    display_name: l10n.tile.a\n    color: {r: 1, g: 2, b: 3, a: 4}\n    tile_states: 2\n    tags: [tag.a]\n"),
        ("presets.yml", b"p:\n  name: l10n.preset.p\n  tile_size_m: 2.0\n  regions:\n    - origin: {x: 0, y: 0}\n      size: {x: 2, y: 2}\n      source:\n        fixed:\n          key: tile.a\n          variant: 1\n"),
        ("elements.yml", b"element.a:\n  bounding_box:\n    lower: {x: 0.0, y: 0.0, z: 0.0}\n    upper: {x: 1.0, y: 1.0, z: 1.0}\n  tags: [tag.a]\n  ports:\n    - nets: [0]\n  waypoint_count: 0\n  params:\n    - name: x\n      display_name: l10n.param.x\n      typ: f64\n      default: {f64: 1.0}\n  primitives:\n    - resistor:\n        r: \"(1.0 + 2.0)\"\n        in_port: 0\n        out_port: 0\n  outputs:\n    - name: out\n      typ: f64\n      expr: \"(x * 2.0)\"\n"),
        ("lines.yml", b"line.a:\n  name: l10n.line.a\n  desc: l10n.line.a.desc\n  tags: [tag.a]\n  params: []\n  outputs: []\n  characteristics:\n    resistance: \"(length * 0.1)\"\n    l: \"0.0\"\n    shunt_capacitance: \"0.0\"\n    grounding_resistance: \"0.0\"\n"),
    ]);
    let tree = NodeTree::load(&files).expect("archive");
    let manifest = BehaviorManifest::load(&tree.root()).expect("manifest");
    let split = BehaviorPack::load(&manifest.record).expect("split pack");
    assert_eq!(split, inline);
    assert_eq!(split.content_hash, inline.content_hash);
}

#[test]
fn tile_registry_rejects_invalid_definitions_at_the_record() {
    let bad = PACK.replace("      tile_states: 2", "      tile_states: 0");
    let error = load_pack_yaml(&bad).expect_err("tile without states");
    assert!(
        error.message.contains("no visual states"),
        "{}",
        error.message
    );
    assert_eq!(node_location(&error).0, "pack.yml");

    let mut tiles = TileRegistryBuilder::new();
    tiles.add(
        "tile.a",
        TileDef {
            display_name: RegistryKey::from_lit("l10n.tile"),
            color: ccineud_util::math::Rgba::WHITE,
            tile_states: 0,
            tags: Default::default(),
        },
    );
    assert!(tiles.finish().is_err());

    let mut tags = RegistryBuilder::<TagDef>::new();
    tags.add(
        "tag.b",
        TagDef {
            desc: RegistryKey::from_lit("l10n.tag"),
        },
    );
    let tags: Registry<TagDef> = tags.finish().expect("tag table");
    assert_eq!(
        tags.resolve("tag.b").map(|tag| tag.desc.as_str()),
        Some("l10n.tag")
    );
}
