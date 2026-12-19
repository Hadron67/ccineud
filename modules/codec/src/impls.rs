//! Implementations for primitive scalars and common containers.

use std::collections::HashSet;

use crate::{Decode, Decoder, Encode, Encoder, Error};

macro_rules! scalar_impl {
    ($ty:ty, $write:ident, $read:ident) => {
        impl<C: ?Sized> Encode<C> for $ty {
            fn encode<E: Encoder>(
                &self,
                encoder: &mut E,
                _ctx: &mut C,
            ) -> Result<(), Error<E::Source>> {
                encoder.$write(*self)
            }
        }

        impl<C: ?Sized> Decode<C> for $ty {
            fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
                decoder.$read()
            }
        }
    };
}

scalar_impl!(bool, bool, bool);
scalar_impl!(i8, i8, i8);
scalar_impl!(i16, i16, i16);
scalar_impl!(i32, i32, i32);
scalar_impl!(i64, i64, i64);
scalar_impl!(u8, u8, u8);
scalar_impl!(u16, u16, u16);
scalar_impl!(u32, u32, u32);
scalar_impl!(u64, u64, u64);
scalar_impl!(f32, f32, f32);
scalar_impl!(f64, f64, f64);

impl<C: ?Sized> Encode<C> for str {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.str(self)
    }
}

impl<C: ?Sized> Encode<C> for String {
    fn encode<E: Encoder>(&self, encoder: &mut E, _ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.str(self.as_str())
    }
}

impl<C: ?Sized> Decode<C> for String {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.str()
    }
}

impl<C: ?Sized, T: Encode<C> + ?Sized> Encode<C> for Box<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        (**self).encode(encoder, ctx)
    }
}

impl<C: ?Sized, T: Decode<C>> Decode<C> for Box<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        Ok(Box::new(decoder.decode::<T, C>(ctx)?))
    }
}

impl<C: ?Sized> Decode<C> for Box<str> {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, Error<D::Source>> {
        Ok(decoder.str()?.into_boxed_str())
    }
}

impl<C: ?Sized, T: Encode<C>> Encode<C> for [T] {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_seq(self.len())?;
        for item in self {
            item.encode(encoder, ctx)?;
        }
        encoder.end_seq()
    }
}

impl<C: ?Sized, T: Encode<C>> Encode<C> for Vec<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        self.as_slice().encode(encoder, ctx)
    }
}

impl<C: ?Sized, T: Decode<C>> Decode<C> for Vec<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_seq()?;
        let mut items = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            items.push(decoder.decode::<T, C>(ctx)?);
        }
        decoder.end_seq()?;
        Ok(items)
    }
}

impl<C: ?Sized, T: Encode<C>> Encode<C> for Option<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_enum("Option")?;
        match self {
            None => {
                encoder.variant(0, "none")?;
                encoder.end_enum()
            }
            Some(value) => {
                encoder.variant(1, "some")?;
                value.encode(encoder, ctx)?;
                encoder.end_enum()
            }
        }
    }
}

impl<C: ?Sized, T: Decode<C>> Decode<C> for Option<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        decoder.begin_enum("Option")?;
        if decoder.variant("none")?.is_some() {
            decoder.end_enum()?;
            return Ok(None);
        }
        if decoder.variant("some")?.is_some() {
            let value = decoder.decode::<T, C>(ctx)?;
            decoder.end_enum()?;
            return Ok(Some(value));
        }
        decoder.end_enum()?;
        Err(Error::invalid("unknown Option variant"))
    }
}

impl<C: ?Sized, T: Encode<C> + ?Sized> Encode<C> for &T {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        (**self).encode(encoder, ctx)
    }
}

impl<C: ?Sized, T: Encode<C>, const N: usize> Encode<C> for [T; N] {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_seq(N)?;
        for item in self {
            item.encode(encoder, ctx)?;
        }
        encoder.end_seq()
    }
}

impl<C: ?Sized, T: Decode<C>, const N: usize> Decode<C> for [T; N] {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_seq()?;
        if len != N {
            return Err(Error::invalid(format!(
                "expected {N} array elements, found {len}"
            )));
        }
        let mut items = Vec::with_capacity(N);
        for _ in 0..N {
            items.push(decoder.decode::<T, C>(ctx)?);
        }
        decoder.end_seq()?;
        items
            .try_into()
            .map_err(|_| Error::invalid("array length mismatch"))
    }
}

impl<C: ?Sized, T: Decode<C>> Decode<C> for Box<[T]> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        Ok(Vec::<T>::decode(decoder, ctx)?.into_boxed_slice())
    }
}

impl<C: ?Sized, T: Encode<C> + Eq + std::hash::Hash + Ord> Encode<C> for HashSet<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        let mut items: Vec<&T> = self.iter().collect();
        items.sort();
        encoder.begin_seq(items.len())?;
        for item in items {
            item.encode(encoder, ctx)?;
        }
        encoder.end_seq()
    }
}

impl<C: ?Sized, T: Decode<C> + Eq + std::hash::Hash> Decode<C> for HashSet<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_seq()?;
        let mut items = HashSet::with_capacity(len.min(4096));
        for _ in 0..len {
            items.insert(decoder.decode::<T, C>(ctx)?);
        }
        decoder.end_seq()?;
        Ok(items)
    }
}

impl<C: ?Sized, A: Encode<C>, B: Encode<C>> Encode<C> for (A, B) {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_seq(2)?;
        self.0.encode(encoder, ctx)?;
        self.1.encode(encoder, ctx)?;
        encoder.end_seq()
    }
}

impl<C: ?Sized, A: Decode<C>, B: Decode<C>> Decode<C> for (A, B) {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_seq()?;
        if len != 2 {
            return Err(Error::invalid(format!(
                "expected a two-element sequence, found {len} elements"
            )));
        }
        let first = decoder.decode::<A, C>(ctx)?;
        let second = decoder.decode::<B, C>(ctx)?;
        decoder.end_seq()?;
        Ok((first, second))
    }
}
