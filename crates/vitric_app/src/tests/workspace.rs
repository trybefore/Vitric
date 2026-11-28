use gpui::{Entity, TestAppContext, VisualTestContext};
use vitric_vault::EntryKind;

use super::*;
use crate::document::{AUTOSAVE_DELAY, DocumentState};
use crate::file_tree::FileTreeEvent;
use crate::state_files::{self, WorkspaceFile};
use crate::workspace::{ErrorKind, Tab, Workspace};

fn paths(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |w, cx| {
        w.tabs().iter().map(|t| t.path(cx).to_string()).collect()
    })
}

fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<usize> {
    workspace.read_with(cx, |w, _| w.active_tab())
}

fn open(workspace: &Entity<Workspace>, path: &str, cx: &mut VisualTestContext) {
    let path = vp(path);
    workspace.update_in(cx, |w, window, cx| w.open_note(path, window, cx));
    cx.run_until_parked();
}

/// Sends a file tree event, as a click or a menu item does.
fn tree_event(workspace: &Entity<Workspace>, event: FileTreeEvent, cx: &mut VisualTestContext) {
    let file_tree = workspace.read_with(cx, |w, _| w.file_tree().clone());
    file_tree.update(cx, |_, cx| cx.emit(event));
    cx.run_until_parked();
}

fn type_in_active(workspace: &Entity<Workspace>, text: &str, cx: &mut VisualTestContext) {
    let document = workspace.read_with(cx, |w, _| w.active_document().unwrap());
    cx.update(|window, cx| {
        let focus = document.read(cx).editor().focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_input(text);
}

#[gpui::test]
fn the_tree_shows_when_the_scan_is_complete(cx: &mut TestAppContext) {
    let (_dir, vault) = temp_vault(&[("a.md", b""), ("f/b.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    let tree = workspace.read_with(cx, |w, cx| w.file_tree().read(cx).tree().cloned());
    let tree = tree.unwrap();
    assert_eq!(tree.get(&vp("f/b.md")), Some(EntryKind::Note));
}

#[gpui::test]
fn opening_an_open_note_shows_its_existing_tab(cx: &mut TestAppContext) {
    let (_dir, vault) = temp_vault(&[("a.md", b"A"), ("b.md", b"B")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    tree_event(&workspace, FileTreeEvent::Open(vp("a.md")), cx);
    tree_event(&workspace, FileTreeEvent::Open(vp("b.md")), cx);
    assert_eq!(active(&workspace, cx), Some(1));
    tree_event(&workspace, FileTreeEvent::Open(vp("a.md")), cx);
    assert_eq!(paths(&workspace, cx), vec!["a.md", "b.md"]);
    assert_eq!(active(&workspace, cx), Some(0));
}

#[gpui::test]
fn files_that_are_not_utf8_text_open_an_error_tab(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("latin1.md", b"caf\xE9")]);
    let big = dir.write("big.md", b"");
    std::fs::File::options()
        .write(true)
        .open(big)
        .unwrap()
        .set_len(vitric_vault::MAX_NOTE_BYTES + 1)
        .unwrap();
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "latin1.md", cx);
    open(&workspace, "big.md", cx);
    workspace.read_with(cx, |w, _| {
        for tab in w.tabs() {
            let Tab::Error(error) = tab else {
                panic!("expected an error tab");
            };
            assert_eq!(error.kind, ErrorKind::NotText);
            assert_eq!(error.message, "Vitric can only open UTF-8 text");
        }
    });
    assert_eq!(paths(&workspace, cx), vec!["latin1.md", "big.md"]);
}

#[gpui::test]
fn a_missing_file_opens_an_error_tab_with_retry(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "later.md", cx);
    let kind = workspace.read_with(cx, |w, _| match &w.tabs()[0] {
        Tab::Error(error) => error.kind,
        Tab::Note(_) => panic!("expected an error tab"),
    });
    assert_eq!(kind, ErrorKind::Io);
    dir.write("later.md", b"now");
    workspace.update_in(cx, |w, window, cx| w.retry_tab(0, window, cx));
    cx.run_until_parked();
    let document = workspace.read_with(cx, |w, _| w.active_document()).unwrap();
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).text()),
        "now"
    );
    assert_eq!(paths(&workspace, cx), vec!["later.md"]);
}

#[gpui::test]
fn switching_tabs_saves_the_note_that_was_active(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b""), ("b.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "a.md", cx);
    open(&workspace, "b.md", cx);
    workspace.update_in(cx, |w, window, cx| w.activate_tab(0, window, cx));
    type_in_active(&workspace, "x", cx);
    workspace.update_in(cx, |w, window, cx| w.activate_tab(1, window, cx));
    cx.run_until_parked();
    assert_eq!(disk(&dir, "a.md"), b"x");
}

#[gpui::test]
fn focus_loss_saves_all_notes(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    // A test window is not active until a test activates it.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    open(&workspace, "a.md", cx);
    type_in_active(&workspace, "x", cx);
    cx.deactivate_window();
    cx.run_until_parked();
    assert_eq!(disk(&dir, "a.md"), b"x");
}

#[gpui::test]
fn closing_a_tab_saves_the_note_first(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "a.md", cx);
    type_in_active(&workspace, "x", cx);
    workspace.update_in(cx, |w, window, cx| w.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(disk(&dir, "a.md"), b"x");
    assert!(paths(&workspace, cx).is_empty());
}

