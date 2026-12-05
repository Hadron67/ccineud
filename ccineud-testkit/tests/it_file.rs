//! File lifecycle cases: autosave, in-flight writes, stale indices and
//! quitting (`IT-FILE`, `IT-SAVE-023/024`).

use ccineud_common::proto::{
    CmdOp, DocState, ErrorCode, FileEntry, FileKind, FileOp, ObjId, ObjKind,
};
use ccineud_common::registry::{Key, MapPreset};
use ccineud_main::file::FileIndex;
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

/// An edit that touches the netlist, so a commit is actually attempted.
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
        tiles: ccineud_common::registry::TileRect {
            x: rect.x + 1,
            ..rect
        },
        rot,
    }
}

fn map_id(harness: &Harness, key: &str) -> Id<MapPreset> {
    let index = harness
        .registry()
        .map_presets
        .iter()
        .position(|preset| preset.key == Key::new(key))
        .expect("known preset");
    Id::new(index as u32)
}

fn dirty(harness: &Harness, doc: ccineud_common::proto::DocId) -> bool {
    harness
        .game()
        .workspace()
        .get(doc)
        .expect("open document")
        .dirty()
}

#[test]
fn it_file_016_autosave_writes_a_dirty_bound_document() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "autosaved").expect("save as");
    harness.ops(doc, &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 0 }]);
    let ack = harness.cmd(doc, &[rename_op(&harness, doc, "autosaved edit")]);
    assert!(ack.error.is_none());
    assert!(dirty(&harness, doc));
    let before = harness.file_bytes(file).expect("bytes");

    // Below the five-minute window nothing is written.
    harness.tick_many(280, 1.0);
    assert!(dirty(&harness, doc), "an early tick must not autosave");
    assert_eq!(harness.file_bytes(file).expect("bytes"), before);

    // Cross the window; the write completes in the following tick.
    harness.tick_many(25, 1.0);
    harness.tick();
    assert!(!dirty(&harness, doc), "autosave clears the covered dirty epoch");
    let after = harness.file_bytes(file).expect("bytes");
    assert_ne!(before, after, "autosave writes the edit");

    let reopened = harness
        .open_file(file)
        .expect("reopen the autosaved file");
    let renamed = harness
        .session(reopened)
        .world
        .model
        .elements()
        .any(|(_, element)| element.name == "autosaved edit");
    assert!(renamed, "the autosaved rename is in the file");
    harness.assert_invariants();
}

#[test]
fn it_file_024_autosave_skips_ineligible_documents() {
    // Unnamed documents are never autosaved.
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.ops(doc, &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 0 }]);
    let ack = harness.cmd(doc, &[rename_op(&harness, doc, "unnamed edit")]);
    assert!(ack.error.is_none());
    harness.tick_many(305, 1.0);
    harness.tick();
    assert!(harness.list_files(Some(FileKind::Save)).is_empty());
    assert!(dirty(&harness, doc));

    // `CoreInvalid` documents are skipped, and the check is spent.
    let file = harness.save_as(doc, "broken").expect("save as");
    let saved = harness.file_bytes(file).expect("bytes");
    harness.session_mut(doc).force_core_invalid(true);
    let ack = harness.cmd(doc, &[assembly_edit(&harness, doc)]);
    assert!(ack.error.is_none());
    assert_eq!(harness.doc_state(doc), DocState::CoreInvalid);
    harness.tick_many(305, 1.0);
    harness.tick();
    assert!(dirty(&harness, doc));
    assert_eq!(
        harness.file_bytes(file).expect("bytes"),
        saved,
        "an invalid document is not autosaved"
    );
}

#[test]
fn it_file_011_a_busy_document_rejects_a_second_save() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.save_as(doc, "busy").expect("save as");
    let ack = harness.cmd(doc, &[rename_op(&harness, doc, "busy edit")]);
    assert!(ack.error.is_none());

    let first = harness.send_file_cmd(FileOp::Save { doc });
    let second = harness.send_file_cmd(FileOp::Save { doc });
    harness.tick();
    assert_eq!(
        harness.peer_mut().take_file_result(second),
        Some(Err(ErrorCode::DOC_BUSY)),
        "the second save while the first is in flight is rejected"
    );
    assert_eq!(
        harness.close_doc(doc, false),
        Err(ErrorCode::DOC_BUSY),
        "closing while a write is in flight is rejected"
    );
    assert_eq!(harness.wait_file_result(first), Ok(()));
    assert!(!dirty(&harness, doc));
}

