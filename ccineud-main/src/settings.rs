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
/// Future game-wide settings live here rather than as free-standing fields on
/// [`crate::game::Game`].
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Core simulation configuration used by documents created with these
    /// settings.
    pub config: Config,
    /// Length of the implicit-Euler window opened after a numeric or structural
    /// edit, in seconds.
    pub transient_window_s: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            config: Config::default(),
            transient_window_s: 0.02,
        }
    }
}

/// Encoded in declaration order: `config`, `transient_window_s`.
impl Encode for Settings {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.config.encode(sink)?;
        self.transient_window_s.encode(sink)
    }
}

impl Decode for Settings {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Settings {
            config: Config::decode(source)?,
            transient_window_s: f64::decode(source)?,
        })
    }
}
