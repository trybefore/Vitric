use std::collections::BTreeMap;
use std::path::Path;

use crate::error::VaultError;
use crate::path::VaultPath;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Folder,
    /// A `.md` file.
    Note,
    /// Any other file. The file tree shows it in grey and opens it in the default OS app.
    Other,
}

impl EntryKind {
    pub(crate) fn of_file(path: &VaultPath) -> Self {
        if path.is_markdown() {
            EntryKind::Note
        } else {
            EntryKind::Other
        }
    }
}

/// The folders and files in a vault, without hidden paths.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    entries: BTreeMap<VaultPath, EntryKind>,
}

impl Tree {
    /// Reads all folders and files under `root`. It skips hidden names, symbolic links and
    /// names that are not valid UTF-8.
    pub fn scan(root: &Path) -> Result<Tree, VaultError> {
        let mut tree = Tree::default();
        let mut folders = vec![VaultPath::root()];
        while let Some(folder) = folders.pop() {
            let absolute = folder.to_fs_path(root);
            for entry in std::fs::read_dir(&absolute).map_err(VaultError::io(&absolute))? {
                let entry = entry.map_err(VaultError::io(&absolute))?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let Ok(path) = folder.join(&name) else {
                    continue;
                };
                let file_type = entry.file_type().map_err(VaultError::io(entry.path()))?;
                if file_type.is_dir() {
                    tree.entries.insert(path.clone(), EntryKind::Folder);
                    folders.push(path);
                } else if file_type.is_file() {
                    let kind = EntryKind::of_file(&path);
                    tree.entries.insert(path, kind);
                }
            }
        }
        Ok(tree)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, path: &VaultPath) -> Option<EntryKind> {
        self.entries.get(path).copied()
    }

    /// Adds or replaces one entry. It also adds missing parent folders.
    /// It does nothing for hidden paths and for the root.
    pub fn insert(&mut self, path: VaultPath, kind: EntryKind) {
        if path.is_root() || path.is_hidden() {
            return;
        }
        let mut parent = path.parent();
        while let Some(folder) = parent.filter(|p| !p.is_root()) {
            parent = folder.parent();
            self.entries.entry(folder).or_insert(EntryKind::Folder);
        }
        self.entries.insert(path, kind);
    }

    /// Removes the entry and, for a folder, everything inside it.
    pub fn remove(&mut self, path: &VaultPath) {
        self.entries.retain(|p, _| !p.starts_with(path));
    }

    /// Moves the entry and everything inside it from `from` to `to`.
    pub fn rename(&mut self, from: &VaultPath, to: &VaultPath) {
        let moved: Vec<(VaultPath, EntryKind)> = self
            .entries
            .iter()
            .filter(|(p, _)| p.starts_with(from))
            .map(|(p, k)| (p.clone(), *k))
            .collect();
        self.remove(from);
        for (path, kind) in moved {
            let rest = &path.as_str()[from.as_str().len()..];
            if let Ok(new_path) = VaultPath::new(&format!("{}{rest}", to.as_str())) {
                self.insert(new_path, kind);
            }
        }
    }

    /// The direct children of `folder`: folders first, then files, each group sorted by
    /// name without letter case.
    pub fn children(&self, folder: &VaultPath) -> Vec<(VaultPath, EntryKind)> {
        let mut children: Vec<(VaultPath, EntryKind)> = self
            .entries
            .iter()
            .filter(|(p, _)| p.parent().as_ref() == Some(folder))
            .map(|(p, k)| (p.clone(), *k))
            .collect();
        children
            .sort_by_cached_key(|(p, k)| (*k != EntryKind::Folder, p.file_name().to_lowercase()));
        children
    }

    /// All notes, in path order.
    pub fn notes(&self) -> impl Iterator<Item = &VaultPath> {
        self.entries
            .iter()
            .filter(|(_, k)| **k == EntryKind::Note)
            .map(|(p, _)| p)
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
    fn scan_finds_folders_notes_and_other_files_and_skips_hidden_names() {
        let dir = TempDir::new();
        dir.write("Inbox/idea.md", b"");
        dir.write("Inbox/photo.png", b"");
        dir.write("readme.MD", b"");
        dir.write(".obsidian/app.json", b"");
        dir.write(".trash/old.md", b"");
        dir.write("Inbox/.hidden.md", b"");
        std::fs::create_dir(dir.path().join("Empty")).unwrap();

        let tree = Tree::scan(dir.path()).unwrap();
        assert_eq!(tree.len(), 5);
        assert_eq!(tree.get(&vp("Inbox")), Some(EntryKind::Folder));
        assert_eq!(tree.get(&vp("Inbox/idea.md")), Some(EntryKind::Note));
        assert_eq!(tree.get(&vp("Inbox/photo.png")), Some(EntryKind::Other));
        assert_eq!(tree.get(&vp("readme.MD")), Some(EntryKind::Note));
        assert_eq!(tree.get(&vp("Empty")), Some(EntryKind::Folder));
    }

    #[test]
    fn children_sort_folders_first_then_by_name() {
        let mut tree = Tree::default();
        tree.insert(vp("b.md"), EntryKind::Note);
        tree.insert(vp("A.md"), EntryKind::Note);
        tree.insert(vp("z/inner.md"), EntryKind::Note);
        tree.insert(vp("c.png"), EntryKind::Other);
        let names: Vec<_> = tree
            .children(&VaultPath::root())
            .into_iter()
            .map(|(p, _)| p.to_string())
            .collect();
        assert_eq!(names, vec!["z", "A.md", "b.md", "c.png"]);
        assert_eq!(tree.children(&vp("z")).len(), 1);
    }

    #[test]
    fn insert_adds_parents_and_ignores_hidden_paths() {
        let mut tree = Tree::default();
        tree.insert(vp("a/b/c.md"), EntryKind::Note);
        tree.insert(vp(".trash/x.md"), EntryKind::Note);
        assert_eq!(tree.get(&vp("a")), Some(EntryKind::Folder));
        assert_eq!(tree.get(&vp("a/b")), Some(EntryKind::Folder));
        assert_eq!(tree.len(), 3);
    }

    #[test]
    fn remove_and_rename_move_whole_folders() {
        let mut tree = Tree::default();
        tree.insert(vp("a/x.md"), EntryKind::Note);
        tree.insert(vp("a/y/z.md"), EntryKind::Note);
        tree.insert(vp("ab.md"), EntryKind::Note);

        tree.rename(&vp("a"), &vp("b"));
        assert_eq!(tree.get(&vp("b/y/z.md")), Some(EntryKind::Note));
        assert_eq!(tree.get(&vp("a/x.md")), None);
        assert_eq!(tree.get(&vp("ab.md")), Some(EntryKind::Note));

        tree.remove(&vp("b"));
        assert_eq!(
            tree.notes().map(|p| p.to_string()).collect::<Vec<_>>(),
            vec!["ab.md"]
        );
    }
}
