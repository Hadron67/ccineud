use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode,
};

#[allow(dead_code)]
#[derive(DeriveDecode, DeriveComputed)]
struct Bound {
    base: u32,
    #[codec(computed = |offset: &u32| Ok(base + *offset))]
    total: u32,
}
