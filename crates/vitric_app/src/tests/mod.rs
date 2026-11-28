//! GPUI tests for the app. They run without a display on GPUI's test platform, on real
//! temp folders, with GPUI's fake clock.

mod document;
mod external;
mod file_tree;
mod quit;
mod recovery;
mod root;
mod workspace;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use vitric_vault::testutil::TempDir;
use vitric_vault::{RecoveryStore, Vault, VaultPath};

use crate::document::Document;
use crate::workspace::Workspace;

pub(crate) fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).unwrap()
}

/// A vault in a temp folder. Writes fail at once, with no retries.
pub(crate) fn temp_vault(files: &[(&str, &[u8])]) -> (TempDir, Vault) {
    let dir = TempDir::new();
    for (path, bytes) in files {
        dir.write(path, bytes);
    }
    let vault = Vault::open(dir.path()).unwrap().with_write_retries(&[]);
    (dir, vault)
}

/// Opens `path` from `vault` in a document, in a window, with the editor focused.
pub(crate) fn open_document<'a>(
    cx: &'a mut TestAppContext,
    vault: &Vault,
    path: &str,
) -> (Entity<Document>, &'a mut VisualTestContext) {
    open_document_with(cx, vault, path, None)
}

/// `open_document`, with a recovery store.
pub(crate) fn open_document_with<'a>(
    cx: &'a mut TestAppContext,
    vault: &Vault,
    path: &str,
    recovery: Option<RecoveryStore>,
) -> (Entity<Document>, &'a mut VisualTestContext) {
    cx.update(crate::init);
    let path = vp(path);
    let note = vault.read_note(&path).unwrap();
    let vault = vault.clone();
    let (document, cx) = cx.add_window_view(|_, cx| Document::new(path, note, vault, recovery, cx));
    cx.update(|window, cx| {
        let focus = document.read(cx).editor().focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    (document, cx)
}

pub(crate) fn disk(dir: &TempDir, path: &str) -> Vec<u8> {
    std::fs::read(dir.path().join(path)).unwrap()
}

/// A workspace for `vault` in a window, after the scan and the tab restore.
pub(crate) fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    vault: &Vault,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    open_workspace_with(cx, vault, None)
}

/// `open_workspace`, with a recovery store.
pub(crate) fn open_workspace_with<'a>(
    cx: &'a mut TestAppContext,
    vault: &Vault,
    recovery: Option<RecoveryStore>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(crate::init);
    let vault = vault.clone();
    let (workspace, cx) =
        cx.add_window_view(|window, cx| Workspace::new(vault, recovery, window, cx));
    cx.run_until_parked();
    (workspace, cx)
}
