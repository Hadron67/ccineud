use ccineud_codec::binary::{BinaryDecode, BinaryEncode, BinaryEncoder};
use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error, ErrorKind};
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode)]
struct Generic<C> {
    value: C,
    r#type: u32,
}

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode)]
struct Binary {
    a: u8,
    b: Option<u32>,
    c: i64,
}

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode)]
enum Shape {
    Unit,
    Empty(),
    EmptyNamed {},
    Single(u32),
    Tuple(u8, u16),
    Named { x: i32, y: i32 },
}

#[test]
fn generic_context_and_raw_identifiers_do_not_shadow() {
    let value = Generic {
        value: 7u32,
        r#type: 9,
    };
    let bytes = value.to_bytes().unwrap();
    let decoded = Generic::<u32>::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, value);
}

#[test]
fn named_defaults_and_options_round_trip_in_binary() {
    let value = Binary {
        a: 1,
        b: Some(0x1234_5678),
        c: -5,
    };
    let bytes = value.to_bytes().unwrap();
    assert_eq!(Binary::from_bytes(&bytes).unwrap(), value);
    let none = Binary {
        a: 2,
        b: None,
        c: 0,
    };
    assert_eq!(Binary::from_bytes(&none.to_bytes().unwrap()).unwrap(), none);
}

#[test]
fn every_enum_shape_round_trips() {
    for value in [
        Shape::Unit,
        Shape::Empty(),
        Shape::EmptyNamed {},
        Shape::Single(5),
        Shape::Tuple(3, 400),
        Shape::Named { x: -2, y: 9 },
    ] {
        let bytes = value.to_bytes().unwrap();
        let decoded = Shape::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, value);
        assert_eq!(decoded.to_bytes().unwrap(), bytes);
    }
}

#[test]
fn binary_rejects_invalid_variant_index_and_trailing_bytes() {
    let mut bad = vec![200u8];
    assert_eq!(
        Shape::from_bytes(&bad).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    bad.clear();
    let mut bytes = Shape::Unit.to_bytes().unwrap();
    bytes.push(0);
    assert_eq!(
        Shape::from_bytes(&bytes).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    let mut empty: &[u8] = &[];
    let error = Binary::from_bytes(&empty).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Backend);
    empty = &[];
    let _ = empty;
}

// Encoding context tests.
struct Inner {
    log: Vec<&'static str>,
}

struct Outer {
    log: Vec<&'static str>,
    inner: Inner,
}

struct InnerLeaf;

impl Encode<Inner> for InnerLeaf {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut Inner) -> Result<(), Error<E::Source>> {
        ctx.log.push("leaf");
        encoder.u32(41)
    }
}

impl Decode<Inner> for InnerLeaf {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut Inner) -> Result<Self, Error<D::Source>> {
        ctx.log.push("leaf-decode");
        let _ = decoder.u32()?;
        Ok(InnerLeaf)
    }
}

struct OuterLeaf;

impl Encode<Outer> for OuterLeaf {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut Outer) -> Result<(), Error<E::Source>> {
        assert!(ctx.log.contains(&"first"));
        assert!(ctx.inner.log.contains(&"leaf"));
        ctx.log.push("outer");
        encoder.u32(42)
    }
}

impl Decode<Outer> for OuterLeaf {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut Outer) -> Result<Self, Error<D::Source>> {
        assert!(ctx.log.contains(&"first"));
        assert!(ctx.inner.log.contains(&"leaf-decode"));
        ctx.log.push("outer-decode");
        let _ = decoder.u32()?;
        Ok(OuterLeaf)
    }
}

#[derive(DeriveEncode)]
#[codec(encode_ctx = Outer)]
struct EncodeWithContext {
    #[codec(encode_ctx = ctx => { ctx.log.push("first"); &mut ctx.inner })]
    first: InnerLeaf,
    second: OuterLeaf,
}

#[test]
fn encode_context_is_scoped_to_the_field_and_mutations_are_visible() {
    let value = EncodeWithContext {
        first: InnerLeaf,
        second: OuterLeaf,
    };
    let mut ctx = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    value.encode(&mut encoder, &mut ctx).unwrap();
    assert_eq!(ctx.log, vec!["first", "outer"]);
    assert_eq!(ctx.inner.log, vec!["leaf"]);
}

#[derive(DeriveDecode)]
#[codec(decode_ctx = Outer)]
#[allow(dead_code)]
struct DecodeWithContext {
    #[codec(decode_ctx = ctx => { ctx.log.push("first"); &mut ctx.inner })]
    first: InnerLeaf,
    second: OuterLeaf,
}

#[test]
fn decode_context_is_scoped_to_the_field_and_mutations_are_visible() {
    let mut bytes = Vec::new();
    {
        let mut encoder = BinaryEncoder::new(&mut bytes);
        encoder.begin_struct("DecodeWithContext").unwrap();
        encoder.field("first").unwrap();
        encoder.u32(1).unwrap();
        encoder.field("second").unwrap();
        encoder.u32(2).unwrap();
        encoder.end_struct().unwrap();
    }
    let mut ctx = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let mut source: &[u8] = &bytes;
    let mut decoder = ccineud_codec::binary::BinaryDecoder::new(&mut source);
    let value = DecodeWithContext::decode(&mut decoder, &mut ctx).unwrap();
    decoder.finish().unwrap();
    let _ = value;
    assert_eq!(ctx.log, vec!["first", "outer-decode"]);
    assert_eq!(ctx.inner.log, vec!["leaf-decode"]);
}