#[test]
fn it_file_013_a_stale_index_entry_is_cleaned_on_open() {
    let mut harness = Harness::new(Fixture::baseline());
    let mut index = FileIndex::new();
    let file = index.alloc();
    index.upsert(FileEntry {
        file,
        kind: FileKind::Save,
        name: "ghost".to_owned(),
        size: 12,
    });
    // An index entry whose `file.<id>` bytes do not exist.
    harness.inject_storage("files", &index.encode());
    harness.boot();
    assert_eq!(harness.list_files(Some(FileKind::Save)).len(), 1);
    assert_eq!(harness.open_file(file), Err(ErrorCode::FILE_NOT_FOUND));
    assert!(
        harness.list_files(Some(FileKind::Save)).is_empty(),
        "opening a missing file drops the stale index entry"
    );
    assert!(harness.game().files().get(file).is_none());
}

#[test]
fn it_file_008_quit_waits_for_loading_and_in_flight_work() {
    let mut harness = harness();
    let req = harness.send_file_cmd(FileOp::New {
        kind: FileKind::Save,
        map: map_id(&harness, "preset.example"),
        load_level: 1.0,
        start_of_day: 6.0 * 3600.0,
    });
    harness.tick();
    assert_eq!(
        harness.quit_result(false),
        Err(ErrorCode::DOC_BUSY),
        "a loading document blocks quitting without force"
    );
    let _ = req;
    assert!(matches!(harness.quit_result(true), Ok(true)));
}

#[test]
fn it_file_016b_one_autosave_per_tick_active_first() {
    let mut harness = harness();
    let first = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.save_as(first, "first").expect("save as");
    let second = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.save_as(second, "second").expect("save as");
    harness.ops(first, &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 0 }]);
    harness.ops(second, &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 0 }]);
    assert!(harness
        .cmd(first, &[rename_op(&harness, first, "first edit")])
        .error
        .is_none());
    assert!(harness
        .cmd(second, &[rename_op(&harness, second, "second edit")])
        .error
        .is_none());
    // The newer document is active; both checks fall due at the same tick.
    harness.activate(second);
    let dt = 400.0;
    harness.tick_dt(dt);
    // The next tick completes the first queued write; the older document is
    // next in line.
    harness.tick();
    assert!(
        !dirty(&harness, second),
        "the active document is autosaved first"
    );
    assert!(
        dirty(&harness, first),
        "at most one autosave is encoded per tick"
    );
    harness.tick();
    assert!(!dirty(&harness, first), "the older document follows");
}

#[test]
fn it_file_027_two_documents_save_without_blocking_each_other() {
    let mut harness = harness();
    let first = harness.new_file(&NewFileSpec::preset("preset.example"));
    let first_file = harness.save_as(first, "first").expect("save as");
    let second = harness.new_file(&NewFileSpec::preset("preset.example"));
    let second_file = harness.save_as(second, "second").expect("save as");
    assert!(harness
        .cmd(first, &[rename_op(&harness, first, "first edit")])
        .error
        .is_none());
    assert!(harness
        .cmd(second, &[rename_op(&harness, second, "second edit")])
        .error
        .is_none());

    // Both saves are accepted in the same tick: they belong to different
    // documents and only the per-document binding is exclusive.
    let first_req = harness.send_file_cmd(FileOp::Save { doc: first });
    let second_req = harness.send_file_cmd(FileOp::Save { doc: second });
    harness.tick();
    assert_eq!(harness.wait_file_result(first_req), Ok(()));
    assert_eq!(harness.wait_file_result(second_req), Ok(()));
    assert!(!dirty(&harness, first));
    assert!(!dirty(&harness, second));

    let reopened = harness.open_file(first_file).expect("open first");
    assert!(harness
        .session(reopened)
        .world
        .model
        .elements()
        .any(|(_, element)| element.name == "first edit"));
    let reopened = harness.open_file(second_file).expect("open second");
    assert!(harness
        .session(reopened)
        .world
        .model
        .elements()
        .any(|(_, element)| element.name == "second edit"));
}

