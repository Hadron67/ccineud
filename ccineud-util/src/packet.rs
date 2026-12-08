use crate::io::{write_u32, Write};

/// A byte stream splitter
///
/// Stream is splitted into packets, by firstly reading a [`u32`]
/// as the packet length, and then read that length of bytes.
#[derive(Debug)]
pub struct Splitter {
    buffer: Vec<u8>,
}

impl Splitter {
    /// Creates an empty splitter.
    pub fn new() -> Splitter {
        Splitter { buffer: Vec::new() }
    }

    /// Appends `data` to the receive buffer and hands every complete packet to
    /// `handler`, in stream order.
    ///
    /// A packet is complete once its [`u32`] little-endian length prefix and
    /// that many payload bytes have arrived. Bytes that do not yet form a
    /// complete packet stay buffered for the next call, so the caller may feed
    /// the stream in arbitrarily sized chunks.
    pub fn on_data(&mut self, data: &[u8], mut handler: impl FnMut(&[u8])) {
        self.buffer.extend_from_slice(data);

        let mut consumed = 0;
        while self.buffer.len() - consumed >= 4 {
            let mut len_bytes = [0u8; 4];
            len_bytes.copy_from_slice(&self.buffer[consumed..consumed + 4]);
            let len = u32::from_le_bytes(len_bytes) as usize;
            let start = consumed + 4;
            // Saturating arithmetic keeps a corrupted length from wrapping the
            // end offset; such a packet simply waits for more data.
            let end = start.saturating_add(len);
            if end > self.buffer.len() {
                break;
            }
            handler(&self.buffer[start..end]);
            consumed = end;
        }

        if consumed > 0 {
            self.buffer.drain(..consumed);
        }
    }
}

impl Default for Splitter {
    fn default() -> Splitter {
        Splitter::new()
    }
}

/// Write the length of `data` as u32, and then write the data itself.
///
/// # Panics
///
/// Panics if `data` is longer than [`u32::MAX`] bytes, since the length prefix
/// cannot represent it.
pub fn write_packet<W: Write>(w: &mut W, data: &[u8]) -> Result<(), W::Err> {
    let len = u32::try_from(data.len()).expect("packet length exceeds u32");
    write_u32(w, len)?;
    w.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::{write_packet, Splitter};
    use crate::io::Write;

    fn build(packets: &[&[u8]]) -> Vec<u8> {
        let mut stream = Vec::new();
        for packet in packets {
            write_packet(&mut stream, packet).unwrap();
        }
        stream
    }

    fn feed(splitter: &mut Splitter, data: &[u8], packets: &mut Vec<Vec<u8>>) {
        splitter.on_data(data, |packet| packets.push(packet.to_vec()));
    }

    fn split_in_chunks(stream: &[u8], chunk: usize) -> Vec<Vec<u8>> {
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();
        for part in stream.chunks(chunk) {
            feed(&mut splitter, part, &mut packets);
        }
        packets
    }

    #[test]
    fn packet_layout_is_length_then_payload() {
        let mut stream = Vec::new();
        write_packet(&mut stream, b"abc").unwrap();
        assert_eq!(stream, b"\x03\x00\x00\x00abc");

        let payload = vec![0x5au8; 300];
        let mut stream = Vec::new();
        write_packet(&mut stream, &payload).unwrap();
        assert_eq!(&stream[..4], &300u32.to_le_bytes());
        assert_eq!(&stream[4..], payload.as_slice());

        let mut stream = Vec::new();
        write_packet(&mut stream, b"").unwrap();
        assert_eq!(stream, [0u8; 4]);
    }

    #[test]
    fn packets_are_split_at_every_chunk_size() {
        let expected = vec![
            Vec::new(),
            b"a".to_vec(),
            b"hello world".to_vec(),
            vec![0x42u8; 300],
            b"tail".to_vec(),
        ];
        let refs: Vec<&[u8]> = expected.iter().map(|packet| packet.as_slice()).collect();
        let stream = build(&refs);

        for chunk in 1..=stream.len() {
            assert_eq!(
                split_in_chunks(&stream, chunk),
                expected,
                "stream split into chunks of {chunk}"
            );
        }
    }

    #[test]
    fn multiple_packets_in_one_call() {
        let stream = build(&[b"one", b"two", b"three"]);
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();
        feed(&mut splitter, &stream, &mut packets);
        assert_eq!(
            packets,
            vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]
        );
    }

    #[test]
    fn empty_packets_are_delivered() {
        let stream = build(&[b"", b"", b"x"]);
        assert_eq!(
            split_in_chunks(&stream, 1),
            vec![Vec::new(), Vec::new(), b"x".to_vec()]
        );
    }

    #[test]
    fn partial_packet_is_buffered_until_complete() {
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();

        // Header split across two calls.
        feed(&mut splitter, &[5, 0, 0], &mut packets);
        assert!(packets.is_empty());
        feed(&mut splitter, &[0, b'h', b'e'], &mut packets);
        assert!(packets.is_empty());
        feed(&mut splitter, b"llo", &mut packets);
        assert_eq!(packets, vec![b"hello".to_vec()]);
    }

    #[test]
    fn complete_packet_is_delivered_before_a_trailing_partial_one() {
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();

        let first = build(&[b"first"]);
        let second = build(&[b"second"]);
        feed(&mut splitter, &first, &mut packets);
        assert_eq!(packets, vec![b"first".to_vec()]);

        // Length prefix plus two payload bytes; the rest is still missing.
        feed(&mut splitter, &second[..6], &mut packets);
        assert_eq!(packets, vec![b"first".to_vec()]);

        feed(&mut splitter, &second[6..], &mut packets);
        assert_eq!(packets, vec![b"first".to_vec(), b"second".to_vec()]);
    }

    #[test]
    fn incomplete_header_followed_by_more_data() {
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();

        // A lone byte is not enough for a prefix.
        feed(&mut splitter, &[7], &mut packets);
        assert!(packets.is_empty());

        // Now the prefix is complete, but the seven payload bytes are not.
        feed(&mut splitter, &[0, 0, 0, b'a', b'b'], &mut packets);
        assert!(packets.is_empty());

        feed(&mut splitter, b"cdefg", &mut packets);
        assert_eq!(packets, vec![b"abcdefg".to_vec()]);
    }

    struct FailingWriter {
        remaining: usize,
    }

    impl Write for FailingWriter {
        type Err = ();

        fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()> {
            if bytes.len() > self.remaining {
                return Err(());
            }
            self.remaining -= bytes.len();
            Ok(())
        }
    }

    #[test]
    fn write_errors_are_propagated() {
        // Not enough room for the length prefix.
        let mut writer = FailingWriter { remaining: 3 };
        assert_eq!(write_packet(&mut writer, b"data"), Err(()));

        // Room for the prefix, but not for the payload.
        let mut writer = FailingWriter { remaining: 4 };
        assert_eq!(write_packet(&mut writer, b"data"), Err(()));

        // Enough room for both.
        let mut writer = FailingWriter { remaining: 8 };
        assert_eq!(write_packet(&mut writer, b"data"), Ok(()));
        assert_eq!(writer.remaining, 0);
    }
}
