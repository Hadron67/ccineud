//! Save/open round trips, header validation and file commands (`IT-SAVE`,
//! `IT-FILE`, `IT-STOR`).

use ccineud_common::proto::{CmdOp, DocState, ErrorCode, FileKind, ObjId, ObjKind, RuntimeOp};
use ccineud_common::registry::TileRect;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

fn harness() -> Harness {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    harness
}

fn first_element(harness: &Harness, doc: ccineud_common::proto::DocId) -> ObjId {
    harness
        .objects(doc)
        .into_iter()
        .find(|(_, kind)| *kind == ObjKind::Element)
        .map(|(obj, _)| obj)
        .expect("the example grid has elements")
}

fn rename_op(harness: &Harness, doc: ccineud_common::proto::DocId, name: &str) -> CmdOp {
    CmdOp::Rename {
        obj: first_element(harness, doc),
        name: name.to_owned(),
    }
}

/// An edit that touches the netlist (a rename alone is an object-only change
/// and never reaches `finish_edits`).
fn assembly_edit(harness: &Harness, doc: ccineud_common::proto::DocId) -> CmdOp {
    let obj = first_element(harness, doc);
    let map = harness
        .session(doc)
        .world
        .model
        .obj(obj)
        .and_then(|slot| match slot {
            ccineud_main::id::ObjSlot::Element(handle) => {
                harness.session(doc).world.model.element(handle)
            }
            _ => None,
        })
        .map(|element| element.placement.map)
        .expect("element placement");
    let (rect, rot) = map;
    CmdOp::MoveMap {
        obj,
        tiles: TileRect {
            x: rect.x + 1,
            ..rect
        },
        rot,
    }
}

fn expect_open_error(bytes: &[u8]) -> ErrorCode {
    let mut harness = Harness::new(Fixture::baseline());
    harness.seed_file("broken", FileKind::Save, bytes);
    harness.boot();
    match harness.open_file(ccineud_common::proto::FileId(0)) {
        Ok(_) => panic!("the corrupt file was opened"),
        Err(code) => code,
    }
}

#[test]
fn it_save_001_save_close_open_round_trips_the_same_bytes() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "round-trip").expect("save as");
    let first = harness.file_bytes(file).expect("the file bytes are stored");
    assert_eq!(&first[..4], b"CCSV");
    assert_eq!(
        harness.session(doc).world.run.sim_time,
        harness.session(doc).world.sim.core.state().t
    );

    harness.close_doc(doc, false).expect("discard close");
    let opened = harness.open_file(file).expect("open");
    let second_file = harness.save_as(opened, "round-trip-2").expect("save again");
    let second = harness
        .file_bytes(second_file)
        .expect("the second file bytes are stored");
    assert_eq!(first, second, "re-saving an unmodified open is byte-identical");
    assert_eq!(harness.doc_state(opened), DocState::Running);
    harness.assert_invariants();
}

#[test]
fn it_save_002_reopening_and_advancing_matches_the_live_trajectory() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    // Freeze the wall clock so harness ticks do not sneak in extra simulation
    // steps between the explicitly advanced segments.
    harness.ops(doc, &[RuntimeOp::SetSpeed { speed: 0 }]);
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(1.0);
        assert_eq!(summary.steps, 10);
    }
    let first = harness.save_as(doc, "checkpoint").expect("checkpoint save");
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(1.0);
        assert_eq!(summary.steps, 10);
    }
    let expected = harness.save_as(doc, "reference").expect("reference save");
    let expected = harness.file_bytes(expected).expect("reference bytes");

    harness.close_doc(doc, false).expect("discard close");
    let reopened = harness.open_file(first).expect("open checkpoint");
    assert!((harness.session(reopened).world.run.sim_time - 1.0).abs() < 1e-9);
    {
        let mut sim = harness.sim(reopened);
        let summary = sim.advance(1.0);
        assert_eq!(summary.steps, 10);
    }
    let actual = harness.save_as(reopened, "resumed").expect("resumed save");
    let actual = harness.file_bytes(actual).expect("resumed bytes");
    assert_same_trajectory(&expected, &actual, &harness.registry().clone());
    harness.assert_invariants();
}

