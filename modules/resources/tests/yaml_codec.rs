use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::Decode as DeriveDecode;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::{
    read_registry_key, RegistryCodec, RegistryContext, RegistryId, RegistryResolveError,
    RegistryTableIds, RegistryType,
};
use ccineud_resources::zip::write_stored;

fn archive(files: &[(&str, &str)]) -> Vec<u8> {
    let borrowed: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, text)| (*name, text.as_bytes()))
        .collect();
    write_stored(&borrowed).expect("test archive")
}

fn load<T: Decode<()>>(yaml: &str) -> Result<T, PackError> {
    ccineud_resources::load::<(), T>(&archive(&[("pack.yml", yaml)]), ())
}

#[derive(Debug, PartialEq, DeriveDecode)]
struct Basic {
    first: u32,
    second: String,
    third: bool,
}

#[derive(Debug, PartialEq, DeriveDecode)]
struct WithDefault {
    present: u32,
    #[codec(default = 41)]
    absent: u32,
}

#[derive(Debug, PartialEq, DeriveDecode)]
struct WithOption {
    #[codec(default = None)]
    optional: Option<String>,
}

#[derive(Debug, PartialEq)]
struct ReverseOrder {
    earlier: u32,
    later: u32,
}

impl Decode<()> for ReverseOrder {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut ()) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "ReverseOrder")?;
        // Query the later field first, then return to the earlier one.
        if !Decoder::field(decoder, "later")? {
            return Err(CodecError::invalid("missing field `later`"));
        }
        let later = decoder.decode::<u32, ()>(ctx)?;
        if !Decoder::field(decoder, "earlier")? {
            return Err(CodecError::invalid("missing field `earlier`"));
        }
        let earlier = decoder.decode::<u32, ()>(ctx)?;
        Decoder::end_struct(decoder)?;
        Ok(ReverseOrder { earlier, later })
    }
}

#[test]
fn fields_are_read_by_name_in_any_order() {
    let value: Basic = load("second: hello\nfirst: 7\nthird: true\n").expect("out of order");
    assert_eq!(
        value,
        Basic {
            first: 7,
            second: "hello".to_string(),
            third: true
        }
    );
    let value: ReverseOrder = load("earlier: 1\nlater: 2\n").expect("reverse queries");
    assert_eq!(
        value,
        ReverseOrder {
            earlier: 1,
            later: 2
        }
    );
}

#[test]
fn missing_unknown_duplicate_and_shape_errors_have_locations() {
    let error = load::<Basic>("first: 1\nsecond: a\n").expect_err("missing field");
    assert!(error.message.contains("missing field `third`"));
    assert!(error.location.is_some());

    let error =
        load::<Basic>("first: 1\nsecond: a\nthird: true\nextra: 2\n").expect_err("unknown field");
    assert!(error.message.contains("unknown field `extra`"));
    assert!(error.location.is_some());

    let error =
        load::<Basic>("first: 1\nfirst: 2\nsecond: a\nthird: true\n").expect_err("duplicate field");
    assert!(error.message.contains("duplicate"));
    assert!(error.location.is_some());

    let error = load::<Basic>("- 1\n- a\n- true\n").expect_err("record shape");
    assert!(error.message.contains("expected a mapping"));
    assert!(error.location.is_some());

    let error = load::<u32>("[1, 2]\n").expect_err("scalar shape");
    assert!(error.message.contains("expected a scalar"));
    assert!(error.location.is_some());

    let error = load::<Basic>("first: 1\nsecond: a\nthird: 1\n").expect_err("scalar kind");
    assert!(error.message.contains("expected a boolean"));
    assert!(error.location.is_some());
}

#[test]
fn defaults_apply_only_when_missing() {
    let missing: WithDefault = load("present: 5\n").expect("default");
    assert_eq!(
        missing,
        WithDefault {
            present: 5,
            absent: 41
        }
    );
    let present: WithDefault = load("present: 5\nabsent: 9\n").expect("explicit");
    assert_eq!(
        present,
        WithDefault {
            present: 5,
            absent: 9
        }
    );
}

#[test]
fn option_uses_none_and_some_branch_shapes() {
    let missing: WithOption = load("{}").expect("default none");
    assert_eq!(missing, WithOption { optional: None });
    let none: WithOption = load("optional: none\n").expect("none branch");
    assert_eq!(none, WithOption { optional: None });
    let some: WithOption = load("optional: {some: text}\n").expect("some branch");
    assert_eq!(
        some,
        WithOption {
            optional: Some("text".to_string())
        }
    );
    let error = load::<WithOption>("optional: text\n").expect_err("plain optional value");
    assert!(error.message.contains("variant") || error.message.contains("expected"));
    let error = load::<WithOption>("optional: null\n").expect_err("null is not none");
    assert!(error.location.is_some());
}

#[test]
fn missing_option_without_default_is_an_error() {
    #[derive(Debug, PartialEq, DeriveDecode)]
    struct RequiredOption {
        #[allow(dead_code)]
        value: Option<u32>,
    }
    let error = load::<RequiredOption>("{}").expect_err("missing option field");
    assert!(error.message.contains("missing field `value`"));
}

