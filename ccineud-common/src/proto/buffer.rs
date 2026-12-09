use ccineud_util::{io::{Decode, Encode}, packet::Splitter};

#[derive(Debug)]
pub struct ChannelBuffer {
    splitter: Splitter,
    out_buffer: Vec<u8>,
}

impl ChannelBuffer {
    pub fn on_data<P: Decode>(&mut self, data: &[u8], mut handler: impl FnMut(P)) {
        todo!()
    }
    pub fn write<P: Encode>(&mut self, packet: P) {
        todo!()
    }
}