/// Compares two saves section by section. The core archive carries a
/// `refactorizations` counter that is a cache observation, not state: a
/// restored world refactorises once on its first step, so the raw blobs differ
/// by that counter while the electrical state is identical.
fn assert_same_trajectory(expected: &[u8], actual: &[u8], registry: &ccineud_common::registry::Registry) {
    use ccineud_core::world::{StateBlob, World};
    let a = ccineud_main::store::decode(expected, ccineud_common::proto::PROTO, registry, 1000)
        .expect("decode expected");
    let b = ccineud_main::store::decode(actual, ccineud_common::proto::PROTO, registry, 1000)
        .expect("decode actual");
    assert_eq!(a.model, b.model, "the world model differs");
    assert_eq!(a.run, b.run, "the persistent run state differs");
    assert_eq!(a.binding, b.binding, "the binding differs");
    let mut wa = World::restore(StateBlob::from_bytes(a.core.as_bytes().to_vec()))
        .expect("restore expected");
    let mut wb = World::restore(StateBlob::from_bytes(b.core.as_bytes().to_vec()))
        .expect("restore actual");
    let (sa, sb) = (wa.state(), wb.state());
    assert_eq!(sa.t.to_bits(), sb.t.to_bits(), "time differs");
    assert_eq!(sa.phi.to_bits(), sb.phi.to_bits(), "phase differs");
    assert_eq!(sa.omega.to_bits(), sb.omega.to_bits(), "frequency differs");
    assert_eq!(sa.dt.to_bits(), sb.dt.to_bits(), "step size differs");
    assert_eq!(sa.step_count, sb.step_count, "step count differs");
    assert_eq!(sa.rejected_steps, sb.rejected_steps);
    let snap_a = wa.snapshot().expect("snapshot expected").clone();
    let snap_b = wb.snapshot().expect("snapshot actual").clone();
    assert_eq!(snap_a.nodes_ac_re, snap_b.nodes_ac_re);
    assert_eq!(snap_a.nodes_ac_im, snap_b.nodes_ac_im);
    assert_eq!(snap_a.branches_ac_re, snap_b.branches_ac_re);
    assert_eq!(snap_a.branches_ac_im, snap_b.branches_ac_im);
    assert_eq!(snap_a.columns, snap_b.columns);
}

#[test]
fn it_save_003_a_corrupt_byte_is_rejected() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "corrupt-me").expect("save as");
    let mut bytes = harness.file_bytes(file).expect("bytes");
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x5a;
    assert_eq!(expect_open_error(&bytes), ErrorCode::SAVE_CORRUPT);
}

#[test]
fn it_save_004_the_header_layers_report_their_own_errors() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "header").expect("save as");
    let pristine = harness.file_bytes(file).expect("bytes");

    // Magic: a map file is a kind mismatch, an unknown magic is corruption.
    let mut map = pristine.clone();
    map[..4].copy_from_slice(b"CCMV");
    ccineud_main::store::reseal(&mut map);
    assert_eq!(expect_open_error(&map), ErrorCode::SAVE_KIND_MISMATCH);

    let mut foreign = pristine.clone();
    foreign[..4].copy_from_slice(b"ZZZZ");
    ccineud_main::store::reseal(&mut foreign);
    assert_eq!(expect_open_error(&foreign), ErrorCode::SAVE_CORRUPT);

    // Save format version.
    let mut version = pristine.clone();
    version[4..6].copy_from_slice(&2u16.to_le_bytes());
    ccineud_main::store::reseal(&mut version);
    assert_eq!(expect_open_error(&version), ErrorCode::SAVE_INCOMPATIBLE);

    // Protocol version.
    let mut protocol = pristine.clone();
    protocol[6..8].copy_from_slice(&(ccineud_common::proto::PROTO + 1).to_le_bytes());
    ccineud_main::store::reseal(&mut protocol);
    assert_eq!(expect_open_error(&protocol), ErrorCode::SAVE_CORRUPT);

    // Registry schema and content hash.
    let mut schema = pristine.clone();
    schema[8..10].copy_from_slice(&0xffffu16.to_le_bytes());
    ccineud_main::store::reseal(&mut schema);
    assert_eq!(expect_open_error(&schema), ErrorCode::SAVE_INCOMPATIBLE);

    let mut content = pristine.clone();
    content[10..18].copy_from_slice(&0u64.to_le_bytes());
    ccineud_main::store::reseal(&mut content);
    assert_eq!(expect_open_error(&content), ErrorCode::SAVE_INCOMPATIBLE);
}

