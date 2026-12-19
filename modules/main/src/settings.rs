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

use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError};
use ccineud_core::config::Config;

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
impl Encode<()> for Settings {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut (),
    ) -> Result<(), CodecError<E::Source>> {
        encoder.begin_struct("Settings")?;
        encoder.field("config")?;
        self.config.encode(encoder, ctx)?;
        encoder.field("transient_window_s")?;
        self.transient_window_s.encode(encoder, ctx)?;
        encoder.field("max_dt_attempts")?;
        self.max_dt_attempts.encode(encoder, ctx)?;
        encoder.end_struct()
    }
}

impl Decode<()> for Settings {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut ()) -> Result<Self, CodecError<D::Source>> {
        decoder.begin_struct("Settings")?;
        if !decoder.field("config")? {
            return Err(CodecError::invalid("missing field `config`"));
        }
        let config = Config::decode(decoder, ctx)?;
        if config.validate().is_err() {
            return Err(CodecError::invalid("invalid simulation configuration"));
        }
        if !decoder.field("transient_window_s")? {
            return Err(CodecError::invalid("missing field `transient_window_s`"));
        }
        let transient_window_s = decoder.decode::<f64, ()>(ctx)?;
        if !decoder.field("max_dt_attempts")? {
            return Err(CodecError::invalid("missing field `max_dt_attempts`"));
        }
        let max_dt_attempts = decoder.decode::<u32, ()>(ctx)?;
        decoder.end_struct()?;
        Ok(Settings {
            config,
            transient_window_s,
            max_dt_attempts,
        })
    }
}
