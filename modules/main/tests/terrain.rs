//! Terrain transfer tests: preset terrain, tile and region edits, late joiners
//! and the save round trip.
//!
//! Terrain is part of the shared world: a document's finite regions arrive with
//! `NewDocument`, later tile and region edits travel as ordinary
//! `DocumentUpdate` values, and nothing else carries terrain. These cases check
//! that both directions of that single stream agree, including what a session
//! that joins after the edits sees.

mod harness;

use ccineud_common::math::Vec2;
use ccineud_common::proto::c2s::{ClientToServer, SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::registry::tile::TileStateId;
use ccineud_common::world::terrain::{Terrain, TerrainRegion, TileEdit, TilePos};
use ccineud_common::world::{DocId, DocumentStatus};
use ccineud_main::content::BuiltinProvider;
use ccineud_util::io::Decode;
use ccineud_util::packet::Splitter;
use ccineud_util::palette::PalettedContainer;

use harness::{Client, Harness, ELEMENT_BUS, PACK, PRESET_FLAT};

/// Path the save round trip writes to and reads back.
const SAVE_PATH: &str = "save.ccineud";

/// Decodes every frame one connection has ever received, in arrival order.
///
/// [`Inbox`](harness::Inbox) already decoded the same bytes, but its per-variant
/// queries hide the order, which the order assertions of this suite need.
fn sent_messages(h: &Harness<'_>, client: Client) -> Vec<ServerToClient> {
    let mut splitter = Splitter::new();
    let mut packets: Vec<Vec<u8>> = Vec::new();
    splitter
        .on_data(h.host().sent_total(client.connection), |packet| {
            packets.push(packet.to_vec());
        })
        .expect("the server splits its own frames");
    packets
        .iter()
        .map(|packet| ServerToClient::from_bytes(packet).expect("every server frame decodes"))
        .collect()
}

/// Builds one region whose cells all carry the same state.
fn region(origin: TilePos, size: Vec2<u32>, state: TileStateId) -> TerrainRegion {
    TerrainRegion {
        origin,
        size,
        tiles: PalettedContainer::new(size.x * size.y, state),
    }
}

/// Terrain a freshly connected session receives in its `NewDocument`.
fn late_terrain(h: &mut Harness<'_>, doc: DocId) -> Terrain {
    let late = h.connect();
    h.hello(late);
    let inbox = h.take(late);
    inbox
        .new_document(doc)
        .expect("the snapshot introduces the document")
        .terrain
        .clone()
}

/// TER-1: a new document carries the terrain of its preset.
///
/// `preset.flat` installs a 10 m tile and one `16 × 16` region at the origin,
/// filled with the grassland state. The terrain arrives in the `NewDocument`
/// that introduces the document; no tile update is needed for it, and the
/// document is introduced before any frame of that document.
#[test]
fn a_new_document_carries_the_preset_terrain() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let request = h.request_id();
    h.deliver(
        client,
        ClientToServer::Command {
            request,
            command: WorkspaceCommand::NewDocument {
                name: None,
                pack: PACK.into(),
                preset: Some(PRESET_FLAT.into()),
            },
        },
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox
        .applied(request)
        .expect("`preset.flat` creates the document");
    let doc = applied
        .doc
        .expect("`NewDocument` reports the created document");
    let view = inbox
        .new_document(doc)
        .expect("the new document is introduced");

    assert_eq!(view.terrain.tile_size_m, 10.0);
    assert_eq!(
        view.terrain.regions.len(),
        1,
        "the preset installs one region"
    );
    let origin = TilePos::new(0, 0);
    let installed = view
        .terrain
        .regions
        .get(&origin)
        .expect("`preset.flat` installs the region at the origin");
    assert_eq!(installed.origin, origin);
    assert_eq!(installed.size, Vec2::new(16, 16));
    for (index, state) in installed.tiles.iter().enumerate() {
        assert_eq!(
            state,
            TileStateId::new(0),
            "cell {index} of the flat preset is grassland"
        );
    }
    assert_eq!(
        view.terrain.state_at(TilePos::new(15, 15)),
        Some(TileStateId::new(0)),
        "the last cell of the region is inside the region"
    );
    assert_eq!(
        view.terrain.state_at(TilePos::new(16, 0)),
        None,
        "a position outside every region has no terrain"
    );

    h.clock_tick();
    let messages = sent_messages(&h, client);
    let introduced = messages
        .iter()
        .position(|message| {
            matches!(message, ServerToClient::NewDocument { doc: target, .. } if *target == doc)
        })
        .expect("the snapshot introduces the document");
    let first_frame = messages
        .iter()
        .position(|message| {
            matches!(message, ServerToClient::Frame { doc: target, .. } if *target == doc)
        })
        .expect("the clock iteration produces a frame");
    assert!(
        introduced < first_frame,
        "the document is introduced before its first frame"
    );
    assert!(
        !messages[..introduced].iter().any(|message| matches!(
            message,
            ServerToClient::Frame { doc: target, .. } if *target == doc
        )),
        "no frame of the document precedes its introduction"
    );
}

/// TER-2: a tile edit is validated, acknowledged and echoed.
///
/// One `SetTiles` request overwriting an in-region cell with the water state is
/// answered with `Applied` and echoed as a `SetTiles` update carrying the same
/// edit; a following `RequestFrame` produces a frame, so the edit left the
/// document usable.
#[test]
fn tile_edits_are_validated_and_echoed() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));

    let edited = TilePos::new(3, 4);
    let edit = TileEdit {
        pos: edited,
        state: TileStateId::new(1),
    };
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetTiles { tiles: vec![edit] }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "the in-region water edit is applied"
    );
    let echoes: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(echoes.len(), 1, "the accepted edit is echoed exactly once");
    match echoes[0] {
        WorldUpdate::SetTiles { tiles } => {
            assert_eq!(tiles.len(), 1, "the echo carries the same single edit");
            assert_eq!(tiles[0], edit, "the echo carries the same edit");
        }
        other => panic!("expected a `SetTiles` echo, got {other:?}"),
    }

    let frame_request = h.request_frame(client, doc);
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(frame_request).is_some(),
        "the frame request is applied"
    );
    assert_eq!(
        inbox.frames(doc).count(),
        1,
        "the edited document still produces a frame"
    );
}

