//! Terrain cache tests (`IT-MAP-001/003/010` and the map-edit refresh).

use std::collections::BTreeMap;

use ccineud_common::proto::CmdOp;
use ccineud_common::registry::{ChunkKey, ChunkTerrain, Tile};
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

fn harness() -> Harness {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    harness
}

fn loaded_terrain(harness: &mut Harness, doc: ccineud_common::proto::DocId) -> BTreeMap<ChunkKey, ChunkTerrain> {
    let sim = harness.sim(doc);
    let cache = sim.terrain();
    let mut out = BTreeMap::new();
    for key in [ChunkKey::new(0, 0), ChunkKey::new(1, 0), ChunkKey::new(0, 1)] {
        if let Some(chunk) = cache.get(key) {
            out.insert(key, chunk.terrain.clone());
        }
    }
    out
}

#[test]
fn it_map_001_a_request_generates_each_visible_chunk_once_per_request() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let focus = ChunkKey::new(0, 0);
    let (req, events) = harness.terrain_request(doc, focus, &[focus, ChunkKey::new(1, 0)]);
    assert!(!events.is_empty(), "the first tick generates part of the load set");
    assert!(
        events.iter().all(|(event_req, _)| *event_req == req),
        "every chunk echoes the request id"
    );
    let mut seen = std::collections::BTreeSet::new();
    for (_, chunk) in &events {
        assert!(seen.insert(*chunk), "a chunk is generated once per request");
    }

    // The focus margin joins the load set; the rest follows at two chunks per
    // tick.
    for _ in 0..8 {
        harness.tick();
    }
    let terrain = harness
        .peer()
        .terrain(doc)
        .expect("the document is open");
    assert!(terrain.len() >= 9, "focus plus the one-chunk margin");
    assert!(terrain.contains_key(&focus));
    for (_, (event_req, cells)) in terrain.iter() {
        assert!(*event_req == req, "solicited chunks echo the request id");
        assert_eq!(cells.len(), 1024);
    }
    harness.assert_invariants();
}

#[test]
fn it_map_003_a_repeated_request_resends_cached_chunks() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let focus = ChunkKey::new(0, 0);
    let (first, _) = harness.terrain_request(doc, focus, &[]);
    for _ in 0..8 {
        harness.tick();
    }
    let before = harness.peer().terrain(doc).map(|terrain| terrain.len()).unwrap_or(0);
    assert!(before >= 9);

    let (second, events) = harness.terrain_request(doc, focus, &[]);
    assert_ne!(first, second, "request ids are not reused");
    assert_eq!(
        events.len(),
        before,
        "every cached chunk is resent immediately with the new request id"
    );
    assert!(events.iter().all(|(req, _)| *req == second));

    // The cache hit does not duplicate or regenerate anything.
    assert!(
        harness
            .sim(doc)
            .terrain()
            .loaded_len()
            >= before,
        "loaded chunks stay cached"
    );
}

#[test]
fn it_map_010_unloaded_chunks_reload_bit_for_bit() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let origin = ChunkKey::new(0, 0);
    harness.terrain_request(doc, origin, &[]);
    for _ in 0..8 {
        harness.tick();
    }
    let before = loaded_terrain(&mut harness, doc);
    assert!(!before.is_empty());
    let original = before.get(&origin).expect("the focus chunk is loaded").clone();

    // Move the view far away; the old chunks stop being requested and are
    // evicted after the delay.
    harness.terrain_request(doc, ChunkKey::new(1000, 1000), &[]);
    for _ in 0..320 {
        harness.tick();
    }
    assert!(
        harness.sim(doc).terrain().get(origin).is_none(),
        "chunks outside the view are unloaded after the delay"
    );

    // Reloading reproduces the same terrain.
    harness.terrain_request(doc, origin, &[]);
    for _ in 0..8 {
        harness.tick();
    }
    let after = harness
        .sim(doc)
        .terrain()
        .get(origin)
        .expect("the chunk is loaded again")
        .terrain
        .clone();
    assert_eq!(after, original, "generation is deterministic");
}

#[test]
fn it_map_004_a_map_edit_regenerates_the_affected_chunk() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let chunk = ChunkKey::new(0, 0);
    harness.terrain_request(doc, chunk, &[]);
    for _ in 0..8 {
        harness.tick();
    }
    let original_tile = harness
        .peer()
        .terrain(doc)
        .and_then(|terrain| terrain.get(&chunk))
        .map(|(_, cells)| cells[0].tile)
        .expect("the chunk is loaded");
    let mut tiles = [Id::new(0), Id::new(1), Id::new(2), Id::new(3)];
    let new_tile: Id<Tile> = *tiles
        .iter_mut()
        .find(|tile| **tile != original_tile)
        .expect("the content has several tile types");

    let ack = harness.cmd(
        doc,
        &[CmdOp::SetMapEdit {
            chunk,
            set: vec![(0u32, new_tile)],
            clear: Vec::new(),
        }],
    );
    assert!(ack.error.is_none(), "map edit: {:?}", ack.error);
    let cells = harness
        .peer()
        .terrain(doc)
        .and_then(|terrain| terrain.get(&chunk))
        .map(|(req, cells)| (*req, cells.clone()))
        .expect("the edited chunk is pushed again");
    assert_eq!(cells.0, 0, "map-edit pushes are unsolicited");
    assert_eq!(cells.1[0].tile, new_tile);
    assert_eq!(cells.1.len(), 1024);
    // The cache serves the override too.
    let cached = harness
        .sim(doc)
        .terrain()
        .get(chunk)
        .map(|chunk| chunk.terrain.clone())
        .expect("the edited chunk is cached");
    assert_eq!(cached.cells()[0].tile, new_tile);
}
