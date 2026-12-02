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
//!
//! The codecs are generic over [`ccineud_util::io::Read`] and
//! [`ccineud_util::io::Write`]: [`World::export_state_to`] streams the blob
//! into any sink, and [`World::import_state_from`] / [`World::restore_from`]
//! decode from any source, so a caller can go through a file without buffering
//! the blob twice. Any I/O failure is reported as [`Code::MalformedState`].

use ccineud_util::io::{
    at_end, read_bool, read_bytes, read_f64, read_to_end, read_u16, read_u32, read_u64, read_u8,
    read_vec, write_bool, write_bytes, write_f64, write_u16, write_u32, write_u64, write_u8, Read,
    Write,
};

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
        let mut bytes = Vec::new();
        self.export_state_to(&mut bytes)?;
        Ok(StateBlob { bytes })
    }

    /// Streams the archive blob into `sink`.
    ///
    /// Only the canonical configuration and netlist are buffered (the digest
    /// has to be written before them); everything else is written straight
    /// through. If the sink fails, the bytes written so far stay with it and
    /// the call reports `Code::MalformedState`.
    pub fn export_state_to<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        self.encode_archive(sink).map_err(failure)
    }

    fn encode_archive<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodeOrIoError<W::Err>> {
        let mut config_bytes = Vec::new();
        encode_config_code(self.config_ref(), &mut config_bytes).map_err(CodeOrIoError::Code)?;
        let mut netlist_bytes = Vec::new();
        encode_netlist_code(self.netlist(), &mut netlist_bytes).map_err(CodeOrIoError::Code)?;
        let digest = digest(&netlist_bytes, &config_bytes);

        write_u8(sink, FORMAT_VERSION)?;
        write_bytes(sink, &digest)?;
        write_bytes(sink, &config_bytes)?;
        write_bytes(sink, &netlist_bytes)?;
        encode_events(&self.events, sink)?;
        encode_state(
            &self.state,
            self.next_omega_update(),
            self.implicit_until(),
            sink,
        )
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
        let mut source: &[u8] = &blob.bytes;
        let version = read_u8(&mut source).map_err(io_failure)?;
        if version != FORMAT_VERSION {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)]);
        }
        let mut stored_digest = [0u8; 16];
        read_bytes(&mut source, &mut stored_digest).map_err(io_failure)?;

        let config = decode_config_code(&mut source).map_err(encoding_error)?;
        let config_diagnostics = config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let netlist = decode_netlist_code(&mut source).map_err(encoding_error)?;
        // Bind the configuration and netlist carried by the blob before paying
        // for a compile; `import_state` checks the same digest again against
        // the values it decodes from the blob.
        let mut netlist_bytes = Vec::new();
        encode_netlist_code(&netlist, &mut netlist_bytes).map_err(encoding_error)?;
        let mut config_bytes = Vec::new();
        encode_config_code(&config, &mut config_bytes).map_err(encoding_error)?;
        if digest(&netlist_bytes, &config_bytes) != stored_digest {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        let mut world = World::new(config);
        world.load(netlist)?;
        world.import_state(blob)?;
        Ok(world)
    }

    /// Restores a world from any archive byte source.
    ///
    /// The blob has to be decoded twice (the netlist is compiled before the
    /// state is installed), so the whole stream is buffered first. Any I/O
    /// failure reports `Code::MalformedState`.
    pub fn restore_from<R: Read + ?Sized>(source: &mut R) -> Result<World, Diagnostics> {
        let bytes = read_to_end(source).map_err(io_failure)?;
        World::restore(StateBlob::from_bytes(bytes))
    }

    /// Imports an archive blob into a world with the same netlist and config.
    pub fn import_state(&mut self, blob: StateBlob) -> Result<(), Diagnostics> {
        let mut source: &[u8] = &blob.bytes;
        self.import_state_from(&mut source)
    }

    /// Imports an archive from any byte source.
    ///
    /// Any I/O failure reports `Code::MalformedState`; a truncated blob is one
    /// of them.
    pub fn import_state_from<R: Read + ?Sized>(
        &mut self,
        source: &mut R,
    ) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        let version = read_u8(source).map_err(io_failure)?;
        if version != FORMAT_VERSION {
            return Err(vec![Diagnostic::error(Code::StateVersionMismatch)]);
        }
        let mut stored_digest = [0u8; 16];
        read_bytes(source, &mut stored_digest).map_err(io_failure)?;

        // The blob carries its configuration. Importing it into a world with a
        // different configuration would install a state that was produced under
        // other solver parameters, so reject it explicitly before the digest
        // check (which would reject it anyway).
        let stored_config = decode_config_code(source).map_err(encoding_error)?;
        let mut stored_config_bytes = Vec::new();
        encode_config_code(&stored_config, &mut stored_config_bytes).map_err(encoding_error)?;
        let mut current_config_bytes = Vec::new();
        encode_config_code(self.config_ref(), &mut current_config_bytes).map_err(encoding_error)?;
        if stored_config_bytes != current_config_bytes {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)
                .with_message("archive configuration does not match the world")]);
        }

        let mut netlist_bytes = Vec::new();
        encode_netlist_code(self.netlist(), &mut netlist_bytes).map_err(encoding_error)?;
        let current = digest(&netlist_bytes, &stored_config_bytes);
        if current != stored_digest {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        // Decode and cross-check the netlist carried by the blob. The digest
        // already binds it, but decoding keeps malformed blobs from reaching
        // the state installation.
        let decoded_netlist = decode_netlist_code(source).map_err(encoding_error)?;
        let mut decoded_bytes = Vec::new();
        encode_netlist_code(&decoded_netlist, &mut decoded_bytes).map_err(encoding_error)?;
        let mut expected = Vec::new();
        encode_netlist_code(self.netlist(), &mut expected).map_err(encoding_error)?;
        if decoded_bytes != expected {
            return Err(vec![Diagnostic::error(Code::StateDigestMismatch)]);
        }

        let events = decode_events_code(source).map_err(encoding_error)?;
        let decoded = decode_state_code(source).map_err(encoding_error)?;
        if !at_end(source).map_err(io_failure)? {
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

/// An archive failure: either a semantic code or an I/O failure.
///
/// The codec functions are generic over the byte source/sink, so their I/O
/// error type is `R::Err` / `W::Err`; the semantic failures are already a
/// [`Code`]. Carrying both lets the codecs use `?` on every helper call and
/// leaves the collapse onto `Code::MalformedState` to the `*_code` wrappers
/// and to [`failure`].
#[derive(Debug)]
enum CodeOrIoError<E> {
    /// The archive content is invalid; the code says why.
    Code(Code),
    /// The byte source or sink failed.
    IoError(E),
}

impl<E> From<E> for CodeOrIoError<E> {
    fn from(error: E) -> CodeOrIoError<E> {
        CodeOrIoError::IoError(error)
    }
}

impl<E> From<CodeOrIoError<E>> for Code {
    fn from(error: CodeOrIoError<E>) -> Code {
        match error {
            CodeOrIoError::Code(code) => code,
            CodeOrIoError::IoError(_) => Code::MalformedState,
        }
    }
}

/// An archive value that cannot represent the current netlist.
fn unsupported<E>() -> CodeOrIoError<E> {
    CodeOrIoError::Code(Code::StateEncodingUnsupported)
}

/// Maps an archive failure onto diagnostics.
fn failure<E>(error: CodeOrIoError<E>) -> Diagnostics {
    vec![Diagnostic::error(Code::from(error))]
}

/// Maps a raw I/O failure onto a diagnostic.
fn io_failure<E>(_: E) -> Diagnostics {
    vec![Diagnostic::error(Code::MalformedState)]
}

fn encoding_error(code: Code) -> Diagnostics {
    vec![Diagnostic::error(code)]
}

// ---------------------------------------------------------------------------
// State encoding
// ---------------------------------------------------------------------------

fn encode_state<W: Write + ?Sized>(
    state: &crate::run::State,
    next_omega_update: f64,
    implicit_until: f64,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    write_f64(w, state.t)?;
    write_f64(w, state.phi)?;
    write_f64(w, state.omega)?;
    write_f64(w, state.dt)?;
    write_u8(
        w,
        match state.scheme {
            Scheme::Trapezoidal => 0,
            Scheme::ImplicitEuler => 1,
        },
    )?;
    write_u64(w, state.step_count)?;
    write_u64(w, state.rejected_steps)?;
    write_u64(w, state.refactorizations)?;
    write_u64(w, state.event_cursor as u64)?;
    encode_f64_slice(&state.x_dc, w)?;
    write_u32(w, state.x_ac.len() as u32)?;
    for value in &state.x_ac {
        write_f64(w, value.re)?;
        write_f64(w, value.im)?;
    }
    encode_f64_slice(&state.u, w)?;
    encode_f64_slice(&state.u_prev, w)?;
    encode_f64_slice(&state.z, w)?;
    encode_f64_slice(&state.y, w)?;
    encode_f64_slice(&state.y_prev, w)?;
    encode_f64_slice(&state.columns, w)?;
    // Run-schedule state (`State` itself does not own these two fields).
    write_f64(w, next_omega_update)?;
    write_f64(w, implicit_until)?;
    // Warnings of the last accepted step.
    encode_diagnostics(&state.warnings, w)
}

/// A decoded state plus the two schedule fields owned by the `World`.
struct DecodedState {
    state: crate::run::State,
    next_omega_update: f64,
    implicit_until: f64,
}

fn decode_state<R: Read + ?Sized>(r: &mut R) -> Result<DecodedState, CodeOrIoError<R::Err>> {
    let t = read_f64(r)?;
    let phi = read_f64(r)?;
    let omega = read_f64(r)?;
    let dt = read_f64(r)?;
    let scheme = match read_u8(r)? {
        0 => Scheme::Trapezoidal,
        1 => Scheme::ImplicitEuler,
        _ => return Err(unsupported()),
    };
    let step_count = read_u64(r)?;
    let rejected_steps = read_u64(r)?;
    let refactorizations = read_u64(r)?;
    let event_cursor = read_u64(r)? as usize;
    let x_dc = decode_f64_slice(r)?;
    let ac_count = read_u32(r)? as usize;
    let mut x_ac = Vec::new();
    for _ in 0..ac_count {
        let re = read_f64(r)?;
        let im = read_f64(r)?;
        x_ac.push(Complex64::new(re, im));
    }
    let u = decode_f64_slice(r)?;
    let u_prev = decode_f64_slice(r)?;
    let z = decode_f64_slice(r)?;
    let y = decode_f64_slice(r)?;
    let y_prev = decode_f64_slice(r)?;
    let columns = decode_f64_slice(r)?;
    let next_omega_update = read_f64(r)?;
    let implicit_until = read_f64(r)?;
    let warnings = decode_diagnostics(r)?;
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

fn decode_state_code<R: Read + ?Sized>(r: &mut R) -> Result<DecodedState, Code> {
    decode_state(r).map_err(Code::from)
}

fn encode_diagnostics<W: Write + ?Sized>(
    items: &[Diagnostic],
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    write_u32(w, items.len() as u32)?;
    for item in items {
        write_u8(w, item.severity as u8)?;
        write_u16(w, item.code.as_u16())?;
        write_u32(w, item.nodes.len() as u32)?;
        for node in &item.nodes {
            write_u32(w, node.index)?;
        }
        write_u32(w, item.elements.len() as u32)?;
        for element in &item.elements {
            write_u32(w, element.index)?;
        }
        write_u32(w, item.message.len() as u32)?;
        write_bytes(w, item.message.as_bytes())?;
    }
    Ok(())
}

fn decode_diagnostics<R: Read + ?Sized>(
    r: &mut R,
) -> Result<Vec<Diagnostic>, CodeOrIoError<R::Err>> {
    let count = read_u32(r)? as usize;
    let mut items = Vec::new();
    for _ in 0..count {
        let severity = match read_u8(r)? {
            0 => Severity::Error,
            1 => Severity::Warning,
            2 => Severity::Info,
            _ => return Err(unsupported()),
        };
        let code = Code::from_u16(read_u16(r)?).ok_or(unsupported())?;
        let node_count = read_u32(r)? as usize;
        let mut nodes = Vec::new();
        for _ in 0..node_count {
            nodes.push(crate::ids::NodeId::new(read_u32(r)?));
        }
        let element_count = read_u32(r)? as usize;
        let mut elements = Vec::new();
        for _ in 0..element_count {
            elements.push(crate::ids::ElementId::new(read_u32(r)?));
        }
        let message_len = read_u32(r)? as usize;
        let message = read_vec(r, message_len)?;
        let message = String::from_utf8(message).map_err(|_| unsupported())?;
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

fn encode_f64_slice<W: Write + ?Sized>(
    values: &[f64],
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    write_u32(w, values.len() as u32)?;
    for value in values {
        write_f64(w, *value)?;
    }
    Ok(())
}

fn decode_f64_slice<R: Read + ?Sized>(r: &mut R) -> Result<Vec<f64>, CodeOrIoError<R::Err>> {
    let count = read_u32(r)? as usize;
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(read_f64(r)?);
    }
    Ok(values)
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

fn encode_events<W: Write + ?Sized>(
    events: &[super::Event],
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    write_u32(w, events.len() as u32)?;
    for event in events {
        write_f64(w, event.time)?;
        write_u32(w, event.element.index)?;
        encode_element_data(&event.data, w)?;
    }
    Ok(())
}

fn decode_events<R: Read + ?Sized>(r: &mut R) -> Result<Vec<super::Event>, CodeOrIoError<R::Err>> {
    let count = read_u32(r)? as usize;
    let mut events = Vec::new();
    for _ in 0..count {
        let time = read_f64(r)?;
        let element = ElementId::new(read_u32(r)?);
        let data = decode_element_data(r)?;
        events.push(super::Event {
            time,
            element,
            data,
        });
    }
    Ok(events)
}

fn decode_events_code<R: Read + ?Sized>(r: &mut R) -> Result<Vec<super::Event>, Code> {
    decode_events(r).map_err(Code::from)
}

// ---------------------------------------------------------------------------
// Netlist
// ---------------------------------------------------------------------------

fn encode_netlist<W: Write + ?Sized>(
    netlist: &Netlist,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    let node_slots = netlist.nodes.capacity();
    write_u32(w, node_slots as u32)?;
    for index in 0..node_slots {
        match netlist.nodes.entry(index as u32) {
            Some(Entry::Occupied { value }) => {
                write_u8(w, 1)?;
                write_bool(w, value.is_prefered_reference)?;
                write_u32(w, value.terminals.len() as u32)?;
                for terminal in value.terminals.iter() {
                    write_u32(w, terminal.element_id.index)?;
                    write_u32(w, terminal.terminal_id)?;
                }
            }
            _ => write_u8(w, 0)?,
        }
    }
    let element_slots = netlist.elements.capacity();
    write_u32(w, element_slots as u32)?;
    for index in 0..element_slots {
        match netlist.elements.entry(index as u32) {
            Some(Entry::Occupied { value }) => {
                write_u8(w, 1)?;
                write_u32(w, value.terminals.len() as u32)?;
                for terminal in &value.terminals {
                    match terminal {
                        Some(node) => {
                            write_u8(w, 1)?;
                            write_u32(w, node.index)?;
                        }
                        None => write_u8(w, 0)?,
                    }
                }
                encode_element_data(&value.data, w)?;
            }
            _ => write_u8(w, 0)?,
        }
    }
    Ok(())
}

fn encode_netlist_code<W: Write + ?Sized>(netlist: &Netlist, w: &mut W) -> Result<(), Code> {
    encode_netlist(netlist, w).map_err(Code::from)
}

fn decode_netlist<R: Read + ?Sized>(r: &mut R) -> Result<Netlist, CodeOrIoError<R::Err>> {
    let node_slots = read_u32(r)? as usize;
    let mut node_entries = Vec::new();
    for _ in 0..node_slots {
        match read_u8(r)? {
            0 => node_entries.push(Entry::Vacant { next: None }),
            _ => {
                let preferred = read_bool(r)?;
                let count = read_u32(r)? as usize;
                let mut terminals = crate::ids::Set::new();
                for _ in 0..count {
                    let element = ElementId::new(read_u32(r)?);
                    let terminal = read_u32(r)?;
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
    let element_slots = read_u32(r)? as usize;
    let mut element_entries = Vec::new();
    for _ in 0..element_slots {
        match read_u8(r)? {
            0 => element_entries.push(Entry::Vacant { next: None }),
            _ => {
                let count = read_u32(r)? as usize;
                let mut terminals = Vec::new();
                for _ in 0..count {
                    let present = read_u8(r)?;
                    if present == 0 {
                        terminals.push(None);
                    } else {
                        terminals.push(Some(NodeId::new(read_u32(r)?)));
                    }
                }
                let data = decode_element_data(r)?;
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

fn decode_netlist_code<R: Read + ?Sized>(r: &mut R) -> Result<Netlist, Code> {
    decode_netlist(r).map_err(Code::from)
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

fn encode_element_data<W: Write + ?Sized>(
    data: &ElementData,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    match data {
        ElementData::Resistor { r } => {
            write_u8(w, TAG_RESISTOR)?;
            write_f64(w, *r)?;
        }
        ElementData::Capacitor { c } => {
            write_u8(w, TAG_CAPACITOR)?;
            write_f64(w, *c)?;
        }
        ElementData::ResistorNetwork { r } => {
            write_u8(w, TAG_RESISTOR_NETWORK)?;
            encode_mat(r, w)?;
        }
        ElementData::CapacitorNetwork { c } => {
            write_u8(w, TAG_CAPACITOR_NETWORK)?;
            encode_mat(c, w)?;
        }
        ElementData::MutualNetwork(network) => {
            write_u8(w, TAG_MUTUAL)?;
            write_u32(w, network.r().len() as u32)?;
            for value in network.r() {
                write_f64(w, *value)?;
            }
            write_f64(w, network.l0())?;
            encode_mat(network.l0m(), w)?;
        }
        ElementData::Source { form, dc, ac } => {
            write_u8(w, TAG_SOURCE)?;
            write_u8(
                w,
                match form {
                    SourceForm::Voltage => 0,
                    SourceForm::Current => 1,
                },
            )?;
            encode_waveform_option(dc.as_ref(), w)?;
            encode_waveform_option(ac.as_ref(), w)?;
        }
        ElementData::Generator(generator) => {
            write_u8(w, TAG_GENERATOR)?;
            write_u32(w, generator.n)?;
            write_f64(w, generator.flux)?;
            write_u32(w, generator.p)?;
            write_f64(w, generator.j)?;
            write_f64(w, generator.d)?;
            write_f64(w, generator.k_g)?;
            write_f64(w, generator.p_m)?;
            write_f64(w, generator.t_max)?;
            write_f64(w, generator.omega_ref)?;
            write_f64(w, generator.freq_weight)?;
        }
        ElementData::Vsc(vsc) => {
            write_u8(w, TAG_VSC)?;
            write_u32(w, vsc.n)?;
            write_f64(w, vsc.beta)?;
            write_f64(w, vsc.k_i)?;
            write_f64(w, vsc.tau_i)?;
            write_f64(w, vsc.p_max)?;
            write_f64(w, vsc.i_max)?;
            write_f64(w, vsc.p_loss)?;
            write_f64(w, vsc.u_dc_ref)?;
            write_f64(w, vsc.q_ref)?;
            write_f64(w, vsc.k_aw)?;
        }
        ElementData::Lcc(lcc) => {
            write_u8(w, TAG_LCC)?;
            write_u32(w, lcc.n)?;
            write_u32(w, lcc.n_bridges)?;
            write_f64(w, lcc.alpha_min)?;
            write_f64(w, lcc.alpha_max)?;
            write_f64(w, lcc.i_max)?;
            write_f64(w, lcc.p_loss)?;
            write_f64(w, lcc.gamma_ref)?;
            write_f64(w, lcc.i_d_ref)?;
            write_f64(w, lcc.k_r)?;
            write_f64(w, lcc.beta_r)?;
            write_f64(w, lcc.k_aw)?;
            write_bool(w, lcc.inverter)?;
        }
        ElementData::Dynamic(_) => return Err(unsupported()),
    }
    Ok(())
}

fn decode_element_data<R: Read + ?Sized>(r: &mut R) -> Result<ElementData, CodeOrIoError<R::Err>> {
    match read_u8(r)? {
        TAG_RESISTOR => Ok(ElementData::Resistor { r: read_f64(r)? }),
        TAG_CAPACITOR => Ok(ElementData::Capacitor { c: read_f64(r)? }),
        TAG_RESISTOR_NETWORK => Ok(ElementData::ResistorNetwork { r: decode_mat(r)? }),
        TAG_CAPACITOR_NETWORK => Ok(ElementData::CapacitorNetwork { c: decode_mat(r)? }),
        TAG_MUTUAL => {
            let count = read_u32(r)? as usize;
            let mut values = Vec::new();
            for _ in 0..count {
                values.push(read_f64(r)?);
            }
            let l0 = read_f64(r)?;
            let l0m = decode_mat(r)?;
            Ok(ElementData::MutualNetwork(MutualNetwork::new(
                values, l0, l0m,
            )))
        }
        TAG_SOURCE => {
            let form = match read_u8(r)? {
                0 => SourceForm::Voltage,
                1 => SourceForm::Current,
                _ => return Err(unsupported()),
            };
            let dc = decode_waveform_option(r)?;
            let ac = decode_waveform_option(r)?;
            Ok(ElementData::Source { form, dc, ac })
        }
        TAG_GENERATOR => {
            let n = read_u32(r)?;
            let flux = read_f64(r)?;
            let p = read_u32(r)?;
            let j = read_f64(r)?;
            let d = read_f64(r)?;
            let k_g = read_f64(r)?;
            let p_m = read_f64(r)?;
            let t_max = read_f64(r)?;
            let omega_ref = read_f64(r)?;
            let freq_weight = read_f64(r)?;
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
            n: read_u32(r)?,
            beta: read_f64(r)?,
            k_i: read_f64(r)?,
            tau_i: read_f64(r)?,
            p_max: read_f64(r)?,
            i_max: read_f64(r)?,
            p_loss: read_f64(r)?,
            u_dc_ref: read_f64(r)?,
            q_ref: read_f64(r)?,
            k_aw: read_f64(r)?,
        })),
        TAG_LCC => Ok(ElementData::Lcc(Lcc {
            n: read_u32(r)?,
            n_bridges: read_u32(r)?,
            alpha_min: read_f64(r)?,
            alpha_max: read_f64(r)?,
            i_max: read_f64(r)?,
            p_loss: read_f64(r)?,
            gamma_ref: read_f64(r)?,
            i_d_ref: read_f64(r)?,
            k_r: read_f64(r)?,
            beta_r: read_f64(r)?,
            k_aw: read_f64(r)?,
            inverter: read_bool(r)?,
        })),
        _ => Err(unsupported()),
    }
}

fn encode_mat<W: Write + ?Sized>(mat: &Mat, w: &mut W) -> Result<(), CodeOrIoError<W::Err>> {
    write_u32(w, mat.rows)?;
    write_u32(w, mat.cols)?;
    write_u32(w, mat.data.len() as u32)?;
    for value in &mat.data {
        write_f64(w, *value)?;
    }
    Ok(())
}

fn decode_mat<R: Read + ?Sized>(r: &mut R) -> Result<Mat, CodeOrIoError<R::Err>> {
    let rows = read_u32(r)?;
    let cols = read_u32(r)?;
    let count = read_u32(r)? as usize;
    let mut data = Vec::new();
    for _ in 0..count {
        data.push(read_f64(r)?);
    }
    Mat::try_new(rows, cols, data).ok_or(unsupported())
}

fn encode_waveform_option<W: Write + ?Sized>(
    value: Option<&Waveform>,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    match value {
        None => write_u8(w, 0)?,
        Some(waveform) => {
            write_u8(w, 1)?;
            encode_waveform(waveform, w)?;
        }
    }
    Ok(())
}

fn decode_waveform_option<R: Read + ?Sized>(
    r: &mut R,
) -> Result<Option<Waveform>, CodeOrIoError<R::Err>> {
    match read_u8(r)? {
        0 => Ok(None),
        1 => Ok(Some(decode_waveform(r)?)),
        _ => Err(unsupported()),
    }
}

fn encode_waveform<W: Write + ?Sized>(
    waveform: &Waveform,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    match waveform {
        Waveform::Const(value) => {
            write_u8(w, 0)?;
            write_f64(w, *value)?;
        }
        Waveform::Sine { amp, freq, phase } => {
            write_u8(w, 1)?;
            write_f64(w, *amp)?;
            write_f64(w, *freq)?;
            write_f64(w, *phase)?;
        }
        Waveform::Step { t0, before, after } => {
            write_u8(w, 2)?;
            write_f64(w, *t0)?;
            write_f64(w, *before)?;
            write_f64(w, *after)?;
        }
        Waveform::Pwl(points) => {
            write_u8(w, 3)?;
            write_u32(w, points.len() as u32)?;
            for (time, value) in points {
                write_f64(w, *time)?;
                write_f64(w, *value)?;
            }
        }
        Waveform::Complex(real, imag) => {
            write_u8(w, 4)?;
            encode_waveform(real, w)?;
            encode_waveform(imag, w)?;
        }
    }
    Ok(())
}

fn decode_waveform<R: Read + ?Sized>(r: &mut R) -> Result<Waveform, CodeOrIoError<R::Err>> {
    match read_u8(r)? {
        0 => Ok(Waveform::Const(read_f64(r)?)),
        1 => Ok(Waveform::Sine {
            amp: read_f64(r)?,
            freq: read_f64(r)?,
            phase: read_f64(r)?,
        }),
        2 => Ok(Waveform::Step {
            t0: read_f64(r)?,
            before: read_f64(r)?,
            after: read_f64(r)?,
        }),
        3 => {
            let count = read_u32(r)? as usize;
            let mut points = Vec::new();
            for _ in 0..count {
                let time = read_f64(r)?;
                let value = read_f64(r)?;
                points.push((time, value));
            }
            Ok(Waveform::Pwl(points))
        }
        4 => Ok(Waveform::Complex(
            Box::new(decode_waveform(r)?),
            Box::new(decode_waveform(r)?),
        )),
        _ => Err(unsupported()),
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
fn encode_config<W: Write + ?Sized>(
    config: &Config,
    w: &mut W,
) -> Result<(), CodeOrIoError<W::Err>> {
    let mut levels = config.step_levels.clone();
    levels.sort_by(f64::total_cmp);
    write_u32(w, levels.len() as u32)?;
    for level in &levels {
        write_f64(w, *level)?;
    }
    write_f64(w, config.atol)?;
    write_f64(w, config.rtol)?;
    write_u32(w, config.max_iter)?;
    write_u32(w, config.max_attempts)?;
    write_f64(w, config.implicit_euler_window)?;
    write_f64(w, config.omega_update_interval)?;
    write_f64(w, config.omega_ref)?;
    write_u8(
        w,
        match config.h_mode {
            HMode::MeasurementRows => 0,
            HMode::Full => 1,
        },
    )?;
    write_bool(w, config.init.channels[0])?;
    write_bool(w, config.init.channels[1])?;
    let mut values: Vec<&InitialValue> = config.init.values.iter().collect();
    values.sort_by_key(|value| init_value_key(value));
    write_u32(w, values.len() as u32)?;
    for value in values {
        write_u8(
            w,
            match value.channel {
                None => 0,
                Some(crate::model::Channel::Dc) => 1,
                Some(crate::model::Channel::Ac) => 2,
            },
        )?;
        match value.target {
            InitTarget::Node(node) => {
                write_u8(w, 0)?;
                write_u32(w, node.index)?;
            }
            InitTarget::Element(element) => {
                write_u8(w, 1)?;
                write_u32(w, element.index)?;
            }
        }
        write_u8(
            w,
            match value.segment {
                Segment::NodeVoltage => 0,
                Segment::GroupCurrent => 1,
                Segment::ExtraUnknown => 2,
                Segment::InterfaceUnknown => 3,
            },
        )?;
        write_u32(w, value.index)?;
        write_f64(w, value.value)?;
    }
    write_u32(w, config.event_capacity as u32)?;
    Ok(())
}

fn encode_config_code<W: Write + ?Sized>(config: &Config, w: &mut W) -> Result<(), Code> {
    encode_config(config, w).map_err(Code::from)
}

fn decode_config<R: Read + ?Sized>(r: &mut R) -> Result<Config, CodeOrIoError<R::Err>> {
    let level_count = read_u32(r)? as usize;
    let mut step_levels = Vec::new();
    for _ in 0..level_count {
        step_levels.push(read_f64(r)?);
    }
    let atol = read_f64(r)?;
    let rtol = read_f64(r)?;
    let max_iter = read_u32(r)?;
    let max_attempts = read_u32(r)?;
    let implicit_euler_window = read_f64(r)?;
    let omega_update_interval = read_f64(r)?;
    let omega_ref = read_f64(r)?;
    let h_mode = match read_u8(r)? {
        0 => HMode::MeasurementRows,
        1 => HMode::Full,
        _ => return Err(unsupported()),
    };
    let channels = [read_bool(r)?, read_bool(r)?];
    let value_count = read_u32(r)? as usize;
    let mut values = Vec::new();
    for _ in 0..value_count {
        let channel = match read_u8(r)? {
            0 => None,
            1 => Some(crate::model::Channel::Dc),
            2 => Some(crate::model::Channel::Ac),
            _ => return Err(unsupported()),
        };
        let target = match read_u8(r)? {
            0 => InitTarget::Node(NodeId::new(read_u32(r)?)),
            1 => InitTarget::Element(ElementId::new(read_u32(r)?)),
            _ => return Err(unsupported()),
        };
        let segment = match read_u8(r)? {
            0 => Segment::NodeVoltage,
            1 => Segment::GroupCurrent,
            2 => Segment::ExtraUnknown,
            3 => Segment::InterfaceUnknown,
            _ => return Err(unsupported()),
        };
        let index = read_u32(r)?;
        let value = read_f64(r)?;
        values.push(InitialValue {
            channel,
            target,
            segment,
            index,
            value,
        });
    }
    let event_capacity = read_u32(r)? as usize;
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

fn decode_config_code<R: Read + ?Sized>(r: &mut R) -> Result<Config, Code> {
    decode_config(r).map_err(Code::from)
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

    struct FailingWriter {
        remaining: usize,
    }

    impl Write for FailingWriter {
        type Err = ();

        fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()> {
            if bytes.len() > self.remaining {
                self.remaining = 0;
                return Err(());
            }
            self.remaining -= bytes.len();
            Ok(())
        }
    }

    struct FailingReader {
        bytes: Vec<u8>,
        position: usize,
        limit: usize,
    }

    impl Read for FailingReader {
        type Err = ();

        fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
            if self.position >= self.limit {
                return Err(());
            }
            let end = (self.position + buf.len())
                .min(self.limit)
                .min(self.bytes.len());
            let count = end - self.position;
            buf[..count].copy_from_slice(&self.bytes[self.position..end]);
            self.position = end;
            Ok(count)
        }

        fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
            let mut filled = 0;
            while filled < buf.len() {
                let count = self.read(&mut buf[filled..])?;
                if count == 0 {
                    return Err(());
                }
                filled += count;
            }
            Ok(())
        }
    }

    #[test]
    fn export_state_to_matches_the_blob() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world.advance_for(0.1).unwrap();
        let blob = world.export_state().unwrap();

        let mut bytes = Vec::new();
        world.export_state_to(&mut bytes).unwrap();
        assert_eq!(bytes, blob.as_bytes());
    }

    #[test]
    fn restore_from_accepts_any_reader() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        world.advance_for(0.1).unwrap();
        let blob = world.export_state().unwrap();

        let mut cursor = std::io::Cursor::new(blob.as_bytes().to_vec());
        let mut restored = World::restore_from(&mut cursor).expect("restores");
        assert_eq!(restored.state().t.to_bits(), world.state().t.to_bits());

        world.advance_for(0.1).unwrap();
        restored.advance_for(0.1).unwrap();
        assert_eq!(
            node_value(&mut world, NodeId::new(2)).to_bits(),
            node_value(&mut restored, NodeId::new(2)).to_bits()
        );
    }

    #[test]
    fn write_failures_report_malformed_state() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        let mut sink = FailingWriter { remaining: 8 };
        let error = world.export_state_to(&mut sink).unwrap_err();
        assert_eq!(error[0].code, Code::MalformedState);
    }

    #[test]
    fn read_failures_report_malformed_state() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        let blob = world.export_state().unwrap();
        let bytes = blob.as_bytes().to_vec();

        let mut source = FailingReader {
            bytes: bytes.clone(),
            position: 0,
            limit: 10,
        };
        let error = world.import_state_from(&mut source).unwrap_err();
        assert_eq!(error[0].code, Code::MalformedState);

        let mut source = FailingReader {
            bytes,
            position: 0,
            limit: 4,
        };
        let error = World::restore_from(&mut source).unwrap_err();
        assert_eq!(error[0].code, Code::MalformedState);
    }

    #[test]
    fn truncated_sources_report_malformed_state() {
        let mut world = World::new(config());
        world.load(netlist()).unwrap();
        let blob = world.export_state().unwrap();

        let mut source: &[u8] = &blob.as_bytes()[..10];
        let error = world.import_state_from(&mut source).unwrap_err();
        assert_eq!(error[0].code, Code::MalformedState);

        let mut source: &[u8] = &blob.as_bytes()[..4];
        let error = World::restore_from(&mut source).unwrap_err();
        assert_eq!(error[0].code, Code::MalformedState);
    }
}
