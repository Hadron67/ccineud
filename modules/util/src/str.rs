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

impl<C: ?Sized> ccineud_codec::Encode<C> for Str {
    fn encode<E: ccineud_codec::Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), ccineud_codec::Error<E::Source>> {
        self.as_str().encode(encoder, ctx)
    }
}

impl<C: ?Sized> ccineud_codec::Decode<C> for Str {
    fn decode<D: ccineud_codec::Decoder>(
        decoder: &mut D,
        _ctx: &mut C,
    ) -> Result<Self, ccineud_codec::Error<D::Source>> {
        Ok(Str::Dynamic(decoder.str()?.into_boxed_str()))
    }
}
