#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Str {
    Static(&'static str),
    Dynamic(Box<str>),
}

impl Str {
    /// Borrows the text.
    pub fn as_str(&self) -> &str {
        match self {
            Str::Static(text) => text,
            Str::Dynamic(text) => text,
        }
    }
}

impl crate::io::Encode for Str {
    fn encode<W: crate::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), crate::io::Error<W::Err>> {
        self.as_str().encode(sink)
    }
}

impl crate::io::Decode for Str {
    fn decode<R: crate::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, crate::io::Error<R::Err>> {
        Ok(Str::Dynamic(String::decode(source)?.into_boxed_str()))
    }
}
