//! Per-connection packet buffer.
//!
//! A [`ChannelBuffer`] is the byte-level half of one session: it splits the
//! incoming stream into packets for the decoder and collects the encoded frames
//! of the outgoing stream. The connection layer owns one buffer per connection
//! and drains the outbox once per tick, usually at the end of the main loop.
//!
//! Size limits are configured, never hard-coded: [`PacketLimits`] carries the
//! largest accepted payload and the largest outbox, and `0` means unlimited on
//! either field. The platform layer is responsible for setting values that fit
//! its memory budget.

use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
use ccineud_util::packet::{write_packet, Splitter, SplitterError};

/// Configurable size limits of one session.
///
/// Both fields count bytes; `0` means unlimited.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PacketLimits {
    /// Largest accepted payload of one inbound wire packet.
    pub max_packet_bytes: usize,
    /// Largest number of encoded bytes one session may queue between two ticks.
    pub max_outbox_bytes: usize,
}

/// Failure to consume an inbound byte stream.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// A packet's length prefix exceeds the configured maximum packet length.
    PacketTooLarge,
    /// A complete packet did not decode into the message type.
    Malformed,
    /// The encoded packet would overflow the configured outbox limit.
    OutboxFull,
}

impl core::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ChannelError::PacketTooLarge => f.write_str("packet exceeds the size limit"),
            ChannelError::Malformed => f.write_str("packet payload is malformed"),
            ChannelError::OutboxFull => f.write_str("session outbox is full"),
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
    /// Configured size limits; `0` means unlimited.
    limits: PacketLimits,
}

impl ChannelBuffer {
    /// An empty buffer with no size limit.
    pub fn new() -> ChannelBuffer {
        ChannelBuffer::with_limits(PacketLimits::default())
    }

    /// An empty buffer with the given limits.
    pub fn with_limits(limits: PacketLimits) -> ChannelBuffer {
        ChannelBuffer {
            splitter: Splitter::with_max_packet_len(limits.max_packet_bytes),
            out_buffer: Vec::new(),
            limits,
        }
    }

    /// Configured limits.
    pub fn limits(&self) -> PacketLimits {
        self.limits
    }

    /// Feeds received bytes into the splitter and decodes every complete packet,
    /// in stream order.
    ///
    /// Bytes that do not yet form a complete packet stay buffered for the next
    /// call. A packet above the configured limit or one that does not decode is
    /// returned as the error of the whole call; the caller closes the session.
    pub fn on_data<P: BinaryDecode>(&mut self, data: &[u8]) -> Result<Vec<P>, ChannelError> {
        let mut packets = Vec::new();
        let mut malformed = false;
        let split = self.splitter.on_data(data, |packet| {
            if malformed {
                return;
            }
            match P::from_bytes(packet) {
                Ok(message) => packets.push(message),
                Err(_) => malformed = true,
            }
        });
        if let Err(error) = split {
            return Err(match error {
                SplitterError::PacketTooLarge => ChannelError::PacketTooLarge,
            });
        }
        if malformed {
            return Err(ChannelError::Malformed);
        }
        Ok(packets)
    }

    /// Encodes one frame and appends it to the outbox.
    ///
    /// The encoded payload is checked against `max_packet_bytes` and the whole
    /// frame against the remaining outbox budget; either limit is skipped when
    /// it is zero. The buffer appends unconditionally otherwise and never drops
    /// a queued frame.
    pub fn write<P: BinaryEncode>(&mut self, packet: P) -> Result<(), ChannelError> {
        let payload = packet.to_bytes().map_err(|_| ChannelError::Malformed)?;
        let max_packet = self.limits.max_packet_bytes;
        if max_packet != 0 && payload.len() > max_packet {
            return Err(ChannelError::PacketTooLarge);
        }
        let frame_len = 4 + payload.len();
        let max_outbox = self.limits.max_outbox_bytes;
        if max_outbox != 0 && self.out_buffer.len() + frame_len > max_outbox {
            return Err(ChannelError::OutboxFull);
        }
        write_packet(&mut self.out_buffer, &payload).map_err(|_| ChannelError::Malformed)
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
        core::mem::take(&mut self.out_buffer)
    }
}

impl Default for ChannelBuffer {
    /// An empty buffer with no size limit.
    fn default() -> ChannelBuffer {
        ChannelBuffer::new()
    }
}
