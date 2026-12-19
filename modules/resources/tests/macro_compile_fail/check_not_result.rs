use ccineud_codec_macros::Decode;
#[derive(Decode)]
#[codec(check = 1)]
struct Checked {
    value: u32,
}
fn main() {}
