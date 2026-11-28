//! Files on disk for Vitric: vault paths, the file tree, note reads and atomic writes,
//! file operations, the file watcher and recovery copies.
//!
//! This crate must not depend on GPUI. See `docs/adr/0003-pure-core-crates-without-gpui.md`.

mod error;
mod hash;
mod io;
mod path;
mod recovery;
mod tree;
mod vault;
mod watch;

/// Test helpers. Other crates get them with the `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
pub mod testutil;

pub use error::VaultError;
pub use hash::content_hash;
pub use io::{MAX_NOTE_BYTES, NoteFile, WriteStamp, write_atomic};
pub use path::{VaultPath, validate_name};
pub use recovery::{RecoveryEntry, RecoveryStore};
pub use tree::{EntryKind, Tree};
pub use vault::Vault;
pub use watch::{VaultEvent, VaultWatcher};
