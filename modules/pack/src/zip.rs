//! Dependency-free read-only ZIP archive reader.
//!
//! Only single-disk archives with STORED (uncompressed) members are supported.
//! Member names must be valid UTF-8, relative, separated by `/`, and contain
//! no empty, `.` or `..` components, no backslash and no NUL. Directory
//! members (names ending in `/`) are ignored entirely.
//!
//! [`Archive::parse`] validates the end of central directory record and every
//! central directory entry. Local headers and member CRCs are validated lazily
//! by [`Archive::read`]. All offsets are bounds-checked against the input, so
//! malformed input is rejected with [`ZipError`] instead of panicking.

use std::collections::HashMap;
use std::fmt;

/// Platform-supplied limits for one archive.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum sum of the declared uncompressed sizes of all stored members.
    pub max_total_size: u64,
    /// Maximum declared uncompressed size of one stored member.
    pub max_member_size: u64,
}

/// Errors produced while parsing or reading a ZIP archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZipError {
    /// The structure is inconsistent, out of bounds or a member name is not
    /// valid UTF-8.
    Malformed,
    /// A member uses a compression method other than STORED (`0`).
    UnsupportedCompression,
    /// A member has the traditional or strong encryption flag set.
    Encrypted,
    /// Two stored members have the same name.
    DuplicateName(Box<str>),
    /// A member name violates the path rules.
    InvalidPath(Box<str>),
    /// Stored member bytes do not match the central directory CRC-32.
    CrcMismatch(Box<str>),
    /// A member or the sum of all members exceeds the supplied limits.
    TooLarge(Box<str>),
    /// The archive uses ZIP64 or spans multiple disks.
    Unsupported,
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZipError::Malformed => f.write_str("malformed ZIP archive"),
            ZipError::UnsupportedCompression => {
                f.write_str("compressed ZIP members are not supported")
            }
            ZipError::Encrypted => f.write_str("encrypted ZIP members are not supported"),
            ZipError::DuplicateName(name) => write!(f, "duplicate ZIP member name `{name}`"),
            ZipError::InvalidPath(name) => write!(f, "invalid ZIP member path `{name}`"),
            ZipError::CrcMismatch(name) => write!(f, "CRC mismatch for ZIP member `{name}`"),
            ZipError::TooLarge(name) => write!(f, "ZIP member `{name}` exceeds the size limits"),
            ZipError::Unsupported => f.write_str("unsupported ZIP feature"),
        }
    }
}

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ENCRYPTED_FLAG: u16 = 1 << 0;
const STRONG_ENCRYPTION_FLAG: u16 = 1 << 6;
const EOCD_SIZE: usize = 22;
const CENTRAL_HEADER_SIZE: usize = 46;
const LOCAL_HEADER_SIZE: usize = 30;
const MAX_COMMENT_SIZE: usize = 65535;

/// One stored, non-directory member described by the central directory.
struct Entry<'a> {
    /// Member path, borrowed from the archive bytes.
    name: &'a str,
    /// Expected CRC-32 of the stored bytes.
    crc: u32,
    /// Stored size; equal to the uncompressed size for STORED members.
    size: u32,
    /// Offset of the local file header in the archive.
    local_header: usize,
}

/// A validated view of one ZIP archive.
///
/// The archive borrows the input bytes; member contents are returned as slices
/// into the input and never allocated.
pub struct Archive<'a> {
    bytes: &'a [u8],
    /// Stored members in central directory order.
    entries: Vec<Entry<'a>>,
    /// Entry index by member name, used for exact lookups.
    index: HashMap<&'a str, usize>,
}

