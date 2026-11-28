//! The document model for Vitric: a rope buffer that keeps the exact bytes of a
//! file, undo history, cursor movement and find.
//!
//! This crate must not depend on GPUI. See `docs/adr/0003-pure-core-crates-without-gpui.md`.

mod buffer;
mod find;
mod history;
pub mod movement;
mod point;
mod transaction;

pub use buffer::{Buffer, LineEnding, rope_to_bytes};
pub use find::find_all;
pub use point::{Point, offset_of, point_of};
pub use ropey::Rope;
pub use transaction::{Edit, Selection, Transaction};
