use ccineud_codec_macros::Decode;
#[derive(Decode)]
#[codec(check = Ok(()))]
#[codec(check = Ok(()))]
struct Checked {
    value: u32,
}
fn main() {}
