//! Per-game settings and the initial value of every document's settings.
//!
//! A document clones the game's settings when it is created or opened. Changes
//! inside a document (for example switching the integration scheme) never flow
//! back into the game, so opening a second document starts from the same
//! defaults again.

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
