//! State-machine codec protocol shared by binary and structured formats.
//!
//! Types describe their structure once by implementing [`Encode`] and
//! [`Decode`]. A backend implements [`Encoder`] or [`Decoder`] and owns the
//! representation: the binary backend reads and writes values in call order,
//! while a structured backend keeps field names and can answer field queries
//! in any order. The protocol has no value tree, no accessors and no field
//! descriptor traits.
//!
//! Records are opened with [`Encoder::begin_struct`], declared field by field
//! with [`Encoder::field`], and closed with [`Encoder::end_struct`]. Sequences
//! carry their item count in [`Encoder::begin_seq`] and every item ends with
//! [`Encoder::end_seq`]. Maps are opened with [`Encoder::begin_map`], declare
//! each string key with the same [`Encoder::field`] call, and are closed with
//! [`Encoder::end_map`]; decoders get the entry count from
//! [`Decoder::begin_map`], read one key at a time with
//! [`Decoder::next_entry`] before each value, and close with
//! [`Decoder::end_map`]. Enums declare a variant with its declaration index and
//! name through [`Encoder::variant`]; a payload may follow, and
//! [`Encoder::end_enum`] closes the value. Decoders query a supported variant
//! by name with [`Decoder::variant`] and receive its declaration index when it
//! is the selected one. Structured backends may defer the unit/payload decision
//! until the operation after `variant`.
//!
//! Contexts are explicit: methods take `&mut C`, types implement
//! `Encode<C>`/`Decode<C>`, and types without an environment use `()`. A
//! backend never owns the context.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

use std::fmt;

pub mod binary;
pub mod bytes;
mod impls;
pub mod map;
pub mod semantic;

/// Byte sink of a semantic hash.
pub trait SemanticHasher {
    /// Folds one byte slice into the state.
    fn write(&mut self, bytes: &[u8]);
}

/// A value with a backend-independent semantic hash.
///
/// Implementations fold the semantic value of the type without consulting an
/// [`Encoder`], a [`Decoder`] or a context. Structs fold their fields in
/// declaration order and skip `computed` fields, enums fold the variant
/// declaration index followed by the payload fields, sequences fold their
/// length followed by the items, options fold a presence marker, and floats
/// fold their IEEE bit pattern with `-0.0` normalized to `0.0`. Lengths are
/// little-endian `u64` values.
pub trait SemanticHash {
    /// Folds the semantic value of `self` into `state`.
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H);
}

/// Category of a codec failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The byte source, byte sink or structured backend failed.
    Backend,
    /// The encoder or decoder was used in an unbalanced or out-of-order way.
    Protocol,
    /// The input does not contain a valid value of the requested type.
    Invalid,
    /// The value cannot be represented by the selected representation.
    Unsupported,
}

/// Failure of an [`Encode`], [`Decode`] or backend operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error<E> {
    kind: ErrorKind,
    message: Box<str>,
    source: Option<E>,
    location: Option<usize>,
}

impl<E> Error<E> {
    /// Rebuilds an error from its category, description and backend detail.
    pub fn from_parts(
        kind: ErrorKind,
        message: impl Into<Box<str>>,
        source: Option<E>,
    ) -> Error<E> {
        Error {
            kind,
            message: message.into(),
            source,
            location: None,
        }
    }

    /// Splits the error into its category, description and backend detail.
    pub fn into_parts(self) -> (ErrorKind, Box<str>, Option<E>) {
        (self.kind, self.message, self.source)
    }

    /// A failure reported by the backend itself.
    pub fn backend(source: E) -> Error<E> {
        Error {
            kind: ErrorKind::Backend,
            message: Box::from(""),
            source: Some(source),
            location: None,
        }
    }

    /// A backend failure with an additional description.
    pub fn backend_with(source: E, message: impl Into<Box<str>>) -> Error<E> {
        Error {
            kind: ErrorKind::Backend,
            message: message.into(),
            source: Some(source),
            location: None,
        }
    }

    /// A protocol misuse (unbalanced or out-of-order calls).
    pub fn protocol(message: impl Into<Box<str>>) -> Error<E> {
        Error {
            kind: ErrorKind::Protocol,
            message: message.into(),
            source: None,
            location: None,
        }
    }

    /// Invalid input data.
    pub fn invalid(message: impl Into<Box<str>>) -> Error<E> {
        Error {
            kind: ErrorKind::Invalid,
            message: message.into(),
            source: None,
            location: None,
        }
    }

    /// A value the selected representation cannot express.
    pub fn unsupported(message: impl Into<Box<str>>) -> Error<E> {
        Error {
            kind: ErrorKind::Unsupported,
            message: message.into(),
            source: None,
            location: None,
        }
    }

    /// Error category.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Human-readable description; may be empty for backend failures.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Backend-provided source/detail value, when present.
    pub fn source(&self) -> Option<&E> {
        self.source.as_ref()
    }

    /// Mutable access to the backend-provided source/detail value.
    pub fn source_mut(&mut self) -> Option<&mut E> {
        self.source.as_mut()
    }

