use ccineud_codec::binary::{BinaryDecode, BinaryDecoder, BinaryEncode, BinaryEncoder};
use ccineud_codec::{Decode, Decoder, Encoder, ErrorKind};

#[test]
fn encoder_rejects_unbalanced_and_out_of_order_calls() {
    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    assert_eq!(encoder.field("a").unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(
        encoder.end_struct().unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(encoder.end_seq().unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(encoder.end_enum().unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(
        encoder.variant(0, "a").unwrap_err().kind(),
        ErrorKind::Protocol
    );

    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.begin_struct("S").unwrap();
    encoder.field("a").unwrap();
    assert_eq!(encoder.field("b").unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(
        encoder.end_struct().unwrap_err().kind(),
        ErrorKind::Protocol
    );
    encoder.u8(1).unwrap();
    encoder.end_struct().unwrap();

    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.begin_seq(1).unwrap();
    encoder.u8(1).unwrap();
    assert_eq!(encoder.u8(2).unwrap_err().kind(), ErrorKind::Protocol);
    encoder.end_seq().unwrap();

    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.begin_enum("E").unwrap();
    encoder.variant(0, "a").unwrap();
    assert_eq!(
        encoder.variant(1, "b").unwrap_err().kind(),
        ErrorKind::Protocol
    );
    encoder.end_enum().unwrap();

    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.begin_enum("E").unwrap();
    assert_eq!(encoder.end_enum().unwrap_err().kind(), ErrorKind::Protocol);
}

#[test]
fn decoder_rejects_protocol_misuse_and_bad_data_without_panicking() {
    let mut input: &[u8] = &[];
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.field("a").unwrap_err().kind(), ErrorKind::Protocol);
    assert_eq!(
        decoder.end_struct().unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(
        decoder.variant("a").unwrap_err().kind(),
        ErrorKind::Protocol
    );
    assert_eq!(decoder.u8().unwrap_err().kind(), ErrorKind::Backend);

    let bytes = [2u8, 0, 0, 0, 7, 8];
    let mut input: &[u8] = &bytes;
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.begin_seq().unwrap(), 2);
    assert_eq!(decoder.u8().unwrap(), 7);
    assert_eq!(decoder.u8().unwrap(), 8);
    assert_eq!(decoder.u8().unwrap_err().kind(), ErrorKind::Protocol);
    decoder.end_seq().unwrap();
    decoder.finish().unwrap();

    let bytes = [2u8, 0, 0, 0, 1];
    let mut input: &[u8] = &bytes;
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.begin_seq().unwrap(), 2);
    assert_eq!(decoder.u8().unwrap(), 1);
    assert_eq!(decoder.end_seq().unwrap_err().kind(), ErrorKind::Protocol);
}

#[test]
fn invalid_scalars_lengths_and_trailing_bytes_are_data_errors() {
    assert_eq!(
        bool::from_bytes(&[2]).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    assert!(bool::from_bytes(&[1]).unwrap());
    assert!(!bool::from_bytes(&[0]).unwrap());

    let huge_string = [0xffu8, 0xff, 0xff, 0xff];
    assert_eq!(
        String::from_bytes(&huge_string).unwrap_err().kind(),
        ErrorKind::Backend
    );
    let huge_vec = [0xffu8, 0xff, 0xff, 0xff];
    assert_eq!(
        Vec::<u8>::from_bytes(&huge_vec).unwrap_err().kind(),
        ErrorKind::Backend
    );
    let truncated_vec = [2u8, 0, 0, 0, 1];
    assert_eq!(
        Vec::<u8>::from_bytes(&truncated_vec).unwrap_err().kind(),
        ErrorKind::Backend
    );
    let invalid_utf8 = [1u8, 0, 0, 0, 0xff];
    assert_eq!(
        String::from_bytes(&invalid_utf8).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    let trailing = [1u8, 2];
    assert_eq!(
        u8::from_bytes(&trailing).unwrap_err().kind(),
        ErrorKind::Invalid
    );

    let mut input: &[u8] = &[0xff, 0xff, 0xff, 0xff];
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.str().unwrap_err().kind(), ErrorKind::Backend);
}

#[test]
fn unknown_option_tag_is_invalid() {
    assert_eq!(
        Option::<u8>::from_bytes(&[2]).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    assert_eq!(Option::<u8>::from_bytes(&[0]).unwrap(), None);
    assert_eq!(Option::<u8>::from_bytes(&[1, 7]).unwrap(), Some(7));
}

#[test]
fn binary_reads_requested_width_without_conversion() {
    let mut input: &[u8] = &[0xff, 0x00, 0xff];
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.u8().unwrap(), 0xff);
    assert_eq!(decoder.u8().unwrap(), 0x00);
    assert_eq!(decoder.u8().unwrap(), 0xff);
    assert_eq!(decoder.i8().unwrap_err().kind(), ErrorKind::Backend);

    let bytes = (-1i32).to_bytes().unwrap();
    let mut input: &[u8] = &bytes;
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.i32().unwrap(), -1);
    decoder.finish().unwrap();
}

#[test]
fn arrays_and_tuples_follow_sequence_protocol() {
    let value = ([1u8, 2, 3], (4u16, 5i32));
    let bytes = value.to_bytes().unwrap();
    let decoded = <([u8; 3], (u16, i32))>::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, value);
    let short = [3u8, 0, 0, 0, 1, 2];
    assert_eq!(
        <[u8; 3]>::from_bytes(&short).unwrap_err().kind(),
        ErrorKind::Backend
    );
    let wrong_len = [2u8, 0, 0, 0, 1, 2];
    assert_eq!(
        <[u8; 3]>::from_bytes(&wrong_len).unwrap_err().kind(),
        ErrorKind::Invalid
    );
}

#[test]
fn encoder_unsupported_values_report_unsupported() {
    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.begin_enum("E").unwrap();
    assert_eq!(
        encoder.variant(300, "many").unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    encoder.variant(0, "zero").unwrap();
    encoder.end_enum().unwrap();

    #[cfg(target_pointer_width = "64")]
    {
        let mut sink = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut sink);
        let huge: usize = u32::MAX as usize + 1;
        assert_eq!(
            encoder.begin_seq(huge).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
}

#[derive(Debug, PartialEq)]
struct Ordered {
    first: u8,
    second: u8,
}

impl Decode<()> for Ordered {
    fn decode<D: Decoder>(
        decoder: &mut D,
        _ctx: &mut (),
    ) -> Result<Self, ccineud_codec::Error<D::Source>> {
        Decoder::begin_struct(decoder, "AnyRecordName")?;
        if !Decoder::field(decoder, "this_name_is_ignored")? {
            return Err(ccineud_codec::Error::invalid("missing"));
        }
        let first = decoder.u8()?;
        if !Decoder::field(decoder, "another_unknown_name")? {
            return Err(ccineud_codec::Error::invalid("missing"));
        }
        let second = decoder.u8()?;
        Decoder::end_struct(decoder)?;
        Ok(Ordered { first, second })
    }
}

impl ccineud_codec::Encode<()> for Ordered {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        _ctx: &mut (),
    ) -> Result<(), ccineud_codec::Error<E::Source>> {
        // Write a different record name and reversed field order; the binary
        // backend still reads values strictly in call order.
        Encoder::begin_struct(encoder, "DifferentRecord")?;
        Encoder::field(encoder, "second")?;
        encoder.u8(self.second)?;
        Encoder::field(encoder, "first")?;
        encoder.u8(self.first)?;
        Encoder::end_struct(encoder)
    }
}

#[test]
fn binary_ignores_names_and_reads_in_call_order() {
    let bytes = BinaryEncode::to_bytes(&Ordered {
        first: 1,
        second: 2,
    })
    .unwrap();
    assert_eq!(bytes, vec![2, 1]);
    let decoded = <Ordered as BinaryDecode>::from_bytes(&bytes).unwrap();
    assert_eq!(
        decoded,
        Ordered {
            first: 2,
            second: 1
        }
    );
}

#[derive(Debug, PartialEq)]
struct Defaulted {
    value: u32,
}

impl Decode<()> for Defaulted {
    fn decode<D: Decoder>(
        decoder: &mut D,
        _ctx: &mut (),
    ) -> Result<Self, ccineud_codec::Error<D::Source>> {
        Decoder::begin_struct(decoder, "Defaulted")?;
        let value = if Decoder::field(decoder, "value")? {
            decoder.u32()?
        } else {
            99
        };
        Decoder::end_struct(decoder)?;
        Ok(Defaulted { value })
    }
}

#[test]
fn binary_field_claims_always_exist_and_never_use_defaults() {
    let mut input: &[u8] = &[];
    let mut decoder = BinaryDecoder::new(&mut input);
    // `field` claims existence, then reading the value fails as truncation
    // instead of falling back to the `99` default.
    let error = Defaulted::decode(&mut decoder, &mut ()).expect_err("must not default");
    assert_eq!(error.kind(), ErrorKind::Backend);
}

#[test]
fn u64_roundtrips_over_the_full_range() {
    for value in [
        0u64,
        1,
        u64::from(u32::MAX),
        0x0123_4567_89ab_cdef,
        u64::MAX,
    ] {
        let bytes = value.to_bytes().unwrap();
        assert_eq!(bytes, value.to_le_bytes());
        assert_eq!(u64::from_bytes(&bytes).unwrap(), value);
    }

    let mut sink = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut sink);
    encoder.u64(u64::MAX).unwrap();
    assert_eq!(sink, u64::MAX.to_le_bytes());
    let mut input: &[u8] = &sink;
    let mut decoder = BinaryDecoder::new(&mut input);
    assert_eq!(decoder.u64().unwrap(), u64::MAX);
    decoder.finish().unwrap();
}

#[test]
fn error_location_survives_source_operations_and_mapping() {
    let error = ccineud_codec::Error::<u8>::invalid("bad value").with_location(17);
    assert_eq!(error.location(), Some(17));
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert_eq!(error.message(), "bad value");

    let error = error.with_source(3);
    assert_eq!(error.location(), Some(17));
    assert_eq!(error.source(), Some(&3));

    let mut error = error;
    error.set_source(4);
    assert_eq!(error.location(), Some(17));
    assert_eq!(error.source(), Some(&4));

    let error = error.replace_source(5);
    assert_eq!(error.location(), Some(17));
    assert_eq!(error.source(), Some(&5));

    let mapped = error.map_source(|source| u16::from(source) + 1);
    assert_eq!(mapped.location(), Some(17));
    assert_eq!(mapped.source(), Some(&6));

    let error = mapped.with_message("changed");
    assert_eq!(error.location(), Some(17));
    assert_eq!(error.message(), "changed");

    let error = error.with_location(99);
    assert_eq!(error.location(), Some(17));

    let mut error = ccineud_codec::Error::<u8>::invalid("bad");
    assert_eq!(error.location(), None);
    error.set_location(9);
    assert_eq!(error.location(), Some(9));
}

#[test]
fn error_display_without_location_is_unchanged() {
    let error = ccineud_codec::Error::<u8>::invalid("bad");
    assert_eq!(error.to_string(), "invalid data: bad");
    let located = error.with_location(17);
    assert!(located.to_string().contains("17"));
}
