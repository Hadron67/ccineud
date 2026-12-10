//! Per-connection packet buffer.
//!
//! A [`ChannelBuffer`] is the byte-level half of one session: it splits the
//! incoming stream into packets for the decoder and collects the encoded frames
//! of the outgoing stream. The connection layer owns one buffer per connection
//! and drains the outbox once per tick, usually at the end of the main loop.

use ccineud_util::{
    io::{Decode, Encode},
    packet::Splitter,
};

/// Largest accepted payload of one wire packet, in bytes.
///
/// A length prefix above this value is a protocol error: the connection is
/// closed instead of buffering an unbounded payload.
pub const MAX_PACKET_BYTES: usize = 16 * 1024 * 1024;

/// Failure to consume an inbound byte stream.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// A packet's length prefix exceeds [`MAX_PACKET_BYTES`].
    PacketTooLarge,
    /// A complete packet did not decode into the message type.
    Malformed,
}

impl core::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ChannelError::PacketTooLarge => f.write_str("packet exceeds the size limit"),
            ChannelError::Malformed => f.write_str("packet payload is malformed"),
        }
    }
}

/// Receive and send buffer of one connection.
///
/// The receive side is a [`Splitter`]: the caller feeds arbitrary chunks of the
/// wire stream and receives every complete packet in order. The send side is an
/// append-only byte buffer; frames are encoded in the order they are submitted
/// and handed to the host unchanged.
#[derive(Debug)]
pub struct ChannelBuffer {
    /// Splits the incoming byte stream into packets.
    splitter: Splitter,
    /// Encoded outbound frames, in submission order.
    out_buffer: Vec<u8>,
}

impl ChannelBuffer {
    /// An empty buffer with no buffered input and no pending frame.
    pub fn new() -> ChannelBuffer {
        ChannelBuffer {
            splitter: Splitter::new(),
            out_buffer: Vec::new(),
        }
    }

    /// Feeds received bytes into the splitter and decodes every complete packet,
    /// in stream order.
    ///
    /// Bytes that do not yet form a complete packet stay buffered for the next
    /// call. A packet above [`MAX_PACKET_BYTES`] or one that does not decode is
    /// returned as the error of the whole call; the caller closes the session.
    pub fn on_data<P: Decode>(&mut self, data: &[u8]) -> Result<Vec<P>, ChannelError> {
        let _ = (data, self);
        todo!("split the stream, reject oversized packets and decode every packet")
    }

    /// Encodes one frame and appends it to the outbox.
    ///
    /// The connection layer enforces the host's per-connection size limit before
    /// calling this; the buffer appends unconditionally and never drops a queued
    /// frame.
    pub fn write<P: Encode>(&mut self, packet: P) {
        let _ = packet;
        todo!()
    }

    /// Number of bytes currently queued for the host.
    pub fn outbox_len(&self) -> usize {
        self.out_buffer.len()
    }

    /// Takes every encoded frame collected since the last call.
    ///
    /// The returned bytes are one contiguous stream, ready to hand to the
    /// platform host's `send`; the internal buffer is empty afterwards, so the
    /// next tick starts with a fresh outbox.
    pub fn take_outbox(&mut self) -> Vec<u8> {
        let _ = self;
        todo!()
    }
}

impl Default for ChannelBuffer {
    /// An empty buffer.
    fn default() -> ChannelBuffer {
        ChannelBuffer::new()
    }
}
