//! Record and replay of the renderer → main stream (`IT-DET-011`).
//!
//! The format is a test/tool artifact, never a product protocol. A recording is
//! two things: the exact wire bytes the renderer sent per tick, and the
//! wall-clock `dt` of every tick (the `dt` sequence is an input to the main
//! loop, so a replay without it would run different step counts). Replaying
//! re-queues every frame at its recorded tick with the recorded `dt`, so the
//! main loop sees the same schedule, and checks that every command or file
//! request is answered.

use ccineud_common::proto::{self, DocId, FileOp, RenderMsg};

use crate::harness::Harness;

const MAGIC: &str = "CCRP";
const VERSION: u32 = 1;

/// What the replayer waits for after one recorded message.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Expect {
    /// No dedicated answer (handshake, UI blob, terrain request, quit, …).
    None,
    /// A `Cmd`/`Ops` batch answered by an `Ack` for `(doc, req)`.
    Ack {
        /// Document the batch targeted.
        doc: DocId,
        /// Request number.
        req: u32,
    },
    /// A file command answered by a `FileResult` for `req`.
    FileResult {
        /// Request number.
        req: u32,
    },
}

impl Expect {
    fn token(self) -> String {
        match self {
            Expect::None => "none".to_owned(),
            Expect::Ack { doc, req } => format!("ack,{},{}", doc.0, req),
            Expect::FileResult { req } => format!("file,{req}"),
        }
    }

    fn parse(token: &str) -> Result<Expect, ReplayError> {
        if token == "none" {
            return Ok(Expect::None);
        }
        let mut parts = token.split(',');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("ack"), Some(doc), Some(req)) => {
                let doc = doc
                    .parse::<u64>()
                    .map_err(|_| ReplayError::Malformed("bad doc id"))?;
                let req = req
                    .parse::<u32>()
                    .map_err(|_| ReplayError::Malformed("bad request"))?;
                if parts.next().is_some() {
                    return Err(ReplayError::Malformed("trailing answer fields"));
                }
                Ok(Expect::Ack {
                    doc: DocId(doc),
                    req,
                })
            }
            (Some("file"), Some(req), None) => {
                let req = req
                    .parse::<u32>()
                    .map_err(|_| ReplayError::Malformed("bad request"))?;
                Ok(Expect::FileResult { req })
            }
            _ => Err(ReplayError::Malformed("bad answer token")),
        }
    }
}

/// One recorded renderer frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayEntry {
    /// Tick the frame was queued in.
    pub tick: u64,
    /// Answer the frame must produce.
    pub expect: Expect,
    /// Encoded frame.
    pub bytes: Vec<u8>,
}

/// A recorded renderer → main stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReplayFile {
    ticks: Vec<(u64, f64)>,
    entries: Vec<ReplayEntry>,
}

/// Why a replay could not be trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The text form is not a valid replay file.
    Malformed(&'static str),
    /// The harness already ran past a recorded tick: the boot drifted.
    Ahead {
        /// Recorded tick.
        tick: u64,
        /// Harness tick when the frame had to be queued.
        at: u64,
    },
    /// The harness exited before the recorded stream was replayed.
    Exited {
        /// Recorded tick.
        tick: u64,
    },
    /// A recorded request was not answered.
    MissingAnswer {
        /// Tick the request was queued in.
        tick: u64,
    },
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplayError::Malformed(reason) => write!(f, "malformed replay file: {reason}"),
            ReplayError::Ahead { tick, at } => {
                write!(f, "replay drifted: tick {tick} recorded, harness at {at}")
            }
            ReplayError::Exited { tick } => write!(f, "the harness exited before tick {tick}"),
            ReplayError::MissingAnswer { tick } => {
                write!(f, "a request queued at tick {tick} was not answered")
            }
        }
    }
}

impl std::error::Error for ReplayError {}

impl ReplayFile {
    /// An empty recording.
    pub fn new() -> ReplayFile {
        ReplayFile::default()
    }

    /// Records the `dt` used by one tick.
    pub fn record_tick(&mut self, tick: u64, dt: f64) {
        self.ticks.push((tick, dt));
    }

    /// Records one frame queued at `tick`.
    pub fn record_message(&mut self, tick: u64, bytes: &[u8]) {
        let expect = expect_of(bytes);
        self.entries.push(ReplayEntry {
            tick,
            expect,
            bytes: bytes.to_vec(),
        });
    }

    /// The recorded ticks and their wall-clock deltas.
    pub fn ticks(&self) -> &[(u64, f64)] {
        &self.ticks
    }

    /// The recorded frames in queue order.
    pub fn entries(&self) -> &[ReplayEntry] {
        &self.entries
    }

