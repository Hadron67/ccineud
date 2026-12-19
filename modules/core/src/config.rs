//! Simulation configuration: pure data, so the compiled product is a function
//! of `(netlist, config)` and the whole configuration can be encoded by the
//! byte codecs.
//!
//! It lives at the crate root (rather than inside `world`) because both `run`
//! and `world` consume it and it must stay below both.
//!
//! # Fields
//!
//! [`Config`] contains only simulation parameters and the initial-value plan:
//!
//! * Newton tolerances and iteration limit;
//! * the reference-frequency update interval and the initial reference
//!   frequency;
//! * the storage mode of the sensitivity matrix ([`HMode`]);
//! * the initial-value plan ([`InitialPlan`]).
//!
//! It contains no wall clock, random seed, thread count or callback. `init` is
//! pure data, which keeps `Compiled` a function of `(netlist, config)` and lets
//! the whole configuration enter a save.
//!
//! `initial_omega` and `init` are fixed after construction: the former is the
//! starting reference frequency, the latter participates in the block-skip
//! decision through `init.channels`. `atol`, `rtol`, `max_iter`,
//! `omega_update_interval` and `h_mode` are runtime-tunable through
//! [`Circuit::set_config`](crate::world::Circuit::set_config). Validation is
//! explicit ([`Config::validate`]); the boundary functions assert it and panic
//! on an invalid configuration, so the caller validates first.
//!
//! # Initial-value plan
//!
//! [`InitialPlan`] is keyed by netlist handles and segment indices, never by
//! compiled slots, so the upper layer can build it before `load`.
//! `channels` declares which channels may carry a non-zero initial value; the
//! block-skip criterion reads only that flag. `values` is a flat table; a
//! complex value is two entries at adjacent indices (real part first). An empty
//! table means "all defaults": interface unknowns take their declared rule,
//! everything else is zero.

use crate::field::Complex64;
use crate::model::{Channel, Element, Node};
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::id::Id;

/// How the sensitivity matrix is stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, DeriveEncode, DeriveDecode)]
pub enum HMode {
    /// Store only the measurement rows (`H_y`), the default.
    ///
    /// The step then needs the second triangular solve
    /// $x = K^{-1}(b_0 + Bz)$.
    #[default]
    MeasurementRows,
    /// Also store the full sensitivity $H = K^{-1} B$ over every $x$ row.
    ///
    /// The step then commits $x = x_0 + Hz$ without a second triangular solve,
    /// at $O(n_x n_z)$ memory. The interface still reads the measurement
    /// rows, which are the same in both modes.
    Full,
}

/// One initial value.
///
/// `index` is the real slot index inside the segment; a complex quantity is
/// given by two entries with adjacent indices (real part first). Keeping one
/// scalar per entry keeps the table flat and unambiguous.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct InitialValue {
    /// Channel of an `x` value; `None` only for interface unknowns.
    pub channel: Option<Channel>,
    /// Node or element the value belongs to.
    pub target: InitTarget,
    /// Which kind of slot.
    pub segment: Segment,
    /// Slot index inside the segment.
    pub index: u32,
    /// Value (real part for a complex quantity).
    pub value: f64,
}

/// Target of an initial value.
#[derive(Copy, Clone, Debug, PartialEq, Eq, DeriveEncode, DeriveDecode)]
pub enum InitTarget {
    /// A node.
    Node(Id<Node>),
    /// An element.
    Element(Id<Element>),
}

/// Segment of an initial value.
#[derive(Copy, Clone, Debug, PartialEq, Eq, DeriveEncode, DeriveDecode)]
pub enum Segment {
    /// Node voltage (index must be 0).
    NodeVoltage,
    /// Group current; the index is the terminal index.
    GroupCurrent,
    /// Extra unknown; the index is the slot inside the element's extra range.
    ExtraUnknown,
    /// Interface unknown; the index is the real slot inside the element's `u`.
    InterfaceUnknown,
}

