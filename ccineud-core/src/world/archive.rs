//! Deterministic archive of `(config, netlist, events, state)`.
//!
//! The blob layout is fixed and little-endian:
//!
//! `version:u8 | digest:16 | config | netlist | events | state`
//!
//! The blob carries the whole configuration, so a restored world is
//! self-contained: the caller no longer supplies the configuration that was
//! used to write it. The digest covers the canonical netlist encoding plus the
//! canonical configuration encoding, and `import_state` rejects a blob whose
//! stored configuration or netlist differs from the current world; there is no
//! silent migration. Netlists containing `Dynamic` variants cannot be archived
//! without a host-side factory, and `export_state` reports that instead of
//! writing a bad blob.

use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics, Severity};
use crate::field::Complex64;
use crate::ids::{ElementId, Entry, NodeId, Slab};
use crate::linalg::Mat;
use crate::model::{
    ElementData, Generator, Lcc, MutualNetwork, Netlist, Node, SourceForm, Vsc, Waveform,
};
use crate::scheme::Scheme;

use super::World;

/// Opaque archive blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateBlob {
    bytes: Vec<u8>,
}

impl StateBlob {
    /// Wraps raw bytes (e.g. received from the JS side).
    pub fn from_bytes(bytes: Vec<u8>) -> StateBlob {
        StateBlob { bytes }
    }

    /// Raw bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

// Pre-alpha: the layout may change and old blobs are rejected by version.
// Bump this whenever the byte layout changes; there is no migration path.
const FORMAT_VERSION: u8 = 2;

impl World {
    /// Exports the archive blob.
    pub fn export_state(&self) -> Result<StateBlob, Diagnostics> {
        self.ensure_not_editing()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let mut netlist_bytes = Writer::new();
        encode_netlist(self.netlist(), &mut netlist_bytes).map_err(encoding_error)?;
        let mut config_bytes = Writer::new();
        encode_config(self.config_ref(), &mut config_bytes);
        let digest = digest(&netlist_bytes.bytes, &config_bytes.bytes);

        let mut writer = Writer::new();
        writer.u8(FORMAT_VERSION);
        writer.bytes(&digest);
        writer.bytes(&config_bytes.bytes);
        writer.bytes(&netlist_bytes.bytes);
        encode_events(&self.events, &mut writer).map_err(encoding_error)?;
        encode_state(
            &self.state,
            self.next_omega_update(),
            self.implicit_until(),
            &mut writer,
        );
        Ok(StateBlob {
            bytes: writer.bytes,
        })
    }

    /// Restores a world from an archive blob.
    ///
    /// This is the save-game entry point: unlike [`World::import_state`], which
    /// installs a blob into a world that already carries the same netlist and
    /// configuration, the blob here supplies the configuration and the netlist
    /// too, so the returned world is built from scratch (compile included) and
    /// is immediately usable. The digest is checked before the netlist is
    /// compiled, and any failure leaves no world behind.
    ///
    /// `topo_epoch` is a cache version, not part of the blob: the restored world
    /// starts at epoch 1 (the `load` it performs internally), exactly like a
    /// freshly loaded netlist.
    pub fn restore(blob: StateBlob) -> Result<World, Diagnostics> {
        let mut reader = Reader::new(&blob.bytes);
        let version = reader.u8().ok_or_else(truncated)?;
        if version != FORMAT_VERSION {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)]);
        }
        let stored = reader.take(16).ok_or_else(truncated)?;
        let stored_digest: [u8; 16] = stored.try_into().expect("16 bytes");

        let config = decode_config(&mut reader).map_err(encoding_error)?;
        let config_diagnostics = config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let netlist = decode_netlist(&mut reader).map_err(encoding_error)?;
        // Bind the configuration and netlist carried by the blob before paying
        // for a compile; `import_state` checks the same digest again against
        // the values it decodes from the blob.
        let mut netlist_bytes = Writer::new();
        encode_netlist(&netlist, &mut netlist_bytes).map_err(encoding_error)?;
        let mut config_bytes = Writer::new();
        encode_config(&config, &mut config_bytes);
        if digest(&netlist_bytes.bytes, &config_bytes.bytes) != stored_digest {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        let mut world = World::new(config);
        world.load(netlist)?;
        world.import_state(blob)?;
        Ok(world)
    }

    /// Imports an archive blob into a world with the same netlist and config.
    pub fn import_state(&mut self, blob: StateBlob) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        let mut reader = Reader::new(&blob.bytes);
        let version = reader.u8().ok_or_else(truncated)?;
        if version != FORMAT_VERSION {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)]);
        }
        let stored = reader.take(16).ok_or_else(truncated)?;
        let stored_digest: [u8; 16] = stored.try_into().expect("16 bytes");

        // The blob carries its configuration. Importing it into a world with a
        // different configuration would install a state that was produced under
        // other solver parameters, so reject it explicitly before the digest
        // check (which would reject it anyway).
        let stored_config = decode_config(&mut reader).map_err(encoding_error)?;
        let mut stored_config_bytes = Writer::new();
        encode_config(&stored_config, &mut stored_config_bytes);
        let mut current_config_bytes = Writer::new();
        encode_config(self.config_ref(), &mut current_config_bytes);
        if stored_config_bytes.bytes != current_config_bytes.bytes {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)
                .with_message("archive configuration does not match the world")]);
        }

        let mut netlist_bytes = Writer::new();
        encode_netlist(self.netlist(), &mut netlist_bytes).map_err(encoding_error)?;
        let current = digest(&netlist_bytes.bytes, &stored_config_bytes.bytes);
        if current != stored_digest {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        // Decode and cross-check the netlist carried by the blob. The digest
        // already binds it, but decoding keeps malformed blobs from reaching
        // the state installation.
        let decoded_netlist = decode_netlist(&mut reader).map_err(encoding_error)?;
        let mut decoded_bytes = Writer::new();
        encode_netlist(&decoded_netlist, &mut decoded_bytes).map_err(encoding_error)?;
        let mut expected = Writer::new();
        encode_netlist(self.netlist(), &mut expected).map_err(encoding_error)?;
        if decoded_bytes.bytes != expected.bytes {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        let events = decode_events(&mut reader).map_err(encoding_error)?;
        let decoded = decode_state(&mut reader).map_err(encoding_error)?;
        if !reader.at_end() {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)
                .with_message("trailing bytes in the archive blob")]);
        }

        // Validate the event table against the current netlist.
        let mut previous = f64::NEG_INFINITY;
        for event in &events {
            if !event.time.is_finite() || event.time <= previous {
                return Err(vec![Diagnostic::error(Code::EventTableInvalid)]);
            }
            previous = event.time;
            let Some(element) = self.netlist().elements.get(event.element.index) else {
                return Err(vec![
                    Diagnostic::error(Code::EventTableInvalid).with_element(event.element)
                ]);
            };
            if event.data.terminal_count() as usize != element.terminals.len() {
                return Err(vec![
                    Diagnostic::error(Code::EventTableInvalid).with_element(event.element)
                ]);
            }
        }
        if events.len() > self.config_ref().event_capacity {
            return Err(vec![Diagnostic::error(Code::EventTableInvalid)]);
        }

        // Restore the state; every vector must match the compiled layout.
        let compiled = self.compiled_ref();
        let mut state = decoded.state;
        if state.x_dc.len() != compiled.x_len(crate::model::Channel::Dc) as usize
            || state.x_ac.len() != compiled.x_len(crate::model::Channel::Ac) as usize
            || state.u.len() != compiled.layout.n_u as usize
            || state.u_prev.len() != compiled.layout.n_u as usize
            || state.z.len() != compiled.n_z as usize
            || state.y.len() != compiled.layout.n_y as usize
            || state.y_prev.len() != compiled.layout.n_y as usize
            || state.columns.len() != compiled.layout.n_columns as usize
        {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)
                .with_message("archive state does not match the compiled layout")]);
        }
        if state.event_cursor > events.len() {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)]);
        }
        if !decoded.next_omega_update.is_finite() || !decoded.implicit_until.is_finite() {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)
                .with_message("archive schedule is not finite")]);
        }
        state.numbering_version = self.numbering_version();
        state.columns_dirty = true;
        *self.state_mut() = state;
        *self.events_mut() = events;
        // The frequency-update schedule and the implicit-Euler window are part
        // of the run trajectory: restoring them keeps "resume" bit-identical
        // to an uninterrupted run.
        self.set_next_omega_update(decoded.next_omega_update);
        self.set_implicit_until(decoded.implicit_until);
        self.set_snapshot_dirty();
        // The imported state may carry a different step size, scheme or
        // frequency, and edits may have made the coefficients stale since the
        // product was built. Drop the numeric product and the record; the next
        // `advance` rebuilds both from the current netlist and state.
        self.numeric = None;
        self.clear_dirty();
        Ok(())
    }
}