#[test]
fn it_file_020_a_failed_autosave_only_logs_and_keeps_dirty() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let file = harness.save_as(doc, "quota").expect("save as");
    harness.ops(doc, &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 0 }]);
    assert!(harness.cmd(doc, &[rename_op(&harness, doc, "quota edit")]).error.is_none());
    let before = harness.file_bytes(file).expect("bytes");

    harness.fail_storage(
        Some(ccineud_lib::storage::StorageOpKind::Write),
        Some("file."),
        ccineud_lib::StorageError::Quota,
    );
    harness.tick_dt(400.0);
    harness.tick_dt(0.1);
    assert!(dirty(&harness, doc), "a failed autosave keeps the dirty flag");
    assert_eq!(harness.file_bytes(file).expect("bytes"), before);
    assert_eq!(
        harness.game().workspace().get(doc).expect("doc").file,
        Some(file),
        "a failed autosave keeps the binding"
    );
    let logged = harness.logs(doc).iter().any(|entry| {
        entry.kind == ccineud_common::proto::LogKind::Storage
            && entry.code == Some(ErrorCode::STORAGE_QUOTA.0)
    });
    assert!(logged, "the failed autosave is logged");

    // The next five-minute window retries and succeeds.
    harness.clear_storage_faults();
    harness.tick_dt(400.0);
    harness.tick_dt(0.1);
    assert!(!dirty(&harness, doc));
    assert_ne!(harness.file_bytes(file).expect("bytes"), before);
}

fn place_bus(
    harness: &mut Harness,
    doc: ccineud_common::proto::DocId,
    map: ccineud_common::registry::TileRect,
) -> ObjId {
    let registry = harness.registry().clone();
    let def = *registry
        .by_key
        .get(&Key::new("element.bus"))
        .expect("element.bus");
    let preset = registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .expect("preset")
        .clone();
    let ack = harness.cmd(
        doc,
        &[CmdOp::Place {
            def,
            preset: 0,
            diagram: Some((ccineud_common::registry::DiagramPos::new(0, 0), 0)),
            map: (map, 0),
            dims: preset.dims,
            params: preset.params,
            states: preset.states,
            group: None,
            name: String::new(),
        }],
    );
    assert!(ack.error.is_none(), "the placement failed: {:?}", ack.error);
    ack.created
        .iter()
        .find(|created| created.kind == ObjKind::Element)
        .map(|created| created.obj)
        .expect("the placement created an element")
}

#[test]
fn it_file_017_object_ids_are_process_wide_across_documents() {
    let mut harness = harness();
    let a = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let first = place_bus(&mut harness, a, ccineud_common::registry::TileRect::new(100, 100, 8, 2));

    // Editing `A` advances its own counter; the next document must continue
    // above every id handed out so far.
    let b = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let second = place_bus(&mut harness, b, ccineud_common::registry::TileRect::new(100, 100, 8, 2));
    assert_ne!(first, second, "two documents reused one ObjId");
    assert!(second.0 > first.0, "the second document did not continue the sequence");

    // Switching back keeps the sequence monotonic and never reuses an id.
    harness.activate(a);
    let third = place_bus(&mut harness, a, ccineud_common::registry::TileRect::new(200, 100, 8, 2));
    assert!(third.0 > second.0, "a reopened focus rewound the id sequence");

    // Every object resolves in its own document only.
    for (doc, obj) in [(a, first), (b, second), (a, third)] {
        assert!(
            harness.session(doc).world.model.obj(obj).is_some(),
            "{obj:?} does not resolve in {doc:?}"
        );
    }
    assert!(harness.session(b).world.model.obj(first).is_none());
    harness.assert_invariants();
}