/// TER-3: a tile outside every region is rejected.
///
/// Editing a position that no region contains is rejected with the
/// `Terrain(NoTerrain)` code and produces no `DocumentUpdate`; a session that
/// joins afterwards still receives the unedited terrain.
#[test]
fn a_tile_outside_every_region_is_rejected() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));
    let before = late_terrain(&mut h, doc);

    let outside = TilePos::new(100, 100);
    assert_eq!(
        before.state_at(outside),
        None,
        "the position has no terrain"
    );
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetTiles {
            tiles: vec![TileEdit {
                pos: outside,
                state: TileStateId::new(1),
            }],
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("the out-of-region edit is rejected");
    assert_eq!(rejected.code, 4, "`Terrain(NoTerrain)` is code 4");
    assert_eq!(rejected.failed_request, 0, "the only request failed");
    assert_eq!(rejected.doc, Some(doc));
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected edit produces no world update"
    );
    assert!(
        inbox.deltas(doc).next().is_none(),
        "a rejected edit produces no document update at all"
    );

    let after = late_terrain(&mut h, doc);
    assert_eq!(after, before, "the terrain is unchanged");
    assert_eq!(after.state_at(outside), None, "no region was created");
}

/// TER-4: a tile state that the behavior pack does not declare is rejected.
///
/// The state id is resolved against the document's immutable tile registry; an
/// id beyond the last state is rejected (`Terrain(UnknownTile)`) and the cell
/// keeps its previous state.
#[test]
fn an_unknown_tile_state_is_rejected() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));
    let states = h.game().packs()[0].behavior.tiles.state_count();
    assert_eq!(states, 2, "the built-in pack declares two tile states");
    let before = late_terrain(&mut h, doc);

    let edited = TilePos::new(2, 2);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetTiles {
            tiles: vec![TileEdit {
                pos: edited,
                state: TileStateId::new(states),
            }],
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an undeclared tile state is rejected");
    assert_eq!(rejected.code, 5, "`Terrain(UnknownTile)` is code 5");
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected edit produces no world update"
    );

    let after = late_terrain(&mut h, doc);
    assert_eq!(after, before, "the cell keeps its previous state");
    assert_eq!(
        after.state_at(edited),
        Some(TileStateId::new(0)),
        "the cell is still grassland"
    );
}