fn truncated() -> Diagnostics {
    vec![Diagnostic::error(Code::StateEncodingUnsupported).with_message("archive blob is truncated")]
}

fn encoding_error(code: Code) -> Diagnostics {
    vec![Diagnostic::error(code)]
}

// ---------------------------------------------------------------------------
// State encoding
// ---------------------------------------------------------------------------

fn encode_state(
    state: &crate::run::State,
    next_omega_update: f64,
    implicit_until: f64,
    writer: &mut Writer,
) {
    writer.f64(state.t);
    writer.f64(state.phi);
    writer.f64(state.omega);
    writer.f64(state.dt);
    writer.u8(match state.scheme {
        Scheme::Trapezoidal => 0,
        Scheme::ImplicitEuler => 1,
    });
    writer.u64(state.step_count);
    writer.u64(state.rejected_steps);
    writer.u64(state.refactorizations);
    writer.u64(state.event_cursor as u64);
    encode_f64_slice(&state.x_dc, writer);
    writer.u32(state.x_ac.len() as u32);
    for value in &state.x_ac {
        writer.f64(value.re);
        writer.f64(value.im);
    }
    encode_f64_slice(&state.u, writer);
    encode_f64_slice(&state.u_prev, writer);
    encode_f64_slice(&state.z, writer);
    encode_f64_slice(&state.y, writer);
    encode_f64_slice(&state.y_prev, writer);
    encode_f64_slice(&state.columns, writer);
    // Run-schedule state (`State` itself does not own these two fields).
    writer.f64(next_omega_update);
    writer.f64(implicit_until);
    // Warnings of the last accepted step.
    encode_diagnostics(&state.warnings, writer);
}

/// A decoded state plus the two schedule fields owned by the `World`.
struct DecodedState {
    state: crate::run::State,
    next_omega_update: f64,
    implicit_until: f64,
}

fn decode_state(reader: &mut Reader<'_>) -> Result<DecodedState, Code> {
    let t = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let phi = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let omega = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let dt = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let scheme = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
        0 => Scheme::Trapezoidal,
        1 => Scheme::ImplicitEuler,
        _ => return Err(Code::StateEncodingUnsupported),
    };
    let step_count = reader.u64().ok_or(Code::StateEncodingUnsupported)?;
    let rejected_steps = reader.u64().ok_or(Code::StateEncodingUnsupported)?;
    let refactorizations = reader.u64().ok_or(Code::StateEncodingUnsupported)?;
    let event_cursor = reader.u64().ok_or(Code::StateEncodingUnsupported)? as usize;
    let x_dc = decode_f64_slice(reader)?;
    let ac_count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut x_ac = Vec::with_capacity(ac_count);
    for _ in 0..ac_count {
        let re = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
        let im = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
        x_ac.push(Complex64::new(re, im));
    }
    let u = decode_f64_slice(reader)?;
    let u_prev = decode_f64_slice(reader)?;
    let z = decode_f64_slice(reader)?;
    let y = decode_f64_slice(reader)?;
    let y_prev = decode_f64_slice(reader)?;
    let columns = decode_f64_slice(reader)?;
    let next_omega_update = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let implicit_until = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let warnings = decode_diagnostics(reader)?;
    Ok(DecodedState {
        state: crate::run::State {
            x_dc,
            x_ac,
            u,
            u_prev,
            z,
            y,
            y_prev,
            columns,
            t,
            phi,
            omega,
            dt,
            scheme,
            step_count,
            rejected_steps,
            refactorizations,
            numbering_version: 0,
            columns_dirty: true,
            warnings,
            event_cursor,
        },
        next_omega_update,
        implicit_until,
    })
}

