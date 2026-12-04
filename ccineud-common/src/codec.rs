//! Deterministic little-endian byte codecs for the wire format.
//!
//! The protocol is defined in `doc/ccineud-main.md`「编码与分帧」: little-endian
//! fixed-width integers, no alignment padding, strings as `u16` length + UTF-8,
//! lists as `u32` count + elements, enums as `u8` tag + payload and options as
//! `u8` tag + value. Floats travel as their IEEE-754 bit patterns.
//!
//! Encoding never fails: it appends to a `Vec<u8>`. Decoding is total and
//! returns an error instead of panicking on malformed input; a failed decode
//! never partially applies because callers build values only on `Ok`.

use ccineud_util::Id;

/// A failed decode.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// Byte offset at which the failure was detected.
    pub offset: usize,
    /// What went wrong.
    pub kind: DecodeErrorKind,
}

/// Failure categories of the wire codec.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DecodeErrorKind {
    /// The input ended before the value was complete.
    UnexpectedEnd,
    /// An enum tag or boolean is not one of the defined values.
    BadTag,
    /// A string is not valid UTF-8.
    BadUtf8,
    /// A length prefix exceeds the remaining input.
    BadLength,
    /// A float is not finite (the protocol never transmits NaN or infinities).
    NonFinite,
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let what = match self.kind {
            DecodeErrorKind::UnexpectedEnd => "unexpected end of input",
            DecodeErrorKind::BadTag => "invalid tag",
            DecodeErrorKind::BadUtf8 => "invalid utf-8",
            DecodeErrorKind::BadLength => "invalid length prefix",
            DecodeErrorKind::NonFinite => "non-finite float",
        };
        write!(f, "{} at byte {}", what, self.offset)
    }
}

impl std::error::Error for DecodeError {}

/// A cursor over a byte slice.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Wraps a byte slice.
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, pos: 0 }
    }

    /// Current offset.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// Remaining byte count.
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Whether the whole input has been consumed.
    pub fn is_empty(&self) -> bool {
        self.pos == self.data.len()
    }

    /// Takes the next `n` bytes.
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError {
            offset: self.pos,
            kind: DecodeErrorKind::BadLength,
        })?;
        if end > self.data.len() {
            return Err(DecodeError {
                offset: self.pos,
                kind: DecodeErrorKind::UnexpectedEnd,
            });
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    /// Reads one byte.
    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    /// Reads a `u16`.
    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// Reads a `u32`.
    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Reads a `u64`.
    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        let bytes = self.take(8)?;
        let mut buf = [0u8; 8];
        buf.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(buf))
    }

    /// Reads an `i32`.
    pub fn i32(&mut self) -> Result<i32, DecodeError> {
        Ok(self.u32()? as i32)
    }

    /// Reads an `i16`.
    pub fn i16(&mut self) -> Result<i16, DecodeError> {
        Ok(self.u16()? as i16)
    }

    /// Reads an `i64`.
    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        Ok(self.u64()? as i64)
    }

    /// Reads an `f64`; non-finite values are rejected.
    pub fn f64(&mut self) -> Result<f64, DecodeError> {
        let offset = self.pos;
        let value = f64::from_bits(self.u64()?);
        if !value.is_finite() {
            return Err(DecodeError {
                offset,
                kind: DecodeErrorKind::NonFinite,
            });
        }
        Ok(value)
    }

    /// Reads an `f32`; non-finite values are rejected.
    pub fn f32(&mut self) -> Result<f32, DecodeError> {
        let offset = self.pos;
        let value = f32::from_bits(self.u32()?);
        if !value.is_finite() {
            return Err(DecodeError {
                offset,
                kind: DecodeErrorKind::NonFinite,
            });
        }
        Ok(value)
    }

    /// Reads a boolean byte.
    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError {
                offset: self.pos - 1,
                kind: DecodeErrorKind::BadTag,
            }),
        }
    }

    /// Reads a length-prefixed UTF-8 string.
    pub fn string(&mut self) -> Result<String, DecodeError> {
        let len = self.u16()? as usize;
        let offset = self.pos;
        let bytes = self.take(len)?;
        core::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| DecodeError {
                offset,
                kind: DecodeErrorKind::BadUtf8,
            })
    }

    /// Reads a `u32`-prefixed element count and then each element.
    pub fn list<T: Decode>(&mut self) -> Result<Vec<T>, DecodeError> {
        let count = self.u32()? as usize;
        // A malicious count must not trigger a huge allocation: every element
        // is at least one byte, so the count is bounded by the input.
        if count > self.remaining() {
            return Err(DecodeError {
                offset: self.pos - 4,
                kind: DecodeErrorKind::BadLength,
            });
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(T::decode(self)?);
        }
        Ok(out)
    }

    /// Reads an optional value.
    pub fn option<T: Decode>(&mut self) -> Result<Option<T>, DecodeError> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(self)?)),
            _ => Err(DecodeError {
                offset: self.pos - 1,
                kind: DecodeErrorKind::BadTag,
            }),
        }
    }

    /// Reads an enum tag as `u8`.
    pub fn tag(&mut self) -> Result<u8, DecodeError> {
        self.u8()
    }
}

