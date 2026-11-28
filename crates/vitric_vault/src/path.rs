use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::error::VaultError;

/// A path inside a vault, relative to the vault root, with `/` between components.
///
/// The empty path is the vault root. A `VaultPath` never contains `.` or `..` components,
/// so it cannot point outside the vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VaultPath(String);

impl VaultPath {
    pub fn root() -> Self {
        Self(String::new())
    }

    /// Parses `a/b/c.md`. Rejects absolute paths, empty components, `.`, `..` and `\`.
    /// Use it for paths that Vitric stored. Names that the user types also need `validate_name`.
    pub fn new(path: &str) -> Result<Self, VaultError> {
        if path.is_empty() {
            return Ok(Self::root());
        }
        let valid = path
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains('\\'));
        // A first component like `C:` is a Windows drive, so the path is absolute.
        let drive = path.split('/').next().is_some_and(|c| c.ends_with(':'));
        if !valid || drive {
            return Err(VaultError::InvalidPath(path.to_owned()));
        }
        Ok(Self(path.to_owned()))
    }

    /// The vault path of `absolute`, when it is inside `root`. Returns `None` for paths
    /// outside the root, for the root itself, and for names that are not valid UTF-8.
    pub fn from_fs_path(root: &Path, absolute: &Path) -> Option<Self> {
        let relative = absolute.strip_prefix(root).ok()?;
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(name) => parts.push(name.to_str()?),
                _ => return None,
            }
        }
        if parts.is_empty() {
            return None;
        }
        Some(Self(parts.join("/")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// The child `name` of this path. `name` must be one component.
    pub fn join(&self, name: &str) -> Result<Self, VaultError> {
        if name.is_empty() || name.contains('/') {
            return Err(VaultError::InvalidPath(name.to_owned()));
        }
        if self.is_root() {
            Self::new(name)
        } else {
            Self::new(&format!("{}/{name}", self.0))
        }
    }

    /// The parent path. The root has no parent.
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        Some(match self.0.rsplit_once('/') {
            Some((parent, _)) => Self(parent.to_owned()),
            None => Self::root(),
        })
    }

    /// The last component. The root gives `""`.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or("")
    }

    /// The same parent, with a different last component.
    pub fn with_file_name(&self, name: &str) -> Result<Self, VaultError> {
        self.parent().unwrap_or_default().join(name)
    }

    /// True when this path is `ancestor` or is inside it.
    pub fn starts_with(&self, ancestor: &VaultPath) -> bool {
        ancestor.is_root()
            || self.0 == ancestor.0
            || self
                .0
                .strip_prefix(&ancestor.0)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    /// True when a component starts with `.`. Vitric hides these paths, for example
    /// `.vitric/`, `.trash/`, `.git/`, `.obsidian/` and its own temp files.
    pub fn is_hidden(&self) -> bool {
        self.0.split('/').any(|c| c.starts_with('.'))
    }

    /// True for a `.md` file name, in any letter case.
    pub fn is_markdown(&self) -> bool {
        let name = self.file_name();
        name.len() > 3 && name[name.len() - 3..].eq_ignore_ascii_case(".md")
    }

    /// The absolute file-system path under `root`.
    pub fn to_fs_path(&self, root: &Path) -> PathBuf {
        let mut path = root.to_path_buf();
        if !self.is_root() {
            path.extend(self.0.split('/'));
        }
        path
    }
}

impl fmt::Display for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Checks a name that the user typed for a new or renamed note or folder.
///
/// The rules are the Windows rules on all platforms, so a vault stays usable on Windows.
/// Names that start with `.` are refused, because the file tree hides them.
pub fn validate_name(name: &str) -> Result<(), VaultError> {
    if name.is_empty() {
        return Err(VaultError::InvalidName("the name is empty"));
    }
    if name.starts_with('.') {
        return Err(VaultError::InvalidName("the name cannot start with a dot"));
    }
    if name.ends_with(['.', ' ']) {
        return Err(VaultError::InvalidName(
            "the name cannot end with a dot or a space",
        ));
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c < ' ')
    {
        return Err(VaultError::InvalidName(
            "the name cannot contain < > : \" / \\ | ? * or control characters",
        ));
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        return Err(VaultError::InvalidName("the name is reserved on Windows"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    #[test]
    fn new_rejects_paths_that_leave_the_vault() {
        for bad in ["/a", "a//b", "a/", "../a", "a/./b", "a\\b", "C:/notes"] {
            assert!(VaultPath::new(bad).is_err(), "{bad} must be refused");
        }
        assert!(VaultPath::new("").unwrap().is_root());
        assert_eq!(vp("a/b c/d.md").as_str(), "a/b c/d.md");
    }

    #[test]
    fn parent_file_name_and_join() {
        let p = vp("a/b/note.md");
        assert_eq!(p.parent(), Some(vp("a/b")));
        assert_eq!(vp("note.md").parent(), Some(VaultPath::root()));
        assert_eq!(VaultPath::root().parent(), None);
        assert_eq!(p.file_name(), "note.md");
        assert_eq!(VaultPath::root().join("x").unwrap(), vp("x"));
        assert_eq!(vp("a").join("x").unwrap(), vp("a/x"));
        assert!(vp("a").join("x/y").is_err());
        assert_eq!(p.with_file_name("other.md").unwrap(), vp("a/b/other.md"));
    }

    #[test]
    fn starts_with_matches_whole_components() {
        assert!(vp("a/b").starts_with(&vp("a")));
        assert!(vp("a").starts_with(&vp("a")));
        assert!(vp("a").starts_with(&VaultPath::root()));
        assert!(!vp("ab").starts_with(&vp("a")));
    }

    #[test]
    fn hidden_and_markdown() {
        assert!(vp(".trash/a.md").is_hidden());
        assert!(vp("a/.git").is_hidden());
        assert!(!vp("a/b.md").is_hidden());
        assert!(vp("a/B.MD").is_markdown());
        assert!(!vp("a/b.md.png").is_markdown());
        assert!(!vp(".md").is_markdown());
    }

    #[test]
    fn fs_path_round_trip() {
        let root = Path::new("/vault");
        let p = vp("a/b.md");
        let fs = p.to_fs_path(root);
        assert_eq!(fs, Path::new("/vault").join("a").join("b.md"));
        assert_eq!(VaultPath::from_fs_path(root, &fs), Some(p));
        assert_eq!(
            VaultPath::from_fs_path(root, Path::new("/other/a.md")),
            None
        );
        assert_eq!(VaultPath::from_fs_path(root, root), None);
    }

    #[test]
    fn validate_name_uses_the_windows_rules() {
        for good in ["Note.md", "my note", "CONSOLE.md", "a.b.c", "Ünïcødé 👍.md"] {
            assert!(validate_name(good).is_ok(), "{good} must be accepted");
        }
        for bad in [
            "",
            ".hidden",
            "trailing.",
            "trailing ",
            "a:b",
            "a?b",
            "a*b",
            "a|b",
            "a\"b",
            "a<b",
            "a>b",
            "a/b",
            "a\\b",
            "tab\there",
            "CON",
            "con.md",
            "Lpt1.txt",
            "NUL .md",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} must be refused");
        }
    }
}