impl<'a> Archive<'a> {
    /// Parses and validates the central directory of `bytes`.
    ///
    /// Rejects multi-disk and ZIP64 archives, encrypted members, compression
    /// methods other than STORED, inconsistent stored sizes, invalid paths,
    /// duplicate member names and members exceeding `limits`. Local file
    /// headers, member bounds and CRCs are validated lazily by [`Archive::read`].
    pub fn parse(bytes: &'a [u8], limits: Limits) -> Result<Archive<'a>, ZipError> {
        let eocd = find_eocd(bytes).ok_or(ZipError::Malformed)?;

        let disk = read_u16(bytes, eocd + 4)?;
        let central_disk = read_u16(bytes, eocd + 6)?;
        let entries_on_disk = read_u16(bytes, eocd + 8)?;
        let entries_total = read_u16(bytes, eocd + 10)?;
        let central_size = read_u32(bytes, eocd + 12)?;
        let central_offset = read_u32(bytes, eocd + 16)?;

        let has_zip64_marker = disk == u16::MAX
            || central_disk == u16::MAX
            || entries_on_disk == u16::MAX
            || entries_total == u16::MAX
            || central_size == u32::MAX
            || central_offset == u32::MAX
            || (eocd >= 20 && read_u32(bytes, eocd - 20)? == ZIP64_LOCATOR_SIGNATURE);
        if has_zip64_marker {
            return Err(ZipError::Unsupported);
        }
        if disk != 0 || central_disk != 0 || entries_on_disk != entries_total {
            return Err(ZipError::Unsupported);
        }

        let central_start = central_offset as usize;
        let central_end = central_start
            .checked_add(central_size as usize)
            .ok_or(ZipError::Malformed)?;
        if central_end > eocd {
            return Err(ZipError::Malformed);
        }

        let mut entries: Vec<Entry<'a>> = Vec::new();
        let mut index: HashMap<&'a str, usize> = HashMap::new();
        let mut total_size: u64 = 0;
        let mut position = central_start;
        for _ in 0..entries_total {
            let fixed_end = position
                .checked_add(CENTRAL_HEADER_SIZE)
                .ok_or(ZipError::Malformed)?;
            if fixed_end > central_end || read_u32(bytes, position)? != CENTRAL_SIGNATURE {
                return Err(ZipError::Malformed);
            }
            let flags = read_u16(bytes, position + 8)?;
            let method = read_u16(bytes, position + 10)?;
            let crc = read_u32(bytes, position + 16)?;
            let compressed_size = read_u32(bytes, position + 20)?;
            let uncompressed_size = read_u32(bytes, position + 24)?;
            let name_len = read_u16(bytes, position + 28)? as usize;
            let extra_len = read_u16(bytes, position + 30)? as usize;
            let comment_len = read_u16(bytes, position + 32)? as usize;
            let start_disk = read_u16(bytes, position + 34)?;
            let local_offset = read_u32(bytes, position + 42)?;

            let name_start = fixed_end;
            let name_end = name_start
                .checked_add(name_len)
                .filter(|&end| end <= central_end)
                .ok_or(ZipError::Malformed)?;
            let next = name_end
                .checked_add(extra_len)
                .and_then(|end| end.checked_add(comment_len))
                .filter(|&end| end <= central_end)
                .ok_or(ZipError::Malformed)?;
            let name = std::str::from_utf8(&bytes[name_start..name_end])
                .map_err(|_| ZipError::Malformed)?;
            position = next;

            if start_disk == u16::MAX
                || compressed_size == u32::MAX
                || uncompressed_size == u32::MAX
                || local_offset == u32::MAX
            {
                return Err(ZipError::Unsupported);
            }
            if name.ends_with('/') {
                continue;
            }
            if flags & (ENCRYPTED_FLAG | STRONG_ENCRYPTION_FLAG) != 0 {
                return Err(ZipError::Encrypted);
            }
            if method != 0 {
                return Err(ZipError::UnsupportedCompression);
            }
            if compressed_size != uncompressed_size {
                return Err(ZipError::Malformed);
            }
            if !valid_path(name) {
                return Err(ZipError::InvalidPath(Box::from(name)));
            }

            let size = u64::from(uncompressed_size);
            if size > limits.max_member_size {
                return Err(ZipError::TooLarge(Box::from(name)));
            }
            total_size = total_size
                .checked_add(size)
                .filter(|&sum| sum <= limits.max_total_size)
                .ok_or_else(|| ZipError::TooLarge(Box::from(name)))?;

            let local_header = local_offset as usize;
            if local_header
                .checked_add(LOCAL_HEADER_SIZE)
                .map_or(true, |end| end > bytes.len())
            {
                return Err(ZipError::Malformed);
            }
            if index.insert(name, entries.len()).is_some() {
                return Err(ZipError::DuplicateName(Box::from(name)));
            }
            entries.push(Entry {
                name,
                crc,
                size: uncompressed_size,
                local_header,
            });
        }
        if position != central_end {
            return Err(ZipError::Malformed);
        }

        Ok(Archive {
            bytes,
            entries,
            index,
        })
    }

    /// Stored member names in central directory order.
    ///
    /// Directory members (names ending in `/`) and their content are ignored.
    pub fn entries(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.entries.iter().map(|entry| entry.name)
    }

    /// Reads a stored member by exact case-sensitive path.
    ///
    /// Validates the local header, the data bounds and the CRC-32 on read. A
    /// missing member (or an ignored directory member) yields
    /// [`ZipError::Malformed`].
    pub fn read(&self, name: &str) -> Result<&'a [u8], ZipError> {
        let bytes = self.bytes;
        let index = *self.index.get(name).ok_or(ZipError::Malformed)?;
        let entry = &self.entries[index];

        let header = entry.local_header;
        if header
            .checked_add(LOCAL_HEADER_SIZE)
            .map_or(true, |end| end > bytes.len())
        {
            return Err(ZipError::Malformed);
        }
        if read_u32(bytes, header)? != LOCAL_SIGNATURE || read_u16(bytes, header + 8)? != 0 {
            return Err(ZipError::Malformed);
        }
        let local_name_len = read_u16(bytes, header + 26)? as usize;
        let local_extra_len = read_u16(bytes, header + 28)? as usize;
        let local_name_start = header + LOCAL_HEADER_SIZE;
        let local_name_end = local_name_start
            .checked_add(local_name_len)
            .filter(|&end| end <= bytes.len())
            .ok_or(ZipError::Malformed)?;
        if &bytes[local_name_start..local_name_end] != entry.name.as_bytes() {
            return Err(ZipError::Malformed);
        }
        let data_start = local_name_end
            .checked_add(local_extra_len)
            .ok_or(ZipError::Malformed)?;
        let data_end = data_start
            .checked_add(entry.size as usize)
            .filter(|&end| end <= bytes.len())
            .ok_or(ZipError::Malformed)?;
        let data = &bytes[data_start..data_end];
        if crc32(data) != entry.crc {
            return Err(ZipError::CrcMismatch(Box::from(entry.name)));
        }
        Ok(data)
    }

