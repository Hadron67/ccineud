//! Small geometry and index newtypes shared by the registry and the protocol.

use crate::codec::{Decode, Encode, Reader};
use crate::wire_struct;

/// Single-line diagram position, in quarter diagram units.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DiagramPos {
    /// X.
    pub x: i32,
    /// Y.
    pub y: i32,
}

impl DiagramPos {
    /// Builds a position.
    pub const fn new(x: i32, y: i32) -> DiagramPos {
        DiagramPos { x, y }
    }
}

wire_struct!(DiagramPos { x: i32, y: i32 });

/// Map-plane position in meters.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct GeoPos {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
}

impl GeoPos {
    /// Builds a planar position.
    pub const fn new(x: f64, y: f64) -> GeoPos {
        GeoPos { x, y }
    }
}

wire_struct!(GeoPos { x: f64, y: f64 });

/// Three-dimensional map position: plane x/y plus height `z` above ground.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct GeoPos3 {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
    /// Height above ground in meters.
    pub z: f64,
}

impl GeoPos3 {
    /// Builds a three-dimensional position.
    pub const fn new(x: f64, y: f64, z: f64) -> GeoPos3 {
        GeoPos3 { x, y, z }
    }
}

wire_struct!(GeoPos3 { x: f64, y: f64, z: f64 });

/// A tile-aligned rectangle.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TileRect {
    /// X.
    pub x: i32,
    /// Y.
    pub y: i32,
    /// Width in tiles.
    pub w: i32,
    /// Height in tiles.
    pub h: i32,
}

impl TileRect {
    /// Builds a rectangle.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> TileRect {
        TileRect { x, y, w, h }
    }

    /// The empty rectangle.
    pub const fn empty() -> TileRect {
        TileRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }

    /// Whether the rectangle has positive area.
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Whether the two rectangles overlap.
    pub fn overlaps(&self, other: &TileRect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    /// Whether the rectangle contains a tile.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// Center of the rectangle, in meters (16 m per tile).
    pub fn center_meters(&self) -> GeoPos {
        GeoPos::new(
            f64::from(self.x) * super::TILE_METERS + f64::from(self.w) * super::TILE_METERS / 2.0,
            f64::from(self.y) * super::TILE_METERS + f64::from(self.h) * super::TILE_METERS / 2.0,
        )
    }
}

wire_struct!(TileRect { x: i32, y: i32, w: i32, h: i32 });

/// Which end of a line or branch is meant.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The `a` end.
    From,
    /// The `b` end.
    To,
}

impl Encode for End {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            End::From => 0,
            End::To => 1,
        });
    }
}

impl Decode for End {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(match r.tag()? {
            0 => End::From,
            1 => End::To,
            _ => {
                return Err(crate::codec::DecodeError {
                    offset: r.offset() - 1,
                    kind: crate::codec::DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A single-line grouping box id. It is a plain integer, not an object.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupId(pub u32);

impl Encode for GroupId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for GroupId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(GroupId(u32::decode(r)?))
    }
}

/// A line or cable type: a row of the conductor data table.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConductorType(pub u16);

impl Encode for ConductorType {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for ConductorType {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(ConductorType(u16::decode(r)?))
    }
}

/// Chunk key: 32×32 tile blocks.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkKey {
    /// Chunk x.
    pub cx: i32,
    /// Chunk y.
    pub cy: i32,
}

impl ChunkKey {
    /// Builds a chunk key.
    pub const fn new(cx: i32, cy: i32) -> ChunkKey {
        ChunkKey { cx, cy }
    }

    /// Chunk key of a tile.
    pub fn from_tile(tx: i32, ty: i32) -> ChunkKey {
        ChunkKey {
            cx: tx.div_euclid(super::CHUNK),
            cy: ty.div_euclid(super::CHUNK),
        }
    }

    /// Absolute tile coordinate of the chunk's first tile.
    pub fn origin(self) -> Option<(i32, i32)> {
        let x = i64::from(self.cx) * i64::from(super::CHUNK);
        let y = i64::from(self.cy) * i64::from(super::CHUNK);
        if x < i64::from(i32::MIN) || x > i64::from(i32::MAX) {
            return None;
        }
        if y < i64::from(i32::MIN) || y > i64::from(i32::MAX) {
            return None;
        }
        Some((x as i32, y as i32))
    }

    /// Chebyshev distance between two chunks.
    pub fn chebyshev(self, other: ChunkKey) -> i64 {
        let dx = i64::from(self.cx) - i64::from(other.cx);
        let dy = i64::from(self.cy) - i64::from(other.cy);
        dx.abs().max(dy.abs())
    }
}

wire_struct!(ChunkKey { cx: i32, cy: i32 });

/// One decoded terrain cell.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TileCell {
    /// Tile type.
    pub tile: ccineud_util::Id<super::tile::Tile>,
    /// Elevation in meters.
    pub elevation: u8,
    /// Appearance variant.
    pub variant: u8,
}

wire_struct!(TileCell {
    tile: ccineud_util::Id<super::tile::Tile>,
    elevation: u8,
    variant: u8,
});

impl TileCell {
    /// Encodes the four-byte packed form used by `Terrain` messages.
    pub fn to_bytes(self, out: &mut Vec<u8>) {
        self.tile.index().encode(out);
        out.push(self.elevation);
        out.push(self.variant);
    }
}
