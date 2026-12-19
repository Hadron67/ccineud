use ccineud_codec_macros::Encode;
#[derive(Encode)]
#[codec(transparent)]
struct Transparent {
    first: u32,
    second: u32,
}
fn main() {}
