//! Non-structured, little-endian binary backend.
//!
//! Records and field names occupy no bytes: fields are written and read in call
//! order. Lengths are `u32` and enum indices are one byte, matching the data
//! widths the project already uses. Scalar reads use the requested width
//! directly and never convert between widths; an unknown enum index, a boolean
//! byte other than 0 or 1, truncation and trailing bytes are data errors.

use std::collections::HashSet;
use std::io;

use crate::bytes;
use crate::bytes::{Read, Write};
use crate::{Decode, Decoder, Encode, Encoder, Error};

const UNKNOWN_VARIANT: &str = "unknown enum variant";

enum EncFrame {
    Struct { field: bool },
    Map { remaining: usize, key_written: bool },
    Seq { remaining: usize },
    Enum { variant: bool, payload: bool },
}

impl EncFrame {
    fn take_value(&mut self) -> Result<(), Error<()>> {
        match self {
            EncFrame::Struct { field } => {
                if !*field {
                    return Err(Error::protocol("a record field value was not declared"));
                }
                *field = false;
                Ok(())
            }
            EncFrame::Map { key_written, .. } => {
                if !*key_written {
                    return Err(Error::protocol("a map entry value was not declared"));
                }
                *key_written = false;
                Ok(())
            }
            EncFrame::Seq { remaining } => {
                if *remaining == 0 {
                    return Err(Error::protocol("a sequence received too many items"));
                }
                *remaining -= 1;
                Ok(())
            }
            EncFrame::Enum { variant, payload } => {
                if !*variant {
                    return Err(Error::protocol("an enum value has no selected variant"));
                }
                if *payload {
                    return Err(Error::protocol(
                        "an enum variant received too many payloads",
                    ));
                }
                *payload = true;
                Ok(())
            }
        }
    }
}

/// Binary encoder over a byte sink.
pub struct BinaryEncoder<'a, W: Write + ?Sized> {
    sink: &'a mut W,
    frames: Vec<EncFrame>,
}

impl<'a, W: Write + ?Sized> BinaryEncoder<'a, W> {
    /// Creates an encoder over `sink`.
    pub fn new(sink: &'a mut W) -> BinaryEncoder<'a, W> {
        BinaryEncoder {
            sink,
            frames: Vec::new(),
        }
    }

    fn take_value(&mut self) -> Result<(), Error<W::Err>> {
        if let Some(frame) = self.frames.last_mut() {
            frame
                .take_value()
                .map_err(|error| Error::protocol(error.message()))?;
        }
        Ok(())
    }

    fn write_u32(&mut self, value: u32) -> Result<(), Error<W::Err>> {
        bytes::write_u32(self.sink, value).map_err(Error::backend)
    }
}

impl<W: Write + ?Sized> std::fmt::Debug for BinaryEncoder<'_, W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinaryEncoder")
            .field("open_frames", &self.frames.len())
            .finish_non_exhaustive()
    }
}

