//! Little-endian byte codecs for the core data types.
//!
//! The [`Encode`] and [`Decode`] traits, the error type and the primitive /
//! container implementations live in [`ccineud_util::io`]. This module only
//! implements them for the core's own types; `ccineud-util` cannot depend on
//! `ccineud-core`, so the impls necessarily stay on this side of the
//! dependency edge.
//!
//! There is no blob envelope here: versioning, digests and cross-checks between
//! a configuration, a netlist and a state belong to the upper layer that
//! composes these codecs.

use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
use crate::diag::{Code, Diagnostic, Severity};
use crate::field::Complex64;
use crate::ids::{ElementId, ElementTerminal, NodeId, Set};
use ccineud_util::slab::{Entry, Slab};
use crate::linalg::Mat;
use crate::model::{
    Channel, Element, ElementData, Generator, Lcc, MutualNetwork, Netlist, Node, SourceForm, Vsc,
    Waveform,
};
use crate::run::State;
use crate::scheme::Scheme;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

impl<E> From<CodecError<E>> for Code {
    fn from(error: CodecError<E>) -> Code {
        match error {
            CodecError::Io(_) | CodecError::Malformed => Code::MalformedState,
            CodecError::Unsupported => Code::StateEncodingUnsupported,
        }
    }
}

fn encode_len<W: Write + ?Sized>(len: usize, sink: &mut W) -> Result<(), CodecError<W::Err>> {
    let len = u32::try_from(len).map_err(|_| CodecError::Unsupported)?;
    len.encode(sink)
}

// ---------------------------------------------------------------------------
// Diagnostics and small enums
// ---------------------------------------------------------------------------

impl Encode for Severity {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        (*self as u8).encode(sink)
    }
}

impl Decode for Severity {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Severity::Error),
            1 => Ok(Severity::Warning),
            2 => Ok(Severity::Info),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Code {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.as_u16().encode(sink)
    }
}

impl Decode for Code {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let value = u16::decode(source)?;
        Code::from_u16(value).ok_or(CodecError::Malformed)
    }
}

impl Encode for Diagnostic {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.severity.encode(sink)?;
        self.code.encode(sink)?;
        self.nodes.encode(sink)?;
        self.elements.encode(sink)?;
        self.message.encode(sink)
    }
}

impl Decode for Diagnostic {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Diagnostic {
            severity: Severity::decode(source)?,
            code: Code::decode(source)?,
            nodes: Vec::<NodeId>::decode(source)?,
            elements: Vec::<ElementId>::decode(source)?,
            message: String::decode(source)?,
        })
    }
}

impl Encode for Scheme {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        (*self as u8).encode(sink)
    }
}

impl Decode for Scheme {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Scheme::Trapezoidal),
            1 => Ok(Scheme::ImplicitEuler),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Channel {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        (*self as u8).encode(sink)
    }
}

impl Decode for Channel {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let value = u8::decode(source)? as usize;
        Channel::from_index(value).ok_or(CodecError::Malformed)
    }
}

impl Encode for HMode {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        (*self as u8).encode(sink)
    }
}

impl Decode for HMode {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(HMode::MeasurementRows),
            1 => Ok(HMode::Full),
            _ => Err(CodecError::Malformed),
        }
    }
}

// ---------------------------------------------------------------------------
// Handles
// ---------------------------------------------------------------------------

impl Encode for NodeId {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.index.encode(sink)
    }
}

impl Decode for NodeId {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(NodeId::new(u32::decode(source)?))
    }
}

impl Encode for ElementId {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.index.encode(sink)
    }
}

impl Decode for ElementId {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ElementId::new(u32::decode(source)?))
    }
}

impl Encode for ElementTerminal {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.element_id.encode(sink)?;
        self.terminal_id.encode(sink)
    }
}

impl Decode for ElementTerminal {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ElementTerminal::new(
            ElementId::decode(source)?,
            u32::decode(source)?,
        ))
    }
}

