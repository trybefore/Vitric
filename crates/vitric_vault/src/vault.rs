use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::error::VaultError;
use crate::hash::content_hash;
use crate::io::{NoteFile, WRITE_RETRY_DELAYS, WriteStamp, read_note_file, retry, write_atomic};
use crate::path::{VaultPath, validate_name};
use crate::tree::{EntryKind, Tree};
use crate::watch::{VaultEvent, VaultWatcher};

const TRASH: &str = ".trash";
const UNTITLED: &str = "Untitled";

/// A vault: a folder of notes. Cheap to clone, and safe to use from background threads.
///
/// `Vault` does file I/O only. The caller owns the `Tree`, and updates it with the paths
/// that the operations return and with `apply_event`.
#[derive(Clone, Debug)]
pub struct Vault {
    root: Arc<PathBuf>,
    write_retries: &'static [Duration],
}

impl Vault {
    /// Opens the folder at `root`. The path is made canonical, so it matches the paths that
    /// the watcher reports.
    pub fn open(root: impl AsRef<Path>) -> Result<Vault, VaultError> {
        let root = root.as_ref();
        let root = root.canonicalize().map_err(VaultError::io(root))?;
        if !root.is_dir() {
            return Err(VaultError::NotAFolder(root));
        }
        Ok(Vault {
            root: Arc::new(root),
            write_retries: WRITE_RETRY_DELAYS,
        })
    }

    /// The same vault, with other waits between write attempts. Tests use `&[]`, so a
    /// failed write fails at once and does not wait about 2 s.
    pub fn with_write_retries(mut self, delays: &'static [Duration]) -> Vault {
        self.write_retries = delays;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn abs_path(&self, path: &VaultPath) -> PathBuf {
        path.to_fs_path(&self.root)
    }

    pub fn read_note(&self, path: &VaultPath) -> Result<NoteFile, VaultError> {
        read_note_file(&self.abs_path(path), path)
    }

    /// Writes the note atomically. A failed attempt retries 3 times in about 2 s.
    pub fn write_note(&self, path: &VaultPath, bytes: &[u8]) -> Result<WriteStamp, VaultError> {
        let absolute = self.abs_path(path);
        retry(self.write_retries, || write_atomic(&absolute, bytes))
            .map_err(VaultError::io(&absolute))?;
        Ok(WriteStamp {
            hash: content_hash(bytes),
        })
    }

    pub fn scan(&self) -> Result<Tree, VaultError> {
        Tree::scan(&self.root)
    }

    /// Creates an empty `Untitled.md` in `folder`, or `Untitled 1.md`, `Untitled 2.md` and so
    /// on when the name is taken.
    pub fn create_note(&self, folder: &VaultPath) -> Result<VaultPath, VaultError> {
        self.create_unique(
            folder,
            |absolute| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(absolute)
                    .map(drop)
            },
            ".md",
        )
    }

    /// Creates an empty folder `Untitled` in `parent`, with the same suffix rule as notes.
    pub fn create_folder(&self, parent: &VaultPath) -> Result<VaultPath, VaultError> {
        self.create_unique(parent, |absolute| std::fs::create_dir(absolute), "")
    }

    fn create_unique(
        &self,
        folder: &VaultPath,
        create: impl Fn(&Path) -> std::io::Result<()>,
        extension: &str,
    ) -> Result<VaultPath, VaultError> {
        for n in 0..10_000 {
            let name = if n == 0 {
                format!("{UNTITLED}{extension}")
            } else {
                format!("{UNTITLED} {n}{extension}")
            };
            let path = folder.join(&name)?;
            let absolute = self.abs_path(&path);
            match create(&absolute) {
                Ok(()) => return Ok(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(VaultError::Io {
                        path: absolute,
                        source: e,
                    });
                }
            }
        }
        Err(VaultError::AlreadyExists(folder.join(UNTITLED)?))
    }

