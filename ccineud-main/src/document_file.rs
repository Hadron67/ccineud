use ccineud_common::registry::Registries;
use ccineud_common::world::terrain::ServerChunkMap;
use ccineud_common::world::World;
use ccineud_util::io::{Error as CodecError, Read, Write};

/// SCAFFOLDING ITEM
///
/// Version of the document file layout.
///
/// Bumped when the order or meaning of the stored fields changes. The first
/// version that separates object arenas from terrain and stores `tile_size_m` is
/// version 2; a reader rejects an unknown version before decoding any object.
pub const DOCUMENT_FORMAT_VERSION: u16 = 2;

/// SCAFFOLDING ITEM
///
/// One saved document: the object world plus its authoritative terrain.
///
/// The two are kept apart in memory because only terrain is streamed by chunk to
/// render, but a document file stores both. The file starts with the
/// [`ccineud_common::proto::SchemaTag`] (schema and content hash), followed by the
/// object arenas and then the terrain (tile size, source and dirty chunks). A
/// reader rejects a mismatching schema/content pair before decoding any object.
///
/// Invariants:
/// * `terrain.info().source` is valid against the registry's tile table;
/// * the object arenas and terrain are written/read in one fixed order;
/// * vacant slots are preserved so object handles keep their meaning.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentFile {
    /// Object graph of the document.
    pub world: World,
    /// Authoritative terrain of the document.
    pub terrain: ServerChunkMap,
}

impl DocumentFile {
    /// SCAFFOLDING ITEM
    ///
    /// Writes the document header, the object arenas and the terrain.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (sink, self);
        todo!("write the schema tag, the world and the terrain")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Reads a document written by [`DocumentFile::save`].
    ///
    /// The registry is used to validate the content hash and every stored tile
    /// state before any object is built.
    pub fn load<R: Read + ?Sized>(
        source: &mut R,
        regs: Registries,
    ) -> Result<DocumentFile, CodecError<R::Err>> {
        let _ = (source, regs);
        todo!("read and verify the header, then rebuild the world and the terrain")
    }
}
