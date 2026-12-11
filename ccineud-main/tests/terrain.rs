//! Terrain transfer tests: preset terrain, tile and region edits, late joiners
//! and the save round trip.
//!
//! Terrain is part of the shared world: a document's finite regions arrive with
//! `NewDocument`, later tile and region edits travel as ordinary
//! `DocumentUpdate` values, and nothing else carries terrain. These cases check
//! that both directions of that single stream agree, including what a session
//! that joins after the edits sees.

mod harness;

/// TER-1: a new document carries the terrain of its preset.
///
/// `preset.flat` installs a 10 m tile and one `16 × 16` region at the origin,
/// filled with the grassland state. The terrain arrives in the `NewDocument`
/// that introduces the document; no tile update is needed for it, and the
/// document is introduced before any frame of that document.
#[test]
fn a_new_document_carries_the_preset_terrain() {
    todo!()
}

/// TER-2: a tile edit is validated, acknowledged and echoed.
///
/// One `SetTiles` request overwriting an in-region cell with the water state is
/// answered with `Applied` and echoed as a `SetTiles` update carrying the same
/// edit; a following `RequestFrame` produces a frame, so the edit left the
/// document usable.
#[test]
fn tile_edits_are_validated_and_echoed() {
    todo!()
}

/// TER-3: a tile outside every region is rejected.
///
/// Editing a position that no region contains is rejected with the
/// `Terrain(NoTerrain)` code and produces no `DocumentUpdate`; a session that
/// joins afterwards still receives the unedited terrain.
#[test]
fn a_tile_outside_every_region_is_rejected() {
    todo!()
}

/// TER-4: a tile state that the behavior pack does not declare is rejected.
///
/// The state id is resolved against the document's immutable tile registry; an
/// id beyond the last state is rejected (`Terrain(UnknownTile)`) and the cell
/// keeps its previous state.
#[test]
fn an_unknown_tile_state_is_rejected() {
    todo!()
}

/// TER-5: a batch of tile edits is validated as a whole.
///
/// One batch mixing a valid cell and an out-of-region cell is rejected without
/// writing the valid cell either: `World::set_tiles` validates the whole batch
/// before any cell changes. The document therefore still reports the original
/// terrain to a late-joining session.
#[test]
fn a_batch_of_tile_edits_is_atomic() {
    todo!()
}

/// TER-6: terrain regions can be added and removed while the document is open.
///
/// `NewTerrainRegion` inserts a second region and is echoed as
/// `NewTerrainRegion`; `RemoveTerrainRegion` removes it by origin and is echoed
/// as `TerrainRegionRemoved`. Removing an origin that has no region is rejected
/// and leaves the terrain untouched.
#[test]
fn terrain_regions_can_be_added_and_removed_at_runtime() {
    todo!()
}

/// TER-7: invalid regions are rejected by the geometry rules.
///
/// A region overlapping an existing one is rejected, and so is a region whose
/// cells use tile states the document's pack does not declare. Neither attempt
/// changes the existing regions.
#[test]
fn invalid_terrain_regions_are_rejected() {
    todo!()
}

/// TER-8: a late session receives the edited terrain in its snapshot.
///
/// After one session edits tiles and adds a region, a second session that
/// connects afterwards receives the current terrain in `NewDocument`; the replay
/// stream describes objects only and does not repeat the terrain edits, so the
/// snapshot is the single source of the terrain a replica starts from.
#[test]
fn a_late_session_receives_the_edited_terrain() {
    todo!()
}

/// TER-9: terrain survives a save and a reopen.
///
/// A document with an edited cell and an added region is saved; the bytes the
/// fake host received are then opened by a fresh game. The `NewDocument` of the
/// reopened document carries the same tile size, regions and cell states, and
/// the document is paused at the saved simulation time.
#[test]
fn terrain_survives_a_save_and_reopen() {
    todo!()
}
