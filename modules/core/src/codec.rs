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

use crate::model::{ElementData, Generator, Lcc, MutualNetwork, Vsc};
use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error};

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

// ---------------------------------------------------------------------------
// Small enums
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Terminals
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Matrices
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Run state
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
    use crate::field::Complex64;
    use crate::linalg::Mat;
    use crate::model::{Channel, Element, ElementData, Generator, Lcc, Netlist, Node, Vsc};
    use crate::run::State;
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