fn encode_diagnostics(items: &[Diagnostic], writer: &mut Writer) {
    writer.u32(items.len() as u32);
    for item in items {
        writer.u8(item.severity as u8);
        writer.u16(item.code.as_u16());
        writer.u32(item.nodes.len() as u32);
        for node in &item.nodes {
            writer.u32(node.index);
        }
        writer.u32(item.elements.len() as u32);
        for element in &item.elements {
            writer.u32(element.index);
        }
        writer.u32(item.message.len() as u32);
        writer.bytes(item.message.as_bytes());
    }
}

fn decode_diagnostics(reader: &mut Reader<'_>) -> Result<Vec<Diagnostic>, Code> {
    let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let severity = severity_from_u8(reader.u8().ok_or(Code::StateEncodingUnsupported)?)?;
        let code = Code::from_u16(reader.u16().ok_or(Code::StateEncodingUnsupported)?)
            .ok_or(Code::StateEncodingUnsupported)?;
        let node_count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(crate::ids::NodeId::new(
                reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            ));
        }
        let element_count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
        let mut elements = Vec::with_capacity(element_count);
        for _ in 0..element_count {
            elements.push(crate::ids::ElementId::new(
                reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            ));
        }
        let message_len = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
        let message = core::str::from_utf8(
            reader
                .take(message_len)
                .ok_or(Code::StateEncodingUnsupported)?,
        )
        .map_err(|_| Code::StateEncodingUnsupported)?
        .to_string();
        items.push(Diagnostic {
            severity,
            code,
            nodes,
            elements,
            message,
        });
    }
    Ok(items)
}

fn severity_from_u8(value: u8) -> Result<Severity, Code> {
    match value {
        0 => Ok(Severity::Error),
        1 => Ok(Severity::Warning),
        2 => Ok(Severity::Info),
        _ => Err(Code::StateEncodingUnsupported),
    }
}

fn encode_f64_slice(values: &[f64], writer: &mut Writer) {
    writer.u32(values.len() as u32);
    for value in values {
        writer.f64(*value);
    }
}

fn decode_f64_slice(reader: &mut Reader<'_>) -> Result<Vec<f64>, Code> {
    let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(reader.f64().ok_or(Code::StateEncodingUnsupported)?);
    }
    Ok(values)
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

fn encode_events(events: &[super::Event], writer: &mut Writer) -> Result<(), Code> {
    writer.u32(events.len() as u32);
    for event in events {
        writer.f64(event.time);
        writer.u32(event.element.index);
        encode_element_data(&event.data, writer)?;
    }
    Ok(())
}

fn decode_events(reader: &mut Reader<'_>) -> Result<Vec<super::Event>, Code> {
    let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut events = Vec::with_capacity(count);
    for _ in 0..count {
        let time = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
        let element = ElementId::new(reader.u32().ok_or(Code::StateEncodingUnsupported)?);
        let data = decode_element_data(reader)?;
        events.push(super::Event {
            time,
            element,
            data,
        });
    }
    Ok(events)
}

// ---------------------------------------------------------------------------
// Netlist
// ---------------------------------------------------------------------------

fn encode_netlist(netlist: &Netlist, writer: &mut Writer) -> Result<(), Code> {
    let node_slots = netlist.nodes.capacity();
    writer.u32(node_slots as u32);
    for index in 0..node_slots {
        match netlist.nodes.entry(index as u32) {
            Some(Entry::Occupied { value }) => {
                writer.u8(1);
                writer.bool(value.is_prefered_reference);
                writer.u32(value.terminals.len() as u32);
                for terminal in value.terminals.iter() {
                    writer.u32(terminal.element_id.index);
                    writer.u32(terminal.terminal_id);
                }
            }
            _ => writer.u8(0),
        }
    }
    let element_slots = netlist.elements.capacity();
    writer.u32(element_slots as u32);
    for index in 0..element_slots {
        match netlist.elements.entry(index as u32) {
            Some(Entry::Occupied { value }) => {
                writer.u8(1);
                writer.u32(value.terminals.len() as u32);
                for terminal in &value.terminals {
                    match terminal {
                        Some(node) => {
                            writer.u8(1);
                            writer.u32(node.index);
                        }
                        None => writer.u8(0),
                    }
                }
                encode_element_data(&value.data, writer)?;
            }
            _ => writer.u8(0),
        }
    }
    Ok(())
}