    /// Consumes the error and returns its backend-provided source/detail value.
    pub fn into_source(self) -> Option<E> {
        self.source
    }

    /// Position within the source file as a zero-based byte offset, when known.
    pub fn location(&self) -> Option<usize> {
        self.location
    }

    /// Attaches a source-file byte offset if none is present yet.
    pub fn with_location(mut self, location: usize) -> Error<E> {
        if self.location.is_none() {
            self.location = Some(location);
        }
        self
    }

    /// Sets the source-file byte offset.
    pub fn set_location(&mut self, location: usize) {
        self.location = Some(location);
    }

    /// Attaches a backend-provided detail if none is present.
    pub fn with_source(mut self, source: E) -> Error<E> {
        if self.source.is_none() {
            self.source = Some(source);
        }
        self
    }

    /// Sets the backend-provided detail, replacing an existing one.
    pub fn set_source(&mut self, source: E) {
        self.source = Some(source);
    }

    /// Replaces the backend-provided detail.
    pub fn replace_source(mut self, source: E) -> Error<E> {
        self.source = Some(source);
        self
    }

    /// Replaces the description.
    pub fn with_message(mut self, message: impl Into<Box<str>>) -> Error<E> {
        self.message = message.into();
        self
    }

    /// Maps the backend-provided detail to another type.
    pub fn map_source<O, F>(self, f: F) -> Error<O>
    where
        F: FnOnce(E) -> O,
    {
        Error {
            kind: self.kind,
            message: self.message,
            source: self.source.map(f),
            location: self.location,
        }
    }
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.kind {
            ErrorKind::Backend => "backend error",
            ErrorKind::Protocol => "codec protocol error",
            ErrorKind::Invalid => "invalid data",
            ErrorKind::Unsupported => "unsupported value",
        };
        f.write_str(label)?;
        if !self.message.is_empty() {
            write!(f, ": {}", self.message)?;
        }
        if let Some(location) = self.location {
            write!(f, " (at byte offset {location})")?;
        }
        if let Some(source) = &self.source {
            write!(f, ": {source}")?;
        }
        Ok(())
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for Error<E> {}

/// Write side of a format backend.
///
/// A backend maintains the currently open records, sequences and enums and
/// rejects unbalanced or out-of-order calls with [`Error::protocol`].
pub trait Encoder: Sized {
    /// Error type of the underlying byte sink or structured target.
    type Source;

    /// Opens a named record.
    fn begin_struct(&mut self, name: &str) -> Result<(), Error<Self::Source>>;

    /// Declares the next field of the open record or the string key of the
    /// next map entry; the value follows.
    fn field(&mut self, name: &str) -> Result<(), Error<Self::Source>>;

    /// Closes the open record.
    fn end_struct(&mut self) -> Result<(), Error<Self::Source>>;

    /// Opens a map of `len` entries.
    ///
    /// Each entry declares its string key with [`Encoder::field`] and writes
    /// its value next; [`Encoder::end_map`] closes the map.
    fn begin_map(&mut self, _len: usize) -> Result<(), Error<Self::Source>> {
        Err(Error::unsupported("this encoder does not support maps"))
    }

    /// Closes the open map.
    fn end_map(&mut self) -> Result<(), Error<Self::Source>> {
        Err(Error::unsupported("this encoder does not support maps"))
    }

    /// Opens a sequence of `len` items.
    fn begin_seq(&mut self, len: usize) -> Result<(), Error<Self::Source>>;

    /// Closes the open sequence.
    fn end_seq(&mut self) -> Result<(), Error<Self::Source>>;

    /// Opens a named enum value.
    fn begin_enum(&mut self, name: &str) -> Result<(), Error<Self::Source>>;

    /// Selects variant `index` (its declaration position) with `name`.
    fn variant(&mut self, index: u32, name: &str) -> Result<(), Error<Self::Source>>;

    /// Closes the open enum value.
    fn end_enum(&mut self) -> Result<(), Error<Self::Source>>;

    /// Writes a boolean.
    fn bool(&mut self, value: bool) -> Result<(), Error<Self::Source>>;

    /// Writes an `i8`.
    fn i8(&mut self, value: i8) -> Result<(), Error<Self::Source>>;

    /// Writes an `i16`.
    fn i16(&mut self, value: i16) -> Result<(), Error<Self::Source>>;

    /// Writes an `i32`.
    fn i32(&mut self, value: i32) -> Result<(), Error<Self::Source>>;

    /// Writes an `i64`.
    fn i64(&mut self, value: i64) -> Result<(), Error<Self::Source>>;

    /// Writes a `u8`.
    fn u8(&mut self, value: u8) -> Result<(), Error<Self::Source>>;

    /// Writes a `u16`.
    fn u16(&mut self, value: u16) -> Result<(), Error<Self::Source>>;

    /// Writes a `u32`.
    fn u32(&mut self, value: u32) -> Result<(), Error<Self::Source>>;