/// Initial-value plan.
#[derive(Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode)]
pub struct InitialPlan {
    /// Per channel: whether the channel may carry a non-zero initial value.
    /// The block-skip criterion reads this.
    pub channels: [bool; Channel::COUNT],
    /// Values; an empty table means "all defaults".
    pub values: Vec<InitialValue>,
}

/// Simulation configuration.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Config {
    /// Newton absolute tolerance.
    pub atol: f64,
    /// Newton relative tolerance.
    pub rtol: f64,
    /// Newton iteration limit.
    pub max_iter: u32,
    /// Reference-frequency update interval (simulation time).
    pub omega_update_interval: f64,
    /// Rated reference angular frequency.
    pub initial_omega: f64,
    /// Sensitivity storage mode.
    pub h_mode: HMode,
    /// Initial-value plan.
    pub init: InitialPlan,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            atol: 1e-9,
            rtol: 1e-9,
            max_iter: 20,
            omega_update_interval: 0.1,
            initial_omega: std::f64::consts::TAU * 50.0,
            h_mode: HMode::MeasurementRows,
            init: InitialPlan::default(),
        }
    }
}

/// Invalid configuration field.
///
/// This is the result of [`Config::validate`]; the boundary functions that
/// require a valid configuration assert it instead of returning it, so callers
/// validate explicitly before constructing or reconfiguring a circuit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// The Newton absolute tolerance is negative or not finite.
    Atol,
    /// The Newton relative tolerance is negative or not finite.
    Rtol,
    /// The Newton iteration limit is zero.
    MaxIter,
    /// The reference-frequency update interval is not finite or not positive.
    OmegaUpdateInterval,
    /// The initial reference angular frequency is not finite.
    InitialOmega,
}

impl ConfigError {
    /// Name of the offending field.
    pub fn field(self) -> &'static str {
        match self {
            ConfigError::Atol => "atol",
            ConfigError::Rtol => "rtol",
            ConfigError::MaxIter => "max_iter",
            ConfigError::OmegaUpdateInterval => "omega_update_interval",
            ConfigError::InitialOmega => "initial_omega",
        }
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid configuration field `{}`", self.field())
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Validates the configuration; returns the first invalid field.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.atol.is_finite() || self.atol < 0.0 {
            return Err(ConfigError::Atol);
        }
        if !self.rtol.is_finite() || self.rtol < 0.0 {
            return Err(ConfigError::Rtol);
        }
        if self.max_iter == 0 {
            return Err(ConfigError::MaxIter);
        }
        if !self.omega_update_interval.is_finite() || self.omega_update_interval <= 0.0 {
            return Err(ConfigError::OmegaUpdateInterval);
        }
        if !self.initial_omega.is_finite() {
            return Err(ConfigError::InitialOmega);
        }
        Ok(())
    }
}

/// Convenience: interface value of a complex initial value as two entries.
pub fn complex_value(value: Complex64) -> [f64; 2] {
    [value.re, value.im]
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError};

    #[test]
    fn default_config_is_valid() {
        assert_eq!(Config::default().validate(), Ok(()));
    }

    #[test]
    fn non_finite_tolerances_are_rejected() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            let config = Config {
                atol: value,
                ..Config::default()
            };
            assert_eq!(config.validate(), Err(ConfigError::Atol));
            let config = Config {
                rtol: value,
                ..Config::default()
            };
            assert_eq!(config.validate(), Err(ConfigError::Rtol));
        }
    }

    #[test]
    fn degenerate_limits_are_rejected() {
        let config = Config {
            max_iter: 0,
            ..Config::default()
        };
        assert_eq!(config.validate(), Err(ConfigError::MaxIter));
        let config = Config {
            omega_update_interval: 0.0,
            ..Config::default()
        };
        assert_eq!(config.validate(), Err(ConfigError::OmegaUpdateInterval));
        let config = Config {
            initial_omega: f64::NAN,
            ..Config::default()
        };
        assert_eq!(config.validate(), Err(ConfigError::InitialOmega));
    }
}