fn decode_netlist(reader: &mut Reader<'_>) -> Result<Netlist, Code> {
    let node_slots = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut node_entries = Vec::with_capacity(node_slots);
    for _ in 0..node_slots {
        match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
            0 => node_entries.push(Entry::Vacant { next: None }),
            _ => {
                let preferred = reader.bool().ok_or(Code::StateEncodingUnsupported)?;
                let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
                let mut terminals = crate::ids::Set::new();
                for _ in 0..count {
                    let element =
                        ElementId::new(reader.u32().ok_or(Code::StateEncodingUnsupported)?);
                    let terminal = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
                    terminals.insert(crate::ids::ElementTerminal::new(element, terminal));
                }
                node_entries.push(Entry::Occupied {
                    value: Node {
                        terminals,
                        is_prefered_reference: preferred,
                    },
                });
            }
        }
    }
    let element_slots = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut element_entries = Vec::with_capacity(element_slots);
    for _ in 0..element_slots {
        match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
            0 => element_entries.push(Entry::Vacant { next: None }),
            _ => {
                let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
                let mut terminals = Vec::with_capacity(count);
                for _ in 0..count {
                    let present = reader.u8().ok_or(Code::StateEncodingUnsupported)?;
                    if present == 0 {
                        terminals.push(None);
                    } else {
                        terminals.push(Some(NodeId::new(
                            reader.u32().ok_or(Code::StateEncodingUnsupported)?,
                        )));
                    }
                }
                let data = decode_element_data(reader)?;
                element_entries.push(Entry::Occupied {
                    value: crate::model::Element { terminals, data },
                });
            }
        }
    }
    Ok(Netlist {
        nodes: Slab::from_entries(node_entries),
        elements: Slab::from_entries(element_entries),
    })
}

// ---------------------------------------------------------------------------
// Element data
// ---------------------------------------------------------------------------

const TAG_RESISTOR: u8 = 0;
const TAG_CAPACITOR: u8 = 1;
const TAG_RESISTOR_NETWORK: u8 = 2;
const TAG_CAPACITOR_NETWORK: u8 = 3;
const TAG_MUTUAL: u8 = 4;
const TAG_SOURCE: u8 = 5;
const TAG_GENERATOR: u8 = 6;
const TAG_VSC: u8 = 7;
const TAG_LCC: u8 = 8;

fn encode_element_data(data: &ElementData, writer: &mut Writer) -> Result<(), Code> {
    match data {
        ElementData::Resistor { r } => {
            writer.u8(TAG_RESISTOR);
            writer.f64(*r);
        }
        ElementData::Capacitor { c } => {
            writer.u8(TAG_CAPACITOR);
            writer.f64(*c);
        }
        ElementData::ResistorNetwork { r } => {
            writer.u8(TAG_RESISTOR_NETWORK);
            encode_mat(r, writer);
        }
        ElementData::CapacitorNetwork { c } => {
            writer.u8(TAG_CAPACITOR_NETWORK);
            encode_mat(c, writer);
        }
        ElementData::MutualNetwork(network) => {
            writer.u8(TAG_MUTUAL);
            writer.u32(network.r().len() as u32);
            for value in network.r() {
                writer.f64(*value);
            }
            writer.f64(network.l0());
            encode_mat(network.l0m(), writer);
        }
        ElementData::Source { form, dc, ac } => {
            writer.u8(TAG_SOURCE);
            writer.u8(match form {
                SourceForm::Voltage => 0,
                SourceForm::Current => 1,
            });
            encode_waveform_option(dc.as_ref(), writer);
            encode_waveform_option(ac.as_ref(), writer);
        }
        ElementData::Generator(generator) => {
            writer.u8(TAG_GENERATOR);
            writer.u32(generator.n);
            writer.f64(generator.flux);
            writer.u32(generator.p);
            writer.f64(generator.j);
            writer.f64(generator.d);
            writer.f64(generator.k_g);
            writer.f64(generator.p_m);
            writer.f64(generator.t_max);
            writer.f64(generator.omega_ref);
            writer.f64(generator.freq_weight);
        }
        ElementData::Vsc(vsc) => {
            writer.u8(TAG_VSC);
            writer.u32(vsc.n);
            writer.f64(vsc.beta);
            writer.f64(vsc.k_i);
            writer.f64(vsc.tau_i);
            writer.f64(vsc.p_max);
            writer.f64(vsc.i_max);
            writer.f64(vsc.p_loss);
            writer.f64(vsc.u_dc_ref);
            writer.f64(vsc.q_ref);
            writer.f64(vsc.k_aw);
        }
        ElementData::Lcc(lcc) => {
            writer.u8(TAG_LCC);
            writer.u32(lcc.n);
            writer.u32(lcc.n_bridges);
            writer.f64(lcc.alpha_min);
            writer.f64(lcc.alpha_max);
            writer.f64(lcc.i_max);
            writer.f64(lcc.p_loss);
            writer.f64(lcc.gamma_ref);
            writer.f64(lcc.i_d_ref);
            writer.f64(lcc.k_r);
            writer.f64(lcc.beta_r);
            writer.f64(lcc.k_aw);
            writer.bool(lcc.inverter);
        }
        ElementData::Dynamic(_) => return Err(Code::StateEncodingUnsupported),
    }
    Ok(())
}

fn decode_element_data(reader: &mut Reader<'_>) -> Result<ElementData, Code> {
    match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
        TAG_RESISTOR => Ok(ElementData::Resistor {
            r: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        }),
        TAG_CAPACITOR => Ok(ElementData::Capacitor {
            c: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        }),
        TAG_RESISTOR_NETWORK => Ok(ElementData::ResistorNetwork {
            r: decode_mat(reader)?,
        }),
        TAG_CAPACITOR_NETWORK => Ok(ElementData::CapacitorNetwork {
            c: decode_mat(reader)?,
        }),
        TAG_MUTUAL => {
            let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
            let mut r = Vec::with_capacity(count);
            for _ in 0..count {
                r.push(reader.f64().ok_or(Code::StateEncodingUnsupported)?);
            }
            let l0 = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let l0m = decode_mat(reader)?;
            Ok(ElementData::MutualNetwork(MutualNetwork::new(r, l0, l0m)))
        }
        TAG_SOURCE => {
            let form = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
                0 => SourceForm::Voltage,
                1 => SourceForm::Current,
                _ => return Err(Code::StateEncodingUnsupported),
            };
            let dc = decode_waveform_option(reader)?;
            let ac = decode_waveform_option(reader)?;
            Ok(ElementData::Source { form, dc, ac })
        }
        TAG_GENERATOR => {
            let n = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
            let flux = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let p = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
            let j = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let d = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let k_g = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let p_m = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let t_max = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let omega_ref = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            let freq_weight = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
            Ok(ElementData::Generator(Generator {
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
            }))
        }
        TAG_VSC => Ok(ElementData::Vsc(Vsc {
            n: reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            beta: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            k_i: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            tau_i: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            p_max: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            i_max: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            p_loss: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            u_dc_ref: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            q_ref: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            k_aw: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        })),
        TAG_LCC => Ok(ElementData::Lcc(Lcc {
            n: reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            n_bridges: reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            alpha_min: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            alpha_max: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            i_max: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            p_loss: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            gamma_ref: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            i_d_ref: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            k_r: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            beta_r: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            k_aw: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            inverter: reader.bool().ok_or(Code::StateEncodingUnsupported)?,
        })),
        _ => Err(Code::StateEncodingUnsupported),
    }
}

