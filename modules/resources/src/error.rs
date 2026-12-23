//! Pack loading errors with source location and reference chain.

use std::fmt;

/// One position in a YAML file of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// Archive path of the file.
    pub file: Box<str>,
    /// One-based line number.
    pub line: u32,
    /// One-based column number in characters.
    pub column: u32,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// Zero-based byte range of one value in its source file.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SourceSpan {
    /// Byte offset of the first byte of the value.
    pub start: usize,
    /// Length in bytes of the value.
    pub length: usize,
}

/// Failure to parse one file, located within that file.
///
/// The offset is a zero-based byte offset in the source file; archive paths
/// and line/column numbers are attached by the caller that owns the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Zero-based byte offset of the failure in the file.
    pub offset: usize,
    /// Human-readable explanation.
    pub message: Box<str>,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at byte offset {})", self.message, self.offset)
    }
}

impl std::error::Error for ParseError {}

/// Failure to load a content pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackError {
    /// Human-readable explanation.
    pub message: Box<str>,
    /// Location in a YAML file, when the failure has one.
    pub location: Option<Location>,
    /// Paths of the files traversed by file references, from the outer
    /// reference to the inner one.
    pub chain: Vec<Box<str>>,
}

impl PackError {
    /// Builds an error without a location or reference chain.
    pub fn new(message: impl Into<Box<str>>) -> PackError {
        PackError {
            message: message.into(),
            location: None,
            chain: Vec::new(),
        }
    }

    /// Builds the missing-field error of a decoder.
    pub fn missing(field: &str) -> PackError {
        PackError::new(format!("missing field `{field}`"))
    }

    /// Attaches a location unless the error already has one.
    pub fn at(mut self, location: Location) -> PackError {
        if self.location.is_none() {
            self.location = Some(location);
        }
        self
    }

    /// Prepends the outer part of a reference chain.
    pub fn prepend_chain(&mut self, paths: &[Box<str>]) {
        if paths.is_empty() {
            return;
        }
        let mut chain = Vec::with_capacity(paths.len() + self.chain.len());
        chain.extend(paths.iter().cloned());
        chain.extend(self.chain.drain(..));
        self.chain = chain;
    }

    /// Prepends one reference path.
    pub fn prepend_path(&mut self, path: &str) {
        self.chain.insert(0, Box::from(path));
    }
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(location) = &self.location {
            write!(f, "{location}: ")?;
        }
        f.write_str(&self.message)?;
        if !self.chain.is_empty() {
            f.write_str(" (reference chain: ")?;
            for (index, path) in self.chain.iter().enumerate() {
                if index > 0 {
                    f.write_str(" -> ")?;
                }
                f.write_str(path)?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl std::error::Error for PackError {}