/// TER-5: a batch of tile edits is validated as a whole.
///
/// One batch mixing a valid cell and an out-of-region cell is rejected without
/// writing the valid cell either: `World::set_tiles` validates the whole batch
/// before any cell changes. The document therefore still reports the original
/// terrain to a late-joining session.
#[test]
fn a_batch_of_tile_edits_is_atomic() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));
    let before = late_terrain(&mut h, doc);

    let valid = TilePos::new(4, 4);
    let outside = TilePos::new(100, 0);
    let valid_edit = TileEdit {
        pos: valid,
        state: TileStateId::new(1),
    };
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetTiles {
            tiles: vec![
                valid_edit,
                TileEdit {
                    pos: outside,
                    state: TileStateId::new(1),
                },
            ],
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("the batch is rejected as a whole");
    assert_eq!(rejected.code, 4, "the out-of-region cell fails the batch");
    assert_eq!(rejected.failed_request, 0);
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected batch produces no world update"
    );

    let after = late_terrain(&mut h, doc);
    assert_eq!(after, before, "the terrain is unchanged");
    assert_eq!(
        after.state_at(valid),
        Some(TileStateId::new(0)),
        "the valid cell of the batch was not written either"
    );
}

/// TER-6: terrain regions can be added and removed while the document is open.
///
/// `NewTerrainRegion` inserts a second region and is echoed as
/// `NewTerrainRegion`; `RemoveTerrainRegion` removes it by origin and is echoed
/// as `TerrainRegionRemoved`. Removing an origin that has no region is rejected
/// and leaves the terrain untouched.
#[test]
fn terrain_regions_can_be_added_and_removed_at_runtime() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));

    let origin = TilePos::new(16, 0);
    let added = region(origin, Vec2::new(8, 8), TileStateId::new(0));
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewTerrainRegion {
            region: added.clone(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "a second non-overlapping region is accepted"
    );
    let echoes: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(echoes.len(), 1, "the insertion is echoed once");
    match echoes[0] {
        WorldUpdate::NewTerrainRegion { region } => {
            assert_eq!(region, &added, "the echo carries the inserted region");
        }
        other => panic!("expected a `NewTerrainRegion` echo, got {other:?}"),
    }
    let inserted = late_terrain(&mut h, doc);
    assert_eq!(inserted.regions.len(), 2, "both regions are live");
    assert_eq!(
        inserted.state_at(TilePos::new(23, 7)),
        Some(TileStateId::new(0)),
        "the added region is filled with grassland"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveTerrainRegion { origin }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "the region is removed by its origin"
    );
    let echoes: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(echoes.len(), 1, "the removal is echoed once");
    match echoes[0] {
        WorldUpdate::TerrainRegionRemoved { origin: removed } => {
            assert_eq!(*removed, origin, "the echo names the removed origin");
        }
        other => panic!("expected a `TerrainRegionRemoved` echo, got {other:?}"),
    }
    let removed = late_terrain(&mut h, doc);
    assert_eq!(removed.regions.len(), 1, "only the preset region is left");
    assert_eq!(
        removed.state_at(origin),
        None,
        "the removed region has no terrain"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveTerrainRegion { origin }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("removing an absent origin is rejected");
    assert_eq!(rejected.code, 4, "`Terrain(NoTerrain)` is code 4");
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected removal produces no world update"
    );
    assert_eq!(
        late_terrain(&mut h, doc),
        removed,
        "the rejected removal leaves the terrain untouched"
    );
}

