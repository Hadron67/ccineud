//! Byte codecs for the core data types using the state-machine protocol.
//!
//! The [`Encode`] and [`Decode`] protocol traits, their error type and the
//! binary backend live in `ccineud_codec`. This module implements the traits
//! for the core's own types; `ccineud-util` cannot depend on `ccineud-core`,
//! so the impls necessarily stay on this side of the dependency edge.
//!
//! There is no blob envelope here: versioning, digests and cross-checks between
//! a configuration, a netlist and a state belong to the upper layer that
//! composes these codecs.
//!
//! # Coverage
//!
//! The module encodes the simulation value types (`Scheme`, `Channel`, `HMode`,
//! source forms and matrices), the initial-value plan, [`Config`], every
//! built-in [`ElementData`] variant, [`Node`], [`Element`], [`Netlist`] and the
//! run [`State`]. The encoding is little-endian and length-prefixed; the layout
//! is an implementation detail, not a stable file format, so a reader and a
//! writer of the same crate version are assumed.
//!
//! A netlist containing [`ElementData::Dynamic`] cannot be encoded as data: a
//! trait object has no wire representation, so encoding returns an error with
//! [`ccineud_codec::ErrorKind::Unsupported`]. An upper layer that wants to save
//! such a circuit must persist `(factory id, parameter blob)` and rebuild the
//! object itself. [`State`] holds only the progress (solutions, `u`, `phi`,
//! `omega`, countdown); measurements, `z`, output columns and the compiled/
//! numeric products are derived and deliberately not saved. The state carries
//! no netlist or layout fingerprint, so a decoded state can only be checked
//! against the layout it is installed into (see
//! [`Circuit::from_netlist_and_state`](crate::world::Circuit::from_netlist_and_state)).
//! Cross-object integrity is the envelope's job.

use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
use crate::field::Complex64;
use crate::linalg::Mat;
use crate::model::{
    Channel, Element, ElementData, ElementTerminal, Generator, Lcc, MutualNetwork, Netlist, Node,
    SourceForm, Vsc,
};
use crate::run::State;
use crate::scheme::Scheme;
use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error};
use ccineud_util::id::Id;
use ccineud_util::set::Set;
use ccineud_util::slab::{Entry, Slab};

fn encode_field<T, C, E>(
    encoder: &mut E,
    name: &str,
    value: &T,
    ctx: &mut C,
) -> Result<(), Error<E::Source>>
where
    T: Encode<C> + ?Sized,
    C: ?Sized,
    E: Encoder,
{
    encoder.field(name)?;
    value.encode(encoder, ctx)
}

fn decode_field<T, C, D>(decoder: &mut D, name: &str, ctx: &mut C) -> Result<T, Error<D::Source>>
where
    T: Decode<C>,
    C: ?Sized,
    D: Decoder,
{
    if !decoder.field(name)? {
        return Err(Error::invalid(format!("missing field `{name}`")));
    }
    decoder.decode::<T, C>(ctx)
}

fn encode_option<T, C, E>(
    value: Option<&T>,
    encoder: &mut E,
    ctx: &mut C,
) -> Result<(), Error<E::Source>>
where
    T: Encode<C>,
    C: ?Sized,
    E: Encoder,
{
    encoder.begin_enum("Option")?;
    match value {
        None => encoder.variant(0, "none")?,
        Some(value) => {
            encoder.variant(1, "some")?;
            value.encode(encoder, ctx)?;
        }
    }
    encoder.end_enum()
}

// ---------------------------------------------------------------------------
// Small enums
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for Scheme {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("Scheme")?;
        let (index, name) = match self {
            Scheme::Trapezoidal => (0, "trapezoidal"),
            Scheme::ImplicitEuler => (1, "implicit_euler"),
        };
        encoder.variant(index, name)?;
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for Scheme {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("Scheme")?;
        let value = if decoder.variant("trapezoidal")?.is_some() {
            Some(Scheme::Trapezoidal)
        } else if decoder.variant("implicit_euler")?.is_some() {
            Some(Scheme::ImplicitEuler)
        } else {
            None
        };
        decoder.end_enum()?;
        value.ok_or_else(|| Error::invalid("unknown Scheme variant"))
    }
}

