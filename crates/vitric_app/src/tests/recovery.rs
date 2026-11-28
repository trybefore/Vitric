//! Recovery copies and the missing vault (spec sections 6.3 and 7.3).

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use vitric_vault::RecoveryStore;

use super::*;
use crate::document::{AUTOSAVE_DELAY, DocumentState, RETRY_DELAY};
use crate::workspace::{VAULT_POLL_DELAY, Workspace};

fn advance(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

fn store(app_dir: &TempDir, vault: &Vault) -> RecoveryStore {
    RecoveryStore::new(app_dir.path(), vault.root())
}

fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<Document> {
    workspace.read_with(cx, |w, _| w.active_document().unwrap())
}

#[gpui::test]
fn three_failed_saves_write_a_recovery_copy_and_a_good_save_deletes_it(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("sub/n.md", b"base")]);
    let app_dir = TempDir::new();
    let store = store(&app_dir, &vault);
    let (document, cx) = open_document_with(cx, &vault, "sub/n.md", Some(store.clone()));
    std::fs::remove_dir_all(dir.path().join("sub")).unwrap();
    cx.simulate_input("unsaved ");
    advance(cx, AUTOSAVE_DELAY);
    advance(cx, RETRY_DELAY);
    assert!(store.list().unwrap().is_empty());
    advance(cx, RETRY_DELAY);
    let entries = store.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, vp("sub/n.md"));
    assert_eq!(entries[0].bytes, b"unsaved base");
    assert_eq!(entries[0].base_hash, vitric_vault::content_hash(b"base"));

    std::fs::create_dir(dir.path().join("sub")).unwrap();
    advance(cx, RETRY_DELAY);
    assert_eq!(disk(&dir, "sub/n.md"), b"unsaved base");
    assert_eq!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Clean
    );
    assert!(store.list().unwrap().is_empty());
}

#[gpui::test]
fn a_missing_vault_writes_the_recovery_copy_at_the_first_failure(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let app_dir = TempDir::new();
    let store = store(&app_dir, &vault);
    let (_document, cx) = open_document_with(cx, &vault, "n.md", Some(store.clone()));
    std::fs::remove_dir_all(dir.path()).unwrap();
    cx.simulate_input("x");
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(store.list().unwrap().len(), 1);
}

#[gpui::test]
fn the_missing_vault_banner_shows_until_the_folder_is_back(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let app_dir = TempDir::new();
    let (workspace, cx) = open_workspace_with(cx, &vault, Some(store(&app_dir, &vault)));
    let path = vp("n.md");
    workspace.update_in(cx, |w, window, cx| w.open_note(path, window, cx));
    cx.run_until_parked();
    let document = active(&workspace, cx);
    cx.update(|window, cx| {
        let focus = document.read(cx).editor().focus_handle(cx);
        window.focus(&focus, cx);
    });
    std::fs::remove_dir_all(dir.path()).unwrap();
    cx.simulate_input("kept");
    advance(cx, AUTOSAVE_DELAY);
    assert!(workspace.read_with(cx, |w, _| w.vault_missing()));
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).text()),
        "kept"
    );

    std::fs::create_dir_all(dir.path()).unwrap();
    advance(cx, VAULT_POLL_DELAY);
    assert!(!workspace.read_with(cx, |w, _| w.vault_missing()));
    assert_eq!(disk(&dir, "n.md"), b"kept");
    assert_eq!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Clean
    );
}

#[gpui::test]
fn recovered_notes_show_at_launch_and_restore_opens_them_dirty(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"base"), ("b.md", b"b")]);
    let app_dir = TempDir::new();
    let store = store(&app_dir, &vault);
    store
        .save(
            &vp("a.md"),
            b"recovered text",
            vitric_vault::content_hash(b"base"),
        )
        .unwrap();
    store
        .save(&vp("b.md"), b"old", vitric_vault::content_hash(b"b"))
        .unwrap();
    let (workspace, cx) = open_workspace_with(cx, &vault, Some(store.clone()));
    let recovered: Vec<String> = workspace.read_with(cx, |w, _| {
        w.recovered().iter().map(|e| e.path.to_string()).collect()
    });
    assert_eq!(recovered, vec!["a.md", "b.md"]);

    workspace.update_in(cx, |w, window, cx| w.restore_recovered(0, window, cx));
    cx.run_until_parked();
    let document = active(&workspace, cx);
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).text()),
        "recovered text"
    );
    assert_eq!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Dirty
    );
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(disk(&dir, "a.md"), b"recovered text");

    workspace.update_in(cx, |w, window, cx| w.discard_recovered(0, window, cx));
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.recovered().is_empty()));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(disk(&dir, "b.md"), b"b");
}

#[gpui::test]
fn restore_gives_a_conflict_when_the_disk_changed_after_the_copy(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"changed later")]);
    let app_dir = TempDir::new();
    let store = store(&app_dir, &vault);
    store
        .save(&vp("a.md"), b"mine", vitric_vault::content_hash(b"base"))
        .unwrap();
    let (workspace, cx) = open_workspace_with(cx, &vault, Some(store));
    workspace.update_in(cx, |w, window, cx| w.restore_recovered(0, window, cx));
    cx.run_until_parked();
    let document = active(&workspace, cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Conflict
    );
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).text()),
        "mine"
    );
    advance(cx, AUTOSAVE_DELAY * 2);
    assert_eq!(disk(&dir, "a.md"), b"changed later");
}

#[gpui::test]
fn watcher_events_from_a_removed_vault_do_not_mark_notes_deleted(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let app_dir = TempDir::new();
    let store = store(&app_dir, &vault);
    let (workspace, cx) = open_workspace_with(cx, &vault, Some(store.clone()));
    let path = vp("n.md");
    workspace.update_in(cx, |w, window, cx| w.open_note(path, window, cx));
    cx.run_until_parked();
    let document = active(&workspace, cx);
    cx.update(|window, cx| {
        let focus = document.read(cx).editor().focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_input("typed");
    // A removed USB drive: the folder is gone, and the watcher reports the files as
    // removed, or asks for a rescan.
    std::fs::remove_dir_all(dir.path()).unwrap();
    for event in [
        vitric_vault::VaultEvent::Removed(vp("n.md")),
        vitric_vault::VaultEvent::Rescan,
    ] {
        workspace.update_in(cx, |w, window, cx| w.on_vault_event(event, window, cx));
        cx.run_until_parked();
    }
    assert_ne!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Deleted
    );
    assert!(workspace.read_with(cx, |w, _| w.vault_missing()));
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(store.list().unwrap().len(), 1);
}