impl<W: Write + ?Sized> Encoder for BinaryEncoder<'_, W> {
    type Source = W::Err;

    fn begin_struct(&mut self, _name: &str) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        self.frames.push(EncFrame::Struct { field: false });
        Ok(())
    }

    fn field(&mut self, name: &str) -> Result<(), Error<Self::Source>> {
        match self.frames.last_mut() {
            Some(EncFrame::Struct { field }) if !*field => {
                *field = true;
                Ok(())
            }
            Some(EncFrame::Struct { .. }) => Err(Error::protocol(
                "a record field value must be written before the next field",
            )),
            Some(EncFrame::Map {
                remaining,
                key_written,
            }) if !*key_written => {
                if *remaining == 0 {
                    return Err(Error::protocol("a map received too many entries"));
                }
                if name.is_empty() {
                    return Err(Error::invalid("map key must not be empty"));
                }
                let len = u32::try_from(name.len())
                    .map_err(|_| Error::unsupported("map key exceeds u32"))?;
                bytes::write_u32(self.sink, len).map_err(Error::backend)?;
                bytes::write_bytes(self.sink, name.as_bytes()).map_err(Error::backend)?;
                *remaining -= 1;
                *key_written = true;
                Ok(())
            }
            Some(EncFrame::Map { .. }) => Err(Error::protocol(
                "a map entry value must be written before the next field",
            )),
            _ => Err(Error::protocol("field declared outside a record or map")),
        }
    }

    fn end_struct(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(EncFrame::Struct { field: false }) => Ok(()),
            Some(EncFrame::Struct { .. }) => {
                self.frames.push(EncFrame::Struct { field: true });
                Err(Error::protocol(
                    "a record ended before its last field value",
                ))
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_struct does not close the open value"))
            }
            None => Err(Error::protocol("end_struct without an open record")),
        }
    }

    fn begin_map(&mut self, len: usize) -> Result<(), Error<Self::Source>> {
        let len = u32::try_from(len).map_err(|_| Error::unsupported("map length exceeds u32"))?;
        self.take_value()?;
        self.write_u32(len)?;
        self.frames.push(EncFrame::Map {
            remaining: len as usize,
            key_written: false,
        });
        Ok(())
    }

    fn end_map(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(EncFrame::Map {
                remaining: 0,
                key_written: false,
            }) => Ok(()),
            Some(EncFrame::Map {
                remaining,
                key_written,
            }) => {
                self.frames.push(EncFrame::Map {
                    remaining,
                    key_written,
                });
                Err(if key_written {
                    Error::protocol("a map ended before its last entry value")
                } else {
                    Error::protocol("a map ended before all entries")
                })
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_map does not close the open value"))
            }
            None => Err(Error::protocol("end_map without an open map")),
        }
    }

    fn begin_seq(&mut self, len: usize) -> Result<(), Error<Self::Source>> {
        let len =
            u32::try_from(len).map_err(|_| Error::unsupported("sequence length exceeds u32"))?;
        self.take_value()?;
        self.write_u32(len)?;
        self.frames.push(EncFrame::Seq {
            remaining: len as usize,
        });
        Ok(())
    }

    fn end_seq(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(EncFrame::Seq { remaining: 0 }) => Ok(()),
            Some(EncFrame::Seq { remaining }) => {
                self.frames.push(EncFrame::Seq { remaining });
                Err(Error::protocol("a sequence ended before all items"))
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_seq does not close the open value"))
            }
            None => Err(Error::protocol("end_seq without an open sequence")),
        }
    }

    fn begin_enum(&mut self, _name: &str) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        self.frames.push(EncFrame::Enum {
            variant: false,
            payload: false,
        });
        Ok(())
    }

    fn variant(&mut self, index: u32, _name: &str) -> Result<(), Error<Self::Source>> {
        let index = u8::try_from(index).map_err(|_| Error::unsupported("enum index exceeds u8"))?;
        match self.frames.last_mut() {
            Some(EncFrame::Enum { variant: false, .. }) => {
                bytes::write_u8(self.sink, index).map_err(Error::backend)?;
                if let Some(EncFrame::Enum { variant, .. }) = self.frames.last_mut() {
                    *variant = true;
                }
                Ok(())
            }
            Some(EncFrame::Enum { .. }) => {
                Err(Error::protocol("an enum value already has a variant"))
            }
            _ => Err(Error::protocol("variant selected outside an enum")),
        }
    }

    fn end_enum(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(EncFrame::Enum { variant: true, .. }) => Ok(()),
            Some(EncFrame::Enum { variant: false, .. }) => {
                self.frames.push(EncFrame::Enum {
                    variant: false,
                    payload: false,
                });
                Err(Error::protocol("an enum ended without a variant"))
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_enum does not close the open value"))
            }
            None => Err(Error::protocol("end_enum without an open enum")),
        }
    }

    fn bool(&mut self, value: bool) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_bool(self.sink, value).map_err(Error::backend)
    }

    fn i8(&mut self, value: i8) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_i8(self.sink, value).map_err(Error::backend)
    }

    fn i16(&mut self, value: i16) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_i16(self.sink, value).map_err(Error::backend)
    }

    fn i32(&mut self, value: i32) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_i32(self.sink, value).map_err(Error::backend)
    }

    fn i64(&mut self, value: i64) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_i64(self.sink, value).map_err(Error::backend)
    }

    fn u8(&mut self, value: u8) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_u8(self.sink, value).map_err(Error::backend)
    }

    fn u16(&mut self, value: u16) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_u16(self.sink, value).map_err(Error::backend)
    }

    fn u32(&mut self, value: u32) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_u32(self.sink, value).map_err(Error::backend)
    }

    fn u64(&mut self, value: u64) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_u64(self.sink, value).map_err(Error::backend)
    }

    fn f32(&mut self, value: f32) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_f32(self.sink, value).map_err(Error::backend)
    }

    fn f64(&mut self, value: f64) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        bytes::write_f64(self.sink, value).map_err(Error::backend)
    }

    fn str(&mut self, value: &str) -> Result<(), Error<Self::Source>> {
        let len =
            u32::try_from(value.len()).map_err(|_| Error::unsupported("string exceeds u32"))?;
        self.take_value()?;
        self.write_u32(len)?;
        bytes::write_bytes(self.sink, value.as_bytes()).map_err(Error::backend)
    }

    fn bytes(&mut self, value: &[u8]) -> Result<(), Error<Self::Source>> {
        let len = u32::try_from(value.len())
            .map_err(|_| Error::unsupported("byte string exceeds u32"))?;
        self.take_value()?;
        self.write_u32(len)?;
        bytes::write_bytes(self.sink, value).map_err(Error::backend)
    }
}