    /// Number of recorded frames.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing was recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Replays the recording: every tick with its recorded `dt`, every frame at
    /// its recorded tick, then one answer check per request.
    ///
    /// The harness must be at the same point as when the recording started (a
    /// fresh instance that has run the same boot).
    pub fn replay(&self, harness: &mut Harness) -> Result<(), ReplayError> {
        let mut pending: Vec<(u64, Expect)> = Vec::new();
        let mut index = 0;
        for (tick, dt) in &self.ticks {
            if harness.tick_count() > *tick {
                return Err(ReplayError::Ahead {
                    tick: *tick,
                    at: harness.tick_count(),
                });
            }
            while harness.tick_count() < *tick {
                if harness.exited() {
                    return Err(ReplayError::Exited { tick: *tick });
                }
                harness.tick_dt(*dt);
            }
            while index < self.entries.len() && self.entries[index].tick <= *tick {
                let entry = &self.entries[index];
                harness.push_raw(entry.bytes.clone());
                pending.push((entry.tick, entry.expect));
                index += 1;
            }
            if harness.exited() {
                break;
            }
            harness.tick_dt(*dt);
        }
        if index < self.entries.len() {
            return Err(ReplayError::Exited {
                tick: self.entries[index].tick,
            });
        }
        for (tick, expect) in pending {
            match expect {
                Expect::None => {}
                Expect::Ack { doc, req } => {
                    if harness.peer_mut().take_ack(doc, req).is_none() {
                        return Err(ReplayError::MissingAnswer { tick });
                    }
                }
                Expect::FileResult { req } => {
                    if harness.peer_mut().take_file_result(req).is_none() {
                        return Err(ReplayError::MissingAnswer { tick });
                    }
                }
            }
        }
        Ok(())
    }

    /// Renders the recording as text: a header line, one `t` line per tick and
    /// one `m` line per frame.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("{MAGIC} {VERSION}\n"));
        for (tick, dt) in &self.ticks {
            out.push_str(&format!("t {tick} {}\n", hex(&dt.to_bits().to_le_bytes())));
        }
        for entry in &self.entries {
            out.push_str(&format!(
                "m {} {} {}\n",
                entry.tick,
                entry.expect.token(),
                hex(&entry.bytes)
            ));
        }
        out
    }

    /// Parses the text form produced by [`ReplayFile::to_text`].
    pub fn from_text(text: &str) -> Result<ReplayFile, ReplayError> {
        let mut lines = text.lines();
        let header = lines.next().ok_or(ReplayError::Malformed("empty file"))?;
        let mut parts = header.split_whitespace();
        if parts.next() != Some(MAGIC) {
            return Err(ReplayError::Malformed("bad magic"));
        }
        match parts.next().map(str::parse::<u32>) {
            Some(Ok(VERSION)) => {}
            _ => return Err(ReplayError::Malformed("bad version")),
        }
        if parts.next().is_some() {
            return Err(ReplayError::Malformed("trailing header fields"));
        }
        let mut file = ReplayFile::new();
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let mut fields = line.split_whitespace();
            let kind = fields.next().ok_or(ReplayError::Malformed("empty line"))?;
            let tick = fields
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or(ReplayError::Malformed("bad tick"))?;
            match kind {
                "t" => {
                    let bits = unhex(fields.next().ok_or(ReplayError::Malformed("missing dt"))?)?;
                    let bits: [u8; 8] = bits
                        .try_into()
                        .map_err(|_| ReplayError::Malformed("bad dt width"))?;
                    file.record_tick(tick, f64::from_bits(u64::from_le_bytes(bits)));
                }
                "m" => {
                    let expect = Expect::parse(
                        fields.next().ok_or(ReplayError::Malformed("missing expect"))?,
                    )?;
                    let bytes =
                        unhex(fields.next().ok_or(ReplayError::Malformed("missing frame"))?)?;
                    file.entries.push(ReplayEntry {
                        tick,
                        expect,
                        bytes,
                    });
                }
                _ => return Err(ReplayError::Malformed("unknown line kind")),
            }
            if fields.next().is_some() {
                return Err(ReplayError::Malformed("trailing fields"));
            }
        }
        Ok(file)
    }
}

/// The answer a frame has to draw, derived from the decoded message.
fn expect_of(bytes: &[u8]) -> Expect {
    match proto::decode_render(bytes) {
        Ok((_, RenderMsg::Cmd { doc, req, .. })) => Expect::Ack { doc, req },
        Ok((_, RenderMsg::Ops { doc, req, .. })) => Expect::Ack { doc, req },
        // A successful quit exits without a file result.
        Ok((
            _,
            RenderMsg::FileCmd {
                op: FileOp::Quit { .. },
                ..
            },
        )) => Expect::None,
        Ok((_, RenderMsg::FileCmd { req, .. })) => Expect::FileResult { req },
        _ => Expect::None,
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(nibble(byte >> 4));
        out.push(nibble(byte & 0xf));
    }
    out
}

fn nibble(value: u8) -> char {
    match value {
        0..=9 => char::from(b'0' + value),
        _ => char::from(b'a' + value - 10),
    }
}

fn unhex(text: &str) -> Result<Vec<u8>, ReplayError> {
    if text.len() % 2 != 0 {
        return Err(ReplayError::Malformed("odd hex length"));
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let mut digits = text.bytes();
    while let (Some(high), Some(low)) = (digits.next(), digits.next()) {
        let high = from_hex(high)?;
        let low = from_hex(low)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}

fn from_hex(byte: u8) -> Result<u8, ReplayError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ReplayError::Malformed("bad hex digit")),
    }
}
