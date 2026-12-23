use ccineud_codec::binary::{BinaryDecode, BinaryDecoder, BinaryEncode, BinaryEncoder};
use ccineud_codec::map::{Map, MapError};
use ccineud_codec::{Decoder, Encoder, ErrorKind};

#[test]
fn map_encodes_length_then_entries_in_value_order() {
    let mut map = Map::new();
    map.insert("second", 2u64).unwrap();
    map.insert("first", 1u64).unwrap();

    let bytes = map.to_bytes().unwrap();
    let mut expected = vec![2, 0, 0, 0];
    expected.extend_from_slice(&6u32.to_le_bytes());
    expected.extend_from_slice(b"second");
    expected.extend_from_slice(&2u64.to_le_bytes());
    expected.extend_from_slice(&5u32.to_le_bytes());
    expected.extend_from_slice(b"first");
    expected.extend_from_slice(&1u64.to_le_bytes());
    assert_eq!(bytes, expected);

    let decoded = Map::<u64>::from_bytes(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded.entries(), map.entries());
}

#[test]
fn empty_map_roundtrips_with_zero_length() {
    let map = Map::<u8>::new();
    assert_eq!(map.len(), 0);
    assert!(map.is_empty());
    let bytes = map.to_bytes().unwrap();
    assert_eq!(bytes, [0, 0, 0, 0]);
    let decoded = Map::<u8>::from_bytes(&bytes).unwrap();
    assert!(decoded.is_empty());
    assert_eq!(decoded, map);
}

#[test]
fn map_rejects_empty_and_duplicate_keys_differently() {
    let mut map = Map::new();
    assert_eq!(map.insert("", 1u8), Err(MapError::EmptyKey));
    assert_eq!(map.insert("key", 1u8), Ok(()));
    assert_eq!(map.insert("key", 2u8), Err(MapError::DuplicateKey));
    assert_eq!(map.entries().len(), 1);
    assert_eq!(map.entries()[0].1, 1);
    assert_ne!(
        MapError::EmptyKey.to_string(),
        MapError::DuplicateKey.to_string()
    );
}

#[test]
fn map_decoding_rejects_empty_and_duplicate_keys_differently() {
    let mut empty = Vec::new();
    empty.extend_from_slice(&1u32.to_le_bytes());
    empty.extend_from_slice(&0u32.to_le_bytes());
    empty.push(7);
    let error = Map::<u8>::from_bytes(&empty).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert!(error.message().contains("empty"), "{}", error.message());

    let mut duplicate = Vec::new();
    duplicate.extend_from_slice(&2u32.to_le_bytes());
    for value in [1u8, 2u8] {
        duplicate.extend_from_slice(&1u32.to_le_bytes());
        duplicate.push(b'a');
        duplicate.push(value);
    }
    let error = Map::<u8>::from_bytes(&duplicate).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert!(error.message().contains("duplicate"), "{}", error.message());
}

#[test]
fn maps_compose_inside_other_values() {
    let mut map = Map::new();
    map.insert("k", 1u8).unwrap();
    let value = (7u8, vec![map]);
    let bytes = value.to_bytes().unwrap();
    let decoded = <(u8, Vec<Map<u8>>)>::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, value);
}

#[test]
fn binary_map_protocol_tracks_entries_and_values() {
    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    assert_eq!(encoder.end_map().unwrap_err().kind(), ErrorKind::Protocol);
    encoder.begin_map(1).unwrap();
    assert_eq!(encoder.end_map().unwrap_err().kind(), ErrorKind::Protocol);
    encoder.field("key").unwrap();
    assert_eq!(
        encoder.field("other").unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(encoder.end_map().unwrap_err().kind(), ErrorKind::Protocol);
    encoder.u8(5).unwrap();
    encoder.end_map().unwrap();

    let mut empty_key_sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut empty_key_sink);
    encoder.begin_map(1).unwrap();
    assert_eq!(encoder.field("").unwrap_err().kind(), ErrorKind::Invalid);

    let mut input: &[u8] = &[];
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(
        decoder.next_entry().unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(decoder.end_map().unwrap_err().kind(), ErrorKind::Protocol);

    let bytes = [1u8, 0, 0, 0, 1, 0, 0, 0, b'a', 7];
    let mut input: &[u8] = &bytes;
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.begin_map().unwrap(), 1);
    assert_eq!(decoder.next_entry().unwrap(), "a");
    assert_eq!(
        decoder.next_entry().unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(decoder.end_map().unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(decoder.u8().unwrap(), 7);
    decoder.end_map().unwrap();
    decoder.finish().unwrap();
}