enum DecFrame {
    Struct {
        field: bool,
    },
    Map {
        remaining: usize,
        pending: bool,
        seen: HashSet<Box<str>>,
    },
    Seq {
        remaining: usize,
    },
    Enum {
        wire: u32,
        query: u32,
        matched: bool,
        payload: bool,
    },
}

impl DecFrame {
    fn take_value(&mut self) -> Result<(), Error<()>> {
        match self {
            DecFrame::Struct { field } => {
                if !*field {
                    return Err(Error::protocol("a record field value was not declared"));
                }
                *field = false;
                Ok(())
            }
            DecFrame::Map { pending, .. } => {
                if !*pending {
                    return Err(Error::protocol("a map entry value was not declared"));
                }
                *pending = false;
                Ok(())
            }
            DecFrame::Seq { remaining } => {
                if *remaining == 0 {
                    return Err(Error::protocol("a sequence received too many items"));
                }
                *remaining -= 1;
                Ok(())
            }
            DecFrame::Enum {
                matched, payload, ..
            } => {
                if !*matched {
                    return Err(Error::protocol("an enum value has no selected variant"));
                }
                if *payload {
                    return Err(Error::protocol(
                        "an enum variant received too many payloads",
                    ));
                }
                *payload = true;
                Ok(())
            }
        }
    }
}

/// Binary decoder over a byte source.
pub struct BinaryDecoder<'a, R: Read + ?Sized> {
    source: &'a mut R,
    frames: Vec<DecFrame>,
}

impl<'a, R: Read + ?Sized> BinaryDecoder<'a, R> {
    /// Creates a decoder over `source`.
    pub fn new(source: &'a mut R) -> BinaryDecoder<'a, R> {
        BinaryDecoder {
            source,
            frames: Vec::new(),
        }
    }

    fn take_value(&mut self) -> Result<(), Error<R::Err>> {
        if let Some(frame) = self.frames.last_mut() {
            frame
                .take_value()
                .map_err(|error| Error::protocol(error.message()))?;
        }
        Ok(())
    }

    /// Rejects unconsumed top-level input, used after decoding one whole value.
    pub fn finish(&mut self) -> Result<(), Error<R::Err>> {
        if !self.frames.is_empty() {
            return Err(Error::protocol("codec value is still open"));
        }
        if !bytes::at_end(self.source).map_err(Error::backend)? {
            return Err(Error::invalid("trailing bytes after the value"));
        }
        Ok(())
    }
}

impl<R: Read + ?Sized> std::fmt::Debug for BinaryDecoder<'_, R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinaryDecoder")
            .field("open_frames", &self.frames.len())
            .finish_non_exhaustive()
    }
}