    /// Writes a `u64`.
    fn u64(&mut self, value: u64) -> Result<(), Error<Self::Source>>;

    /// Writes an `f32`.
    fn f32(&mut self, value: f32) -> Result<(), Error<Self::Source>>;

    /// Writes an `f64`.
    fn f64(&mut self, value: f64) -> Result<(), Error<Self::Source>>;

    /// Writes a string.
    fn str(&mut self, value: &str) -> Result<(), Error<Self::Source>>;

    /// Writes a byte string.
    fn bytes(&mut self, value: &[u8]) -> Result<(), Error<Self::Source>>;
}

/// Read side of a format backend.
///
/// Container values must be read through [`Decoder::decode`] so a structured
/// backend can associate semantic errors with the current node.
pub trait Decoder: Sized {
    /// Error type of the underlying byte source or structured input.
    type Source;

    /// Opens a named record.
    fn begin_struct(&mut self, name: &str) -> Result<(), Error<Self::Source>>;

    /// Returns whether the field `name` exists; a present value follows.
    fn field(&mut self, name: &str) -> Result<bool, Error<Self::Source>>;

    /// Closes the open record, rejecting unconsumed or unknown fields.
    fn end_struct(&mut self) -> Result<(), Error<Self::Source>>;

    /// Opens a map and returns its number of entries.
    ///
    /// Each entry reads its key with [`Decoder::next_entry`] before its value;
    /// [`Decoder::end_map`] closes the map.
    fn begin_map(&mut self) -> Result<usize, Error<Self::Source>> {
        Err(Error::unsupported("this decoder does not support maps"))
    }

    /// Returns the key of the next entry of the open map; its value follows.
    fn next_entry(&mut self) -> Result<String, Error<Self::Source>> {
        Err(Error::unsupported("this decoder does not support maps"))
    }

    /// Closes the open map.
    fn end_map(&mut self) -> Result<(), Error<Self::Source>> {
        Err(Error::unsupported("this decoder does not support maps"))
    }

    /// Opens a sequence and returns the number of items.
    fn begin_seq(&mut self) -> Result<usize, Error<Self::Source>>;

    /// Closes the open sequence.
    fn end_seq(&mut self) -> Result<(), Error<Self::Source>>;

    /// Opens a named enum value.
    fn begin_enum(&mut self, name: &str) -> Result<(), Error<Self::Source>>;

    /// Queries whether a supported variant `name` is selected and returns its
    /// declaration index when it is. Queries must follow declaration order so
    /// the binary backend can match the encoded index.
    fn variant(&mut self, name: &str) -> Result<Option<u32>, Error<Self::Source>>;

    /// Closes the open enum value.
    fn end_enum(&mut self) -> Result<(), Error<Self::Source>>;

    /// Reads a boolean.
    fn bool(&mut self) -> Result<bool, Error<Self::Source>>;

    /// Reads an `i8`.
    fn i8(&mut self) -> Result<i8, Error<Self::Source>>;

    /// Reads an `i16`.
    fn i16(&mut self) -> Result<i16, Error<Self::Source>>;

    /// Reads an `i32`.
    fn i32(&mut self) -> Result<i32, Error<Self::Source>>;

    /// Reads an `i64`.
    fn i64(&mut self) -> Result<i64, Error<Self::Source>>;

    /// Reads a `u8`.
    fn u8(&mut self) -> Result<u8, Error<Self::Source>>;

    /// Reads a `u16`.
    fn u16(&mut self) -> Result<u16, Error<Self::Source>>;

    /// Reads a `u32`.
    fn u32(&mut self) -> Result<u32, Error<Self::Source>>;

    /// Reads a `u64`.
    fn u64(&mut self) -> Result<u64, Error<Self::Source>>;

    /// Reads an `f32`.
    fn f32(&mut self) -> Result<f32, Error<Self::Source>>;

    /// Reads an `f64`.
    fn f64(&mut self) -> Result<f64, Error<Self::Source>>;

    /// Reads a string.
    fn str(&mut self) -> Result<String, Error<Self::Source>>;

    /// Reads a byte string.
    fn bytes(&mut self) -> Result<Vec<u8>, Error<Self::Source>>;

    /// Reads one child value of type `T` using context `ctx`.
    ///
    /// Structured backends override this entry to attach the child node to
    /// semantic errors that carry no position yet.
    fn decode<T, C>(&mut self, ctx: &mut C) -> Result<T, Error<Self::Source>>
    where
        T: Decode<C>,
        C: ?Sized,
    {
        T::decode(self, ctx)
    }
}

/// A value that can be written by any [`Encoder`] using context `C`.
pub trait Encode<C: ?Sized = ()> {
    /// Writes `self`.
    fn encode<E>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>>
    where
        E: Encoder;
}

/// A value that can be read by any [`Decoder`] using context `C`.
pub trait Decode<C: ?Sized = ()>: Sized {
    /// Reads a value.
    fn decode<D>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>>
    where
        D: Decoder;
}
