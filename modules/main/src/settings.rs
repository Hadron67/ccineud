//! Game-level settings.
//!
//! `Settings` is not part of a document: the document's core configuration lives
//! in its [`WorldCircuit`](crate::world::WorldCircuit), and `Settings::config`
//! is only the initial value used when a new document is created. The step
//! control ([`StepControl`]) is copied into each circuit when the document is
//! created or opened; it is game-level and never saved with a document.
//! Future game-wide settings live here too and are saved separately from
//! documents; the `Encode`/`Decode` implementations are kept for that global
//! settings file.

use ccineud_core::config::Config;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

use crate::world::StepControl;

/// Settings that are not part of the shared world.
///
/// Future game-wide settings live here rather than as free-standing fields on
/// [`crate::game::Game`].
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Core simulation configuration used by documents created with these
    /// settings.
    ///
    /// Core asserts a valid configuration when a circuit is constructed, so
    /// [`Settings::decode`] rejects a saved configuration that does not pass
    /// [`Config::validate`]; a directly constructed `Settings` is expected to
    /// satisfy it as well.
    pub config: Config,
    /// Length of the implicit-Euler window the circuit arms after a numeric or
    /// structural commit, in seconds.
    ///
    /// A non-finite or non-positive value disables the window.
    pub transient_window_s: f64,
    /// Retries allowed after a non-converged step inside one adaptive advance.
    ///
    /// The retry sequence is `dt/2`, `dt/3`, …; the initial attempt does not
    /// count. `0` disables retries.
    pub max_dt_attempts: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            config: Config::default(),
            transient_window_s: 0.02,
            max_dt_attempts: 4,
        }
    }
}

impl From<&Settings> for StepControl {
    fn from(settings: &Settings) -> StepControl {
        StepControl {
            max_dt_attempts: settings.max_dt_attempts,
            transient_window_s: settings.transient_window_s,
        }
    }
}

/// Encoded in declaration order: `config`, `transient_window_s`,
/// `max_dt_attempts`.
impl Encode for Settings {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.config.encode(sink)?;
        self.transient_window_s.encode(sink)?;
        self.max_dt_attempts.encode(sink)
    }
}

impl Decode for Settings {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let config = Config::decode(source)?;
        if config.validate().is_err() {
            return Err(CodecError::Malformed);
        }
        Ok(Settings {
            config,
            transient_window_s: f64::decode(source)?,
            max_dt_attempts: u32::decode(source)?,
        })
    }
}