/// TER-7: invalid regions are rejected by the geometry rules.
///
/// A region overlapping an existing one is rejected, and so is a region whose
/// cells use tile states the document's pack does not declare. Neither attempt
/// changes the existing regions.
#[test]
fn invalid_terrain_regions_are_rejected() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));
    let before = late_terrain(&mut h, doc);

    let overlap = region(TilePos::new(8, 8), Vec2::new(16, 16), TileStateId::new(0));
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewTerrainRegion { region: overlap }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an overlapping region is rejected");
    assert_eq!(rejected.code, 6, "an overlap violates a terrain invariant");
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected region produces no world update"
    );

    let foreign = region(TilePos::new(32, 0), Vec2::new(4, 4), TileStateId::new(9));
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewTerrainRegion { region: foreign }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an undeclared tile state is rejected");
    assert_eq!(rejected.code, 5, "`Terrain(UnknownTile)` is code 5");
    assert!(
        inbox.world_updates(doc).next().is_none(),
        "a rejected region produces no world update"
    );

    let after = late_terrain(&mut h, doc);
    assert_eq!(after, before, "neither attempt changes the terrain");
    assert_eq!(after.regions.len(), 1, "no region was added");
    assert_eq!(
        after.state_at(TilePos::new(8, 8)),
        Some(TileStateId::new(0)),
        "the existing region still owns the overlapping position"
    );
}

/// TER-8: a late session receives the edited terrain in its snapshot.
///
/// After one session edits tiles and adds a region, a second session that
/// connects afterwards receives the current terrain in `NewDocument`; the replay
/// stream describes objects only and does not repeat the terrain edits, so the
/// snapshot is the single source of the terrain a replica starts from.
#[test]
fn a_late_session_receives_the_edited_terrain() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let first = h.connect_ready();
    let doc = h.new_document(first, PACK, Some(PRESET_FLAT));

    let edited = TilePos::new(1, 1);
    let request = h.edit(
        first,
        doc,
        vec![WorldUpdateRequest::SetTiles {
            tiles: vec![TileEdit {
                pos: edited,
                state: TileStateId::new(1),
            }],
        }],
    );
    h.clock_tick();
    assert!(
        h.take(first).applied(request).is_some(),
        "the water edit is applied"
    );

    let origin = TilePos::new(16, 0);
    let added = region(origin, Vec2::new(8, 8), TileStateId::new(0));
    let request = h.edit(
        first,
        doc,
        vec![WorldUpdateRequest::NewTerrainRegion {
            region: added.clone(),
        }],
    );
    h.clock_tick();
    assert!(
        h.take(first).applied(request).is_some(),
        "the second region is accepted"
    );

    let (transform, schematic) = h.placement(0);
    let proto = h.element(ELEMENT_BUS);
    let request = h.edit(
        first,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto,
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    assert!(
        h.take(first).applied(request).is_some(),
        "the element is created"
    );

    let late = h.connect();
    h.hello(late);
    let inbox = h.take(late);
    let view = inbox
        .new_document(doc)
        .expect("the late session receives the document introduction");
    assert_eq!(view.terrain.tile_size_m, 10.0);
    assert_eq!(
        view.terrain.regions.len(),
        2,
        "the added region is in the snapshot"
    );
    assert_eq!(
        view.terrain.regions.get(&origin),
        Some(&added),
        "the snapshot carries the added region"
    );
    assert_eq!(
        view.terrain.state_at(edited),
        Some(TileStateId::new(1)),
        "the snapshot carries the edited cell"
    );
    assert_eq!(
        view.terrain.state_at(TilePos::new(0, 0)),
        Some(TileStateId::new(0)),
        "the untouched cells keep their state"
    );

    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert!(
        updates
            .iter()
            .copied()
            .any(|update| matches!(update, WorldUpdate::NewElement { .. })),
        "the replay stream describes the current objects"
    );
    assert!(
        updates.iter().copied().all(|update| !matches!(
            update,
            WorldUpdate::SetTiles { .. }
                | WorldUpdate::NewTerrainRegion { .. }
                | WorldUpdate::TerrainRegionRemoved { .. }
        )),
        "the replay stream does not repeat the terrain edits"
    );
}

