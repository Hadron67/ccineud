//! Little-endian byte codecs shared by the ccineud crates.
//!
//! [`Read`] and [`Write`] mirror the subset of `std::io` that byte codecs
//! need. The standard library types implement them through a blanket impl, so
//! a codec generic over these traits accepts `Vec<u8>`, `&[u8]`, `File`,
//! `Cursor` and so on; a target without `std::io` can provide its own
//! implementation instead.
//!
//! Readers are taken by `&mut R` because consuming bytes advances the stream.
//! That is also why the helpers cannot take `&R`: moving the cursor would need
//! interior mutability. All multi-byte helpers are little-endian.

/// Byte source: the subset of [`std::io::Read`] the codecs need.
pub trait Read {
    /// I/O failure type.
    type Err;

    /// Reads up to `buf.len()` bytes and returns how many were read; `0`
    /// means the input is exhausted.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Err>;

    /// Fills `buf` completely, failing when the input ends first.
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Self::Err>;
}

/// Byte sink: the subset of [`std::io::Write`] the codecs need.
pub trait Write {
    /// I/O failure type.
    type Err;

    /// Writes `bytes` completely.
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Err>;
}

impl<T: std::io::Read + ?Sized> Read for T {
    type Err = std::io::Error;

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        loop {
            match std::io::Read::read(self, buf) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), std::io::Error> {
        std::io::Read::read_exact(self, buf)
    }
}

impl<T: std::io::Write + ?Sized> Write for T {
    type Err = std::io::Error;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), std::io::Error> {
        std::io::Write::write_all(self, bytes)
    }
}

/// Reads exactly `out.len()` bytes.
#[inline]
pub fn read_bytes<R: Read + ?Sized>(r: &mut R, out: &mut [u8]) -> Result<(), R::Err> {
    r.read_exact(out)
}

/// Reads one byte.
#[inline]
pub fn read_u8<R: Read + ?Sized>(r: &mut R) -> Result<u8, R::Err> {
    let mut bytes = [0u8; 1];
    r.read_exact(&mut bytes)?;
    Ok(bytes[0])
}

