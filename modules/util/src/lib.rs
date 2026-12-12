//! Low-level containers shared by the ccineud crates.
//!
//! The crate only depends on the standard library and is platform independent.
//! It currently provides:
//!
//! * [`Id<T>`]: a typed slot handle, a plain `u32` index tagged with `T`;
//! * [`Slab<T>`]: a slot arena with a free list that owns the objects the
//!   handles index, plus its [`Entry`] type for invariant checks and
//!   (de)serialisation and [`Slab::insert_at`] for restoring an object into a
//!   specific free slot;
//! * [`set::Set<T>`]: a sorted set whose iteration order is part of the
//!   result, used where determinism must not depend on hashing;
//! * [`io`]: little-endian byte codecs, the [`io::Read`] / [`io::Write`]
//!   traits they are generic over, and the [`io::Encode`] / [`io::Decode`]
//!   traits for the data types of the higher layers;
//! * [`palette`]: the [`palette::PackedIntArray`] bit packer and
//!   [`palette::PalettedContainer`], which store chunk terrain as a palette
//!   plus packed indices (or raw values in direct mode);
//! * [`math`]: plain geometric and colour value types (vectors, rectangles
//!   and colours) shared by the simulation and the renderer;
//! * [`input`]: the platform-neutral pointer and keyboard vocabulary of the
//!   client.
//!
//! Handles carry no generation counter: deleting an object and inserting a new
//! one may reuse its slot, so an old handle can silently address the new
//! object. Lifetime bookkeeping is the caller's job.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod bitset;
pub mod codec;
pub mod id;
pub mod input;
pub mod io;
pub mod math;
pub mod packet;
pub mod palette;
pub mod set;
pub mod slab;
pub mod str;
