///! A structural version of [`crate::io::Encode`] and [`crate::io::Decode`], used to
/// allow implementing (de)serialize to objects such as JSON and NBT.
///
/// This is for future plan: the first version of the project uses [`crate::io::Encode`] and [`crate::io::Decode`].

pub trait Encoder {
    type Error;

    fn write_u8(&mut self, value: u8) -> Result<(), Self::Error>;

    fn begin_records(&mut self, name: &str) -> Result<(), Self::Error>;
    fn begin_field(&mut self, name: &str) -> Result<(), Self::Error>;
    fn end_field(&mut self) -> Result<(), Self::Error>;
    fn end_records(&mut self) -> Result<(), Self::Error>;
}
