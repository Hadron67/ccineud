//! The client-side per-document replica data.
//!
//! The shared part of a document lives in `ccineud-common`; the client adds
//! the identity translation tables and the last frame and diagnostics, none of
//! which cross the wire. Views read this data and never write it.

use ccineud_common::proto::s2c::{DiagnosticWire, Frame};
use ccineud_common::proto::DocumentIds;
use ccineud_common::world::{Document, Workspace};

/// Client-private data of one open document.
#[derive(Clone, Debug)]
pub struct ClientDocumentPart {
    /// Wire identity to local slot translation tables of this replica.
    pub ids: DocumentIds,
    /// Last frame received for the document, if any.
    pub frame: Option<Frame>,
    /// Last diagnostic list received for the document.
    pub diagnostics: Vec<DiagnosticWire>,
}

impl ClientDocumentPart {
    /// Empty replica data for a newly introduced document.
    pub fn new() -> ClientDocumentPart {
        ClientDocumentPart {
            ids: DocumentIds::new(),
            frame: None,
            diagnostics: Vec::new(),
        }
    }
}

/// One mirrored document with its client-private data.
pub type ClientDocument = Document<ClientDocumentPart>;

/// The mirrored workspace.
pub type ClientWorkspace = Workspace<ClientDocumentPart>;