impl<T: Encode + Ord> Encode for Set<T> {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.as_slice().encode(sink)
    }
}

impl<T: Decode + Ord> Decode for Set<T> {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let items = Vec::<T>::decode(source)?;
        let mut set = Set::new();
        for item in items {
            set.insert(item);
        }
        Ok(set)
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

impl Encode for InitTarget {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        match self {
            InitTarget::Node(node) => {
                0u8.encode(sink)?;
                node.encode(sink)
            }
            InitTarget::Element(element) => {
                1u8.encode(sink)?;
                element.encode(sink)
            }
        }
    }
}

impl Decode for InitTarget {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(InitTarget::Node(NodeId::decode(source)?)),
            1 => Ok(InitTarget::Element(ElementId::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Segment {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let tag = match self {
            Segment::NodeVoltage => 0u8,
            Segment::GroupCurrent => 1,
            Segment::ExtraUnknown => 2,
            Segment::InterfaceUnknown => 3,
        };
        tag.encode(sink)
    }
}

impl Decode for Segment {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Segment::NodeVoltage),
            1 => Ok(Segment::GroupCurrent),
            2 => Ok(Segment::ExtraUnknown),
            3 => Ok(Segment::InterfaceUnknown),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for InitialValue {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.channel.encode(sink)?;
        self.target.encode(sink)?;
        self.segment.encode(sink)?;
        self.index.encode(sink)?;
        self.value.encode(sink)
    }
}

impl Decode for InitialValue {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(InitialValue {
            channel: Option::<Channel>::decode(source)?,
            target: InitTarget::decode(source)?,
            segment: Segment::decode(source)?,
            index: u32::decode(source)?,
            value: f64::decode(source)?,
        })
    }
}

impl Encode for InitialPlan {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.channels[0].encode(sink)?;
        self.channels[1].encode(sink)?;
        self.values.encode(sink)
    }
}

impl Decode for InitialPlan {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(InitialPlan {
            channels: [bool::decode(source)?, bool::decode(source)?],
            values: Vec::<InitialValue>::decode(source)?,
        })
    }
}

impl Encode for Config {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.step_levels.encode(sink)?;
        self.atol.encode(sink)?;
        self.rtol.encode(sink)?;
        self.max_iter.encode(sink)?;
        self.max_attempts.encode(sink)?;
        self.omega_update_interval.encode(sink)?;
        self.omega_ref.encode(sink)?;
        self.h_mode.encode(sink)?;
        self.init.encode(sink)
    }
}

impl Decode for Config {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Config {
            step_levels: Vec::<f64>::decode(source)?,
            atol: f64::decode(source)?,
            rtol: f64::decode(source)?,
            max_iter: u32::decode(source)?,
            max_attempts: u32::decode(source)?,
            omega_update_interval: f64::decode(source)?,
            omega_ref: f64::decode(source)?,
            h_mode: HMode::decode(source)?,
            init: InitialPlan::decode(source)?,
        })
    }
}

// ---------------------------------------------------------------------------
// Matrices and waveforms
// ---------------------------------------------------------------------------

impl Encode for Mat {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.rows.encode(sink)?;
        self.cols.encode(sink)?;
        self.data.encode(sink)
    }
}

impl Decode for Mat {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let rows = u32::decode(source)?;
        let cols = u32::decode(source)?;
        let data = Vec::<f64>::decode(source)?;
        Mat::try_new(rows, cols, data).ok_or(CodecError::Malformed)
    }
}

impl Encode for Complex64 {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.re.encode(sink)?;
        self.im.encode(sink)
    }
}

impl Decode for Complex64 {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Complex64::new(f64::decode(source)?, f64::decode(source)?))
    }
}

const MAX_WAVEFORM_DEPTH: usize = 32;

