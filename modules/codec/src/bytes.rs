//! Byte sources, byte sinks and little-endian scalar helpers.
//!
//! [`Read`] and [`Write`] mirror the subset of `std::io` the codecs and packet
//! framing need. Standard library types implement them through blanket impls,
//! so a codec generic over these traits accepts `Vec<u8>`, `&[u8]`, `File`,
//! `Cursor` and so on; a target without `std::io` can provide its own
//! implementation instead. Readers are taken by `&mut R` because consuming
//! bytes advances the stream. All multi-byte helpers are little-endian.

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

/// Reads a little-endian `i8`.
#[inline]
pub fn read_i8<R: Read + ?Sized>(r: &mut R) -> Result<i8, R::Err> {
    Ok(read_u8(r)? as i8)
}

/// Reads a little-endian `u16`.
#[inline]
pub fn read_u16<R: Read + ?Sized>(r: &mut R) -> Result<u16, R::Err> {
    let mut bytes = [0u8; 2];
    r.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

/// Reads a little-endian `i16`.
#[inline]
pub fn read_i16<R: Read + ?Sized>(r: &mut R) -> Result<i16, R::Err> {
    let mut bytes = [0u8; 2];
    r.read_exact(&mut bytes)?;
    Ok(i16::from_le_bytes(bytes))
}

/// Reads a little-endian `u32`.
#[inline]
pub fn read_u32<R: Read + ?Sized>(r: &mut R) -> Result<u32, R::Err> {
    let mut bytes = [0u8; 4];
    r.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Reads a little-endian `i32`.
#[inline]
pub fn read_i32<R: Read + ?Sized>(r: &mut R) -> Result<i32, R::Err> {
    let mut bytes = [0u8; 4];
    r.read_exact(&mut bytes)?;
    Ok(i32::from_le_bytes(bytes))
}

/// Reads a little-endian `u64`.
#[inline]
pub fn read_u64<R: Read + ?Sized>(r: &mut R) -> Result<u64, R::Err> {
    let mut bytes = [0u8; 8];
    r.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Reads a little-endian `i64`.
#[inline]
pub fn read_i64<R: Read + ?Sized>(r: &mut R) -> Result<i64, R::Err> {
    let mut bytes = [0u8; 8];
    r.read_exact(&mut bytes)?;
    Ok(i64::from_le_bytes(bytes))
}

/// Reads a little-endian `f32`.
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

/// Writes a little-endian `i8`.
#[inline]
pub fn write_i8<W: Write + ?Sized>(w: &mut W, value: i8) -> Result<(), W::Err> {
    write_u8(w, value as u8)
}

/// Writes a little-endian `u16`.
#[inline]
pub fn write_u16<W: Write + ?Sized>(w: &mut W, value: u16) -> Result<(), W::Err> {
    write_bytes(w, &value.to_le_bytes())
}

/// Writes a little-endian `i16`.
#[inline]
pub fn write_i16<W: Write + ?Sized>(w: &mut W, value: i16) -> Result<(), W::Err> {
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

/// Writes a little-endian `i64`.
#[inline]
pub fn write_i64<W: Write + ?Sized>(w: &mut W, value: i64) -> Result<(), W::Err> {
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