impl<C: ?Sized> Encode<C> for Channel {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("Channel")?;
        let (index, name) = match self {
            Channel::Dc => (0, "dc"),
            Channel::Ac => (1, "ac"),
        };
        encoder.variant(index, name)?;
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for Channel {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("Channel")?;
        let value = if decoder.variant("dc")?.is_some() {
            Some(Channel::Dc)
        } else if decoder.variant("ac")?.is_some() {
            Some(Channel::Ac)
        } else {
            None
        };
        decoder.end_enum()?;
        value.ok_or_else(|| Error::invalid("unknown Channel variant"))
    }
}

impl<C: ?Sized> Encode<C> for HMode {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("HMode")?;
        let (index, name) = match self {
            HMode::MeasurementRows => (0, "measurement_rows"),
            HMode::Full => (1, "full"),
        };
        encoder.variant(index, name)?;
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for HMode {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("HMode")?;
        let value = if decoder.variant("measurement_rows")?.is_some() {
            Some(HMode::MeasurementRows)
        } else if decoder.variant("full")?.is_some() {
            Some(HMode::Full)
        } else {
            None
        };
        decoder.end_enum()?;
        value.ok_or_else(|| Error::invalid("unknown HMode variant"))
    }
}

// ---------------------------------------------------------------------------
// Terminals
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for ElementTerminal {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("ElementTerminal")?;
        encode_field(encoder, "element_id", &self.element_id, ctx)?;
        encode_field(encoder, "terminal_id", &self.terminal_id, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for ElementTerminal {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("ElementTerminal")?;
        let element_id = decode_field(decoder, "element_id", ctx)?;
        let terminal_id = decode_field(decoder, "terminal_id", ctx)?;
        decoder.end_struct()?;
        Ok(ElementTerminal::new(element_id, terminal_id))
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for InitTarget {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("InitTarget")?;
        match self {
            InitTarget::Node(node) => {
                encoder.variant(0, "node")?;
                node.encode(encoder, ctx)?;
            }
            InitTarget::Element(element) => {
                encoder.variant(1, "element")?;
                element.encode(encoder, ctx)?;
            }
        }
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for InitTarget {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("InitTarget")?;
        if decoder.variant("node")?.is_some() {
            let node = decoder.decode::<Id<Node>, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(InitTarget::Node(node));
        }
        if decoder.variant("element")?.is_some() {
            let element = decoder.decode::<Id<Element>, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(InitTarget::Element(element));
        }
        decoder.end_enum()?;
        Err(Error::invalid("unknown InitTarget variant"))
    }
}

impl<C: ?Sized> Encode<C> for Segment {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("Segment")?;
        let (index, name) = match self {
            Segment::NodeVoltage => (0, "node_voltage"),
            Segment::GroupCurrent => (1, "group_current"),
            Segment::ExtraUnknown => (2, "extra_unknown"),
            Segment::InterfaceUnknown => (3, "interface_unknown"),
        };
        encoder.variant(index, name)?;
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for Segment {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("Segment")?;
        let value = if decoder.variant("node_voltage")?.is_some() {
            Some(Segment::NodeVoltage)
        } else if decoder.variant("group_current")?.is_some() {
            Some(Segment::GroupCurrent)
        } else if decoder.variant("extra_unknown")?.is_some() {
            Some(Segment::ExtraUnknown)
        } else if decoder.variant("interface_unknown")?.is_some() {
            Some(Segment::InterfaceUnknown)
        } else {
            None
        };
        decoder.end_enum()?;
        value.ok_or_else(|| Error::invalid("unknown Segment variant"))
    }
}

impl<C: ?Sized> Encode<C> for InitialValue {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("InitialValue")?;
        encode_field(encoder, "channel", &self.channel, ctx)?;
        encode_field(encoder, "target", &self.target, ctx)?;
        encode_field(encoder, "segment", &self.segment, ctx)?;
        encode_field(encoder, "index", &self.index, ctx)?;
        encode_field(encoder, "value", &self.value, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for InitialValue {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("InitialValue")?;
        let channel = decode_field(decoder, "channel", ctx)?;
        let target = decode_field(decoder, "target", ctx)?;
        let segment = decode_field(decoder, "segment", ctx)?;
        let index = decode_field(decoder, "index", ctx)?;
        let value = decode_field(decoder, "value", ctx)?;
        decoder.end_struct()?;
        Ok(InitialValue {
            channel,
            target,
            segment,
            index,
            value,
        })
    }
}

impl<C: ?Sized> Encode<C> for InitialPlan {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("InitialPlan")?;
        encode_field(encoder, "channels", &self.channels, ctx)?;
        encode_field(encoder, "values", &self.values, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for InitialPlan {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("InitialPlan")?;
        let channels = decode_field::<[bool; 2], C, D>(decoder, "channels", ctx)?;
        let values = decode_field(decoder, "values", ctx)?;
        decoder.end_struct()?;
        Ok(InitialPlan { channels, values })
    }
}

impl<C: ?Sized> Encode<C> for Config {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Config")?;
        encode_field(encoder, "atol", &self.atol, ctx)?;
        encode_field(encoder, "rtol", &self.rtol, ctx)?;
        encode_field(encoder, "max_iter", &self.max_iter, ctx)?;
        encode_field(
            encoder,
            "omega_update_interval",
            &self.omega_update_interval,
            ctx,
        )?;
        encode_field(encoder, "initial_omega", &self.initial_omega, ctx)?;
        encode_field(encoder, "h_mode", &self.h_mode, ctx)?;
        encode_field(encoder, "init", &self.init, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Config {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Config")?;
        let atol = decode_field(decoder, "atol", ctx)?;
        let rtol = decode_field(decoder, "rtol", ctx)?;
        let max_iter = decode_field(decoder, "max_iter", ctx)?;
        let omega_update_interval = decode_field(decoder, "omega_update_interval", ctx)?;
        let initial_omega = decode_field(decoder, "initial_omega", ctx)?;
        let h_mode = decode_field(decoder, "h_mode", ctx)?;
        let init = decode_field(decoder, "init", ctx)?;
        decoder.end_struct()?;
        Ok(Config {
            atol,
            rtol,
            max_iter,
            omega_update_interval,
            initial_omega,
            h_mode,
            init,
        })
    }
}

// ---------------------------------------------------------------------------
// Matrices
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for Mat {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Mat")?;
        encode_field(encoder, "rows", &self.rows, ctx)?;
        encode_field(encoder, "cols", &self.cols, ctx)?;
        encode_field(encoder, "data", &self.data, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Mat {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Mat")?;
        let rows = decode_field(decoder, "rows", ctx)?;
        let cols = decode_field(decoder, "cols", ctx)?;
        let data = decode_field(decoder, "data", ctx)?;
        decoder.end_struct()?;
        Mat::try_new(rows, cols, data)
            .ok_or_else(|| Error::invalid("matrix dimensions do not match its data"))
    }
}

impl<C: ?Sized> Encode<C> for Complex64 {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Complex64")?;
        encode_field(encoder, "re", &self.re, ctx)?;
        encode_field(encoder, "im", &self.im, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Complex64 {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Complex64")?;
        let re = decode_field(decoder, "re", ctx)?;
        let im = decode_field(decoder, "im", ctx)?;
        decoder.end_struct()?;
        Ok(Complex64::new(re, im))
    }
}

impl<C: ?Sized> Encode<C> for SourceForm {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("SourceForm")?;
        let (index, name) = match self {
            SourceForm::Voltage => (0, "voltage"),
            SourceForm::Current => (1, "current"),
        };
        encoder.variant(index, name)?;
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for SourceForm {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("SourceForm")?;
        let value = if decoder.variant("voltage")?.is_some() {
            Some(SourceForm::Voltage)
        } else if decoder.variant("current")?.is_some() {
            Some(SourceForm::Current)
        } else {
            None
        };
        decoder.end_enum()?;
        value.ok_or_else(|| Error::invalid("unknown SourceForm variant"))
    }
}

// ---------------------------------------------------------------------------
// Elements and netlist
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for MutualNetwork {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("MutualNetwork")?;
        encode_field(encoder, "r", self.r(), ctx)?;
        encode_field(encoder, "l0", &self.l0(), ctx)?;
        encode_field(encoder, "l0m", self.l0m(), ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for MutualNetwork {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("MutualNetwork")?;
        let r = decode_field(decoder, "r", ctx)?;
        let l0 = decode_field(decoder, "l0", ctx)?;
        let l0m = decode_field(decoder, "l0m", ctx)?;
        decoder.end_struct()?;
        Ok(MutualNetwork::new(r, l0, l0m))
    }
}

impl<C: ?Sized> Encode<C> for Generator {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Generator")?;
        encode_field(encoder, "n", &self.n, ctx)?;
        encode_field(encoder, "flux", &self.flux, ctx)?;
        encode_field(encoder, "p", &self.p, ctx)?;
        encode_field(encoder, "j", &self.j, ctx)?;
        encode_field(encoder, "d", &self.d, ctx)?;
        encode_field(encoder, "k_g", &self.k_g, ctx)?;
        encode_field(encoder, "p_m", &self.p_m, ctx)?;
        encode_field(encoder, "t_max", &self.t_max, ctx)?;
        encode_field(encoder, "omega_ref", &self.omega_ref, ctx)?;
        encode_field(encoder, "freq_weight", &self.freq_weight, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Generator {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Generator")?;
        let n = decode_field(decoder, "n", ctx)?;
        let flux = decode_field(decoder, "flux", ctx)?;
        let p = decode_field(decoder, "p", ctx)?;
        let j = decode_field(decoder, "j", ctx)?;
        let d = decode_field(decoder, "d", ctx)?;
        let k_g = decode_field(decoder, "k_g", ctx)?;
        let p_m = decode_field(decoder, "p_m", ctx)?;
        let t_max = decode_field(decoder, "t_max", ctx)?;
        let omega_ref = decode_field(decoder, "omega_ref", ctx)?;
        let freq_weight = decode_field(decoder, "freq_weight", ctx)?;
        decoder.end_struct()?;
        Ok(Generator {
            n,
            flux,
            p,
            j,
            d,
            k_g,
            p_m,
            t_max,
            omega_ref,
            freq_weight,
        })
    }
}

impl<C: ?Sized> Encode<C> for Vsc {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Vsc")?;
        encode_field(encoder, "n", &self.n, ctx)?;
        encode_field(encoder, "beta", &self.beta, ctx)?;
        encode_field(encoder, "k_i", &self.k_i, ctx)?;
        encode_field(encoder, "tau_i", &self.tau_i, ctx)?;
        encode_field(encoder, "p_max", &self.p_max, ctx)?;
        encode_field(encoder, "i_max", &self.i_max, ctx)?;
        encode_field(encoder, "p_loss", &self.p_loss, ctx)?;
        encode_field(encoder, "u_dc_ref", &self.u_dc_ref, ctx)?;
        encode_field(encoder, "q_ref", &self.q_ref, ctx)?;
        encode_field(encoder, "k_aw", &self.k_aw, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Vsc {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Vsc")?;
        let n = decode_field(decoder, "n", ctx)?;
        let beta = decode_field(decoder, "beta", ctx)?;
        let k_i = decode_field(decoder, "k_i", ctx)?;
        let tau_i = decode_field(decoder, "tau_i", ctx)?;
        let p_max = decode_field(decoder, "p_max", ctx)?;
        let i_max = decode_field(decoder, "i_max", ctx)?;
        let p_loss = decode_field(decoder, "p_loss", ctx)?;
        let u_dc_ref = decode_field(decoder, "u_dc_ref", ctx)?;
        let q_ref = decode_field(decoder, "q_ref", ctx)?;
        let k_aw = decode_field(decoder, "k_aw", ctx)?;
        decoder.end_struct()?;
        Ok(Vsc {
            n,
            beta,
            k_i,
            tau_i,
            p_max,
            i_max,
            p_loss,
            u_dc_ref,
            q_ref,
            k_aw,
        })
    }
}

impl<C: ?Sized> Encode<C> for Lcc {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Lcc")?;
        encode_field(encoder, "n", &self.n, ctx)?;
        encode_field(encoder, "n_bridges", &self.n_bridges, ctx)?;
        encode_field(encoder, "alpha_min", &self.alpha_min, ctx)?;
        encode_field(encoder, "alpha_max", &self.alpha_max, ctx)?;
        encode_field(encoder, "i_max", &self.i_max, ctx)?;
        encode_field(encoder, "p_loss", &self.p_loss, ctx)?;
        encode_field(encoder, "gamma_ref", &self.gamma_ref, ctx)?;
        encode_field(encoder, "i_d_ref", &self.i_d_ref, ctx)?;
        encode_field(encoder, "k_r", &self.k_r, ctx)?;
        encode_field(encoder, "beta_r", &self.beta_r, ctx)?;
        encode_field(encoder, "k_aw", &self.k_aw, ctx)?;
        encode_field(encoder, "inverter", &self.inverter, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Lcc {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Lcc")?;
        let n = decode_field(decoder, "n", ctx)?;
        let n_bridges = decode_field(decoder, "n_bridges", ctx)?;
        let alpha_min = decode_field(decoder, "alpha_min", ctx)?;
        let alpha_max = decode_field(decoder, "alpha_max", ctx)?;
        let i_max = decode_field(decoder, "i_max", ctx)?;
        let p_loss = decode_field(decoder, "p_loss", ctx)?;
        let gamma_ref = decode_field(decoder, "gamma_ref", ctx)?;
        let i_d_ref = decode_field(decoder, "i_d_ref", ctx)?;
        let k_r = decode_field(decoder, "k_r", ctx)?;
        let beta_r = decode_field(decoder, "beta_r", ctx)?;
        let k_aw = decode_field(decoder, "k_aw", ctx)?;
        let inverter = decode_field(decoder, "inverter", ctx)?;
        decoder.end_struct()?;
        Ok(Lcc {
            n,
            n_bridges,
            alpha_min,
            alpha_max,
            i_max,
            p_loss,
            gamma_ref,
            i_d_ref,
            k_r,
            beta_r,
            k_aw,
            inverter,
        })
    }
}

impl<C: ?Sized> Encode<C> for ElementData {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        if matches!(self, ElementData::Dynamic(_)) {
            return Err(Error::unsupported("dynamic elements cannot be encoded"));
        }
        encoder.begin_enum("ElementData")?;
        match self {
            ElementData::Resistor { r } => {
                encoder.variant(0, "resistor")?;
                encoder.begin_struct("Resistor")?;
                encode_field(encoder, "r", r, ctx)?;
                encoder.end_struct()?;
            }
            ElementData::Capacitor { c } => {
                encoder.variant(1, "capacitor")?;
                encoder.begin_struct("Capacitor")?;
                encode_field(encoder, "c", c, ctx)?;
                encoder.end_struct()?;
            }
            ElementData::ResistorNetwork { r } => {
                encoder.variant(2, "resistor_network")?;
                encoder.begin_struct("ResistorNetwork")?;
                encode_field(encoder, "r", r, ctx)?;
                encoder.end_struct()?;
            }
            ElementData::CapacitorNetwork { c } => {
                encoder.variant(3, "capacitor_network")?;
                encoder.begin_struct("CapacitorNetwork")?;
                encode_field(encoder, "c", c, ctx)?;
                encoder.end_struct()?;
            }
            ElementData::MutualNetwork(network) => {
                encoder.variant(4, "mutual_network")?;
                network.encode(encoder, ctx)?;
            }
            ElementData::Source { form, dc } => {
                encoder.variant(5, "source")?;
                encoder.begin_struct("Source")?;
                encode_field(encoder, "form", form, ctx)?;
                encode_field(encoder, "dc", dc, ctx)?;
                encoder.end_struct()?;
            }
            ElementData::Generator(generator) => {
                encoder.variant(6, "generator")?;
                generator.encode(encoder, ctx)?;
            }
            ElementData::Vsc(vsc) => {
                encoder.variant(7, "vsc")?;
                vsc.encode(encoder, ctx)?;
            }
            ElementData::Lcc(lcc) => {
                encoder.variant(8, "lcc")?;
                lcc.encode(encoder, ctx)?;
            }
            ElementData::Dynamic(_) => {
                return Err(Error::unsupported("dynamic elements cannot be encoded"));
            }
        }
        encoder.end_enum()
    }
}

impl<C: ?Sized> Decode<C> for ElementData {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("ElementData")?;
        if decoder.variant("resistor")?.is_some() {
            decoder.begin_struct("Resistor")?;
            let r = decode_field(decoder, "r", ctx)?;
            decoder.end_struct()?;
            decoder.end_enum()?;
            return Ok(ElementData::Resistor { r });
        }
        if decoder.variant("capacitor")?.is_some() {
            decoder.begin_struct("Capacitor")?;
            let c = decode_field(decoder, "c", ctx)?;
            decoder.end_struct()?;
            decoder.end_enum()?;
            return Ok(ElementData::Capacitor { c });
        }
        if decoder.variant("resistor_network")?.is_some() {
            decoder.begin_struct("ResistorNetwork")?;
            let r = decode_field(decoder, "r", ctx)?;
            decoder.end_struct()?;
            decoder.end_enum()?;
            return Ok(ElementData::ResistorNetwork { r });
        }
        if decoder.variant("capacitor_network")?.is_some() {
            decoder.begin_struct("CapacitorNetwork")?;
            let c = decode_field(decoder, "c", ctx)?;
            decoder.end_struct()?;
            decoder.end_enum()?;
            return Ok(ElementData::CapacitorNetwork { c });
        }
        if decoder.variant("mutual_network")?.is_some() {
            let network = decoder.decode::<MutualNetwork, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(ElementData::MutualNetwork(network));
        }
        if decoder.variant("source")?.is_some() {
            decoder.begin_struct("Source")?;
            let form = decode_field(decoder, "form", ctx)?;
            let dc = decode_field(decoder, "dc", ctx)?;
            decoder.end_struct()?;
            decoder.end_enum()?;
            return Ok(ElementData::Source { form, dc });
        }
        if decoder.variant("generator")?.is_some() {
            let generator = decoder.decode::<Generator, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(ElementData::Generator(generator));
        }
        if decoder.variant("vsc")?.is_some() {
            let vsc = decoder.decode::<Vsc, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(ElementData::Vsc(vsc));
        }
        if decoder.variant("lcc")?.is_some() {
            let lcc = decoder.decode::<Lcc, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(ElementData::Lcc(lcc));
        }
        decoder.end_enum()?;
        Err(Error::invalid("unknown ElementData variant"))
    }
}

impl<C: ?Sized> Encode<C> for Node {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Node")?;
        encode_field(encoder, "terminals", &self.terminals, ctx)?;
        encode_field(
            encoder,
            "is_prefered_reference",
            &self.is_prefered_reference,
            ctx,
        )?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Node {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Node")?;
        let terminals: Set<ElementTerminal> = decode_field(decoder, "terminals", ctx)?;
        let is_prefered_reference = decode_field(decoder, "is_prefered_reference", ctx)?;
        decoder.end_struct()?;
        Ok(Node {
            terminals,
            is_prefered_reference,
        })
    }
}

impl<C: ?Sized> Encode<C> for Element {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Element")?;
        encode_field(encoder, "terminals", &self.terminals, ctx)?;
        encode_field(encoder, "data", &self.data, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Element {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Element")?;
        let terminals: Vec<Option<Id<Node>>> = decode_field(decoder, "terminals", ctx)?;
        let data = decode_field(decoder, "data", ctx)?;
        decoder.end_struct()?;
        Ok(Element { terminals, data })
    }
}

impl<C: ?Sized> Encode<C> for Netlist {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("Netlist")?;
        encoder.field("nodes")?;
        encoder.begin_seq(self.nodes.capacity())?;
        for index in 0..self.nodes.capacity() {
            let slot = match self.nodes.entry(index as u32) {
                Some(Entry::Occupied { value }) => Some(value),
                _ => None,
            };
            encode_option(slot, encoder, ctx)?;
        }
        encoder.end_seq()?;
        encoder.field("elements")?;
        encoder.begin_seq(self.elements.capacity())?;
        for index in 0..self.elements.capacity() {
            let slot = match self.elements.entry(index as u32) {
                Some(Entry::Occupied { value }) => Some(value),
                _ => None,
            };
            encode_option(slot, encoder, ctx)?;
        }
        encoder.end_seq()?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for Netlist {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("Netlist")?;
        let nodes = decode_field::<Vec<Option<Node>>, C, D>(decoder, "nodes", ctx)?;
        let elements = decode_field::<Vec<Option<Element>>, C, D>(decoder, "elements", ctx)?;
        decoder.end_struct()?;
        let nodes: Vec<Entry<Node>> = nodes
            .into_iter()
            .map(|slot| match slot {
                Some(value) => Entry::Occupied { value },
                None => Entry::Vacant { next: None },
            })
            .collect();
        let elements: Vec<Entry<Element>> = elements
            .into_iter()
            .map(|slot| match slot {
                Some(value) => Entry::Occupied { value },
                None => Entry::Vacant { next: None },
            })
            .collect();
        Ok(Netlist {
            nodes: Slab::from_entries(nodes),
            elements: Slab::from_entries(elements),
        })
    }
}

// ---------------------------------------------------------------------------
// Run state
// ---------------------------------------------------------------------------

impl<C: ?Sized> Encode<C> for State {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_struct("State")?;
        encode_field(encoder, "x_dc", &self.x_dc, ctx)?;
        encode_field(encoder, "x_ac", &self.x_ac, ctx)?;
        encode_field(encoder, "u", &self.u, ctx)?;
        encode_field(encoder, "phi", &self.phi, ctx)?;
        encode_field(encoder, "omega", &self.omega, ctx)?;
        encode_field(encoder, "omega_update_in", &self.omega_update_in, ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for State {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_struct("State")?;
        let x_dc = decode_field(decoder, "x_dc", ctx)?;
        let x_ac = decode_field(decoder, "x_ac", ctx)?;
        let u = decode_field(decoder, "u", ctx)?;
        let phi = decode_field(decoder, "phi", ctx)?;
        let omega = decode_field(decoder, "omega", ctx)?;
        let omega_update_in = decode_field(decoder, "omega_update_in", ctx)?;
        decoder.end_struct()?;
        Ok(State {
            x_dc,
            x_ac,
            u,
            phi,
            omega,
            omega_update_in,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Channel, Complex64, Config, ElementData, Generator, HMode, InitTarget, InitialPlan,
        InitialValue, Lcc, Mat, Netlist, Segment, State, Vsc,
    };
    use crate::model::{Element, Node};
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_codec::ErrorKind;
    use ccineud_util::id::Id;

    fn sample_config() -> Config {
        Config {
            atol: 1e-10,
            rtol: 1e-9,
            max_iter: 40,
            omega_update_interval: 0.05,
            initial_omega: 1.0,
            h_mode: HMode::Full,
            init: InitialPlan {
                channels: [true, false],
                values: vec![
                    InitialValue {
                        channel: Some(Channel::Dc),
                        target: InitTarget::Node(Id::<Node>::new(2)),
                        segment: Segment::NodeVoltage,
                        index: 0,
                        value: 1.0,
                    },
                    InitialValue {
                        channel: None,
                        target: InitTarget::Element(Id::<Element>::new(1)),
                        segment: Segment::InterfaceUnknown,
                        index: 1,
                        value: 2.0,
                    },
                ],
            },
        }
    }

    fn sample_netlist() -> Netlist {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(1.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor_network(
            Mat::from_rows(&[&[1.0, 0.5], &[0.5, 2.0]]).unwrap(),
        ));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, b);
        netlist.connect(resistor, 2, g);
        let capacitor = netlist.add_element(ElementData::capacitor_network(
            Mat::from_rows(&[&[1.0]]).unwrap(),
        ));
        netlist.connect(capacitor, 0, b);
        netlist.connect(capacitor, 1, g);
        let mutual = netlist.add_element(ElementData::mutual_network(
            vec![0.1],
            1.0,
            Mat::from_rows(&[&[1.0]]).unwrap(),
        ));
        netlist.connect(mutual, 0, b);
        netlist.connect(mutual, 1, g);
        let current = netlist.add_element(ElementData::current_source(Some(2.0)));
        netlist.connect(current, 0, a);
        netlist.connect(current, 1, g);
        let generator = netlist.add_element(ElementData::generator(Generator {
            n: 1,
            flux: 1.0,
            p: 1,
            j: 1.0,
            d: 0.0,
            k_g: 0.0,
            p_m: 0.0,
            t_max: 1.0,
            omega_ref: 1.0,
            freq_weight: 1.0,
        }));
        netlist.connect(generator, 0, a);
        netlist.connect(generator, 1, g);
        let vsc = netlist.add_element(ElementData::vsc(Vsc {
            n: 1,
            beta: 1.0,
            k_i: 2.0,
            tau_i: 0.01,
            p_max: 10.0,
            i_max: 10.0,
            p_loss: 0.1,
            u_dc_ref: 1.0,
            q_ref: 0.2,
            k_aw: 0.3,
        }));
        netlist.connect(vsc, 0, a);
        netlist.connect(vsc, 1, g);
        netlist.connect(vsc, 2, b);
        netlist.connect(vsc, 3, g);
        let lcc = netlist.add_element(ElementData::lcc(Lcc {
            n: 1,
            n_bridges: 1,
            alpha_min: 0.1,
            alpha_max: 1.0,
            i_max: 10.0,
            p_loss: 0.1,
            gamma_ref: 0.2,
            i_d_ref: 0.3,
            k_r: 0.4,
            beta_r: 0.5,
            k_aw: 0.6,
            inverter: false,
        }));
        netlist.connect(lcc, 0, a);
        netlist.connect(lcc, 1, g);
        netlist.connect(lcc, 2, b);
        netlist.connect(lcc, 3, g);
        // Leave a hole so the slab layout is exercised.
        let hole = netlist.add_element(ElementData::resistor(1.0));
        netlist.remove_element(hole);
        netlist
    }

    fn sample_state() -> State {
        State {
            x_dc: vec![1.0, 2.0, 3.0],
            x_ac: vec![Complex64::new(1.0, 2.0)],
            u: vec![0.5],
            phi: 0.25,
            omega: 2.0,
            omega_update_in: 0.03,
        }
    }

    fn assert_state_eq(left: &State, right: &State) {
        assert_eq!(left.phi.to_bits(), right.phi.to_bits());
        assert_eq!(left.omega.to_bits(), right.omega.to_bits());
        assert_eq!(
            left.omega_update_in.to_bits(),
            right.omega_update_in.to_bits()
        );
        assert_eq!(left.x_dc, right.x_dc);
        assert_eq!(left.x_ac, right.x_ac);
        assert_eq!(left.u, right.u);
    }

    #[test]
    fn config_round_trips_in_stored_order() {
        let config = sample_config();
        let bytes = config.to_bytes().unwrap();
        let decoded = Config::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, config);
    }

    #[test]
    fn netlist_round_trips_all_builtin_variants() {
        let netlist = sample_netlist();
        let bytes = netlist.to_bytes().unwrap();
        let decoded = Netlist::from_bytes(&bytes).unwrap();
        assert_eq!(format!("{decoded:?}"), format!("{netlist:?}"));
        assert_eq!(decoded.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn state_round_trips_the_run_values() {
        let state = sample_state();
        let bytes = state.to_bytes().unwrap();
        let decoded = State::from_bytes(&bytes).unwrap();
        assert_state_eq(&state, &decoded);
    }

    #[test]
    fn dynamic_elements_are_unsupported() {
        struct Dynamic;
        impl crate::model::ElementOp for Dynamic {
            fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
                spec.clear();
            }
            fn compile_plan(
                &self,
                _spec: &crate::model::ElementSpec,
                _ctx: crate::model::PlanCtx<'_>,
                _plan: &mut crate::model::ElementPlan,
            ) {
            }
            fn fill_coefficients(
                &self,
                _ctx: crate::model::StampCtx,
                _plan: &crate::model::ElementPlan,
                _out: &mut crate::model::Coefficients,
            ) {
            }
            fn sources<'a>(&self, _ctx: crate::model::SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
                (&[], &crate::model::ctx::EMPTY_MAT)
            }
            fn residual<'a>(
                &self,
                _ctx: crate::model::ResidualCtx<'a>,
            ) -> (&'a [f64], &'a Mat, &'a Mat) {
                (
                    &[],
                    &crate::model::ctx::EMPTY_MAT,
                    &crate::model::ctx::EMPTY_MAT,
                )
            }
            fn outputs<'a>(&self, _ctx: crate::model::OutputCtx<'a>) -> &'a [f64] {
                &[]
            }
            fn clone_box(&self) -> Box<dyn crate::model::ElementOp> {
                Box::new(Dynamic)
            }
        }
        let data = ElementData::dynamic(Box::new(Dynamic));
        let error = data
            .to_bytes()
            .expect_err("dynamic encodings are unsupported");
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }

    #[test]
    fn truncated_input_is_rejected() {
        let bytes = sample_config().to_bytes().unwrap();
        let error = Config::from_bytes(&bytes[..bytes.len() - 1]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Backend);
    }

    #[test]
    fn illegal_enum_tags_are_rejected() {
        let error = crate::scheme::Scheme::from_bytes(&[2]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Invalid);
        let error = ElementData::from_bytes(&[9]).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::Invalid);
        let error = ElementData::from_bytes(&[255]).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::Invalid);
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = sample_config().to_bytes().unwrap();
        bytes.push(0);
        let error = Config::from_bytes(&bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Invalid);
    }
}
