use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::error::VaultError;
use crate::hash::content_hash;
use crate::path::VaultPath;

/// Vitric refuses to open files larger than this (20 MB).
pub const MAX_NOTE_BYTES: u64 = 20 * 1024 * 1024;

const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The waits between write attempts. Antivirus, the search indexer and OneDrive can lock
/// a file for a short time on Windows. One attempt plus three retries take about 2 s.
pub(crate) const WRITE_RETRY_DELAYS: &[Duration] = &[
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_millis(1000),
];

/// The text of a note file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteFile {
    /// The text without the BOM.
    pub text: String,
    pub has_bom: bool,
    /// `content_hash` of the full file bytes, BOM included.
    pub hash: u64,
}

/// The result of a write. `hash` is the `content_hash` of the bytes written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteStamp {
    pub hash: u64,
}

pub(crate) fn read_note_file(absolute: &Path, path: &VaultPath) -> Result<NoteFile, VaultError> {
    let size = std::fs::metadata(absolute)
        .map_err(VaultError::io(absolute))?
        .len();
    if size > MAX_NOTE_BYTES {
        return Err(VaultError::TooLarge {
            path: path.clone(),
            size,
            limit: MAX_NOTE_BYTES,
        });
    }
    let bytes = std::fs::read(absolute).map_err(VaultError::io(absolute))?;
    let hash = content_hash(&bytes);
    let (has_bom, body) = match bytes.strip_prefix(BOM) {
        Some(body) => (true, body.to_vec()),
        None => (false, bytes),
    };
    let text = String::from_utf8(body).map_err(|_| VaultError::NotUtf8(path.clone()))?;
    Ok(NoteFile {
        text,
        has_bom,
        hash,
    })
}

/// Writes `bytes` to `absolute` without a moment where the file is half written.
///
/// It writes a temp file in the same folder, then renames it over `absolute`. On Windows,
/// `std::fs::rename` uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`. The temp file name
/// starts with `.`, so the file tree and the watcher ignore it.
pub fn write_atomic(absolute: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = absolute.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let name = absolute
        .file_name()
        .ok_or(std::io::ErrorKind::InvalidInput)?
        .to_string_lossy();
    let temp = parent.join(format!(
        ".{name}.vitric-tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, absolute)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Runs `op`. After each failure it waits for the next delay and tries again.
/// When all attempts fail, it returns the last error.
pub(crate) fn retry<T>(
    delays: &[Duration],
    mut op: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut delays = delays.iter();
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(error) => match delays.next() {
                Some(delay) => std::thread::sleep(*delay),
                None => return Err(error),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    #[test]
    fn read_strips_the_bom_and_hashes_the_full_bytes() {
        let dir = TempDir::new();
        let bytes = b"\xEF\xBB\xBFhi\r\n";
        let file = dir.write("a.md", bytes);
        let note = read_note_file(&file, &vp("a.md")).unwrap();
        assert_eq!(note.text, "hi\r\n");
        assert!(note.has_bom);
        assert_eq!(note.hash, content_hash(bytes));
    }

    #[test]
    fn read_refuses_non_utf8() {
        let dir = TempDir::new();
        let file = dir.write("a.md", b"caf\xE9");
        assert!(matches!(
            read_note_file(&file, &vp("a.md")),
            Err(VaultError::NotUtf8(_))
        ));
    }

    #[test]
    fn read_refuses_files_over_the_limit() {
        let dir = TempDir::new();
        let file = dir.write("big.md", b"");
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_NOTE_BYTES + 1)
            .unwrap();
        assert!(matches!(
            read_note_file(&file, &vp("big.md")),
            Err(VaultError::TooLarge { .. })
        ));
    }

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temp_file() {
        let dir = TempDir::new();
        let file = dir.write("a.md", b"old");
        write_atomic(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["a.md"]);
    }

    #[test]
    fn failed_atomic_write_keeps_the_original() {
        let dir = TempDir::new();
        let missing_folder = dir.path().join("missing").join("a.md");
        assert!(write_atomic(&missing_folder, b"new").is_err());
        assert!(!dir.path().join("missing").exists());
    }

    #[test]
    fn retry_stops_at_the_first_success() {
        let mut calls = 0;
        let result = retry(&[Duration::ZERO; 3], || {
            calls += 1;
            if calls < 3 {
                Err(std::io::Error::other("locked"))
            } else {
                Ok(calls)
            }
        });
        assert_eq!(result.unwrap(), 3);
    }

    #[test]
    fn retry_returns_the_last_error() {
        let mut calls = 0;
        let result: std::io::Result<()> = retry(&[Duration::ZERO; 3], || {
            calls += 1;
            Err(std::io::Error::other(format!("fail {calls}")))
        });
        assert_eq!(result.unwrap_err().to_string(), "fail 4");
    }
}