/// Reads a little-endian `u16`.
#[inline]
pub fn read_u16<R: Read + ?Sized>(r: &mut R) -> Result<u16, R::Err> {
    let mut bytes = [0u8; 2];
    r.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

/// Reads a little-endian `u32`.
#[inline]
pub fn read_u32<R: Read + ?Sized>(r: &mut R) -> Result<u32, R::Err> {
    let mut bytes = [0u8; 4];
    r.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Reads a little-endian `u64`.
#[inline]
pub fn read_u64<R: Read + ?Sized>(r: &mut R) -> Result<u64, R::Err> {
    let mut bytes = [0u8; 8];
    r.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Reads a little-endian `f32`.
/// Reads a little-endian `i32`.
#[inline]
pub fn read_i32<R: Read + ?Sized>(r: &mut R) -> Result<i32, R::Err> {
    let mut bytes = [0u8; 4];
    r.read_exact(&mut bytes)?;
    Ok(i32::from_le_bytes(bytes))
}

#[inline]
pub fn read_f32<R: Read + ?Sized>(r: &mut R) -> Result<f32, R::Err> {
    Ok(f32::from_bits(read_u32(r)?))
}

/// Reads a little-endian `f64`.
#[inline]
pub fn read_f64<R: Read + ?Sized>(r: &mut R) -> Result<f64, R::Err> {
    Ok(f64::from_bits(read_u64(r)?))
}

/// Reads one byte as a boolean (`0` is `false`, anything else is `true`).
#[inline]
pub fn read_bool<R: Read + ?Sized>(r: &mut R) -> Result<bool, R::Err> {
    Ok(read_u8(r)? != 0)
}

/// Reads exactly `len` bytes into a fresh vector.
///
/// The vector grows with the data actually read, so a corrupted length prefix
/// cannot allocate more memory than the input provides.
pub fn read_vec<R: Read + ?Sized>(r: &mut R, len: usize) -> Result<Vec<u8>, R::Err> {
    const CHUNK: usize = 4096;
    let mut out = Vec::new();
    let mut remaining = len;
    while remaining > 0 {
        let take = remaining.min(CHUNK);
        let start = out.len();
        out.resize(start + take, 0);
        r.read_exact(&mut out[start..])?;
        remaining -= take;
    }
    Ok(out)
}

/// Whether the source is exhausted.
///
/// The probe consumes one byte when it is not at the end, so only call this
/// when trailing bytes are about to be rejected anyway.
pub fn at_end<R: Read + ?Sized>(r: &mut R) -> Result<bool, R::Err> {
    let mut probe = [0u8; 1];
    Ok(r.read(&mut probe)? == 0)
}

/// Reads the source to its end.
pub fn read_to_end<R: Read + ?Sized>(r: &mut R) -> Result<Vec<u8>, R::Err> {
    const CHUNK: usize = 4096;
    let mut out = Vec::new();
    let mut chunk = [0u8; CHUNK];
    loop {
        let count = r.read(&mut chunk)?;
        if count == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&chunk[..count]);
    }
}

/// Writes `bytes`.
#[inline]
pub fn write_bytes<W: Write + ?Sized>(w: &mut W, bytes: &[u8]) -> Result<(), W::Err> {
    w.write_all(bytes)
}

/// Writes one byte.
#[inline]
pub fn write_u8<W: Write + ?Sized>(w: &mut W, value: u8) -> Result<(), W::Err> {
    write_bytes(w, &[value])
}

/// Writes a little-endian `u16`.
#[inline]
pub fn write_u16<W: Write + ?Sized>(w: &mut W, value: u16) -> Result<(), W::Err> {
    write_bytes(w, &value.to_le_bytes())
}

/// Writes a little-endian `u32`.
#[inline]
pub fn write_u32<W: Write + ?Sized>(w: &mut W, value: u32) -> Result<(), W::Err> {
    write_bytes(w, &value.to_le_bytes())
}

/// Writes a little-endian `i32`.
#[inline]
pub fn write_i32<W: Write + ?Sized>(w: &mut W, value: i32) -> Result<(), W::Err> {
    write_bytes(w, &value.to_le_bytes())
}

/// Writes a little-endian `u64`.
#[inline]
pub fn write_u64<W: Write + ?Sized>(w: &mut W, value: u64) -> Result<(), W::Err> {
    write_bytes(w, &value.to_le_bytes())
}

/// Writes a little-endian `f32`.
#[inline]
pub fn write_f32<W: Write + ?Sized>(w: &mut W, value: f32) -> Result<(), W::Err> {
    write_u32(w, value.to_bits())
}

/// Writes a little-endian `f64`.
#[inline]
pub fn write_f64<W: Write + ?Sized>(w: &mut W, value: f64) -> Result<(), W::Err> {
    write_u64(w, value.to_bits())
}

/// Writes a boolean as one byte (`0` / `1`).
#[inline]
pub fn write_bool<W: Write + ?Sized>(w: &mut W, value: bool) -> Result<(), W::Err> {
    write_u8(w, u8::from(value))
}

/// Failure of an [`Encode`] or [`Decode`] implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The byte source or sink failed.
    Io(E),
    /// The bytes are structurally invalid or truncated.
    Malformed,
    /// The value cannot be represented by the codec (for example a host-defined
    /// element that has no byte form).
    Unsupported,
}

impl<E> From<E> for Error<E> {
    fn from(error: E) -> Error<E> {
        Error::Io(error)
    }
}

/// Encodes a value into a byte sink.
pub trait Encode {
    /// Writes the value into `sink`.
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>>;

    /// Encodes the value into a fresh byte vector.
    fn to_bytes(&self) -> Result<Vec<u8>, Error<std::io::Error>> {
        let mut bytes = Vec::new();
        self.encode(&mut bytes)?;
        Ok(bytes)
    }
}

/// Decodes a value from a byte source.
pub trait Decode: Sized {
    /// Reads one value from `source`.
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>>;

    /// Decodes a value from a complete byte slice.
    ///
    /// Trailing bytes are rejected; compose several values by calling
    /// [`Decode::decode`] on the same source instead.
    fn from_bytes(bytes: &[u8]) -> Result<Self, Error<std::io::Error>> {
        let mut source = bytes;
        let value = Self::decode(&mut source)?;
        if !at_end(&mut source).map_err(Error::Io)? {
            return Err(Error::Malformed);
        }
        Ok(value)
    }
}

macro_rules! impl_int_codec {
    ($ty:ty, $read:ident, $write:ident) => {
        impl Encode for $ty {
            fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
                $write(sink, *self)?;
                Ok(())
            }
        }

        impl Decode for $ty {
            fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
                Ok($read(source)?)
            }
        }
    };
}

impl_int_codec!(u8, read_u8, write_u8);
impl_int_codec!(u16, read_u16, write_u16);
impl_int_codec!(u32, read_u32, write_u32);
impl_int_codec!(u64, read_u64, write_u64);
impl_int_codec!(i32, read_i32, write_i32);

impl Encode for f64 {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        write_f64(sink, *self)?;
        Ok(())
    }
}

impl Decode for f64 {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        Ok(read_f64(source)?)
    }
}

