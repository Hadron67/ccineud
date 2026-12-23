//! Pack manifest metadata: the format version and, for behavior packs, the
//! stable pack name.
//!
//! The manifest layer owns only these metadata fields. It reads them from the
//! `pack.yml` root record, accepts values inlined from `@file:` references like
//! any other node, and hands the remaining record fields to the pack's
//! handwritten loader in written order. It never lists package tables or model
//! directories, so package fields, including unknown fields and a `name` field
//! in a resource manifest, are left for the package loader to accept or reject.

use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;

/// Manifest format version of behavior packs.
pub const BEHAVIOR_PACK_FORMAT: u32 = 1;

/// Manifest format version of resource packs.
pub const RESOURCE_PACK_FORMAT: u32 = 4;

/// One pack record after removing manifest metadata fields.
///
/// The record keeps the original record node for locating missing fields and
/// the remaining fields in written order. It borrows the immutable node tree;
/// it is the handover value from the manifest layer to a handwritten pack
/// loader.
#[derive(Clone, Debug)]
pub struct FilteredRecord<'a> {
    node: NodeCursor<'a>,
    fields: Vec<(Box<str>, NodeCursor<'a>)>,
}

impl<'a> FilteredRecord<'a> {
    /// Cursor at the original pack record node.
    pub fn node(&self) -> &NodeCursor<'a> {
        &self.node
    }

    /// Remaining fields in written order.
    pub fn fields(&self) -> &[(Box<str>, NodeCursor<'a>)] {
        &self.fields
    }

    fn new(node: &NodeCursor<'a>, fields: Vec<(Box<str>, NodeCursor<'a>)>) -> FilteredRecord<'a> {
        FilteredRecord {
            node: node.clone(),
            fields,
        }
    }
}

/// Behavior pack manifest metadata and the package record it was removed from.
#[derive(Clone, Debug)]
pub struct BehaviorManifest<'a> {
    /// Stable pack name.
    pub name: Box<str>,
    /// Pack record without the manifest metadata fields.
    pub record: FilteredRecord<'a>,
}

impl<'a> BehaviorManifest<'a> {
    /// Reads behavior pack metadata from the root record of `pack.yml`.
    pub fn load(root: &NodeCursor<'a>) -> Result<BehaviorManifest<'a>, PackError> {
        let fields = root.records()?;
        let mut has_format = false;
        let mut name = None;
        for (key, value) in &fields {
            match key.as_ref() {
                "format" => {
                    read_format(value, BEHAVIOR_PACK_FORMAT, "behavior")?;
                    has_format = true;
                }
                "name" => {
                    name = Some(read_name(value)?);
                }
                _ => {}
            }
        }
        if !has_format {
            return Err(root.error("missing manifest field `format`"));
        }
        let name = name.ok_or_else(|| root.error("missing manifest field `name`"))?;
        let record = FilteredRecord::new(
            root,
            fields
                .into_iter()
                .filter(|(key, _)| !matches!(key.as_ref(), "format" | "name"))
                .collect(),
        );
        Ok(BehaviorManifest { name, record })
    }
}

/// Resource pack manifest metadata and the package record it was removed from.
#[derive(Clone, Debug)]
pub struct ResourceManifest<'a> {
    /// Pack record without the manifest metadata fields.
    pub record: FilteredRecord<'a>,
}

impl<'a> ResourceManifest<'a> {
    /// Reads resource pack metadata from the root record of `pack.yml`.
    ///
    /// The resource manifest has no `name` metadata field; a `name` field is
    /// left in the record for the resource pack loader to reject as unknown.
    pub fn load(root: &NodeCursor<'a>) -> Result<ResourceManifest<'a>, PackError> {
        let fields = root.records()?;
        let mut has_format = false;
        for (key, value) in &fields {
            if key.as_ref() == "format" {
                read_format(value, RESOURCE_PACK_FORMAT, "resource")?;
                has_format = true;
            }
        }
        if !has_format {
            return Err(root.error("missing manifest field `format`"));
        }
        let record = FilteredRecord::new(
            root,
            fields
                .into_iter()
                .filter(|(key, _)| key.as_ref() != "format")
                .collect(),
        );
        Ok(ResourceManifest { record })
    }
}

fn read_format(value: &NodeCursor<'_>, expected: u32, kind: &str) -> Result<(), PackError> {
    let format = value
        .u32()
        .map_err(|error| value.error(format!("manifest field `format`: {}", error.message)))?;
    if format != expected {
        return Err(value.error(format!(
            "unsupported {kind} pack format {format}; expected {expected}"
        )));
    }
    Ok(())
}

fn read_name(value: &NodeCursor<'_>) -> Result<Box<str>, PackError> {
    let name = value
        .string()
        .map_err(|error| value.error(format!("manifest field `name`: {}", error.message)))?;
    if name.is_empty() {
        return Err(value.error("manifest field `name` must not be empty"));
    }
    Ok(Box::from(name))
}