fn encode_waveform<W: Write + ?Sized>(
    waveform: &Waveform,
    sink: &mut W,
    depth: usize,
) -> Result<(), CodecError<W::Err>> {
    if depth > MAX_WAVEFORM_DEPTH {
        return Err(CodecError::Unsupported);
    }
    match waveform {
        Waveform::Const(value) => {
            0u8.encode(sink)?;
            value.encode(sink)
        }
        Waveform::Sine { amp, freq, phase } => {
            1u8.encode(sink)?;
            amp.encode(sink)?;
            freq.encode(sink)?;
            phase.encode(sink)
        }
        Waveform::Step { t0, before, after } => {
            2u8.encode(sink)?;
            t0.encode(sink)?;
            before.encode(sink)?;
            after.encode(sink)
        }
        Waveform::Pwl(points) => {
            3u8.encode(sink)?;
            encode_len(points.len(), sink)?;
            for (time, value) in points {
                time.encode(sink)?;
                value.encode(sink)?;
            }
            Ok(())
        }
        Waveform::Complex(real, imag) => {
            4u8.encode(sink)?;
            encode_waveform(real, sink, depth + 1)?;
            encode_waveform(imag, sink, depth + 1)
        }
    }
}

fn decode_waveform<R: Read + ?Sized>(
    source: &mut R,
    depth: usize,
) -> Result<Waveform, CodecError<R::Err>> {
    if depth > MAX_WAVEFORM_DEPTH {
        return Err(CodecError::Malformed);
    }
    match u8::decode(source)? {
        0 => Ok(Waveform::Const(f64::decode(source)?)),
        1 => Ok(Waveform::Sine {
            amp: f64::decode(source)?,
            freq: f64::decode(source)?,
            phase: f64::decode(source)?,
        }),
        2 => Ok(Waveform::Step {
            t0: f64::decode(source)?,
            before: f64::decode(source)?,
            after: f64::decode(source)?,
        }),
        3 => {
            let count = u32::decode(source)? as usize;
            let mut points = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                points.push((f64::decode(source)?, f64::decode(source)?));
            }
            Ok(Waveform::Pwl(points))
        }
        4 => Ok(Waveform::Complex(
            Box::new(decode_waveform(source, depth + 1)?),
            Box::new(decode_waveform(source, depth + 1)?),
        )),
        _ => Err(CodecError::Malformed),
    }
}

impl Encode for Waveform {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        encode_waveform(self, sink, 0)
    }
}

impl Decode for Waveform {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        decode_waveform(source, 0)
    }
}

impl Encode for SourceForm {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let tag = match self {
            SourceForm::Voltage => 0u8,
            SourceForm::Current => 1,
        };
        tag.encode(sink)
    }
}

impl Decode for SourceForm {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(SourceForm::Voltage),
            1 => Ok(SourceForm::Current),
            _ => Err(CodecError::Malformed),
        }
    }
}

// ---------------------------------------------------------------------------
// Elements and netlist
// ---------------------------------------------------------------------------

impl Encode for MutualNetwork {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.r().encode(sink)?;
        self.l0().encode(sink)?;
        self.l0m().encode(sink)
    }
}

impl Decode for MutualNetwork {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(MutualNetwork::new(
            Vec::<f64>::decode(source)?,
            f64::decode(source)?,
            Mat::decode(source)?,
        ))
    }
}

impl Encode for Generator {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.n.encode(sink)?;
        self.flux.encode(sink)?;
        self.p.encode(sink)?;
        self.j.encode(sink)?;
        self.d.encode(sink)?;
        self.k_g.encode(sink)?;
        self.p_m.encode(sink)?;
        self.t_max.encode(sink)?;
        self.omega_ref.encode(sink)?;
        self.freq_weight.encode(sink)
    }
}

impl Decode for Generator {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Generator {
            n: u32::decode(source)?,
            flux: f64::decode(source)?,
            p: u32::decode(source)?,
            j: f64::decode(source)?,
            d: f64::decode(source)?,
            k_g: f64::decode(source)?,
            p_m: f64::decode(source)?,
            t_max: f64::decode(source)?,
            omega_ref: f64::decode(source)?,
            freq_weight: f64::decode(source)?,
        })
    }
}

