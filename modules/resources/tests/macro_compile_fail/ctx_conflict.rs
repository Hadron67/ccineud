use ccineud_codec_macros::Decode;
#[derive(Decode)]
struct Conflict {
    #[ctx(u32 = &mut *ctx)]
    #[decode_ctx(u32 = &mut *ctx)]
    value: u32,
}
fn main() {}
