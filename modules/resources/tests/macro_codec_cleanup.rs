use std::marker::PhantomData;

use ccineud_codec::binary::{BinaryDecode, BinaryEncode, BinaryEncoder};
use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error, ErrorKind};
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(transparent)]
struct TransparentMarker<T> {
    value: u32,
    #[codec(skip)]
    marker: PhantomData<fn() -> T>,
}

#[test]
fn transparent_newtype_with_a_skipped_marker_keeps_the_raw_scalar_layout() {
    let value = TransparentMarker::<u32> {
        value: 7,
        marker: PhantomData,
    };
    let bytes = value.to_bytes().unwrap();
    assert_eq!(bytes, 7u32.to_bytes().unwrap());
    assert_eq!(TransparentMarker::<u32>::from_bytes(&bytes).unwrap(), value);
}

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode)]
struct SkippedField {
    a: u32,
    #[codec(skip)]
    #[codec(default = 9)]
    b: u32,
}

#[test]
fn skipped_fields_are_not_written_or_read_and_use_their_default() {
    let value = SkippedField { a: 3, b: 42 };
    let bytes = value.to_bytes().unwrap();
    assert_eq!(bytes, {
        let mut expected = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut expected);
        encoder.begin_struct("SkippedField").unwrap();
        encoder.field("a").unwrap();
        encoder.u32(3).unwrap();
        encoder.end_struct().unwrap();
        expected
    });
    let decoded = SkippedField::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, SkippedField { a: 3, b: 9 });
}

#[derive(Debug, PartialEq, DeriveDecode)]
#[codec(check = { let _ = "self"; Self::check(&self) })]
struct Checked {
    value: u32,
}

impl Checked {
    fn check(value: &Checked) -> Result<(), &'static str> {
        if value.value == 0 {
            Err("zero value")
        } else {
            Ok(())
        }
    }
}

fn checked_bytes(value: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    encoder.begin_struct("Checked").unwrap();
    encoder.field("value").unwrap();
    encoder.u32(value).unwrap();
    encoder.end_struct().unwrap();
    bytes
}

#[test]
fn check_runs_after_decoding_and_converts_display_errors() {
    let decoded = Checked::from_bytes(&checked_bytes(5)).unwrap();
    assert_eq!(decoded, Checked { value: 5 });
    let error = Checked::from_bytes(&checked_bytes(0)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert_eq!(error.message(), "zero value");
}

#[derive(Debug, PartialEq)]
struct Tagged(u32);

impl<C: ?Sized> Decode<(&mut C, u32)> for Tagged {
    fn decode<D: Decoder>(
        decoder: &mut D,
        ctx: &mut (&mut C, u32),
    ) -> Result<Self, Error<D::Source>> {
        let value = decoder.u32()?;
        Ok(Tagged(value + ctx.1))
    }
}

#[derive(Debug, PartialEq, DeriveDecode)]
struct PreviousFieldContext {
    typ: u32,
    #[codec(decode_ctx = cx => &mut (&mut *cx, typ))]
    payload: Tagged,
}

#[test]
fn decode_context_expressions_can_read_previous_fields() {
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    encoder.begin_struct("PreviousFieldContext").unwrap();
    encoder.field("typ").unwrap();
    encoder.u32(10).unwrap();
    encoder.field("payload").unwrap();
    encoder.u32(5).unwrap();
    encoder.end_struct().unwrap();
    let mut source: &[u8] = &bytes;
    let mut decoder = ccineud_codec::binary::BinaryDecoder::new(&mut source);
    let decoded = PreviousFieldContext::decode(&mut decoder, &mut ()).unwrap();
    decoder.finish().unwrap();
    assert_eq!(
        decoded,
        PreviousFieldContext {
            typ: 10,
            payload: Tagged(15)
        }
    );
}

#[derive(Debug, PartialEq, DeriveEncode)]
struct EncodeOnly {
    value: u32,
}

#[test]
fn encode_only_derive_still_works() {
    let bytes = EncodeOnly { value: 4 }.to_bytes().unwrap();
    assert_eq!(bytes.len(), 4);
    let mut decoded = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut decoded);
    EncodeOnly { value: 4 }
        .encode(&mut encoder, &mut ())
        .unwrap();
    assert_eq!(decoded, bytes);
}
