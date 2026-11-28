//! `config.json` in the OS config folder, and `.vitric/workspace.json` in the vault.
//!
//! These files never contain note text. When one is missing or damaged, Vitric writes a
//! log entry and uses the defaults (spec section 7.5).

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use vitric_vault::VaultPath;

/// The app config, in `config.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// The vault that Vitric opens on the next launch.
    pub last_vault: Option<PathBuf>,
}

/// The open tabs of one vault, in `.vitric/workspace.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceFile {
    /// The vault paths of the open notes, in tab order.
    pub tabs: Vec<String>,
    /// The vault path of the active tab.
    pub active: Option<String>,
}

impl WorkspaceFile {
    pub fn new(tabs: &[VaultPath], active: Option<&VaultPath>) -> Self {
        Self {
            tabs: tabs.iter().map(VaultPath::to_string).collect(),
            active: active.map(VaultPath::to_string),
        }
    }

    /// The tab paths, without the entries that are not valid vault paths.
    pub fn tab_paths(&self) -> Vec<VaultPath> {
        self.tabs.iter().filter_map(|p| parse(p)).collect()
    }

    pub fn active_path(&self) -> Option<VaultPath> {
        self.active.as_deref().and_then(parse)
    }
}

/// `<vault>/.vitric/workspace.json`.
pub fn workspace_file_path(vault_root: &Path) -> PathBuf {
    vault_root.join(".vitric").join("workspace.json")
}

/// Reads a state file. A missing file gives the defaults. A damaged file gives the
/// defaults and a log entry.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log::warn!(
                "cannot read {}: {e}. Vitric uses the defaults.",
                path.display()
            );
            return T::default();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        log::warn!(
            "{} is damaged: {e}. Vitric uses the defaults.",
            path.display()
        );
        T::default()
    })
}

/// Writes a state file atomically, and creates its folder.
pub fn save<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
    }
    let json = serde_json::to_vec_pretty(value)?;
    vitric_vault::write_atomic(path, &json)
        .with_context(|| format!("cannot write {}", path.display()))
}

/// A stored vault path that is not empty and stays inside the vault.
fn parse(path: &str) -> Option<VaultPath> {
    VaultPath::new(path).ok().filter(|p| !p.is_root())
}

#[cfg(test)]
mod tests {
    use vitric_vault::testutil::TempDir;

    use super::*;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    #[test]
    fn save_then_load_round_trips_and_creates_the_folder() {
        let dir = TempDir::new();
        let path = workspace_file_path(dir.path());
        let file = WorkspaceFile::new(&[vp("a.md"), vp("b/c.md")], Some(&vp("b/c.md")));
        save(&path, &file).unwrap();
        assert_eq!(load::<WorkspaceFile>(&path), file);
        assert_eq!(file.tab_paths(), vec![vp("a.md"), vp("b/c.md")]);
        assert_eq!(file.active_path(), Some(vp("b/c.md")));
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = TempDir::new();
        let config: AppConfig = load(&dir.path().join("config.json"));
        assert_eq!(config, AppConfig::default());
    }

    #[test]
    fn a_damaged_file_gives_the_defaults() {
        let dir = TempDir::new();
        let path = dir.write("config.json", b"{\"last_vault\": 12");
        assert_eq!(load::<AppConfig>(&path), AppConfig::default());
        let path = dir.write("other.json", b"[1, 2]");
        assert_eq!(load::<AppConfig>(&path), AppConfig::default());
    }

    #[test]
    fn unknown_fields_and_missing_fields_are_permitted() {
        let dir = TempDir::new();
        let path = dir.write("w.json", br#"{"tabs": ["a.md"], "future": true}"#);
        let file: WorkspaceFile = load(&path);
        assert_eq!(file.tab_paths(), vec![vp("a.md")]);
        assert_eq!(file.active_path(), None);
    }

    #[test]
    fn invalid_tab_paths_are_skipped() {
        let file = WorkspaceFile {
            tabs: vec!["../outside.md".into(), "ok.md".into(), "/abs.md".into()],
            active: Some("../outside.md".into()),
        };
        assert_eq!(file.tab_paths(), vec![vp("ok.md")]);
        assert_eq!(file.active_path(), None);
    }
}