impl Encode for Vsc {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.n.encode(sink)?;
        self.beta.encode(sink)?;
        self.k_i.encode(sink)?;
        self.tau_i.encode(sink)?;
        self.p_max.encode(sink)?;
        self.i_max.encode(sink)?;
        self.p_loss.encode(sink)?;
        self.u_dc_ref.encode(sink)?;
        self.q_ref.encode(sink)?;
        self.k_aw.encode(sink)
    }
}

impl Decode for Vsc {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Vsc {
            n: u32::decode(source)?,
            beta: f64::decode(source)?,
            k_i: f64::decode(source)?,
            tau_i: f64::decode(source)?,
            p_max: f64::decode(source)?,
            i_max: f64::decode(source)?,
            p_loss: f64::decode(source)?,
            u_dc_ref: f64::decode(source)?,
            q_ref: f64::decode(source)?,
            k_aw: f64::decode(source)?,
        })
    }
}

impl Encode for Lcc {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.n.encode(sink)?;
        self.n_bridges.encode(sink)?;
        self.alpha_min.encode(sink)?;
        self.alpha_max.encode(sink)?;
        self.i_max.encode(sink)?;
        self.p_loss.encode(sink)?;
        self.gamma_ref.encode(sink)?;
        self.i_d_ref.encode(sink)?;
        self.k_r.encode(sink)?;
        self.beta_r.encode(sink)?;
        self.k_aw.encode(sink)?;
        self.inverter.encode(sink)
    }
}

impl Decode for Lcc {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Lcc {
            n: u32::decode(source)?,
            n_bridges: u32::decode(source)?,
            alpha_min: f64::decode(source)?,
            alpha_max: f64::decode(source)?,
            i_max: f64::decode(source)?,
            p_loss: f64::decode(source)?,
            gamma_ref: f64::decode(source)?,
            i_d_ref: f64::decode(source)?,
            k_r: f64::decode(source)?,
            beta_r: f64::decode(source)?,
            k_aw: f64::decode(source)?,
            inverter: bool::decode(source)?,
        })
    }
}

const TAG_RESISTOR: u8 = 0;
const TAG_CAPACITOR: u8 = 1;
const TAG_RESISTOR_NETWORK: u8 = 2;
const TAG_CAPACITOR_NETWORK: u8 = 3;
const TAG_MUTUAL: u8 = 4;
const TAG_SOURCE: u8 = 5;
const TAG_GENERATOR: u8 = 6;
const TAG_VSC: u8 = 7;
const TAG_LCC: u8 = 8;

impl Encode for ElementData {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        match self {
            ElementData::Resistor { r } => {
                TAG_RESISTOR.encode(sink)?;
                r.encode(sink)
            }
            ElementData::Capacitor { c } => {
                TAG_CAPACITOR.encode(sink)?;
                c.encode(sink)
            }
            ElementData::ResistorNetwork { r } => {
                TAG_RESISTOR_NETWORK.encode(sink)?;
                r.encode(sink)
            }
            ElementData::CapacitorNetwork { c } => {
                TAG_CAPACITOR_NETWORK.encode(sink)?;
                c.encode(sink)
            }
            ElementData::MutualNetwork(network) => {
                TAG_MUTUAL.encode(sink)?;
                network.encode(sink)
            }
            ElementData::Source { form, dc, ac } => {
                TAG_SOURCE.encode(sink)?;
                form.encode(sink)?;
                dc.encode(sink)?;
                ac.encode(sink)
            }
            ElementData::Generator(generator) => {
                TAG_GENERATOR.encode(sink)?;
                generator.encode(sink)
            }
            ElementData::Vsc(vsc) => {
                TAG_VSC.encode(sink)?;
                vsc.encode(sink)
            }
            ElementData::Lcc(lcc) => {
                TAG_LCC.encode(sink)?;
                lcc.encode(sink)
            }
            ElementData::Dynamic(_) => Err(CodecError::Unsupported),
        }
    }
}

