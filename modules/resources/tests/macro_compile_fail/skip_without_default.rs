use ccineud_codec_macros::Decode;
struct NoDefault(u32);
#[derive(Decode)]
struct Skipped {
    #[codec(skip)]
    value: NoDefault,
}
fn main() {}
