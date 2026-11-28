use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::VaultError;
use crate::hash::content_hash;
use crate::io::write_atomic;
use crate::path::VaultPath;

const META_SUFFIX: &str = ".vitric-recovery.json";

/// A copy of unsaved text, kept outside the vault while saves to the vault fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEntry {
    pub path: VaultPath,
    /// The exact bytes that Vitric could not save, BOM included.
    pub bytes: Vec<u8>,
    /// The `content_hash` of the disk version that the unsaved text started from.
    pub base_hash: u64,
    pub saved_at: SystemTime,
}

#[derive(Serialize, Deserialize)]
struct Metadata {
    path: String,
    base_hash: u64,
    saved_at_unix_secs: u64,
}

/// The recovery copies of one vault, in `<recovery root>/<vault id>/`.
///
/// The vault id is the `content_hash` of the vault root path, in hex. The caller gives the
/// recovery root, for example `%LOCALAPPDATA%\Vitric\recovery`. It must not be the system
/// temp folder, because Windows Storage Sense can delete temp files automatically.
#[derive(Clone, Debug)]
pub struct RecoveryStore {
    dir: PathBuf,
}

impl RecoveryStore {
    pub fn new(recovery_root: &Path, vault_root: &Path) -> Self {
        let id = content_hash(vault_root.to_string_lossy().as_bytes());
        Self {
            dir: recovery_root.join(format!("{id:016x}")),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes or replaces the recovery copy of `path`.
    pub fn save(&self, path: &VaultPath, bytes: &[u8], base_hash: u64) -> Result<(), VaultError> {
        let copy = path.to_fs_path(&self.dir);
        let parent = copy.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(parent).map_err(VaultError::io(parent))?;
        let metadata = Metadata {
            path: path.to_string(),
            base_hash,
            saved_at_unix_secs: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        };
        let json = serde_json::to_vec_pretty(&metadata).map_err(|source| {
            VaultError::RecoveryMetadata {
                path: copy.clone(),
                source,
            }
        })?;
        write_atomic(&copy, bytes).map_err(VaultError::io(&copy))?;
        let meta_path = meta_path_of(&copy);
        write_atomic(&meta_path, &json).map_err(VaultError::io(&meta_path))?;
        Ok(())
    }

    /// All recovery copies of this vault. It skips a copy whose metadata or text is missing
    /// or damaged.
    pub fn list(&self) -> Result<Vec<RecoveryEntry>, VaultError> {
        let mut entries = Vec::new();
        if !self.dir.exists() {
            return Ok(entries);
        }
        let mut folders = vec![self.dir.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).map_err(VaultError::io(&folder))? {
                let entry = entry.map_err(VaultError::io(&folder))?;
                let file = entry.path();
                if file.is_dir() {
                    folders.push(file);
                } else if let Some(entry) = self.read_entry(&file) {
                    entries.push(entry);
                }
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    fn read_entry(&self, meta_path: &Path) -> Option<RecoveryEntry> {
        let name = meta_path.file_name()?.to_str()?;
        let copy_name = name.strip_suffix(META_SUFFIX)?;
        let metadata: Metadata = serde_json::from_slice(&std::fs::read(meta_path).ok()?).ok()?;
        let bytes = std::fs::read(meta_path.with_file_name(copy_name)).ok()?;
        Some(RecoveryEntry {
            path: VaultPath::new(&metadata.path).ok()?,
            bytes,
            base_hash: metadata.base_hash,
            saved_at: UNIX_EPOCH + Duration::from_secs(metadata.saved_at_unix_secs),
        })
    }

    /// Deletes the recovery copy of `path`. A copy that does not exist is not an error.
    pub fn remove(&self, path: &VaultPath) -> Result<(), VaultError> {
        let copy = path.to_fs_path(&self.dir);
        for file in [meta_path_of(&copy), copy] {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(VaultError::Io {
                        path: file,
                        source: e,
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn meta_path_of(copy: &Path) -> PathBuf {
    let mut name = copy.file_name().unwrap_or_default().to_os_string();
    name.push(META_SUFFIX);
    copy.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    #[test]
    fn save_list_remove() {
        let dir = TempDir::new();
        let store = RecoveryStore::new(dir.path(), Path::new("/my/vault"));
        assert!(store.list().unwrap().is_empty());

        store.save(&vp("a/n.md"), b"unsaved\r\n", 42).unwrap();
        store.save(&vp("b.md"), b"first", 1).unwrap();
        store.save(&vp("b.md"), b"second", 2).unwrap();

        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, vp("a/n.md"));
        assert_eq!(entries[0].bytes, b"unsaved\r\n");
        assert_eq!(entries[0].base_hash, 42);
        assert_eq!(entries[1].bytes, b"second");
        assert_eq!(entries[1].base_hash, 2);

        store.remove(&vp("a/n.md")).unwrap();
        store.remove(&vp("never-saved.md")).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn each_vault_has_its_own_folder() {
        let dir = TempDir::new();
        let a = RecoveryStore::new(dir.path(), Path::new("/vault/a"));
        let b = RecoveryStore::new(dir.path(), Path::new("/vault/b"));
        assert_ne!(a.dir(), b.dir());
        a.save(&vp("n.md"), b"x", 0).unwrap();
        assert!(b.list().unwrap().is_empty());
    }

    #[test]
    fn damaged_metadata_is_skipped() {
        let dir = TempDir::new();
        let store = RecoveryStore::new(dir.path(), Path::new("/v"));
        store.save(&vp("n.md"), b"x", 0).unwrap();
        std::fs::write(store.dir().join("n.md.vitric-recovery.json"), b"{not json").unwrap();
        assert!(store.list().unwrap().is_empty());
    }
}