#[derive(Debug, PartialEq, DeriveDecode)]
enum Choice {
    Plain,
    Named { number: u32, text: String },
    Pair(u8, u16),
    One(u32),
}

#[test]
fn enum_variant_shapes_and_errors() {
    let plain: Choice = load("plain\n").expect("unit variant");
    assert_eq!(plain, Choice::Plain);
    let named: Choice = load("named:\n  text: x\n  number: 3\n").expect("named payload");
    assert_eq!(
        named,
        Choice::Named {
            number: 3,
            text: "x".to_string()
        }
    );
    let pair: Choice = load("pair: [4, 5]\n").expect("tuple payload");
    assert_eq!(pair, Choice::Pair(4, 5));
    let one: Choice = load("one: 9\n").expect("single payload");
    assert_eq!(one, Choice::One(9));

    let error = load::<Choice>("bogus\n").expect_err("unknown unit variant");
    assert!(error.message.contains("unknown variant"));
    assert!(error.location.is_some());
    let error = load::<Choice>("bogus: 1\n").expect_err("unknown payload variant");
    assert!(error.message.contains("unknown variant"));
    let error = load::<Choice>("named:\n  number: 3\n").expect_err("missing payload field");
    assert!(error.message.contains("missing field `text`"));
    let error = load::<Choice>("pair: [4]\n").expect_err("short tuple payload");
    assert!(error.message.contains("two-element") || error.message.contains("field"));
    let error = load::<Choice>("plain: 1\n").expect_err("unit variant with payload");
    assert!(error.location.is_some());
}

#[test]
fn integer_conversions_are_exact_and_checked() {
    assert_eq!(load::<u8>("255\n").expect("u8 max"), 255);
    assert!(load::<u8>("256\n").is_err());
    assert!(load::<u8>("-1\n").is_err());
    assert_eq!(load::<u16>("257\n").expect("widening u16"), 257);
    assert!(load::<u8>("257\n").is_err());
    assert_eq!(load::<i32>("-32768\n").expect("signed"), -32768);
    assert_eq!(load::<i8>("-128\n").expect("i8 min"), -128);
    assert!(load::<i8>("128\n").is_err());
    assert!(load::<u16>("-1\n").is_err());
    assert!(load::<i64>("18446744073709551615\n").is_err());
    assert_eq!(
        load::<u64>("18446744073709551615\n").expect("u64 max"),
        u64::MAX
    );
    assert!(load::<u64>("18446744073709551616\n").is_err());
    assert_eq!(
        load::<i64>("-9223372036854775808\n").expect("i64 min"),
        i64::MIN
    );
    assert!(load::<i64>("9223372036854775808\n").is_err());
    assert_eq!(load::<u32>("2.0\n").expect("integral float"), 2);
    assert_eq!(load::<i8>("-1.0\n").expect("negative integral float"), -1);
    assert!(load::<u8>("2.5\n").is_err());
    assert!(load::<u8>("256.0\n").is_err());
    assert!(load::<u8>("-1.0\n").is_err());
}

#[test]
fn float_conversions_are_exact_and_checked() {
    assert_eq!(load::<f64>("1\n").expect("int to f64"), 1.0);
    assert_eq!(load::<f32>("1\n").expect("int to f32"), 1.0);
    assert_eq!(load::<f32>("16777216\n").expect("2^24 to f32"), 16777216.0);
    assert!(load::<f32>("16777217\n").is_err());
    assert_eq!(
        load::<f64>("16777217\n").expect("2^24+1 to f64"),
        16777217.0
    );
    assert_eq!(
        load::<f64>("9007199254740992\n").expect("2^53 to f64"),
        9007199254740992.0
    );
    assert!(load::<f64>("9007199254740993\n").is_err());
    assert_eq!(load::<f32>("1.5\n").expect("exact f32"), 1.5);
    assert!(load::<f32>("0.1\n").is_err());
    assert!(load::<f32>("1e300\n").is_err());
    assert_eq!(
        load::<f64>("-0.0\n").expect("negative zero").to_bits(),
        (-0.0f64).to_bits()
    );
    assert!(load::<f64>(".inf\n").expect("infinity").is_infinite());
    assert!(load::<f64>(".nan\n").expect("nan").is_nan());
}

#[test]
fn strings_bools_and_numbers_do_not_convert() {
    assert!(load::<u32>("\"1\"\n").is_err());
    assert!(load::<bool>("true\n").expect("bool"));
    assert!(load::<bool>("1\n").is_err());
    assert!(load::<bool>("\"true\"\n").is_err());
    assert!(load::<String>("1\n").is_err());
    assert!(load::<String>("true\n").is_err());
    assert_eq!(load::<String>("\"1\"\n").expect("string"), "1");
    assert!(load::<u32>("null\n").is_err());
}