impl Decode for ElementData {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            TAG_RESISTOR => Ok(ElementData::Resistor {
                r: f64::decode(source)?,
            }),
            TAG_CAPACITOR => Ok(ElementData::Capacitor {
                c: f64::decode(source)?,
            }),
            TAG_RESISTOR_NETWORK => Ok(ElementData::ResistorNetwork {
                r: Mat::decode(source)?,
            }),
            TAG_CAPACITOR_NETWORK => Ok(ElementData::CapacitorNetwork {
                c: Mat::decode(source)?,
            }),
            TAG_MUTUAL => Ok(ElementData::MutualNetwork(MutualNetwork::decode(source)?)),
            TAG_SOURCE => Ok(ElementData::Source {
                form: SourceForm::decode(source)?,
                dc: Option::<Waveform>::decode(source)?,
                ac: Option::<Waveform>::decode(source)?,
            }),
            TAG_GENERATOR => Ok(ElementData::Generator(Generator::decode(source)?)),
            TAG_VSC => Ok(ElementData::Vsc(Vsc::decode(source)?)),
            TAG_LCC => Ok(ElementData::Lcc(Lcc::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Node {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.is_prefered_reference.encode(sink)?;
        self.terminals.encode(sink)
    }
}

impl Decode for Node {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Node {
            is_prefered_reference: bool::decode(source)?,
            terminals: Set::<ElementTerminal>::decode(source)?,
        })
    }
}

impl Encode for Element {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.terminals.encode(sink)?;
        self.data.encode(sink)
    }
}

impl Decode for Element {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Element {
            terminals: Vec::<Option<NodeId>>::decode(source)?,
            data: ElementData::decode(source)?,
        })
    }
}

impl Encode for Netlist {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        encode_len(self.nodes.capacity(), sink)?;
        for index in 0..self.nodes.capacity() {
            match self.nodes.entry(index as u32) {
                Some(Entry::Occupied { value }) => {
                    1u8.encode(sink)?;
                    value.encode(sink)?;
                }
                _ => 0u8.encode(sink)?,
            }
        }
        encode_len(self.elements.capacity(), sink)?;
        for index in 0..self.elements.capacity() {
            match self.elements.entry(index as u32) {
                Some(Entry::Occupied { value }) => {
                    1u8.encode(sink)?;
                    value.encode(sink)?;
                }
                _ => 0u8.encode(sink)?,
            }
        }
        Ok(())
    }
}

impl Decode for Netlist {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let node_slots = u32::decode(source)? as usize;
        let mut nodes = Vec::with_capacity(node_slots.min(4096));
        for _ in 0..node_slots {
            match u8::decode(source)? {
                0 => nodes.push(Entry::Vacant { next: None }),
                1 => nodes.push(Entry::Occupied {
                    value: Node::decode(source)?,
                }),
                _ => return Err(CodecError::Malformed),
            }
        }
        let element_slots = u32::decode(source)? as usize;
        let mut elements = Vec::with_capacity(element_slots.min(4096));
        for _ in 0..element_slots {
            match u8::decode(source)? {
                0 => elements.push(Entry::Vacant { next: None }),
                1 => elements.push(Entry::Occupied {
                    value: Element::decode(source)?,
                }),
                _ => return Err(CodecError::Malformed),
            }
        }
        Ok(Netlist {
            nodes: Slab::from_entries(nodes),
            elements: Slab::from_entries(elements),
        })
    }
}

// ---------------------------------------------------------------------------
// Run state
// ---------------------------------------------------------------------------