    /// Whether a stored member with this exact case-sensitive name exists.
    ///
    /// Directory members are never reported as present.
    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }
}

/// Finds the end of central directory record, including a trailing comment.
///
/// The candidate whose comment ends exactly at the end of the input wins,
/// preferring candidates closest to the end.
fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let last = bytes.len().checked_sub(EOCD_SIZE)?;
    let first = last.saturating_sub(MAX_COMMENT_SIZE);
    let mut position = last;
    loop {
        let comment_ends_at_input = read_u16(bytes, position + 20).map_or(false, |comment_len| {
            position
                .checked_add(EOCD_SIZE)
                .and_then(|end| end.checked_add(comment_len as usize))
                == Some(bytes.len())
        });
        if read_u32(bytes, position) == Ok(EOCD_SIGNATURE) && comment_ends_at_input {
            return Some(position);
        }
        if position == first {
            return None;
        }
        position -= 1;
    }
}

/// Whether a non-directory member name satisfies the path rules.
fn valid_path(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains('\0') {
        return false;
    }
    name.split('/')
        .all(|component| !component.is_empty() && component != "." && component != "..")
}

/// Reads a little-endian `u16`, reporting out-of-bounds offsets as malformed.
fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ZipError> {
    let end = offset.checked_add(2).ok_or(ZipError::Malformed)?;
    let slice = bytes.get(offset..end).ok_or(ZipError::Malformed)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

/// Reads a little-endian `u32`, reporting out-of-bounds offsets as malformed.
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ZipError> {
    let end = offset.checked_add(4).ok_or(ZipError::Malformed)?;
    let slice = bytes.get(offset..end).ok_or(ZipError::Malformed)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// CRC-32 table using the reflected IEEE polynomial 0xEDB88320.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};

/// Standard ZIP CRC-32 (IEEE polynomial, reflected); the CRC of empty input is 0.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc = (crc >> 8) ^ CRC_TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

/// Writes a single-disk archive with STORED members and returns its bytes.
///
/// Member paths obey the same rules as [`Archive::parse`]. The writer is used by
/// the content build step and tests; the loader itself never calls it.
pub fn write_stored(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, ZipError> {
    let mut seen = std::collections::HashSet::new();
    let mut local = Vec::new();
    let mut central = Vec::new();
    let mut count: u16 = 0;
    for (name, data) in entries {
        if !valid_member_name(name) {
            return Err(ZipError::InvalidPath(Box::from(*name)));
        }
        if !seen.insert(*name) {
            return Err(ZipError::DuplicateName(Box::from(*name)));
        }
        let name_bytes = name.as_bytes();
        let name_len =
            u16::try_from(name_bytes.len()).map_err(|_| ZipError::TooLarge(Box::from(*name)))?;
        let size = u32::try_from(data.len()).map_err(|_| ZipError::TooLarge(Box::from(*name)))?;
        let offset =
            u32::try_from(local.len()).map_err(|_| ZipError::TooLarge(Box::from(*name)))?;
        let crc = crc32(data);
        let flags = 0x0800u16;
        local.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&flags.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&name_len.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name_bytes);
        local.extend_from_slice(data);

        central.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
        count = count.checked_add(1).ok_or(ZipError::Unsupported)?;
    }
    let central_offset = u32::try_from(local.len()).map_err(|_| ZipError::Unsupported)?;
    let central_size = u32::try_from(central.len()).map_err(|_| ZipError::Unsupported)?;
    let mut out = local;
    out.extend_from_slice(&central);
    out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

fn valid_member_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.ends_with('/') {
        return false;
    }
    for part in name.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('\\')
            || part.contains('\0')
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::crc32;
    use super::{Archive, Limits, ZipError, ENCRYPTED_FLAG, STRONG_ENCRYPTION_FLAG};

    /// Limits large enough for every test archive that does not exercise limits.
    const UNLIMITED: Limits = Limits {
        max_total_size: u64::MAX,
        max_member_size: u64::MAX,
    };

    /// One member of a test archive; `None` fields use the encoded default.
    struct TestMember<'a> {
        name: &'a [u8],
        data: &'a [u8],
        flags: u16,
        method: u16,
        crc: Option<u32>,
        compressed_size: Option<u32>,
        uncompressed_size: Option<u32>,
        local_name: Option<&'a [u8]>,
        local_method: Option<u16>,
        local_offset: Option<u32>,
        local_extra: Option<&'a [u8]>,
        central_extra: Option<&'a [u8]>,
        central_comment: Option<&'a [u8]>,
    }

    impl<'a> TestMember<'a> {
        fn new(name: &'a [u8], data: &'a [u8]) -> TestMember<'a> {
            TestMember {
                name,
                data,
                flags: 0,
                method: 0,
                crc: None,
                compressed_size: None,
                uncompressed_size: None,
                local_name: None,
                local_method: None,
                local_offset: None,
                local_extra: None,
                central_extra: None,
                central_comment: None,
            }
        }
    }

    fn push_u16(output: &mut Vec<u8>, value: u16) {
        output.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(output: &mut Vec<u8>, value: u32) {
        output.extend_from_slice(&value.to_le_bytes());
    }

    /// Builds a minimal single-disk ZIP with stored members, central directory
    /// and end of central directory record.
    fn build_zip(members: &[TestMember<'_>]) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut central = Vec::new();
        for member in members {
            let local_offset = archive.len() as u32;
            let size = member.data.len() as u32;
            let crc = member.crc.unwrap_or_else(|| crc32(member.data));
            let compressed_size = member.compressed_size.unwrap_or(size);
            let uncompressed_size = member.uncompressed_size.unwrap_or(size);
            let local_name = member.local_name.unwrap_or(member.name);
            let local_method = member.local_method.unwrap_or(member.method);
            let local_extra = member.local_extra.unwrap_or(&[]);
            let central_extra = member.central_extra.unwrap_or(&[]);
            let central_comment = member.central_comment.unwrap_or(&[]);

            push_u32(&mut archive, 0x0403_4b50);
            push_u16(&mut archive, 20);
            push_u16(&mut archive, member.flags);
            push_u16(&mut archive, local_method);
            push_u16(&mut archive, 0);
            push_u16(&mut archive, 0);
            push_u32(&mut archive, crc);
            push_u32(&mut archive, compressed_size);
            push_u32(&mut archive, uncompressed_size);
            push_u16(&mut archive, local_name.len() as u16);
            push_u16(&mut archive, local_extra.len() as u16);
            archive.extend_from_slice(local_name);
            archive.extend_from_slice(local_extra);
            archive.extend_from_slice(member.data);

            push_u32(&mut central, 0x0201_4b50);
            push_u16(&mut central, 20);
            push_u16(&mut central, 20);
            push_u16(&mut central, member.flags);
            push_u16(&mut central, member.method);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u32(&mut central, crc);
            push_u32(&mut central, compressed_size);
            push_u32(&mut central, uncompressed_size);
            push_u16(&mut central, member.name.len() as u16);
            push_u16(&mut central, central_extra.len() as u16);
            push_u16(&mut central, central_comment.len() as u16);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u32(&mut central, 0);
            push_u32(&mut central, member.local_offset.unwrap_or(local_offset));
            central.extend_from_slice(member.name);
            central.extend_from_slice(central_extra);
            central.extend_from_slice(central_comment);
        }

        let central_offset = archive.len() as u32;
        let central_size = central.len() as u32;
        archive.extend_from_slice(&central);
        push_u32(&mut archive, 0x0605_4b50);
        push_u16(&mut archive, 0);
        push_u16(&mut archive, 0);
        push_u16(&mut archive, members.len() as u16);
        push_u16(&mut archive, members.len() as u16);
        push_u32(&mut archive, central_size);
        push_u32(&mut archive, central_offset);
        push_u16(&mut archive, 0);
        archive
    }

    fn parse_err(bytes: &[u8], limits: Limits) -> ZipError {
        match Archive::parse(bytes, limits) {
            Ok(_) => panic!("archive should have been rejected"),
            Err(error) => error,
        }
    }

    #[test]
    fn reads_stored_entries() {
        let bytes = build_zip(&[
            TestMember::new(b"b.txt", b"beta"),
            TestMember::new(b"a.txt", b"alpha"),
            TestMember::new(b"dir/data.bin", &[0, 1, 2, 3]),
            TestMember::new("目录.txt".as_bytes(), b"unicode"),
        ]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(
            archive.entries().collect::<Vec<_>>(),
            ["b.txt", "a.txt", "dir/data.bin", "目录.txt"]
        );
        assert!(archive.contains("a.txt"));
        assert!(archive.contains("dir/data.bin"));
        assert!(archive.contains("目录.txt"));
        assert!(!archive.contains("missing"));
        assert!(!archive.contains("A.TXT"));
        assert_eq!(archive.read("a.txt").unwrap(), b"alpha");
        assert_eq!(archive.read("dir/data.bin").unwrap(), &[0, 1, 2, 3]);
        assert_eq!(archive.read("目录.txt").unwrap(), b"unicode");
        assert_eq!(archive.read("missing"), Err(ZipError::Malformed));
        assert_eq!(archive.read("A.TXT"), Err(ZipError::Malformed));
    }

    #[test]
    fn empty_member_has_zero_crc() {
        assert_eq!(crc32(b""), 0);
        let bytes = build_zip(&[TestMember::new(b"empty", b"")]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("empty"), Ok(&b""[..]));
    }

    #[test]
    fn parses_empty_archive() {
        let bytes = build_zip(&[]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.entries().count(), 0);
        assert!(!archive.contains("a.txt"));
        assert_eq!(archive.read("a.txt"), Err(ZipError::Malformed));
    }

    #[test]
    fn skips_extra_fields_and_member_comments() {
        let mut member = TestMember::new(b"a.txt", b"hello");
        member.local_extra = Some(b"local extra");
        member.central_extra = Some(b"central extra");
        member.central_comment = Some(b"member comment");
        let bytes = build_zip(&[member]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt").unwrap(), b"hello");
    }

    #[test]
    fn ignores_directory_entries() {
        let mut directory = TestMember::new(b"dir/", b"");
        directory.flags = ENCRYPTED_FLAG | STRONG_ENCRYPTION_FLAG;
        directory.method = 8;
        directory.compressed_size = Some(0xFFFF_FFF0);
        directory.uncompressed_size = Some(0xFFFF_FFF0);
        let bytes = build_zip(&[
            directory,
            TestMember::new(b"dir/file.txt", b"content"),
            TestMember::new(b"dir/", b""),
        ]);
        let limits = Limits {
            max_total_size: 7,
            max_member_size: 7,
        };
        let archive = Archive::parse(&bytes, limits).unwrap();
        assert_eq!(archive.entries().collect::<Vec<_>>(), ["dir/file.txt"]);
        assert!(!archive.contains("dir/"));
        assert_eq!(archive.read("dir/"), Err(ZipError::Malformed));
        assert_eq!(archive.read("dir/file.txt").unwrap(), b"content");
    }

    #[test]
    fn rejects_duplicate_names() {
        let bytes = build_zip(&[
            TestMember::new(b"a.txt", b"one"),
            TestMember::new(b"a.txt", b"two"),
        ]);
        assert_eq!(
            parse_err(&bytes, UNLIMITED),
            ZipError::DuplicateName(Box::from("a.txt"))
        );
    }

    #[test]
    fn rejects_invalid_paths() {
        let cases: &[&[u8]] = &[
            b"../a", b"/a", b"a/./b", b"a/../b", b"a//b", b"a\\b", b"a\0b", b".", b"..", b"",
        ];
        for &name in cases {
            let bytes = build_zip(&[TestMember::new(name, b"x")]);
            let expected = std::str::from_utf8(name).unwrap();
            assert_eq!(
                parse_err(&bytes, UNLIMITED),
                ZipError::InvalidPath(Box::from(expected)),
                "name {name:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_utf8_names() {
        let bytes = build_zip(&[TestMember::new(b"bad\xFFname.txt", b"x")]);
        assert_eq!(parse_err(&bytes, UNLIMITED), ZipError::Malformed);
    }

    #[test]
    fn rejects_encrypted_members() {
        for flags in [
            ENCRYPTED_FLAG,
            STRONG_ENCRYPTION_FLAG,
            ENCRYPTED_FLAG | STRONG_ENCRYPTION_FLAG,
        ] {
            let mut member = TestMember::new(b"secret.txt", b"data");
            member.flags = flags;
            let bytes = build_zip(&[member]);
            assert_eq!(parse_err(&bytes, UNLIMITED), ZipError::Encrypted);
        }
    }

    #[test]
    fn rejects_compressed_members() {
        for method in [1u16, 8, 12, 99] {
            let mut member = TestMember::new(b"packed.txt", b"data");
            member.method = method;
            let bytes = build_zip(&[member]);
            assert_eq!(
                parse_err(&bytes, UNLIMITED),
                ZipError::UnsupportedCompression
            );
        }
    }

    #[test]
    fn rejects_inconsistent_stored_sizes() {
        let mut member = TestMember::new(b"a.txt", b"data");
        member.compressed_size = Some(2);
        let bytes = build_zip(&[member]);
        assert_eq!(parse_err(&bytes, UNLIMITED), ZipError::Malformed);
    }

    #[test]
    fn detects_crc_mismatch_on_read() {
        let mut member = TestMember::new(b"a.txt", b"hello");
        member.crc = Some(0xDEAD_BEEF);
        let bytes = build_zip(&[member]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(
            archive.read("a.txt"),
            Err(ZipError::CrcMismatch(Box::from("a.txt")))
        );
    }

    #[test]
    fn enforces_size_limits() {
        let bytes = build_zip(&[
            TestMember::new(b"a", b"12345"),
            TestMember::new(b"b", b"67890"),
        ]);
        let fitted = Limits {
            max_total_size: 10,
            max_member_size: 5,
        };
        let archive = Archive::parse(&bytes, fitted).unwrap();
        assert_eq!(archive.read("b").unwrap(), b"67890");

        let member_limit = Limits {
            max_total_size: u64::MAX,
            max_member_size: 4,
        };
        assert_eq!(
            parse_err(&bytes, member_limit),
            ZipError::TooLarge(Box::from("a"))
        );

        let total_limit = Limits {
            max_total_size: 9,
            max_member_size: 5,
        };
        assert_eq!(
            parse_err(&bytes, total_limit),
            ZipError::TooLarge(Box::from("b"))
        );
    }

    #[test]
    fn validates_local_headers_on_read() {
        let mut member = TestMember::new(b"a.txt", b"hello");
        member.local_name = Some(b"b.txt");
        let bytes = build_zip(&[member]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt"), Err(ZipError::Malformed));

        let mut member = TestMember::new(b"a.txt", b"hello");
        member.local_method = Some(8);
        let bytes = build_zip(&[member]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt"), Err(ZipError::Malformed));

        let mut member = TestMember::new(b"a.txt", b"hello");
        member.compressed_size = Some(0xFFFF_FFF0);
        member.uncompressed_size = Some(0xFFFF_FFF0);
        let bytes = build_zip(&[member]);
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt"), Err(ZipError::Malformed));

        let mut bytes = build_zip(&[TestMember::new(b"a.txt", b"hello")]);
        bytes[0] = 0;
        let archive = Archive::parse(&bytes, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt"), Err(ZipError::Malformed));
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!(parse_err(&[], UNLIMITED), ZipError::Malformed);

        let bytes = build_zip(&[TestMember::new(b"a.txt", b"hello")]);

        assert_eq!(
            parse_err(&bytes[..bytes.len() / 2], UNLIMITED),
            ZipError::Malformed
        );
        assert_eq!(
            parse_err(&bytes[..bytes.len() - 22], UNLIMITED),
            ZipError::Malformed
        );

        let mut with_trailing_garbage = bytes.clone();
        with_trailing_garbage.push(0);
        assert_eq!(
            parse_err(&with_trailing_garbage, UNLIMITED),
            ZipError::Malformed
        );

        let eocd = bytes.len() - 22;

        let mut broken = bytes.clone();
        broken[eocd] = 0;
        assert_eq!(parse_err(&broken, UNLIMITED), ZipError::Malformed);

        let mut broken = bytes.clone();
        broken[eocd + 16..eocd + 20].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
        assert_eq!(parse_err(&broken, UNLIMITED), ZipError::Malformed);

        let mut broken = bytes.clone();
        let central_offset = u32::from_le_bytes([
            broken[eocd + 16],
            broken[eocd + 17],
            broken[eocd + 18],
            broken[eocd + 19],
        ]) as usize;
        broken[central_offset] = 0;
        assert_eq!(parse_err(&broken, UNLIMITED), ZipError::Malformed);

        let mut member = TestMember::new(b"a.txt", b"hello");
        member.local_offset = Some(0xFFFF_FFF0);
        let bytes = build_zip(&[member]);
        assert_eq!(parse_err(&bytes, UNLIMITED), ZipError::Malformed);
    }

    #[test]
    fn rejects_zip64_and_multi_disk_archives() {
        let bytes = build_zip(&[TestMember::new(b"a.txt", b"hello")]);
        let eocd = bytes.len() - 22;

        let mut zip64 = bytes.clone();
        zip64[eocd + 12..eocd + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_err(&zip64, UNLIMITED), ZipError::Unsupported);

        let mut with_locator = bytes[..eocd].to_vec();
        with_locator.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
        with_locator.extend_from_slice(&[0u8; 16]);
        with_locator.extend_from_slice(&bytes[eocd..]);
        assert_eq!(parse_err(&with_locator, UNLIMITED), ZipError::Unsupported);

        let mut multi_disk = bytes.clone();
        multi_disk[eocd + 4..eocd + 6].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(parse_err(&multi_disk, UNLIMITED), ZipError::Unsupported);

        let mut multi_disk = bytes.clone();
        multi_disk[eocd + 8..eocd + 10].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_err(&multi_disk, UNLIMITED), ZipError::Unsupported);
    }

    #[test]
    fn handles_eocd_comments() {
        let bytes = build_zip(&[TestMember::new(b"a.txt", b"hello")]);
        let comment = b"comment with PK\x05\x06 inside";
        let mut with_comment = bytes.clone();
        let comment_len_offset = with_comment.len() - 2;
        with_comment[comment_len_offset..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        with_comment.extend_from_slice(comment);
        let archive = Archive::parse(&with_comment, UNLIMITED).unwrap();
        assert_eq!(archive.read("a.txt").unwrap(), b"hello");
    }
}