#[derive(DeriveEncode, DeriveDecode)]
#[codec(encode_ctx = Outer)]
#[codec(decode_ctx = Outer)]
struct Shorthand {
    #[codec(ctx = ctx => { ctx.log.push("first"); &mut ctx.inner })]
    first: InnerLeaf,
    second: OuterLeaf,
}

#[test]
fn ctx_shorthand_applies_to_both_directions() {
    let value = Shorthand {
        first: InnerLeaf,
        second: OuterLeaf,
    };
    let mut ctx = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let mut bytes = Vec::new();
    {
        let mut encoder = BinaryEncoder::new(&mut bytes);
        value.encode(&mut encoder, &mut ctx).unwrap();
    }
    let mut source: &[u8] = &bytes;
    let mut decoder = ccineud_codec::binary::BinaryDecoder::new(&mut source);
    let mut ctx2 = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let _decoded = Shorthand::decode(&mut decoder, &mut ctx2).unwrap();
    decoder.finish().unwrap();
    assert_eq!(ctx2.inner.log, vec!["leaf-decode"]);
}

#[derive(DeriveEncode, DeriveDecode)]
#[codec(encode_ctx = Outer)]
#[codec(decode_ctx = Outer)]
struct SeparateContexts {
    #[codec(encode_ctx = ctx => { ctx.log.push("first"); &mut ctx.inner })]
    #[codec(decode_ctx = ctx => { ctx.log.push("first"); &mut ctx.inner })]
    first: InnerLeaf,
    second: OuterLeaf,
}

#[test]
fn separate_context_attributes_work() {
    let value = SeparateContexts {
        first: InnerLeaf,
        second: OuterLeaf,
    };
    let mut ctx = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let mut bytes = Vec::new();
    {
        let mut encoder = BinaryEncoder::new(&mut bytes);
        value.encode(&mut encoder, &mut ctx).unwrap();
    }
    let mut source: &[u8] = &bytes;
    let mut decoder = ccineud_codec::binary::BinaryDecoder::new(&mut source);
    let mut ctx2 = Outer {
        log: Vec::new(),
        inner: Inner { log: Vec::new() },
    };
    let _ = SeparateContexts::decode(&mut decoder, &mut ctx2).unwrap();
    decoder.finish().unwrap();
    assert_eq!(ctx.log, vec!["first", "outer"]);
    assert_eq!(ctx2.log, vec!["first", "outer-decode"]);
}

// `ctx` shorthand with different encode and decode target types.
struct EncInner {
    log: Vec<&'static str>,
}

struct DecInner {
    log: Vec<&'static str>,
}

struct DualOuter {
    enc: EncInner,
    dec: DecInner,
    log: Vec<&'static str>,
}

struct DualLeaf;

impl Encode<EncInner> for DualLeaf {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut EncInner,
    ) -> Result<(), Error<E::Source>> {
        ctx.log.push("enc-leaf");
        encoder.u32(1)
    }
}

impl Decode<DecInner> for DualLeaf {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut DecInner) -> Result<Self, Error<D::Source>> {
        ctx.log.push("dec-leaf");
        let _ = decoder.u32()?;
        Ok(DualLeaf)
    }
}

#[derive(DeriveEncode, DeriveDecode)]
#[codec(encode_ctx = DualOuter)]
#[codec(decode_ctx = DualOuter)]
struct ShorthandDual {
    #[codec(encode_ctx = ctx => { ctx.log.push("enc-expr"); &mut ctx.enc })]
    #[codec(decode_ctx = ctx => { ctx.log.push("dec-expr"); &mut ctx.dec })]
    leaf: DualLeaf,
}

#[test]
fn ctx_shorthand_allows_different_encode_and_decode_targets() {
    let value = ShorthandDual { leaf: DualLeaf };
    let mut ctx = DualOuter {
        enc: EncInner { log: Vec::new() },
        dec: DecInner { log: Vec::new() },
        log: Vec::new(),
    };
    let mut bytes = Vec::new();
    {
        let mut encoder = BinaryEncoder::new(&mut bytes);
        value.encode(&mut encoder, &mut ctx).unwrap();
    }
    assert_eq!(ctx.log, vec!["enc-expr"]);
    assert_eq!(ctx.enc.log, vec!["enc-leaf"]);
    assert!(ctx.dec.log.is_empty());

    let mut dec = DualOuter {
        enc: EncInner { log: Vec::new() },
        dec: DecInner { log: Vec::new() },
        log: Vec::new(),
    };
    let mut source: &[u8] = &bytes;
    let mut decoder = ccineud_codec::binary::BinaryDecoder::new(&mut source);
    let _ = ShorthandDual::decode(&mut decoder, &mut dec).unwrap();
    decoder.finish().unwrap();
    assert_eq!(dec.log, vec!["dec-expr"]);
    assert_eq!(dec.dec.log, vec!["dec-leaf"]);
    assert!(dec.enc.log.is_empty());
}
