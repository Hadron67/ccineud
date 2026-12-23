use ccineud_codec_macros::Computed as DeriveComputed;

#[allow(dead_code)]
#[derive(DeriveComputed)]
struct Other {
    base: u32,
    #[codec(computed = Ok(base))]
    first: u32,
    #[codec(computed = Ok(first + 1))]
    second: u32,
}