#[test]
fn it_save_006_an_invalid_binding_is_rejected() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "binding").expect("save as");
    let bytes = harness.file_bytes(file).expect("bytes");
    let registry = harness.registry().clone();

    // Decode, damage only the binding table and re-seal: the header still
    // validates, so the open path has to reach the binding layer.
    let mut parsed = ccineud_main::store::decode(
        &bytes,
        ccineud_common::proto::PROTO,
        &registry,
        1000,
    )
    .expect("decode");
    parsed.binding.earth = 0xffff_ff00;
    let broken = ccineud_main::store::encode_parsed(&parsed, &registry);
    assert_eq!(expect_open_error(&broken), ErrorCode::BINDING_INVALID);
}

#[test]
fn it_file_001_save_as_binds_the_document_and_updates_the_index() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    assert_eq!(
        harness.save(doc),
        Err(ErrorCode::UNTITLED_DOCUMENT),
        "an unnamed document cannot save in place"
    );
    let file = harness.save_as(doc, "indexed").expect("save as");
    let entries = harness.list_files(Some(FileKind::Save));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].file, file);
    assert_eq!(entries[0].name, "indexed");
    assert!(entries[0].size > 0);
    assert!(harness.file_bytes(file).is_some());
    assert!(!harness.game().workspace().get(doc).expect("doc").dirty());

    // Renaming only changes the index.
    harness.rename_file(file, "renamed").expect("rename");
    let entries = harness.list_files(Some(FileKind::Save));
    assert_eq!(entries[0].name, "renamed");
    assert!(harness.file_bytes(file).is_some());

    // Deleting removes the index entry and the stored bytes.
    harness.delete_file(file).expect("delete");
    assert!(harness.list_files(Some(FileKind::Save)).is_empty());
    for _ in 0..4 {
        harness.tick();
    }
    assert!(
        harness.file_bytes(file).is_none(),
        "the deleted file bytes are removed"
    );
}

#[test]
fn it_file_002_close_with_save_writes_and_closes() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "close-save").expect("save as");
    let ack = harness.cmd(
        doc,
        &[rename_op(&harness, doc, "before close")],
    );
    assert!(ack.error.is_none());
    assert!(harness.game().workspace().get(doc).expect("doc").dirty());
    harness.close_doc(doc, true).expect("close with save");
    assert!(harness.game().workspace().is_empty());
    let bytes = harness.file_bytes(file).expect("bytes");
    // The closed document saved its edit.
    assert!(!bytes.is_empty());
    let reopened = harness.open_file(file).expect("open after close");
    let name = harness
        .session(reopened)
        .world
        .model
        .elements()
        .find_map(|(_, element)| {
            if element.name == "before close" {
                Some(element.name.clone())
            } else {
                None
            }
        });
    assert_eq!(name.as_deref(), Some("before close"));
}

#[test]
fn it_file_003_dirty_documents_block_quit_unless_forced() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let ack = harness.cmd(
        doc,
        &[rename_op(&harness, doc, "dirty")],
    );
    assert!(ack.error.is_none());
    assert!(!harness.quit(false), "a dirty workspace does not exit");
    assert!(harness.quit(true), "force discards and exits");
}

#[test]
fn it_save_005_pending_edits_block_saving() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.save_as(doc, "pending").expect("save as");
    harness.session_mut(doc).force_core_invalid(true);
    let ack = harness.cmd(doc, &[assembly_edit(&harness, doc)]);
    assert!(ack.error.is_none(), "the edit itself is applied");
    assert_eq!(harness.doc_state(doc), DocState::CoreInvalid);
    assert_eq!(harness.save(doc), Err(ErrorCode::EDITS_PENDING));

    // A later successful commit repairs the structure and saving works again.
    // A rename is object-only and never reaches `finish_edits`, so the repair
    // has to touch the netlist.
    let ack = harness.cmd(doc, &[assembly_edit(&harness, doc)]);
    assert!(ack.error.is_none());
    assert_eq!(harness.doc_state(doc), DocState::Running);
    assert_eq!(harness.save(doc), Ok(()));
    let _ = Id::<()>::new(0);
}
