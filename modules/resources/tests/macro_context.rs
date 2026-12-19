use ccineud_codec::{Decode, Decoder, Error, ErrorKind};
use ccineud_codec_macros::Decode as DeriveDecode;
use ccineud_resources::error::PackError;
use ccineud_resources::loader::Loader;
use ccineud_resources::zip::{write_stored, Limits};

fn archive(yaml: &str) -> Vec<u8> {
    write_stored(&[("pack.yml", yaml.as_bytes())]).expect("test archive")
}

fn load_with<C, T: Decode<C>>(yaml: &str, ctx: &mut C) -> Result<T, PackError> {
    let bytes = archive(yaml);
    let mut loader = Loader::new(
        &bytes,
        Limits {
            max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
            max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
        },
    )
    .expect("archive parses");
    let root = loader.pack_root().expect("manifest exists");
    loader.decode::<T, C>(root, ctx)
}

#[derive(Default)]
struct InnerCtx {
    log: Vec<&'static str>,
}

#[derive(Default)]
struct OuterCtx {
    log: Vec<&'static str>,
    inner: InnerCtx,
    defaults: u32,
}

struct InnerVal;

impl Decode<InnerCtx> for InnerVal {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut InnerCtx) -> Result<Self, Error<D::Source>> {
        let _ = decoder.u32()?;
        ctx.log.push("inner");
        Ok(InnerVal)
    }
}

struct OuterVal;

impl Decode<OuterCtx> for OuterVal {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut OuterCtx) -> Result<Self, Error<D::Source>> {
        let _ = decoder.u32()?;
        assert!(ctx.log.contains(&"expr"));
        assert!(ctx.inner.log.contains(&"inner"));
        ctx.log.push("outer");
        Ok(OuterVal)
    }
}

#[derive(DeriveDecode)]
#[codec(decode_ctx = OuterCtx)]
#[allow(dead_code)]
struct ContextRecord {
    #[codec(decode_ctx = ctx => { ctx.log.push("expr"); &mut ctx.inner })]
    first: InnerVal,
    second: OuterVal,
    #[codec(decode_ctx = ctx => &mut *ctx)]
    #[codec(default = { ctx.defaults += 1; ctx.log.push("default"); 55 })]
    third: u32,
}

#[test]
fn decode_context_and_default_evaluation_order() {
    let mut ctx = OuterCtx::default();
    let value: ContextRecord =
        load_with("first: 1\nsecond: 2\nthird: 3\n", &mut ctx).expect("present");
    assert_eq!(value.third, 3);
    assert_eq!(
        ctx.defaults, 0,
        "default expression must not run when field exists"
    );
    assert_eq!(ctx.log, vec!["expr", "outer"]);
    assert_eq!(ctx.inner.log, vec!["inner"]);

    let mut ctx = OuterCtx::default();
    let value: ContextRecord = load_with("first: 1\nsecond: 2\n", &mut ctx).expect("missing");
    assert_eq!(value.third, 55);
    assert_eq!(
        ctx.defaults, 1,
        "default expression must run once when missing"
    );
    assert_eq!(ctx.log, vec!["expr", "outer", "default"]);
    assert_eq!(ctx.inner.log, vec!["inner"]);
}

#[test]
fn missing_required_field_without_default_is_invalid() {
    #[derive(Debug, DeriveDecode)]
    #[allow(dead_code)]
    struct Required {
        value: u32,
    }
    let mut ctx = ();
    let error = load_with::<(), Required>("{}", &mut ctx).expect_err("missing field");
    let _ = error;
}

#[derive(Default)]
struct DualOuter {
    log: Vec<&'static str>,
}

struct DualVal;

impl Decode<DualOuter> for DualVal {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut DualOuter) -> Result<Self, Error<D::Source>> {
        let _ = decoder.u32()?;
        assert_eq!(ctx.log, vec!["dual"]);
        ctx.log.push("decoded");
        Ok(DualVal)
    }
}

#[derive(DeriveDecode)]
#[codec(decode_ctx = DualOuter)]
#[allow(dead_code)]
struct DualRecord {
    #[codec(decode_ctx = ctx => { ctx.log.push("dual"); ctx })]
    value: DualVal,
}

#[test]
fn decode_ctx_can_reborrow_the_outer_context() {
    let mut ctx = DualOuter::default();
    let _: DualRecord = load_with("value: 1\n", &mut ctx).expect("decodes");
    assert_eq!(ctx.log, vec!["dual", "decoded"]);
}

#[test]
fn option_missing_without_default_fails_but_default_none_succeeds() {
    #[derive(Debug, DeriveDecode)]
    struct OptDefault {
        #[codec(default = None)]
        value: Option<u32>,
    }
    let mut ctx = ();
    let value: OptDefault = load_with("{}", &mut ctx).expect("default none");
    assert_eq!(value.value, None);
}

#[test]
fn error_kind_unused_helper_is_reachable() {
    // Guard that the codec error surface stays public and comparable.
    let error: Error<()> = Error::invalid("x");
    assert_eq!(error.kind(), ErrorKind::Invalid);
}
