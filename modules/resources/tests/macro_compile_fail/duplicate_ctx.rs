use ccineud_codec_macros::Encode;
#[derive(Encode)]
struct Duplicate {
    #[codec(encode_ctx = ctx => &mut *ctx)]
    #[codec(encode_ctx = ctx => &mut *ctx)]
    value: u32,
}
fn main() {}
