//! Semantic hashing independent of codec backends and contexts.
//!
//! A [`SemanticHash`] implementation folds the semantic value of a type into a
//! [`SemanticHasher`]. It never consults an [`crate::Encoder`], a
//! [`crate::Decoder`] or a context, so the same value always produces the same
//! byte stream regardless of how a backend lays the value out on the wire.
//!
//! Structural rules:
//! * structs fold their fields in declaration order and skip `computed` fields;
//! * enums fold the variant declaration index followed by the payload fields;
//! * sequences and strings fold their length followed by their items or bytes;
//! * options fold a presence marker (`0` for `None`, `1` for `Some`) and then
//!   the value;
//! * floats fold the IEEE bit pattern with `-0.0` normalized to `0.0`.
//!
//! Lengths are little-endian `u64` values and scalar integers fold their
//! little-endian bytes.

use crate::{SemanticHash, SemanticHasher};

fn write_length<H: SemanticHasher + ?Sized>(state: &mut H, len: usize) {
    state.write(&(len as u64).to_le_bytes());
}

macro_rules! integer_impl {
    ($ty:ty) => {
        impl SemanticHash for $ty {
            fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
                state.write(&self.to_le_bytes());
            }
        }
    };
}

integer_impl!(u8);
integer_impl!(u16);
integer_impl!(u32);
integer_impl!(u64);
integer_impl!(i8);
integer_impl!(i16);
integer_impl!(i32);
integer_impl!(i64);

impl SemanticHash for bool {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        state.write(&[u8::from(*self)]);
    }
}

impl SemanticHash for f32 {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        let bits = if *self == 0.0 {
            0.0f32.to_bits()
        } else {
            self.to_bits()
        };
        state.write(&bits.to_le_bytes());
    }
}

impl SemanticHash for f64 {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        let bits = if *self == 0.0 {
            0.0f64.to_bits()
        } else {
            self.to_bits()
        };
        state.write(&bits.to_le_bytes());
    }
}

impl SemanticHash for str {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        write_length(state, self.len());
        state.write(self.as_bytes());
    }
}

impl SemanticHash for String {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.as_str().semantic_hash(state);
    }
}

impl<T: SemanticHash + ?Sized> SemanticHash for &T {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        (**self).semantic_hash(state);
    }
}

impl<T: SemanticHash + ?Sized> SemanticHash for Box<T> {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        (**self).semantic_hash(state);
    }
}

impl<T: SemanticHash> SemanticHash for [T] {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        write_length(state, self.len());
        for item in self {
            item.semantic_hash(state);
        }
    }
}

impl<T: SemanticHash> SemanticHash for Vec<T> {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.as_slice().semantic_hash(state);
    }
}

impl<T: SemanticHash, const N: usize> SemanticHash for [T; N] {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.as_slice().semantic_hash(state);
    }
}

impl<A: SemanticHash, B: SemanticHash> SemanticHash for (A, B) {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.0.semantic_hash(state);
        self.1.semantic_hash(state);
    }
}

impl<T: SemanticHash> SemanticHash for Option<T> {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        match self {
            None => state.write(&[0]),
            Some(value) => {
                state.write(&[1]);
                value.semantic_hash(state);
            }
        }
    }
}
