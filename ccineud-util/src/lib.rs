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
//! * [`io`]: little-endian byte codecs, the [`io::Read`] / [`io::Write`]
//!   traits they are generic over, and the [`io::Encode`] / [`io::Decode`]
//!   traits for the data types of the higher layers.
//!
//! Handles carry no generation counter: deleting an object and inserting a new
//! one may reuse its slot, so an old handle can silently address the new
//! object. Lifetime bookkeeping is the caller's job.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

mod id;
pub mod io;
mod slab;
pub mod bitset;
pub mod svg;

pub use id::Id;
pub use slab::{Entry, Slab, SlabError};
