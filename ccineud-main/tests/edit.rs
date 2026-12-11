//! Editing and document-lifecycle tests: object creation, request-list
//! semantics, replies and correlations, save/open.
//!
//! A client never sends an identity for a new object: it sends
//! `WorldUpdateRequest`s, main validates them, allocates every `ObjId`, applies
//! the ordered group and echoes the authoritative updates. These cases check
//! that contract, including its non-transactional request list.

mod harness;

/// EDT-1: creating a document allocates its identity and initial metadata.
///
/// `NewDocument` from `builtin` is applied and reports the new `DocId`; the
/// introduction carries a derived title, no path, `dirty = false` and the
/// initial `SimState` (paused, time zero). Closing it and creating another one
/// yields a different identity, because `DocId`s are never reused.
#[test]
fn new_document_allocates_an_identity_and_initial_metadata() {
    todo!()
}

/// EDT-2: a created element is echoed with its allocated identity.
///
/// One `NewElement` request for `element.bus` is answered with `Applied` and a
/// `CreatedObject` naming the new element; the update stream carries one
/// `NewElement` with the request's definition, transform and schematic
/// placement. The identity is usable in the next request.
#[test]
fn an_element_is_created_and_echoed_with_its_identity() {
    todo!()
}

/// EDT-3: names and parameters are edited and validated.
///
/// `RenameElement` and `SetElementParam` (the breaker's `closed` parameter) are
/// applied and echoed as `ElementName` and `ElementParam`. An out-of-range
/// parameter index and a value of the wrong type are rejected without an update
/// or a dirty transition.
#[test]
fn element_parameters_and_names_are_edited() {
    todo!()
}

/// EDT-4: the first accepted edit marks the document dirty once.
///
/// Two accepted edits produce exactly one `Meta { dirty: true }` on the
/// false-to-true transition, not one per edit; saving clears the flag with a
/// single `Meta { dirty: false, path }`.
#[test]
fn the_first_edit_marks_the_document_dirty_once() {
    todo!()
}

/// EDT-5: a request list stops at its first failure.
///
/// A list of `[valid rename, invalid parameter]` is answered with
/// `PartiallyApplied { failed_request: 1 }`; the rename stays applied and is
/// broadcast, the created list holds only objects of the applied prefix, and no
/// later request of the list is attempted.
#[test]
fn a_request_list_stops_at_its_first_failure() {
    todo!()
}

/// EDT-6: a request cannot refer to an object created by the same list.
///
/// Two `NewElement` requests in one list each get an identity in the reply, but
/// the list cannot also connect them: the requests address existing objects by
/// `ObjId`, and the client learns the new identities only from the reply.
/// Connecting therefore takes a second round trip, as documented on
/// `WorldUpdateRequest`.
#[test]
fn a_request_list_cannot_refer_to_objects_it_creates() {
    todo!()
}

/// EDT-7: connecting two ports creates one shared net.
///
/// `ConnectElement` is applied and echoed as the primitive updates that build
/// the net (`NewNet` plus the affected `Connect`s, or the merge form with a
/// `DeleteNet`). Connecting the same pair again is idempotent: no new net
/// appears and neither port changes net.
#[test]
fn connecting_two_ports_creates_a_shared_net() {
    todo!()
}

/// EDT-8: a line is created complete between two element ports.
///
/// `NewLine` names both endpoints, the optional waypoints, the parameters and
/// the schematic route; it is answered with `Applied` and one `CreatedObject`
/// for the line, and echoed as a single `NewLine` update carrying the same
/// fields. There is no floating-line state and no partial line update.
#[test]
fn a_line_is_created_complete_between_two_elements() {
    todo!()
}

/// EDT-9: an element in use cannot be removed, and removal detaches terminals.
///
/// `RemoveElement` is rejected while a line still attaches to one of its ports;
/// after the line is removed the element can be deleted. The delete is echoed
/// as `ElementRemoved` together with the `Disconnect`s (and the `DeleteNet`s for
/// nets that became empty), so no replica keeps a terminal on a removed element.
#[test]
fn an_element_in_use_cannot_be_removed() {
    todo!()
}

/// EDT-10: unknown or retired identities are rejected.
///
/// A request naming an `ObjId` that was never handed out, and one naming an
/// object that was removed, are both rejected (`UnknownIdentity`) with no world
/// update. A recycled local slot is never edited by a stale identity.
#[test]
fn unknown_and_stale_identities_are_rejected() {
    todo!()
}

/// EDT-11: line groups group and ungroup lines without deleting them.
///
/// `NewLineGroup`, `RenameLineGroup` and `SetLineGroup` are applied and echoed
/// as `NewLineGroup`, `LineGroupName` and `LineGroupSet`; removing the group is
/// echoed as `LineGroupRemoved` and leaves the member lines in place with their
/// group cleared.
#[test]
fn line_groups_group_and_ungroup_lines() {
    todo!()
}

/// EDT-12: closing a document is broadcast and retires its identity.
///
/// `CloseDocument` is applied and every ready session receives
/// `CloseDocument`; a later command addressing that `DocId` is rejected, and a
/// newly created document receives a fresh identity.
#[test]
fn closing_a_document_broadcasts_close_and_retires_its_identity() {
    todo!()
}

/// EDT-13: saving is answered once and the bytes round trip.
///
/// `Save { path: Some(..) }` is answered with one `Saved { ok: true }` once the
/// host reports the write; the resulting `Meta` carries the accepted path and
/// `dirty = false`. A follow-up `Save { path: None }` writes in place, while
/// `Save { path: None }` on a document that was never written is answered with
/// `Saved { ok: false }` instead of inventing a path.
#[test]
fn a_save_is_answered_once_and_the_bytes_round_trip() {
    todo!()
}

/// EDT-14: a missing or corrupt file fails the open without inserting anything.
///
/// A host read failure (`NotFound`), a file with a bad magic and a file with an
/// unsupported version are each answered with `OpenFailed`; no document is
/// inserted, no identity is occupied and the rest of the workspace is
/// unaffected.
#[test]
fn a_corrupt_or_missing_file_fails_the_open() {
    todo!()
}