    /// Renames the note or folder at `from` to `new_name` in the same folder.
    ///
    /// A rename that only changes letter case (`note.md` to `Note.md`) is permitted.
    /// On a file system without letter case, like NTFS, the target "exists" because it is
    /// the same file, so the existence check skips that case.
    pub fn rename(&self, from: &VaultPath, new_name: &str) -> Result<VaultPath, VaultError> {
        validate_name(new_name)?;
        let to = from.with_file_name(new_name)?;
        if to == *from {
            return Ok(to);
        }
        let from_abs = self.abs_path(from);
        let to_abs = self.abs_path(&to);
        if !from_abs.exists() {
            return Err(VaultError::NotFound(from.clone()));
        }
        let case_only = to.as_str().to_lowercase() == from.as_str().to_lowercase();
        if !case_only && to_abs.exists() {
            return Err(VaultError::AlreadyExists(to));
        }
        std::fs::rename(&from_abs, &to_abs).map_err(VaultError::io(&from_abs))?;
        Ok(to)
    }

    /// Moves the note or folder at `path` to `.trash/` in the vault, at the same relative
    /// path. When that name is taken in the trash, it adds ` 1`, ` 2` and so on.
    /// Returns the path in the trash.
    pub fn trash(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        let from_abs = self.abs_path(path);
        if !from_abs.exists() {
            return Err(VaultError::NotFound(path.clone()));
        }
        let trash = VaultPath::new(TRASH)?;
        let folder = match path.parent() {
            Some(parent) if !parent.is_root() => VaultPath::new(&format!("{TRASH}/{parent}"))?,
            _ => trash,
        };
        let folder_abs = self.abs_path(&folder);
        std::fs::create_dir_all(&folder_abs).map_err(VaultError::io(&folder_abs))?;

        let name = path.file_name();
        let (stem, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name, ""),
        };
        for n in 0..10_000 {
            let candidate = if n == 0 {
                name.to_owned()
            } else {
                format!("{stem} {n}{extension}")
            };
            let target = folder.join(&candidate)?;
            let target_abs = self.abs_path(&target);
            if target_abs.exists() {
                continue;
            }
            std::fs::rename(&from_abs, &target_abs).map_err(VaultError::io(&from_abs))?;
            return Ok(target);
        }
        Err(VaultError::AlreadyExists(folder.join(name)?))
    }

    /// Starts watching the vault for changes made outside Vitric.
    pub fn watch(&self) -> Result<VaultWatcher, VaultError> {
        VaultWatcher::start(self.root.as_ref().clone())
    }

    /// Updates `tree` for one watcher event. `Rescan` rebuilds the full tree.
    pub fn apply_event(&self, tree: &mut Tree, event: &VaultEvent) -> Result<(), VaultError> {
        match event {
            VaultEvent::Created(path) | VaultEvent::Modified(path) => {
                match std::fs::metadata(self.abs_path(path)) {
                    Ok(meta) if meta.is_dir() => tree.insert(path.clone(), EntryKind::Folder),
                    Ok(_) => tree.insert(path.clone(), EntryKind::of_file(path)),
                    Err(_) => tree.remove(path),
                }
            }
            VaultEvent::Removed(path) => tree.remove(path),
            VaultEvent::Renamed { from, to } => tree.rename(from, to),
            VaultEvent::Rescan => *tree = self.scan()?,
        }
        Ok(())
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
    fn write_without_retries_fails_at_once() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap().with_write_retries(&[]);
        let started = std::time::Instant::now();
        assert!(vault.write_note(&vp("missing/n.md"), b"x").is_err());
        assert!(started.elapsed() < std::time::Duration::from_millis(200));
    }

    #[test]
    fn open_refuses_a_file() {
        let dir = TempDir::new();
        let file = dir.write("a.md", b"");
        assert!(matches!(Vault::open(&file), Err(VaultError::NotAFolder(_))));
        assert!(Vault::open(dir.path().join("missing")).is_err());
    }

    #[test]
    fn write_then_read_keeps_exact_bytes() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        let bytes = b"\xEF\xBB\xBFa\r\nb\nc\r";
        dir.write("n.md", b"");
        let stamp = vault.write_note(&vp("n.md"), bytes).unwrap();
        assert_eq!(std::fs::read(dir.path().join("n.md")).unwrap(), bytes);
        let note = vault.read_note(&vp("n.md")).unwrap();
        assert_eq!(note.hash, stamp.hash);
        assert_eq!(note.text, "a\r\nb\nc\r");
    }

    #[test]
    fn create_note_and_folder_pick_free_names() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        let root = VaultPath::root();
        assert_eq!(vault.create_note(&root).unwrap(), vp("Untitled.md"));
        assert_eq!(vault.create_note(&root).unwrap(), vp("Untitled 1.md"));
        assert_eq!(vault.create_folder(&root).unwrap(), vp("Untitled"));
        assert_eq!(vault.create_folder(&root).unwrap(), vp("Untitled 1"));
        assert_eq!(
            vault.create_note(&vp("Untitled")).unwrap(),
            vp("Untitled/Untitled.md")
        );
    }

    #[test]
    fn rename_checks_names_and_collisions() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        dir.write("a.md", b"a");
        dir.write("b.md", b"b");
        assert!(matches!(
            vault.rename(&vp("a.md"), "b.md"),
            Err(VaultError::AlreadyExists(_))
        ));
        assert!(matches!(
            vault.rename(&vp("a.md"), "a?.md"),
            Err(VaultError::InvalidName(_))
        ));
        assert!(matches!(
            vault.rename(&vp("x.md"), "y.md"),
            Err(VaultError::NotFound(_))
        ));
        assert_eq!(vault.rename(&vp("a.md"), "c.md").unwrap(), vp("c.md"));
        assert_eq!(std::fs::read(dir.path().join("c.md")).unwrap(), b"a");
    }

    #[test]
    fn rename_that_only_changes_letter_case() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        dir.write("note.md", b"x");
        assert_eq!(
            vault.rename(&vp("note.md"), "Note.md").unwrap(),
            vp("Note.md")
        );
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["Note.md"]);
    }

    #[test]
    fn trash_keeps_the_relative_path_and_adds_suffixes() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        dir.write("a/n.md", b"1");
        assert_eq!(vault.trash(&vp("a/n.md")).unwrap(), vp(".trash/a/n.md"));
        dir.write("a/n.md", b"2");
        assert_eq!(vault.trash(&vp("a/n.md")).unwrap(), vp(".trash/a/n 1.md"));
        dir.write("top.md", b"3");
        assert_eq!(vault.trash(&vp("top.md")).unwrap(), vp(".trash/top.md"));
        assert_eq!(
            std::fs::read(dir.path().join(".trash/a/n 1.md")).unwrap(),
            b"2"
        );
        assert!(!dir.path().join("a/n.md").exists());
    }

    #[test]
    fn apply_event_updates_the_tree() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        let mut tree = vault.scan().unwrap();
        dir.write("new/n.md", b"");
        vault
            .apply_event(&mut tree, &VaultEvent::Created(vp("new/n.md")))
            .unwrap();
        assert_eq!(tree.get(&vp("new/n.md")), Some(EntryKind::Note));
        vault
            .apply_event(
                &mut tree,
                &VaultEvent::Renamed {
                    from: vp("new"),
                    to: vp("old"),
                },
            )
            .unwrap();
        assert_eq!(tree.get(&vp("old/n.md")), Some(EntryKind::Note));
        vault
            .apply_event(&mut tree, &VaultEvent::Removed(vp("old")))
            .unwrap();
        assert!(tree.is_empty());
        vault.apply_event(&mut tree, &VaultEvent::Rescan).unwrap();
        assert_eq!(tree.get(&vp("new/n.md")), Some(EntryKind::Note));
    }
}