impl Encode for State {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.t.encode(sink)?;
        self.phi.encode(sink)?;
        self.omega.encode(sink)?;
        self.dt.encode(sink)?;
        self.scheme.encode(sink)?;
        self.step_count.encode(sink)?;
        self.rejected_steps.encode(sink)?;
        self.refactorizations.encode(sink)?;
        self.next_omega_update.encode(sink)?;
        self.implicit_until.encode(sink)?;
        self.x_dc.encode(sink)?;
        self.x_ac.encode(sink)?;
        self.u.encode(sink)?;
        self.u_prev.encode(sink)?;
        self.z.encode(sink)?;
        self.y.encode(sink)?;
        self.y_prev.encode(sink)?;
        self.columns.encode(sink)?;
        self.warnings.encode(sink)
    }
}

impl Decode for State {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(State {
            t: f64::decode(source)?,
            phi: f64::decode(source)?,
            omega: f64::decode(source)?,
            dt: f64::decode(source)?,
            scheme: Scheme::decode(source)?,
            step_count: u64::decode(source)?,
            rejected_steps: u64::decode(source)?,
            refactorizations: u64::decode(source)?,
            next_omega_update: f64::decode(source)?,
            implicit_until: f64::decode(source)?,
            x_dc: Vec::<f64>::decode(source)?,
            x_ac: Vec::<Complex64>::decode(source)?,
            u: Vec::<f64>::decode(source)?,
            u_prev: Vec::<f64>::decode(source)?,
            z: Vec::<f64>::decode(source)?,
            y: Vec::<f64>::decode(source)?,
            y_prev: Vec::<f64>::decode(source)?,
            columns: Vec::<f64>::decode(source)?,
            warnings: Vec::<Diagnostic>::decode(source)?,
            numbering_version: 0,
            columns_dirty: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Channel, Code, Complex64, Config, Diagnostic, ElementData, ElementId, Generator, HMode,
        InitTarget, InitialPlan, InitialValue, Lcc, Mat, Netlist, NodeId, Scheme, Segment, State,
        Vsc, Waveform,
    };
    use ccineud_util::io::{Decode, Encode, Error as IoError};

    fn sample_config() -> Config {
        Config {
            step_levels: vec![0.2, 0.1],
            atol: 1e-10,
            rtol: 1e-9,
            max_iter: 40,
            max_attempts: 5,
            omega_update_interval: 0.05,
            omega_ref: 1.0,
            h_mode: HMode::Full,
            init: InitialPlan {
                channels: [true, false],
                values: vec![
                    InitialValue {
                        channel: Some(Channel::Dc),
                        target: InitTarget::Node(NodeId::new(2)),
                        segment: Segment::NodeVoltage,
                        index: 0,
                        value: 1.0,
                    },
                    InitialValue {
                        channel: None,
                        target: InitTarget::Element(ElementId::new(1)),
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
        netlist.set_preferred_reference(g, true).unwrap();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            Some(Waveform::Sine {
                amp: 2.0,
                freq: 50.0,
                phase: 0.3,
            }),
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor_network(
            Mat::from_rows(&[&[1.0, 0.5], &[0.5, 2.0]]).unwrap(),
        ));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, b).unwrap();
        netlist.connect(resistor, 2, g).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor_network(
            Mat::from_rows(&[&[1.0]]).unwrap(),
        ));
        netlist.connect(capacitor, 0, b).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
        let mutual = netlist.add_element(ElementData::mutual_network(
            vec![0.1],
            1.0,
            Mat::from_rows(&[&[1.0]]).unwrap(),
        ));
        netlist.connect(mutual, 0, b).unwrap();
        netlist.connect(mutual, 1, g).unwrap();
        let current = netlist.add_element(ElementData::current_source(
            Some(Waveform::Step {
                t0: 1.0,
                before: 0.0,
                after: 2.0,
            }),
            None,
        ));
        netlist.connect(current, 0, a).unwrap();
        netlist.connect(current, 1, g).unwrap();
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
        netlist.connect(generator, 0, a).unwrap();
        netlist.connect(generator, 1, g).unwrap();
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
        netlist.connect(vsc, 0, a).unwrap();
        netlist.connect(vsc, 1, g).unwrap();
        netlist.connect(vsc, 2, b).unwrap();
        netlist.connect(vsc, 3, g).unwrap();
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
        netlist.connect(lcc, 0, a).unwrap();
        netlist.connect(lcc, 1, g).unwrap();
        netlist.connect(lcc, 2, b).unwrap();
        netlist.connect(lcc, 3, g).unwrap();
        // Leave a hole so the slab layout is exercised.
        let hole = netlist.add_element(ElementData::resistor(1.0));
        netlist.remove_element(hole).unwrap();
        netlist
    }

    fn sample_state() -> State {
        State {
            x_dc: vec![1.0, 2.0, 3.0],
            x_ac: vec![Complex64::new(1.0, 2.0)],
            u: vec![0.5],
            u_prev: vec![0.25],
            z: vec![0.75],
            y: vec![0.125],
            y_prev: vec![0.0625],
            columns: vec![1.5, 2.5],
            t: 3.5,
            phi: 0.25,
            omega: 2.0,
            dt: 0.01,
            scheme: Scheme::ImplicitEuler,
            step_count: 7,
            rejected_steps: 2,
            refactorizations: 5,
            next_omega_update: 4.0,
            implicit_until: 3.6,
            numbering_version: 9,
            columns_dirty: false,
            warnings: vec![Diagnostic::warning(Code::LimitSaturated).with_message("pinned")],
        }
    }

    fn assert_state_eq(left: &State, right: &State) {
        assert_eq!(left.t.to_bits(), right.t.to_bits());
        assert_eq!(left.phi.to_bits(), right.phi.to_bits());
        assert_eq!(left.omega.to_bits(), right.omega.to_bits());
        assert_eq!(left.dt.to_bits(), right.dt.to_bits());
        assert_eq!(left.scheme, right.scheme);
        assert_eq!(left.step_count, right.step_count);
        assert_eq!(left.rejected_steps, right.rejected_steps);
        assert_eq!(left.refactorizations, right.refactorizations);
        assert_eq!(
            left.next_omega_update.to_bits(),
            right.next_omega_update.to_bits()
        );
        assert_eq!(
            left.implicit_until.to_bits(),
            right.implicit_until.to_bits()
        );
        assert_eq!(left.x_dc, right.x_dc);
        assert_eq!(left.x_ac, right.x_ac);
        assert_eq!(left.u, right.u);
        assert_eq!(left.u_prev, right.u_prev);
        assert_eq!(left.z, right.z);
        assert_eq!(left.y, right.y);
        assert_eq!(left.y_prev, right.y_prev);
        assert_eq!(left.columns, right.columns);
        assert_eq!(left.warnings, right.warnings);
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
        assert_eq!(decoded.numbering_version, 0);
        assert!(decoded.columns_dirty);
    }

    #[test]
    fn diagnostics_round_trip() {
        let diagnostic = Diagnostic::error(Code::ParamOutOfRange)
            .with_node(NodeId::new(1))
            .with_element(ElementId::new(2))
            .with_message("bad");
        let bytes = diagnostic.to_bytes().unwrap();
        assert_eq!(Diagnostic::from_bytes(&bytes).unwrap(), diagnostic);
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
            fn outputs<'a>(&self, _ctx: crate::model::OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
                (&[], &[])
            }
            fn clone_box(&self) -> Box<dyn crate::model::ElementOp> {
                Box::new(Dynamic)
            }
        }
        let data = ElementData::dynamic(Box::new(Dynamic));
        assert!(matches!(data.to_bytes(), Err(IoError::Unsupported)));
    }

    #[test]
    fn truncated_input_is_rejected() {
        let bytes = sample_config().to_bytes().unwrap();
        assert!(matches!(
            Config::from_bytes(&bytes[..bytes.len() - 1]),
            Err(IoError::Io(_))
        ));
    }
}
