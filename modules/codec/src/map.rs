//! Ordered string-keyed map value.
//!
//! A [`Map`] keeps its entries in insertion order and rejects empty or
//! duplicate keys. Codecs write the entries in that order; a backend chooses
//! the order it reads them in.

use std::fmt;

use crate::{Decode, Decoder, Encode, Encoder, Error};

/// Failure to add an entry to a [`Map`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MapError {
    /// The key is empty.
    EmptyKey,
    /// An entry with the same key already exists.
    DuplicateKey,
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MapError::EmptyKey => f.write_str("map key must not be empty"),
            MapError::DuplicateKey => f.write_str("duplicate map key"),
        }
    }
}

impl std::error::Error for MapError {}

/// Ordered key-value entries with unique, non-empty string keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map<T> {
    entries: Vec<(Box<str>, T)>,
}

impl<T> Map<T> {
    /// Creates an empty map.
    pub fn new() -> Map<T> {
        Map {
            entries: Vec::new(),
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds an entry at the end; rejects empty and duplicate keys.
    pub fn insert(&mut self, key: impl Into<Box<str>>, value: T) -> Result<(), MapError> {
        let key = key.into();
        if key.is_empty() {
            return Err(MapError::EmptyKey);
        }
        if self.entries.iter().any(|(existing, _)| *existing == key) {
            return Err(MapError::DuplicateKey);
        }
        self.entries.push((key, value));
        Ok(())
    }

    /// Entries in their stored order.
    pub fn entries(&self) -> &[(Box<str>, T)] {
        &self.entries
    }

    /// Consumes the map and returns its entries in their stored order.
    pub fn into_entries(self) -> Vec<(Box<str>, T)> {
        self.entries
    }
}

impl<T> Default for Map<T> {
    fn default() -> Map<T> {
        Map::new()
    }
}

impl<C: ?Sized, T: Encode<C>> Encode<C> for Map<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_map(self.entries.len())?;
        for (key, value) in &self.entries {
            encoder.field(key)?;
            value.encode(encoder, ctx)?;
        }
        encoder.end_map()
    }
}

impl<C: ?Sized, T: Decode<C>> Decode<C> for Map<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_map()?;
        let mut map = Map::new();
        for _ in 0..len {
            let key = decoder.next_entry()?;
            let value = decoder.decode::<T, C>(ctx)?;
            map.insert(key, value)
                .map_err(|error| Error::invalid(error.to_string()))?;
        }
        decoder.end_map()?;
        Ok(map)
    }
}
