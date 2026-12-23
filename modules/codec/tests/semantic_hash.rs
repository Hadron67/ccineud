use ccineud_codec::Encode;
use ccineud_codec::{SemanticHash, SemanticHasher};
use ccineud_codec_macros::{Encode as DeriveEncode, SemanticHash as DeriveSemanticHash};

struct Recorder {
    bytes: Vec<u8>,
}

impl Recorder {
    fn new() -> Recorder {
        Recorder { bytes: Vec::new() }
    }
}

impl SemanticHasher for Recorder {
    fn write(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
}

fn hash<T: SemanticHash + ?Sized>(value: &T) -> Vec<u8> {
    let mut recorder = Recorder::new();
    value.semantic_hash(&mut recorder);
    recorder.bytes
}

#[derive(DeriveSemanticHash)]
struct Named {
    first: u32,
    second: u16,
}

#[derive(DeriveSemanticHash)]
struct Tuple(u32, u8);

#[derive(DeriveSemanticHash)]
enum Shape {
    Unit,
    Empty(),
    Single(u32),
    Many(u8, u16),
    Fields { x: i32, y: bool },
}

#[allow(dead_code)]
#[derive(DeriveSemanticHash)]
struct WithComputed {
    base: u32,
    #[codec(computed = Ok(base + 1))]
    derived: u32,
}

#[derive(DeriveEncode, DeriveSemanticHash)]
struct Wire {
    first: u32,
    second: u16,
}

#[derive(DeriveSemanticHash)]
struct AlternateWire {
    first: u32,
    second: u16,
}

impl<C: ?Sized> ccineud_codec::Encode<C> for AlternateWire {
    fn encode<E: ccineud_codec::Encoder>(
        &self,
        encoder: &mut E,
        _ctx: &mut C,
    ) -> Result<(), ccineud_codec::Error<E::Source>> {
        encoder.begin_struct("AlternateWire")?;
        encoder.field("second")?;
        encoder.u16(self.second)?;
        encoder.field("extra")?;
        encoder.u8(0xaa)?;
        encoder.field("first")?;
        encoder.u32(self.first)?;
        encoder.end_struct()
    }
}

#[test]
fn struct_fields_hash_in_declaration_order() {
    let value = Named {
        first: 0x0102_0304,
        second: 0x0506,
    };
    let mut expected = Vec::new();
    expected.extend_from_slice(&0x0102_0304u32.to_le_bytes());
    expected.extend_from_slice(&0x0506u16.to_le_bytes());
    assert_eq!(hash(&value), expected);
    assert_eq!(hash(&Tuple(7, 9)), {
        let mut bytes = 7u32.to_le_bytes().to_vec();
        bytes.push(9);
        bytes
    });
    let changed = Named {
        first: 0x0102_0305,
        second: 0x0506,
    };
    assert_ne!(hash(&value), hash(&changed));
}

#[test]
fn enums_hash_the_variant_index_and_payload() {
    assert_eq!(hash(&Shape::Unit), 0u32.to_le_bytes());
    assert_eq!(hash(&Shape::Empty()), 1u32.to_le_bytes());
    let single = 2u32.to_le_bytes().to_vec();
    assert_eq!(hash(&Shape::Single(7)), {
        let mut bytes = single.clone();
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes
    });
    let mut many = 3u32.to_le_bytes().to_vec();
    many.push(5);
    many.extend_from_slice(&6u16.to_le_bytes());
    assert_eq!(hash(&Shape::Many(5, 6)), many);
    let mut fields = 4u32.to_le_bytes().to_vec();
    fields.extend_from_slice(&(-2i32).to_le_bytes());
    fields.push(1);
    assert_eq!(hash(&Shape::Fields { x: -2, y: true }), fields);
}

#[test]
fn sequences_hash_their_length_then_each_item() {
    let value = vec![1u8, 2, 3];
    let mut expected = 3u64.to_le_bytes().to_vec();
    expected.extend_from_slice(&[1, 2, 3]);
    assert_eq!(hash(&value), expected);
    assert_eq!(hash(&value[..]), expected);
    assert_eq!(hash(&[1u8, 2, 3]), expected);
    let mut empty = Vec::new();
    empty.extend_from_slice(&0u64.to_le_bytes());
    assert_eq!(hash(&Vec::<u8>::new()), empty);
}

#[test]
fn options_hash_a_presence_marker() {
    assert_eq!(hash(&None::<u8>), [0]);
    assert_eq!(hash(&Some(7u8)), [1, 7]);
    assert_ne!(hash(&Some(7u8)), hash(&None::<u8>));
}

#[test]
fn scalars_and_floats_use_deterministic_bytes() {
    assert_eq!(hash(&true), [1]);
    assert_eq!(hash(&false), [0]);
    assert_eq!(hash(&(-1i8)), [0xff]);
    assert_eq!(hash(&(-2i16)), (-2i16).to_le_bytes());
    assert_eq!(hash(&(-3i32)), (-3i32).to_le_bytes());
    assert_eq!(hash(&(-4i64)), (-4i64).to_le_bytes());
    assert_eq!(hash(&5u64), 5u64.to_le_bytes());
    assert_eq!(hash(&1.0f32), 1.0f32.to_bits().to_le_bytes());
    assert_eq!(hash(&1.0f64), 1.0f64.to_bits().to_le_bytes());
    assert_eq!(hash(&-0.0f32), hash(&0.0f32));
    assert_eq!(hash(&-0.0f64), hash(&0.0f64));
    assert_ne!(hash(&1.0f64), hash(&-1.0f64));
    assert_eq!(hash("ab"), {
        let mut bytes = 2u64.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"ab");
        bytes
    });
    assert_eq!(hash(&String::from("ab")), hash("ab"));
    assert_eq!(hash(&Box::<str>::from("ab")), hash("ab"));
}

#[test]
fn computed_fields_are_skipped_by_the_struct_hash() {
    let left = WithComputed {
        base: 4,
        derived: 5,
    };
    let right = WithComputed {
        base: 4,
        derived: 99,
    };
    assert_eq!(hash(&left), hash(&right));
    assert_eq!(hash(&left), 4u32.to_le_bytes());
    assert_ne!(
        hash(&left),
        hash(&WithComputed {
            base: 5,
            derived: 6,
        })
    );
}

#[test]
fn hash_does_not_depend_on_the_encoder_layout() {
    let semantic = Wire {
        first: 11,
        second: 22,
    };
    let alternate = AlternateWire {
        first: 11,
        second: 22,
    };
    assert_eq!(hash(&semantic), hash(&alternate));
    let mut plain = Vec::new();
    let mut encoder = ccineud_codec::binary::BinaryEncoder::new(&mut plain);
    semantic
        .encode(&mut encoder, &mut ())
        .expect("plain encode");
    let mut alternate_bytes = Vec::new();
    let mut encoder = ccineud_codec::binary::BinaryEncoder::new(&mut alternate_bytes);
    alternate
        .encode(&mut encoder, &mut ())
        .expect("alternate encode");
    assert_ne!(plain, alternate_bytes);
}