/// TER-9: terrain survives a save and a reopen.
///
/// A document with an edited cell and an added region is saved; the bytes the
/// fake host received are then opened by a fresh game. The `NewDocument` of the
/// reopened document carries the same tile size, regions and cell states, and
/// the document is paused at the saved simulation time.
#[test]
fn terrain_survives_a_save_and_reopen() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));

    let edited = TilePos::new(2, 3);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetTiles {
            tiles: vec![TileEdit {
                pos: edited,
                state: TileStateId::new(1),
            }],
        }],
    );
    h.clock_tick();
    assert!(
        h.take(client).applied(request).is_some(),
        "the water edit is applied"
    );

    let origin = TilePos::new(16, 0);
    let added = region(origin, Vec2::new(8, 8), TileStateId::new(0));
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewTerrainRegion {
            region: added.clone(),
        }],
    );
    h.clock_tick();
    assert!(
        h.take(client).applied(request).is_some(),
        "the second region is accepted"
    );

    let run = h.simulate(client, doc, SimCommand::Run);
    h.clock_tick();
    assert!(
        h.take(client).applied(run).is_some(),
        "the document starts running"
    );
    h.run_ticks(3);

    // The document keeps running while the save is resolved: the bytes are
    // encoded after the document tick of the tick that resolves the save.
    let save = h.save(client, doc, Some(SAVE_PATH));
    h.clock_tick();
    let saved_sim = h
        .take(client)
        .sims(doc)
        .last()
        .cloned()
        .expect("the running document mirrors its simulation time");
    assert!(
        saved_sim.time > 0.0,
        "simulation time advanced before the save"
    );
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "the save is encoded and queued for the host"
    );
    h.complete_files();
    let outcome = h
        .take(client)
        .saved(save)
        .cloned()
        .expect("the save is answered");
    assert!(outcome.ok, "the document is written");
    assert_eq!(outcome.path.as_deref(), Some(SAVE_PATH));
    let bytes = h
        .host()
        .file(SAVE_PATH)
        .expect("the fake host installed the written bytes")
        .to_vec();

    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);
    h.host_mut().insert_file(SAVE_PATH, &bytes);
    let client = h.connect_ready();
    let open = h.open(client, SAVE_PATH);
    h.clock_tick();
    assert_eq!(
        h.host().pending_reads.len(),
        1,
        "the open is queued for the host"
    );
    h.complete_files();
    let inbox = h.take(client);
    let applied = inbox.applied(open).expect("the saved document is opened");
    let reopened = applied.doc.expect("the open reports the reopened document");
    let view = inbox
        .new_document(reopened)
        .expect("the reopened document is introduced");

    assert_eq!(view.terrain.tile_size_m, 10.0);
    assert_eq!(view.terrain.regions.len(), 2, "both regions survive");
    assert_eq!(
        view.terrain.regions.get(&origin),
        Some(&added),
        "the added region survives with its geometry and cells"
    );
    assert_eq!(
        view.terrain.state_at(edited),
        Some(TileStateId::new(1)),
        "the edited cell survives"
    );
    assert_eq!(
        view.terrain.state_at(TilePos::new(0, 0)),
        Some(TileStateId::new(0)),
        "the untouched cells keep their state"
    );
    assert_eq!(
        view.terrain.state_at(TilePos::new(23, 7)),
        Some(TileStateId::new(0)),
        "the added region is still filled with grassland"
    );
    assert_eq!(
        view.sim.time, saved_sim.time,
        "the reopened document is at the saved simulation time"
    );
    assert_eq!(
        view.sim.status,
        DocumentStatus::Paused,
        "opening pauses the document"
    );
}