/// A value that can be appended to the wire format.
pub trait Encode {
    /// Appends the little-endian encoding of `self`.
    fn encode(&self, out: &mut Vec<u8>);
}

/// A value that can be read from the wire format.
pub trait Decode: Sized {
    /// Reads one value, failing without side effects on malformed input.
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

impl Encode for u8 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self);
    }
}

impl Decode for u8 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.u8()
    }
}

impl Encode for u16 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl Decode for u16 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.u16()
    }
}

impl Encode for u32 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl Decode for u32 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.u32()
    }
}

impl Encode for u64 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl Decode for u64 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.u64()
    }
}

impl Encode for i32 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl Decode for i32 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.i32()
    }
}

impl Encode for i16 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl Decode for i16 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.i16()
    }
}

impl Encode for f32 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_bits().to_le_bytes());
    }
}

impl Decode for f32 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.f32()
    }
}

impl Encode for f64 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_bits().to_le_bytes());
    }
}

impl Decode for f64 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.f64()
    }
}

impl Encode for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
}

impl Decode for bool {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bool()
    }
}

impl Encode for String {
    fn encode(&self, out: &mut Vec<u8>) {
        let bytes = self.as_bytes();
        let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
        len.encode(out);
        // Strings longer than `u16::MAX` are truncated at the encoding layer;
        // the semantic layers reject them first (`NameInvalid`).
        out.extend_from_slice(&bytes[..len as usize]);
    }
}

impl Decode for String {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.string()
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            None => out.push(0),
            Some(value) => {
                out.push(1);
                value.encode(out);
            }
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.option()
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u32).encode(out);
        for item in self {
            item.encode(out);
        }
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.list()
    }
}

impl<T: Encode> Encode for [T] {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u32).encode(out);
        for item in self {
            item.encode(out);
        }
    }
}

impl<A: Encode, B: Encode> Encode for (A, B) {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
        self.1.encode(out);
    }
}

impl<A: Decode, B: Decode> Decode for (A, B) {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok((A::decode(r)?, B::decode(r)?))
    }
}

impl<A: Encode, B: Encode, C: Encode> Encode for (A, B, C) {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
        self.1.encode(out);
        self.2.encode(out);
    }
}

impl<A: Decode, B: Decode, C: Decode> Decode for (A, B, C) {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok((A::decode(r)?, B::decode(r)?, C::decode(r)?))
    }
}

impl<T> Encode for Id<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.index().encode(out);
    }
}

impl<T> Decode for Id<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Id::new(u32::decode(r)?))
    }
}

/// Implements [`Encode`] and [`Decode`] for a struct with named fields, in
/// declaration order.
#[macro_export]
macro_rules! wire_struct {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        impl $crate::codec::Encode for $name {
            fn encode(&self, out: &mut Vec<u8>) {
                $( $crate::codec::Encode::encode(&self.$field, out); )*
            }
        }

        impl $crate::codec::Decode for $name {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> Result<Self, $crate::codec::DecodeError> {
                Ok(Self { $( $field: <$ty as $crate::codec::Decode>::decode(r)?, )* })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_round_trip() {
        let mut out = Vec::new();
        7u8.encode(&mut out);
        300u16.encode(&mut out);
        70000u32.encode(&mut out);
        (-9i32).encode(&mut out);
        1.5f64.encode(&mut out);
        true.encode(&mut out);
        "héllo".to_owned().encode(&mut out);
        Some(3u32).encode(&mut out);
        vec![1u16, 2, 3].encode(&mut out);

        let mut r = Reader::new(&out);
        assert_eq!(u8::decode(&mut r).unwrap(), 7);
        assert_eq!(u16::decode(&mut r).unwrap(), 300);
        assert_eq!(u32::decode(&mut r).unwrap(), 70000);
        assert_eq!(i32::decode(&mut r).unwrap(), -9);
        assert_eq!(f64::decode(&mut r).unwrap(), 1.5);
        assert!(bool::decode(&mut r).unwrap());
        assert_eq!(String::decode(&mut r).unwrap(), "héllo");
        assert_eq!(Option::<u32>::decode(&mut r).unwrap(), Some(3));
        assert_eq!(Vec::<u16>::decode(&mut r).unwrap(), vec![1, 2, 3]);
        assert!(r.is_empty());
    }

    #[test]
    fn truncated_input_fails() {
        let mut out = Vec::new();
        42u32.encode(&mut out);
        out.pop();
        assert!(u32::decode(&mut Reader::new(&out)).is_err());
    }

    #[test]
    fn non_finite_floats_are_rejected() {
        let mut out = Vec::new();
        f64::NAN.encode(&mut out);
        assert_eq!(
            f64::decode(&mut Reader::new(&out)).unwrap_err().kind,
            DecodeErrorKind::NonFinite
        );
    }

    #[test]
    fn absurd_list_length_fails() {
        let mut out = Vec::new();
        u32::MAX.encode(&mut out);
        assert!(Vec::<u8>::decode(&mut Reader::new(&out)).is_err());
    }
}