fn encode_mat(mat: &Mat, writer: &mut Writer) {
    writer.u32(mat.rows);
    writer.u32(mat.cols);
    writer.u32(mat.data.len() as u32);
    for value in &mat.data {
        writer.f64(*value);
    }
}

fn decode_mat(reader: &mut Reader<'_>) -> Result<Mat, Code> {
    let rows = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
    let cols = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
    let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut data = Vec::with_capacity(count);
    for _ in 0..count {
        data.push(reader.f64().ok_or(Code::StateEncodingUnsupported)?);
    }
    Mat::try_new(rows, cols, data).ok_or(Code::StateEncodingUnsupported)
}

fn encode_waveform_option(value: Option<&Waveform>, writer: &mut Writer) {
    match value {
        None => writer.u8(0),
        Some(waveform) => {
            writer.u8(1);
            encode_waveform(waveform, writer);
        }
    }
}

fn decode_waveform_option(reader: &mut Reader<'_>) -> Result<Option<Waveform>, Code> {
    match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
        0 => Ok(None),
        1 => Ok(Some(decode_waveform(reader)?)),
        _ => Err(Code::StateEncodingUnsupported),
    }
}

fn encode_waveform(waveform: &Waveform, writer: &mut Writer) {
    match waveform {
        Waveform::Const(value) => {
            writer.u8(0);
            writer.f64(*value);
        }
        Waveform::Sine { amp, freq, phase } => {
            writer.u8(1);
            writer.f64(*amp);
            writer.f64(*freq);
            writer.f64(*phase);
        }
        Waveform::Step { t0, before, after } => {
            writer.u8(2);
            writer.f64(*t0);
            writer.f64(*before);
            writer.f64(*after);
        }
        Waveform::Pwl(points) => {
            writer.u8(3);
            writer.u32(points.len() as u32);
            for (time, value) in points {
                writer.f64(*time);
                writer.f64(*value);
            }
        }
        Waveform::Complex(real, imag) => {
            writer.u8(4);
            encode_waveform(real, writer);
            encode_waveform(imag, writer);
        }
    }
}

fn decode_waveform(reader: &mut Reader<'_>) -> Result<Waveform, Code> {
    match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
        0 => Ok(Waveform::Const(
            reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        )),
        1 => Ok(Waveform::Sine {
            amp: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            freq: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            phase: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        }),
        2 => Ok(Waveform::Step {
            t0: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            before: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
            after: reader.f64().ok_or(Code::StateEncodingUnsupported)?,
        }),
        3 => {
            let count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
            let mut points = Vec::with_capacity(count);
            for _ in 0..count {
                let time = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
                let value = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
                points.push((time, value));
            }
            Ok(Waveform::Pwl(points))
        }
        4 => Ok(Waveform::Complex(
            Box::new(decode_waveform(reader)?),
            Box::new(decode_waveform(reader)?),
        )),
        _ => Err(Code::StateEncodingUnsupported),
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Canonical field order inside one initial-value table: target kind and
/// index, segment, channel, slot index. Entries that share a key (the real and
/// imaginary parts of one complex value) keep their relative order, which is
/// the order in which the plan applies them.
fn init_value_key(value: &InitialValue) -> (u8, u32, u8, u8, u32) {
    let (kind, target) = match value.target {
        InitTarget::Node(node) => (0u8, node.index),
        InitTarget::Element(element) => (1u8, element.index),
    };
    let segment = match value.segment {
        Segment::NodeVoltage => 0u8,
        Segment::GroupCurrent => 1,
        Segment::ExtraUnknown => 2,
        Segment::InterfaceUnknown => 3,
    };
    let channel = match value.channel {
        None => 0u8,
        Some(crate::model::Channel::Dc) => 1,
        Some(crate::model::Channel::Ac) => 2,
    };
    (kind, target, segment, channel, value.index)
}

/// Encodes the configuration in a canonical order: sorted step levels and
/// initial-value entries. The encoding is used both for the blob and for the
/// digest, so two configurations that differ only in table order produce the
/// same bytes.
fn encode_config(config: &Config, writer: &mut Writer) {
    let mut levels = config.step_levels.clone();
    levels.sort_by(f64::total_cmp);
    writer.u32(levels.len() as u32);
    for level in &levels {
        writer.f64(*level);
    }
    writer.f64(config.atol);
    writer.f64(config.rtol);
    writer.u32(config.max_iter);
    writer.u32(config.max_attempts);
    writer.f64(config.implicit_euler_window);
    writer.f64(config.omega_update_interval);
    writer.f64(config.omega_ref);
    writer.u8(match config.h_mode {
        HMode::MeasurementRows => 0,
        HMode::Full => 1,
    });
    writer.bool(config.init.channels[0]);
    writer.bool(config.init.channels[1]);
    let mut values: Vec<&InitialValue> = config.init.values.iter().collect();
    values.sort_by_key(|value| init_value_key(value));
    writer.u32(values.len() as u32);
    for value in values {
        writer.u8(match value.channel {
            None => 0,
            Some(crate::model::Channel::Dc) => 1,
            Some(crate::model::Channel::Ac) => 2,
        });
        match value.target {
            InitTarget::Node(node) => {
                writer.u8(0);
                writer.u32(node.index);
            }
            InitTarget::Element(element) => {
                writer.u8(1);
                writer.u32(element.index);
            }
        }
        writer.u8(match value.segment {
            Segment::NodeVoltage => 0,
            Segment::GroupCurrent => 1,
            Segment::ExtraUnknown => 2,
            Segment::InterfaceUnknown => 3,
        });
        writer.u32(value.index);
        writer.f64(value.value);
    }
    writer.u32(config.event_capacity as u32);
}

fn decode_config(reader: &mut Reader<'_>) -> Result<Config, Code> {
    let level_count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut step_levels = Vec::new();
    for _ in 0..level_count {
        step_levels.push(reader.f64().ok_or(Code::StateEncodingUnsupported)?);
    }
    let atol = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let rtol = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let max_iter = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
    let max_attempts = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
    let implicit_euler_window = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let omega_update_interval = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let omega_ref = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
    let h_mode = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
        0 => HMode::MeasurementRows,
        1 => HMode::Full,
        _ => return Err(Code::StateEncodingUnsupported),
    };
    let channels = [
        reader.bool().ok_or(Code::StateEncodingUnsupported)?,
        reader.bool().ok_or(Code::StateEncodingUnsupported)?,
    ];
    let value_count = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    let mut values = Vec::new();
    for _ in 0..value_count {
        let channel = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
            0 => None,
            1 => Some(crate::model::Channel::Dc),
            2 => Some(crate::model::Channel::Ac),
            _ => return Err(Code::StateEncodingUnsupported),
        };
        let target = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
            0 => InitTarget::Node(NodeId::new(
                reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            )),
            1 => InitTarget::Element(ElementId::new(
                reader.u32().ok_or(Code::StateEncodingUnsupported)?,
            )),
            _ => return Err(Code::StateEncodingUnsupported),
        };
        let segment = match reader.u8().ok_or(Code::StateEncodingUnsupported)? {
            0 => Segment::NodeVoltage,
            1 => Segment::GroupCurrent,
            2 => Segment::ExtraUnknown,
            3 => Segment::InterfaceUnknown,
            _ => return Err(Code::StateEncodingUnsupported),
        };
        let index = reader.u32().ok_or(Code::StateEncodingUnsupported)?;
        let value = reader.f64().ok_or(Code::StateEncodingUnsupported)?;
        values.push(InitialValue {
            channel,
            target,
            segment,
            index,
            value,
        });
    }
    let event_capacity = reader.u32().ok_or(Code::StateEncodingUnsupported)? as usize;
    Ok(Config {
        step_levels,
        atol,
        rtol,
        max_iter,
        max_attempts,
        implicit_euler_window,
        omega_update_interval,
        omega_ref,
        h_mode,
        init: InitialPlan { channels, values },
        event_capacity,
    })
}