impl Encode for bool {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        write_bool(sink, *self)?;
        Ok(())
    }
}

impl Decode for bool {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        Ok(read_bool(source)?)
    }
}

impl Encode for str {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        let len = u32::try_from(self.len()).map_err(|_| Error::Unsupported)?;
        write_u32(sink, len)?;
        write_bytes(sink, self.as_bytes())?;
        Ok(())
    }
}

impl Encode for String {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        self.as_str().encode(sink)
    }
}

impl Decode for String {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        let len = read_u32(source)? as usize;
        let bytes = read_vec(source, len)?;
        String::from_utf8(bytes).map_err(|_| Error::Malformed)
    }
}

impl<T: Encode> Encode for [T] {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        let len = u32::try_from(self.len()).map_err(|_| Error::Unsupported)?;
        write_u32(sink, len)?;
        for item in self {
            item.encode(sink)?;
        }
        Ok(())
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        self.as_slice().encode(sink)
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        let len = read_u32(source)? as usize;
        let mut items = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            items.push(T::decode(source)?);
        }
        Ok(items)
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        match self {
            None => write_u8(sink, 0)?,
            Some(value) => {
                write_u8(sink, 1)?;
                value.encode(sink)?;
            }
        }
        Ok(())
    }
}

impl<T: Decode> Decode for Option<T> {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        match read_u8(source)? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(source)?)),
            _ => Err(Error::Malformed),
        }
    }
}

#[cfg(test)]
mod codec_tests {
    use super::{Decode, Encode, Error};

    #[test]
    fn primitives_round_trip() {
        assert_eq!(u8::from_bytes(&7u8.to_bytes().unwrap()).unwrap(), 7);
        assert_eq!(
            u16::from_bytes(&0x1234u16.to_bytes().unwrap()).unwrap(),
            0x1234
        );
        assert_eq!(
            u32::from_bytes(&0x1234_5678u32.to_bytes().unwrap()).unwrap(),
            0x1234_5678
        );
        assert_eq!(
            u64::from_bytes(&0x1234_5678_9abc_def0u64.to_bytes().unwrap()).unwrap(),
            0x1234_5678_9abc_def0
        );
        let value = std::f64::consts::PI;
        assert_eq!(
            f64::from_bytes(&value.to_bytes().unwrap())
                .unwrap()
                .to_bits(),
            value.to_bits()
        );
        assert!(bool::from_bytes(&true.to_bytes().unwrap()).unwrap());
        assert!(!bool::from_bytes(&false.to_bytes().unwrap()).unwrap());
    }

    #[test]
    fn strings_and_containers_round_trip() {
        let text = "ccineud".to_string();
        assert_eq!(String::from_bytes(&text.to_bytes().unwrap()).unwrap(), text);

        let values = vec![1.0, -2.5, 0.0];
        assert_eq!(
            Vec::<f64>::from_bytes(&values.to_bytes().unwrap()).unwrap(),
            values
        );

        let maybe: Option<String> = Some("value".to_string());
        assert_eq!(
            Option::<String>::from_bytes(&maybe.to_bytes().unwrap()).unwrap(),
            maybe
        );
        let none: Option<String> = None;
        assert_eq!(
            Option::<String>::from_bytes(&none.to_bytes().unwrap()).unwrap(),
            none
        );
    }

    #[test]
    fn joined_values_round_trip() {
        let bytes = [7u8.to_bytes().unwrap(), 9u8.to_bytes().unwrap()].concat();
        let mut source: &[u8] = &bytes;
        assert_eq!(u8::decode(&mut source).unwrap(), 7);
        assert_eq!(u8::decode(&mut source).unwrap(), 9);
        assert_eq!(source.len(), 0);
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = 7u8.to_bytes().unwrap();
        bytes.push(0);
        assert!(matches!(u8::from_bytes(&bytes), Err(Error::Malformed)));
    }

    #[test]
    fn truncated_input_is_rejected() {
        assert!(matches!(u32::from_bytes(&[1, 2]), Err(Error::Io(_))));
        assert!(matches!(
            String::from_bytes(&[0, 0, 0, 4, b'a']),
            Err(Error::Io(_))
        ));
    }

    #[test]
    fn invalid_option_tag_is_rejected() {
        assert!(matches!(
            Option::<u8>::from_bytes(&[2]),
            Err(Error::Malformed)
        ));
    }
}

impl Encode for f32 {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), Error<W::Err>> {
        write_f32(sink, *self)?;
        Ok(())
    }
}

impl Decode for f32 {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, Error<R::Err>> {
        Ok(read_f32(source)?)
    }
}