#[gpui::test]
fn a_tab_with_a_failed_save_stays_open(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("sub/a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "sub/a.md", cx);
    type_in_active(&workspace, "x", cx);
    std::fs::remove_dir_all(dir.path().join("sub")).unwrap();
    workspace.update_in(cx, |w, window, cx| w.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(paths(&workspace, cx), vec!["sub/a.md"]);
    let document = workspace.read_with(cx, |w, _| w.active_document()).unwrap();
    assert_eq!(
        document.read_with(cx, |d, _| d.state()),
        DocumentState::Unsaved
    );
}

#[gpui::test]
fn a_new_note_opens_with_the_rename_field(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[]);
    let (workspace, cx) = open_workspace(cx, &vault);
    tree_event(&workspace, FileTreeEvent::NewNote(VaultPath::root()), cx);
    assert!(dir.path().join("Untitled.md").exists());
    assert_eq!(paths(&workspace, cx), vec!["Untitled.md"]);
    let renaming = workspace.read_with(cx, |w, cx| w.file_tree().read(cx).renaming().cloned());
    assert_eq!(renaming, Some(vp("Untitled.md")));

    cx.simulate_input("Ideas");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(dir.path().join("Ideas.md").exists());
    assert_eq!(paths(&workspace, cx), vec!["Ideas.md"]);
    let renaming = workspace.read_with(cx, |w, cx| w.file_tree().read(cx).renaming().cloned());
    assert_eq!(renaming, None);
}

#[gpui::test]
fn a_new_folder_is_created_in_the_vault(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("f/a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    tree_event(&workspace, FileTreeEvent::NewFolder(vp("f")), cx);
    assert!(dir.path().join("f/Untitled").is_dir());
    let kind = workspace.read_with(cx, |w, cx| {
        w.file_tree()
            .read(cx)
            .tree()
            .unwrap()
            .get(&vp("f/Untitled"))
    });
    assert_eq!(kind, Some(EntryKind::Folder));
}

#[gpui::test]
fn renaming_an_open_note_saves_it_and_the_tab_follows(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("f/a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "f/a.md", cx);
    type_in_active(&workspace, "typed", cx);
    tree_event(
        &workspace,
        FileTreeEvent::Rename {
            from: vp("f"),
            new_name: "g".into(),
        },
        cx,
    );
    assert_eq!(disk(&dir, "g/a.md"), b"typed");
    assert_eq!(paths(&workspace, cx), vec!["g/a.md"]);
    // Later saves go to the new path.
    type_in_active(&workspace, "!", cx);
    cx.executor().advance_clock(AUTOSAVE_DELAY);
    cx.run_until_parked();
    assert_eq!(disk(&dir, "g/a.md"), b"typed!");
    assert!(!dir.path().join("f").exists());
}

#[gpui::test]
fn a_bad_new_name_shows_an_inline_error_and_changes_nothing(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"a"), ("b.md", b"b")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    let file_tree = workspace.read_with(cx, |w, _| w.file_tree().clone());
    file_tree.update_in(cx, |t, window, cx| t.start_rename(vp("a.md"), window, cx));
    for bad in ["b.md", "a?.md", "CON.md"] {
        tree_event(
            &workspace,
            FileTreeEvent::Rename {
                from: vp("a.md"),
                new_name: bad.into(),
            },
            cx,
        );
        let error = file_tree.read_with(cx, |t, _| t.rename_error().map(str::to_owned));
        assert!(error.is_some(), "{bad} must show an error");
        assert_eq!(disk(&dir, "a.md"), b"a");
        assert_eq!(disk(&dir, "b.md"), b"b");
    }
}

#[gpui::test]
fn deleting_an_open_note_saves_it_moves_it_to_the_trash_and_closes_the_tab(
    cx: &mut TestAppContext,
) {
    let (dir, vault) = temp_vault(&[("a.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "a.md", cx);
    type_in_active(&workspace, "keep me", cx);
    tree_event(&workspace, FileTreeEvent::Delete(vp("a.md")), cx);
    assert_eq!(disk(&dir, ".trash/a.md"), b"keep me");
    assert!(!dir.path().join("a.md").exists());
    assert!(paths(&workspace, cx).is_empty());
    let kind = workspace.read_with(cx, |w, cx| {
        w.file_tree().read(cx).tree().unwrap().get(&vp("a.md"))
    });
    assert_eq!(kind, None);
}

#[gpui::test]
fn the_open_tabs_are_kept_in_workspace_json(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b""), ("b.md", b"")]);
    let (workspace, cx) = open_workspace(cx, &vault);
    open(&workspace, "a.md", cx);
    open(&workspace, "b.md", cx);
    let file: WorkspaceFile = state_files::load(&state_files::workspace_file_path(dir.path()));
    assert_eq!(file.tabs, vec!["a.md", "b.md"]);
    assert_eq!(file.active.as_deref(), Some("b.md"));
    drop(workspace);
}

#[gpui::test]
fn tabs_come_back_from_workspace_json_without_missing_files(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("a.md", b"A"), ("c.md", b"C")]);
    let file = WorkspaceFile {
        tabs: vec!["a.md".into(), "gone.md".into(), "c.md".into()],
        active: Some("a.md".into()),
    };
    state_files::save(&state_files::workspace_file_path(dir.path()), &file).unwrap();
    let (workspace, cx) = open_workspace(cx, &vault);
    assert_eq!(paths(&workspace, cx), vec!["a.md", "c.md"]);
    assert_eq!(active(&workspace, cx), Some(0));
}
