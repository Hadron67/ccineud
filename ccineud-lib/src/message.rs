//! Opaque message bytes.
//!
//! The library never interprets messages: encoding and decoding belong to
//! `ccineud-common`. A `Message` is exactly one encoded frame.

/// One encoded message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message(Vec<u8>);

impl Message {
    /// Wraps encoded bytes.
    pub fn new(bytes: Vec<u8>) -> Message {
        Message(bytes)
    }

    /// The encoded bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Consumes the message and returns its bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    /// Byte length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the message is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A per-side outgoing queue. Messages are delivered in push order at the end
/// of the current callback.
#[derive(Clone, Debug, Default)]
pub struct Outbox {
    items: Vec<Message>,
}

impl Outbox {
    /// An empty outbox.
    pub fn new() -> Outbox {
        Outbox::default()
    }

    /// Queues one message.
    pub fn push(&mut self, message: Message) {
        self.items.push(message);
    }

    /// Number of queued messages.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the outbox is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Takes every queued message, preserving order.
    pub fn drain(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.items)
    }
}
