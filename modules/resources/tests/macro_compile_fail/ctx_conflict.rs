use ccineud_codec_macros::Decode;
#[derive(Decode)]
struct Conflict {
    #[codec(ctx = ctx => &mut *ctx)]
    #[codec(decode_ctx = ctx => &mut *ctx)]
    value: u32,
}
fn main() {}
