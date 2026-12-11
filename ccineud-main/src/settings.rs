//! Game-level settings.
//!
//! `Settings` is not part of a document: the document's core configuration lives
//! in its [`WorldCircuit`](crate::world::WorldCircuit), and `Settings::config`
//! is only the initial value used when a new document is created. Future
//! game-wide settings live here too and are saved separately from documents; the
//! `Encode`/`Decode` implementations are kept for that global settings file.

use ccineud_core::config::Config;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

/// Settings that are not part of the shared world.
///
/// Currently this is only the core simulation configuration; future game-wide
/// settings live here as well rather than as free-standing fields on [`crate::game::Game`].
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Core simulation configuration used by documents created with these
    /// settings.
    pub config: Config,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            config: Config::default(),
        }
    }
}

/// Encoded in declaration order: `config`.
impl Encode for Settings {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.config.encode(sink)
    }
}

impl Decode for Settings {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Settings {
            config: Config::decode(source)?,
        })
    }
}