impl<R: Read + ?Sized> Decoder for BinaryDecoder<'_, R> {
    type Source = R::Err;

    fn begin_struct(&mut self, _name: &str) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        self.frames.push(DecFrame::Struct { field: false });
        Ok(())
    }

    fn field(&mut self, _name: &str) -> Result<bool, Error<Self::Source>> {
        match self.frames.last_mut() {
            Some(DecFrame::Struct { field }) if !*field => {
                *field = true;
                Ok(true)
            }
            Some(DecFrame::Struct { .. }) => Err(Error::protocol(
                "a record field value must be read before the next field",
            )),
            _ => Err(Error::protocol("field read outside a record")),
        }
    }

    fn end_struct(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(DecFrame::Struct { field: false }) => Ok(()),
            Some(DecFrame::Struct { .. }) => {
                self.frames.push(DecFrame::Struct { field: true });
                Err(Error::protocol(
                    "a record ended before its last field value was read",
                ))
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_struct does not close the open value"))
            }
            None => Err(Error::protocol("end_struct without an open record")),
        }
    }

    fn begin_map(&mut self) -> Result<usize, Error<Self::Source>> {
        self.take_value()?;
        let len = bytes::read_u32(self.source).map_err(Error::backend)? as usize;
        self.frames.push(DecFrame::Map {
            remaining: len,
            pending: false,
            seen: HashSet::new(),
        });
        Ok(len)
    }

    fn next_entry(&mut self) -> Result<String, Error<Self::Source>> {
        match self.frames.last_mut() {
            Some(DecFrame::Map {
                remaining,
                pending,
                seen,
            }) => {
                if *pending {
                    return Err(Error::protocol(
                        "a map entry value must be read before the next entry",
                    ));
                }
                if *remaining == 0 {
                    return Err(Error::protocol(
                        "a map requested more entries than declared",
                    ));
                }
                let len = bytes::read_u32(self.source).map_err(Error::backend)? as usize;
                let raw = bytes::read_vec(self.source, len).map_err(Error::backend)?;
                let key = String::from_utf8(raw)
                    .map_err(|_| Error::invalid("map key is not valid UTF-8"))?;
                if key.is_empty() {
                    return Err(Error::invalid("map key must not be empty"));
                }
                if !seen.insert(key.clone().into_boxed_str()) {
                    return Err(Error::invalid(format!("duplicate map key `{key}`")));
                }
                *remaining -= 1;
                *pending = true;
                Ok(key)
            }
            _ => Err(Error::protocol("entry requested outside a map")),
        }
    }

    fn end_map(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.last() {
            Some(DecFrame::Map {
                remaining: 0,
                pending: false,
                ..
            }) => {
                self.frames.pop();
                Ok(())
            }
            Some(DecFrame::Map { pending: true, .. }) => Err(Error::protocol(
                "a map entry value was not read before the map ended",
            )),
            Some(DecFrame::Map { .. }) => {
                Err(Error::protocol("a map ended before all entries were read"))
            }
            Some(_) => Err(Error::protocol("end_map does not close the open value")),
            None => Err(Error::protocol("end_map without an open map")),
        }
    }

    fn begin_seq(&mut self) -> Result<usize, Error<Self::Source>> {
        self.take_value()?;
        let len = bytes::read_u32(self.source).map_err(Error::backend)? as usize;
        self.frames.push(DecFrame::Seq { remaining: len });
        Ok(len)
    }

    fn end_seq(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.pop() {
            Some(DecFrame::Seq { remaining: 0 }) => Ok(()),
            Some(DecFrame::Seq { remaining }) => {
                self.frames.push(DecFrame::Seq { remaining });
                Err(Error::protocol(
                    "a sequence ended before all items were read",
                ))
            }
            Some(other) => {
                self.frames.push(other);
                Err(Error::protocol("end_seq does not close the open value"))
            }
            None => Err(Error::protocol("end_seq without an open sequence")),
        }
    }

    fn begin_enum(&mut self, _name: &str) -> Result<(), Error<Self::Source>> {
        self.take_value()?;
        let wire = bytes::read_u8(self.source).map_err(Error::backend)? as u32;
        self.frames.push(DecFrame::Enum {
            wire,
            query: 0,
            matched: false,
            payload: false,
        });
        Ok(())
    }

    fn variant(&mut self, _name: &str) -> Result<Option<u32>, Error<Self::Source>> {
        match self.frames.last_mut() {
            Some(DecFrame::Enum {
                wire,
                query,
                matched,
                payload,
            }) => {
                if *payload {
                    return Err(Error::protocol("variant queried after its payload"));
                }
                let index = *query;
                *query = query
                    .checked_add(1)
                    .ok_or_else(|| Error::protocol("too many variant queries"))?;
                if index == *wire {
                    if *matched {
                        return Err(Error::protocol("an enum value matched twice"));
                    }
                    *matched = true;
                    Ok(Some(index))
                } else {
                    Ok(None)
                }
            }
            _ => Err(Error::protocol("variant queried outside an enum")),
        }
    }

    fn end_enum(&mut self) -> Result<(), Error<Self::Source>> {
        match self.frames.last() {
            Some(DecFrame::Enum { matched: false, .. }) => Err(Error::invalid(UNKNOWN_VARIANT)),
            Some(DecFrame::Enum { .. }) => {
                self.frames.pop();
                Ok(())
            }
            _ => Err(Error::protocol("end_enum without an open enum")),
        }
    }

    fn bool(&mut self) -> Result<bool, Error<Self::Source>> {
        self.take_value()?;
        match bytes::read_u8(self.source).map_err(Error::backend)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::invalid("invalid boolean byte")),
        }
    }

    fn i8(&mut self) -> Result<i8, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_i8(self.source).map_err(Error::backend)
    }

    fn i16(&mut self) -> Result<i16, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_i16(self.source).map_err(Error::backend)
    }

    fn i32(&mut self) -> Result<i32, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_i32(self.source).map_err(Error::backend)
    }

    fn i64(&mut self) -> Result<i64, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_i64(self.source).map_err(Error::backend)
    }

    fn u8(&mut self) -> Result<u8, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_u8(self.source).map_err(Error::backend)
    }

    fn u16(&mut self) -> Result<u16, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_u16(self.source).map_err(Error::backend)
    }

    fn u32(&mut self) -> Result<u32, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_u32(self.source).map_err(Error::backend)
    }

    fn u64(&mut self) -> Result<u64, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_u64(self.source).map_err(Error::backend)
    }

    fn f32(&mut self) -> Result<f32, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_f32(self.source).map_err(Error::backend)
    }

    fn f64(&mut self) -> Result<f64, Error<Self::Source>> {
        self.take_value()?;
        bytes::read_f64(self.source).map_err(Error::backend)
    }

    fn str(&mut self) -> Result<String, Error<Self::Source>> {
        self.take_value()?;
        let len = bytes::read_u32(self.source).map_err(Error::backend)? as usize;
        let bytes = bytes::read_vec(self.source, len).map_err(Error::backend)?;
        String::from_utf8(bytes).map_err(|_| Error::invalid("string is not valid UTF-8"))
    }

    fn bytes(&mut self) -> Result<Vec<u8>, Error<Self::Source>> {
        self.take_value()?;
        let len = bytes::read_u32(self.source).map_err(Error::backend)? as usize;
        bytes::read_vec(self.source, len).map_err(Error::backend)
    }
}

/// Extension methods for binary encoding with the unit context.
pub trait BinaryEncode: Encode<()> {
    /// Encodes the value into a fresh vector.
    fn to_bytes(&self) -> Result<Vec<u8>, Error<io::Error>> {
        let mut bytes = Vec::new();
        self.encode(&mut BinaryEncoder::new(&mut bytes), &mut ())?;
        Ok(bytes)
    }

    /// Encodes the value into `sink`.
    fn encode_to<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        self.encode(&mut BinaryEncoder::new(sink), &mut ())
    }
}

impl<T: Encode<()> + ?Sized> BinaryEncode for T {}

/// Extension methods for binary decoding with the unit context.
pub trait BinaryDecode: Decode<()> + Sized {
    /// Decodes a complete byte slice, rejecting trailing bytes.
    fn from_bytes(bytes: &[u8]) -> Result<Self, Error<io::Error>> {
        let mut source = bytes;
        let mut decoder = BinaryDecoder::new(&mut source);
        let value = Self::decode(&mut decoder, &mut ())?;
        decoder.finish()?;
        Ok(value)
    }
}

impl<T: Decode<()>> BinaryDecode for T {}