#[test]
fn resolved_and_escaped_file_references_keep_chain_and_location() {
    #[derive(Debug, PartialEq, DeriveDecode)]
    struct Pair {
        a: u32,
        b: String,
    }
    let bytes = archive(&[
        ("pack.yml", "a: 1\nb: \"@file:nested/part\"\n"),
        ("nested/part.yml", "\"@file:missing.yml\"\n"),
    ]);
    let error = ccineud_resources::load::<(), Pair>(&bytes, ()).expect_err("missing target");
    assert!(error.message.contains("file not found"));
    assert!(error.location.is_some());
    assert!(error
        .chain
        .iter()
        .any(|path| path.as_ref() == "nested/part.yml"));

    let bytes = archive(&[
        ("pack.yml", "a: 1\nb: \"@file:nested/ok\"\n"),
        ("nested/ok.yml", "42\n"),
    ]);
    let error = ccineud_resources::load::<(), Pair>(&bytes, ()).expect_err("shape in target");
    assert!(error.message.contains("expected a string"));
    assert!(error.location.is_some());
    assert!(error
        .chain
        .iter()
        .any(|path| path.as_ref() == "nested/ok.yml"));
}

#[test]
fn registry_ids_resolve_in_the_parent_context() {
    #[derive(Debug, PartialEq)]
    struct Marker;

    impl RegistryType for Marker {
        const TYPE_NAME: &'static str = "Marker";
    }

    #[derive(Debug, PartialEq, DeriveDecode)]
    struct RefRoot {
        target: ccineud_resources::registry::RegistryId<Marker>,
    }

    #[derive(Clone)]
    struct Context {
        things: RegistryTableIds,
    }

    impl RegistryContext for Context {
        fn decode_registry_key<D: Decoder>(
            &mut self,
            decoder: &mut D,
        ) -> Result<Box<str>, CodecError<D::Source>> {
            Ok(read_registry_key(decoder)?.into_boxed_str())
        }
    }

    impl RegistryCodec<Marker> for Context {
        fn decode_registry_id<D: Decoder>(
            &self,
            decoder: &mut D,
        ) -> Result<RegistryId<Marker>, CodecError<D::Source>> {
            let key = read_registry_key(decoder)?;
            match self.things.resolve::<Marker>(&key) {
                Ok(id) => Ok(id),
                Err(RegistryResolveError::MissingKey { table, key }) => Err(CodecError::invalid(
                    format!("`@key:{key}` does not name an entry of registry `{table}`"),
                )),
            }
        }
    }

    let map = Context {
        things: RegistryTableIds::new("things", &[Box::from("a"), Box::from("b")]),
    };
    let bytes = archive(&[("pack.yml", "target: \"@key:b\"\n")]);
    let root: RefRoot = ccineud_resources::load(&bytes, map.clone()).expect("resolves");
    assert_eq!(root.target.index(), 1);

    let bytes = archive(&[("pack.yml", "target: \"b\"\n")]);
    let error = ccineud_resources::load::<_, RefRoot>(&bytes, map.clone())
        .expect_err("plain string is not a reference");
    assert!(error.message.contains("@key:"));
    assert!(error.location.is_some());

    let bytes = archive(&[("pack.yml", "target: \"@key:missing\"\n")]);
    let error =
        ccineud_resources::load::<_, RefRoot>(&bytes, map).expect_err("missing key is rejected");
    assert!(error.message.contains("things"));
    assert!(error.message.contains("missing"));
    assert!(error.location.is_some());
}

#[derive(Debug, PartialEq, DeriveDecode)]
struct RawName {
    r#type: u32,
}

#[derive(Debug, PartialEq, DeriveDecode)]
enum Naming {
    HTTPStatus,
}

#[test]
fn raw_identifiers_and_snake_case_names_are_kept() {
    let value: RawName = load("type: 5\n").expect("raw field key");
    assert_eq!(value, RawName { r#type: 5 });
    let value: Naming = load("http_status\n").expect("snake_case variant");
    assert_eq!(value, Naming::HTTPStatus);
}

#[derive(Debug)]
struct SemanticValue;

impl Decode<()> for SemanticValue {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut ()) -> Result<Self, CodecError<D::Source>> {
        let _ = decoder.u32()?;
        let _ = ctx;
        Err(CodecError::invalid("semantic rejection"))
    }
}

#[derive(Debug, DeriveDecode)]
#[allow(dead_code)]
struct SemanticRoot {
    value: SemanticValue,
}

#[test]
fn semantic_errors_from_child_types_get_node_location_and_reference_chain() {
    let bytes = archive(&[
        ("pack.yml", "value: \"@file:nested/bad.yml\"\n"),
        ("nested/bad.yml", "7\n"),
    ]);
    let error =
        ccineud_resources::load::<(), SemanticRoot>(&bytes, ()).expect_err("child semantic error");
    assert!(error.message.contains("semantic rejection"));
    let location = error.location.expect("child node location");
    assert_eq!(location.file.as_ref(), "nested/bad.yml");
    assert!(error
        .chain
        .iter()
        .any(|path| path.as_ref() == "nested/bad.yml"));
}
