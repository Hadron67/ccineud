use ccineud_codec_macros::Encode;
#[derive(Encode)]
union U { a: u32, b: u32 }
fn main() {}
