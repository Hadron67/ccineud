use ccineud_codec_macros::Encode;
#[derive(Encode)]
struct Duplicate {
    #[encode_ctx(u32 = &mut *ctx)]
    #[encode_ctx(u32 = &mut *ctx)]
    value: u32,
}
fn main() {}