// ---------------------------------------------------------------------------
// Digest
// ---------------------------------------------------------------------------

fn digest(netlist: &[u8], config: &[u8]) -> [u8; 16] {
    let mut low = 0xcbf2_9ce4_8422_2325u64;
    for byte in netlist.iter().chain(config.iter()) {
        low ^= *byte as u64;
        low = low.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut high = 0x8422_2325_cbf2_9ce4u64;
    for byte in netlist.iter().rev().chain(config.iter().rev()) {
        high ^= *byte as u64;
        high = high.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&low.to_le_bytes());
    out[8..].copy_from_slice(&high.to_le_bytes());
    out
}

// ---------------------------------------------------------------------------
// Byte reader / writer
// ---------------------------------------------------------------------------

struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Writer {
        Writer { bytes: Vec::new() }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn f64(&mut self, value: f64) {
        self.bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    fn bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes, position: 0 }
    }

    fn at_end(&self) -> bool {
        self.position == self.bytes.len()
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }

    fn bool(&mut self) -> Option<bool> {
        Some(self.u8()? != 0)
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes: [u8; 2] = self.take(2)?.try_into().ok()?;
        Some(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Option<u64> {
        let bytes: [u8; 8] = self.take(8)?.try_into().ok()?;
        Some(u64::from_le_bytes(bytes))
    }

    fn f64(&mut self) -> Option<f64> {
        let bytes: [u8; 8] = self.take(8)?.try_into().ok()?;
        Some(f64::from_bits(u64::from_le_bytes(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{InitialPlan, InitialValue};
    use crate::ids::NodeId;
    use crate::model::{ElementData, Waveform};
    use crate::world::{Event, World};

    fn config() -> Config {
        Config {
            step_levels: vec![0.1],
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 40,
            omega_ref: 0.0,
            init: InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(crate::model::Channel::Dc),
                    target: InitTarget::Node(NodeId::new(2)),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1.0,
                }],
            },
            ..Config::default()
        }
    }

    fn netlist() -> Netlist {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(0.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, b).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
        netlist
    }

    fn node_value(world: &mut World, node: NodeId) -> f64 {
        let layout = world.layout().unwrap();
        let index = layout.nodes[node.index as usize].unwrap().snapshot as usize;
        world.snapshot().unwrap().nodes_dc[index]
    }

    #[test]
    fn export_import_round_trip_continues_identically() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        let source = ElementId::new(0);
        world
            .set_events(vec![Event {
                time: 0.35,
                element: source,
                data: ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            }])
            .unwrap();
        let blob = world.export_state().expect("exports");

        let mut imported = World::new(config());
        imported.load(netlist()).unwrap();
        imported.import_state(blob).expect("imports");
        assert_eq!(imported.state().t.to_bits(), world.state().t.to_bits());
        assert_eq!(imported.state().step_count, world.state().step_count);
        assert_eq!(imported.state().scheme, world.state().scheme);
        assert_eq!(imported.next_event_time(), Some(0.35));

        world.advance_for(0.1).unwrap();
        imported.advance_for(0.1).unwrap();
        assert_eq!(
            node_value(&mut world, NodeId::new(2)).to_bits(),
            node_value(&mut imported, NodeId::new(2)).to_bits()
        );
    }

    fn vsc_netlist() -> Netlist {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let ac_bus = netlist.add_node();
        let dc_bus = netlist.add_node();
        let grid = netlist.add_element(ElementData::voltage_source(
            None,
            Some(Waveform::Const(1000.0)),
        ));
        netlist.connect(grid, 0, ac_bus).unwrap();
        netlist.connect(grid, 1, g).unwrap();
        let vsc = netlist.add_element(ElementData::vsc(Vsc {
            n: 1,
            beta: 1.0e3,
            k_i: 2.0e3,
            tau_i: 2.0e-3,
            p_max: 1.0e6,
            i_max: 1.0e3,
            p_loss: 0.0,
            u_dc_ref: 1000.0,
            q_ref: 0.0,
            k_aw: 1.0,
        }));
        netlist.connect(vsc, 0, ac_bus).unwrap();
        netlist.connect(vsc, 1, g).unwrap();
        netlist.connect(vsc, 2, dc_bus).unwrap();
        netlist.connect(vsc, 3, g).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(0.01));
        netlist.connect(capacitor, 0, dc_bus).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
        let load = netlist.add_element(ElementData::resistor(1000.0));
        netlist.connect(load, 0, dc_bus).unwrap();
        netlist.connect(load, 1, g).unwrap();
        netlist
    }

    fn vsc_config() -> Config {
        Config {
            step_levels: vec![2e-4],
            omega_update_interval: 1.0e9,
            init: InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(crate::model::Channel::Dc),
                    target: InitTarget::Node(NodeId::new(2)),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1000.0,
                }],
            },
            ..Config::default()
        }
    }

    #[test]
    fn archive_round_trips_the_schedule_and_the_warnings() {
        let vsc = ElementId::new(1);
        let mut pressed = vsc_netlist().elements.get(vsc.index).unwrap().data.clone();
        if let ElementData::Vsc(ref mut data) = pressed {
            data.u_dc_ref = 1.0e6;
        }

        let build = || {
            let mut world = World::new(vsc_config());
            world.load(vsc_netlist()).unwrap();
            world.modify_element(vsc, pressed.clone()).unwrap();
            world.finish_edits().unwrap();
            world
        };
        let mut world = build();
        world.advance_for(4e-4).unwrap();
        let warnings = world.snapshot().unwrap().warnings.clone();
        assert!(
            warnings
                .iter()
                .any(|diagnostic| diagnostic.code == Code::LimitSaturated),
            "the DC-voltage loop must be pinned: {warnings:?}"
        );
        let next_omega_update = world.next_omega_update();
        let implicit_until = world.implicit_until();
        let blob = world.export_state().expect("exports");

        let mut imported = build();
        imported.import_state(blob).expect("imports");
        assert_eq!(imported.next_omega_update(), next_omega_update);
        assert_eq!(imported.implicit_until(), implicit_until);
        assert_eq!(imported.snapshot().unwrap().warnings, warnings);
    }

    #[test]
    fn resume_inside_the_implicit_window_matches_an_uninterrupted_run() {
        let source = ElementId::new(0);
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world
            .set_events(vec![Event {
                time: 0.05,
                element: source,
                data: ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            }])
            .unwrap();
        // Past the event, still inside the implicit-Euler window.
        world.advance_for(0.06).unwrap();
        assert!(world.state().t < world.implicit_until());
        let blob = world.export_state().expect("exports");

        // The digest binds the *current* netlist, which the applied event has
        // already replaced; rebuild a world whose netlist carries the new data.
        let mut after = netlist();
        after
            .replace_element_data(
                source,
                ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            )
            .unwrap();
        let mut imported = World::new(config());
        imported.load(after).unwrap();
        imported.import_state(blob).expect("imports");
        assert_eq!(imported.implicit_until(), world.implicit_until());
        assert_eq!(imported.next_omega_update(), world.next_omega_update());

        world.advance_for(0.1).unwrap();
        imported.advance_for(0.1).unwrap();
        assert_eq!(world.state().t.to_bits(), imported.state().t.to_bits());
        assert_eq!(world.state().phi.to_bits(), imported.state().phi.to_bits());
        assert_eq!(
            node_value(&mut world, NodeId::new(2)).to_bits(),
            node_value(&mut imported, NodeId::new(2)).to_bits()
        );
    }

    #[test]
    fn restore_rebuilds_an_immediately_usable_world() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        world
            .set_events(vec![Event {
                time: 0.35,
                element: ElementId::new(0),
                data: ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            }])
            .unwrap();
        let blob = world.export_state().expect("exports");

        let mut restored = World::restore(blob.clone()).expect("restores");
        assert_eq!(restored.state().t.to_bits(), world.state().t.to_bits());
        assert_eq!(restored.state().phi.to_bits(), world.state().phi.to_bits());
        assert_eq!(restored.state().step_count, world.state().step_count);
        assert_eq!(restored.state().scheme, world.state().scheme);
        assert!(!restored.state().edits_pending);
        assert_eq!(restored.next_event_time(), Some(0.35));
        assert_eq!(restored.implicit_until(), world.implicit_until());
        assert_eq!(restored.next_omega_update(), world.next_omega_update());
        // The configuration travels with the blob and is restored verbatim.
        assert_eq!(restored.config(), world.config());
        // The compile and the layout are already in place.
        let _ = restored.layout().expect("layout");
        let _ = restored.snapshot().expect("snapshot");
        // The blob round-trips through the restore path unchanged.
        assert_eq!(
            restored.export_state().expect("re-exports").as_bytes(),
            blob.as_bytes()
        );

        // The restored world continues on the same trajectory.
        world.advance_for(0.1).unwrap();
        restored.advance_for(0.1).unwrap();
        assert_eq!(
            node_value(&mut world, NodeId::new(2)).to_bits(),
            node_value(&mut restored, NodeId::new(2)).to_bits()
        );
        assert_eq!(
            world.state().step_count,
            restored.state().step_count,
            "the restore must not replay or skip steps"
        );
    }

    #[test]
    fn restore_carries_the_config_and_rejects_a_damaged_blob() {
        let mut source_config = config();
        source_config.atol = 1e-12;
        source_config.h_mode = HMode::Full;
        let mut world = World::new(source_config.clone());
        world.load(netlist()).unwrap();
        world.advance_for(0.1).unwrap();
        let blob = world.export_state().unwrap();

        // The configuration is part of the blob; restore needs no caller copy.
        let restored = World::restore(blob.clone()).unwrap();
        assert_eq!(restored.config(), &source_config);

        // A damaged digest is rejected before anything is compiled.
        let mut damaged_digest = blob.clone();
        damaged_digest.bytes[1] ^= 0xff;
        let error = World::restore(damaged_digest).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateDigestMismatch));

        // A bad format version is rejected up front.
        let mut bad_version = blob.clone();
        bad_version.bytes[0] = 99;
        let error = World::restore(bad_version).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateVersionMismatch));

        // A truncated or garbage blob fails with diagnostics, never a panic.
        let mut truncated = blob.clone();
        truncated.bytes.truncate(20);
        let error = World::restore(truncated).unwrap_err();
        assert!(error.iter().all(|diagnostic| diagnostic.is_error()));
        let error = World::restore(StateBlob::from_bytes(vec![1, 2, 3])).unwrap_err();
        assert!(error.iter().all(|diagnostic| diagnostic.is_error()));

        // The source world is untouched and still exports.
        assert!(world.export_state().is_ok());
    }

    #[test]
    fn config_encoding_is_canonical() {
        let mut source = config();
        source.step_levels = vec![0.05, 0.1];
        let mut world = World::new(source.clone());
        world.load(netlist()).unwrap();
        let blob = world.export_state().unwrap();

        let restored = World::restore(blob.clone()).unwrap();
        assert_eq!(restored.config().step_levels, vec![0.05, 0.1]);

        // A world with the same configuration in a different table order
        // accepts the blob: the encoding (and the digest) are canonical.
        let mut unsorted = source;
        unsorted.step_levels = vec![0.1, 0.05];
        let mut other = World::new(unsorted);
        other.load(netlist()).unwrap();
        other.import_state(blob).expect("canonical config matches");
    }

    #[test]
    fn export_and_import_are_gated_while_edits_are_pending() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        let blob = world.export_state().unwrap();
        world
            .modify_element(ElementId::new(1), ElementData::resistor(2.0))
            .unwrap();
        let error = world.export_state().unwrap_err();
        assert_eq!(error[0].code, Code::EditsPending);
        let error = world.import_state(blob).unwrap_err();
        assert_eq!(error[0].code, Code::EditsPending);
        world.finish_edits().unwrap();
        world.export_state().expect("exports after the commit");
    }

    #[test]
    fn import_rejects_a_different_config_or_netlist() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world.advance_for(0.1).unwrap();
        let blob = world.export_state().unwrap();

        let mut different_config = config();
        different_config.atol = 1e-12;
        different_config.step_levels.push(0.2);
        let mut other = World::new(different_config);
        other.load(netlist()).unwrap();
        let error = other.import_state(blob.clone()).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateDigestMismatch));

        let mut changed = netlist();
        let resistor = ElementId::new(1);
        changed
            .replace_element_data(resistor, ElementData::resistor(2.0))
            .unwrap();
        let mut other = World::new(config());
        other.load(changed).unwrap();
        let error = other.import_state(blob).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateDigestMismatch));
    }

    #[test]
    fn malformed_blobs_are_rejected_without_panicking() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        let blob = world.export_state().unwrap();
        let mut truncated = blob.clone();
        truncated.bytes.truncate(10);
        let error = world.import_state(truncated).unwrap_err();
        assert!(error.iter().all(|diagnostic| diagnostic.is_error()));

        let mut bad_version = blob.clone();
        bad_version.bytes[0] = 99;
        let error = world.import_state(bad_version).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateVersionMismatch));
    }

    #[derive(Debug)]
    struct Weird;

    impl crate::model::ElementOp for Weird {
        fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
            spec.clear();
            spec.name = "weird".into();
        }
        fn compile_plan(
            &self,
            _spec: &crate::model::ElementSpec,
            _ctx: crate::model::PlanCtx<'_>,
            plan: &mut crate::model::ElementPlan,
        ) {
            plan.clear();
        }
        fn fill_coefficients(
            &self,
            _ctx: crate::model::StampCtx,
            plan: &crate::model::ElementPlan,
            out: &mut crate::model::Coefficients,
        ) {
            out.prepare(plan);
        }
        fn sources<'a>(
            &self,
            _ctx: crate::model::SourceCtx<'a>,
        ) -> (&'a [f64], &'a crate::linalg::Mat) {
            (&[], &crate::model::ctx::EMPTY_MAT)
        }
        fn residual<'a>(
            &self,
            _ctx: crate::model::ResidualCtx<'a>,
        ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
            (
                &[],
                &crate::model::ctx::EMPTY_MAT,
                &crate::model::ctx::EMPTY_MAT,
            )
        }
        fn outputs<'a>(
            &self,
            _ctx: crate::model::OutputCtx<'a>,
        ) -> (&'a [f64], &'a [crate::diag::Code]) {
            (&[], &[])
        }
        fn clone_box(&self) -> Box<dyn crate::model::ElementOp> {
            Box::new(Weird)
        }
    }

    #[test]
    fn dynamic_elements_cannot_be_exported() {
        let mut world = World::new(Config::default());
        world
            .add_element(ElementData::dynamic(Box::new(Weird)))
            .unwrap();
        world.finish_edits().unwrap();
        let error = world.export_state().unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::StateEncodingUnsupported));
    }
}
