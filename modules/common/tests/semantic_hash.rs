use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
use ccineud_codec::SemanticHash;
use ccineud_codec_macros::SemanticHash as DeriveSemanticHash;
use ccineud_common::registry::tag::TagDef;
use ccineud_common::registry::tile::{
    TileDef, TileId, TileRegistry, TileRegistryBuilder, TileStateId,
};
use ccineud_common::registry::{ContentHash, ContentHasher, L10nKey, RegistryKey};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
use ccineud_util::math::Rgba;

fn hash<T: SemanticHash + ?Sized>(value: &T) -> ContentHash {
    let mut hasher = ContentHasher::new();
    value.semantic_hash(&mut hasher);
    hasher.finish()
}

fn tag_registry(entries: &[(&str, &str)]) -> Registry<TagDef> {
    let mut builder = RegistryBuilder::new();
    for (key, desc) in entries {
        builder.add(
            key,
            TagDef {
                desc: RegistryKey::<L10nKey>::from_str(desc),
            },
        );
    }
    builder.finish().expect("valid tags")
}

#[derive(DeriveSemanticHash)]
struct Pack {
    tag: Registry<TagDef>,
    default_preset: Option<RegistryId<TagDef>>,
    name: String,
}

fn pack(tag: Registry<TagDef>, default_preset: Option<RegistryId<TagDef>>) -> Pack {
    Pack {
        tag,
        name: String::from("pack"),
        default_preset,
    }
}

#[test]
fn registry_hashes_in_ascending_key_order() {
    let reversed = tag_registry(&[("b", "two"), ("a", "one")]);
    let sorted = tag_registry(&[("a", "one"), ("b", "two")]);
    assert_eq!(hash(&reversed), hash(&sorted));
}

#[test]
fn registry_hash_is_sensitive_to_keys_and_values() {
    let base = tag_registry(&[("a", "one"), ("b", "two")]);
    let renamed = tag_registry(&[("a", "one"), ("c", "two")]);
    let edited = tag_registry(&[("a", "one"), ("b", "three")]);
    let extended = tag_registry(&[("a", "one"), ("b", "two"), ("c", "three")]);
    assert_ne!(hash(&base), hash(&renamed));
    assert_ne!(hash(&base), hash(&edited));
    assert_ne!(hash(&base), hash(&extended));
}

#[test]
fn registry_key_id_and_tile_state_hash_their_semantic_form() {
    let key = RegistryKey::<L10nKey>::from_lit("tile.grass");
    assert_eq!(hash(&key), hash("tile.grass"));
    assert_eq!(hash(&RegistryId::<TagDef>::new(42)), hash(&42u32));
    assert_eq!(hash(&TileStateId::new(7)), hash(&7u32));
}

#[test]
fn pack_hash_is_sensitive_to_the_default_preset_and_fields() {
    let tags = tag_registry(&[("a", "one"), ("b", "two")]);
    let none = pack(tags.clone(), None);
    let first = pack(tags.clone(), Some(RegistryId::new(0)));
    let second = pack(tags.clone(), Some(RegistryId::new(1)));
    assert_ne!(hash(&none), hash(&first));
    assert_ne!(hash(&first), hash(&second));

    let original = hash(&none);
    let mut renamed = none;
    renamed.name = String::from("other");
    assert_ne!(original, hash(&renamed));
}

fn tile_def(name: &str, states: u32) -> TileDef {
    TileDef {
        display_name: RegistryKey::<L10nKey>::from_str(name),
        color: Rgba::rgb(10, 20, 30),
        tile_states: states,
        tags: Default::default(),
    }
}

fn tile_registry(entries: &[(&str, &str, u32)]) -> TileRegistry {
    let mut builder = TileRegistryBuilder::new();
    for (key, name, states) in entries {
        builder.add(key, tile_def(name, *states));
    }
    builder.finish().expect("valid tile registry")
}

fn tile_defs(entries: &[(&str, &str, u32)]) -> Registry<TileDef> {
    let mut builder = RegistryBuilder::new();
    for (key, name, states) in entries {
        builder.add(key, tile_def(name, *states));
    }
    builder.finish().expect("valid tile registry")
}

#[test]
fn tile_registry_hash_and_wire_form_contain_only_defs() {
    let entries = [("tile.b", "l10n.b", 2), ("tile.a", "l10n.a", 1)];
    let tiles = tile_registry(&entries);
    let defs = tile_defs(&entries);
    assert_eq!(hash(&tiles), hash(&defs));
    assert_eq!(tiles.to_bytes().unwrap(), defs.to_bytes().unwrap());

    let bytes = tiles.to_bytes().unwrap();
    let decoded = TileRegistry::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, tiles);
    assert_eq!(decoded.state_count(), 3);
    assert_eq!(decoded.find("tile.b"), Some(TileId::new(1)));
    assert_eq!(
        decoded.state_by_key_variant("tile.b", 1),
        Some(TileStateId::new(2))
    );
}

#[test]
fn tile_registry_hash_is_sensitive_to_definitions() {
    let base = tile_registry(&[("tile.a", "l10n.a", 1)]);
    let states = tile_registry(&[("tile.a", "l10n.a", 2)]);
    let renamed = tile_registry(&[("tile.b", "l10n.a", 1)]);
    let display = tile_registry(&[("tile.a", "l10n.b", 1)]);
    assert_ne!(hash(&base), hash(&states));
    assert_ne!(hash(&base), hash(&renamed));
    assert_ne!(hash(&base), hash(&display));
}
