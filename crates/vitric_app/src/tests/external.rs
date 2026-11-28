//! Changes on disk made outside Vitric (spec section 6.2).

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use vitric_text::Selection;

use super::*;
use crate::document::{AUTOSAVE_DELAY, DocumentState};

fn state(document: &Entity<Document>, cx: &mut VisualTestContext) -> DocumentState {
    document.read_with(cx, |d, _| d.state())
}

fn text(document: &Entity<Document>, cx: &mut VisualTestContext) -> String {
    document.read_with(cx, |d, cx| d.editor().read(cx).text())
}

fn check_disk(document: &Entity<Document>, cx: &mut VisualTestContext) {
    document.update(cx, |d, cx| d.check_disk(cx));
    cx.run_until_parked();
}

fn advance(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

#[gpui::test]
fn a_clean_note_reloads_and_undo_restores_the_old_text(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"line one\nline two")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    document.update(cx, |d, cx| {
        d.editor()
            .update(cx, |e, cx| e.set_selection(Selection::cursor(17), cx))
    });
    dir.write("n.md", b"line one\nline 2\nline three");
    check_disk(&document, cx);
    assert_eq!(text(&document, cx), "line one\nline 2\nline three");
    assert_eq!(state(&document, cx), DocumentState::Clean);
    // The cursor keeps its line and column, clamped to the new line.
    let head = document.read_with(cx, |d, cx| d.editor().read(cx).selection().head);
    assert_eq!(head, 15);

    cx.dispatch_action(vitric_editor::Undo);
    assert_eq!(text(&document, cx), "line one\nline two");
}

#[gpui::test]
fn the_own_write_of_vitric_is_ignored(cx: &mut TestAppContext) {
    let (_dir, vault) = temp_vault(&[("n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("a");
    advance(cx, AUTOSAVE_DELAY);
    let version = document.read_with(cx, |d, cx| d.editor().read(cx).buffer().version());
    check_disk(&document, cx);
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).buffer().version()),
        version
    );
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn a_check_during_a_save_waits_for_the_save(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("mine");
    document.update(cx, |d, cx| {
        d.save(cx);
        d.check_disk(cx);
    });
    cx.run_until_parked();
    assert_eq!(state(&document, cx), DocumentState::Clean);
    assert_eq!(disk(&dir, "n.md"), b"mine");
}

#[gpui::test]
fn a_dirty_note_gets_a_conflict_and_autosave_stops(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"base")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("mine ");
    dir.write("n.md", b"theirs");
    check_disk(&document, cx);
    assert_eq!(state(&document, cx), DocumentState::Conflict);
    cx.simulate_input("more ");
    advance(cx, AUTOSAVE_DELAY * 3);
    assert_eq!(disk(&dir, "n.md"), b"theirs");
    assert_eq!(text(&document, cx), "mine more base");
}

#[gpui::test]
fn keep_mine_writes_the_editor_text(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"base")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("mine ");
    dir.write("n.md", b"theirs");
    check_disk(&document, cx);
    document.update(cx, |d, cx| d.keep_mine(cx));
    cx.run_until_parked();
    assert_eq!(disk(&dir, "n.md"), b"mine base");
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn load_theirs_reloads_and_undo_brings_mine_back(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"base")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("mine ");
    dir.write("n.md", b"theirs");
    check_disk(&document, cx);
    document.update(cx, |d, cx| d.load_theirs(cx));
    cx.run_until_parked();
    assert_eq!(text(&document, cx), "theirs");
    assert_eq!(state(&document, cx), DocumentState::Clean);
    assert_eq!(disk(&dir, "n.md"), b"theirs");
    cx.dispatch_action(vitric_editor::Undo);
    assert_eq!(text(&document, cx), "mine base");
}

#[gpui::test]
fn a_deleted_file_stops_autosave_until_save_again(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"text")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    check_disk(&document, cx);
    assert_eq!(state(&document, cx), DocumentState::Deleted);
    cx.simulate_input("x");
    advance(cx, AUTOSAVE_DELAY * 3);
    assert!(!dir.path().join("n.md").exists());

    document.update(cx, |d, cx| d.save_again(cx));
    cx.run_until_parked();
    assert_eq!(disk(&dir, "n.md"), b"xtext");
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn close_on_a_deleted_note_asks_the_workspace_to_close_the_tab(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"text")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    let closes = std::rc::Rc::new(std::cell::RefCell::new(0));
    let counter = closes.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &document,
            move |_, event: &crate::document::DocumentEvent, _| {
                if *event == crate::document::DocumentEvent::CloseRequested {
                    *counter.borrow_mut() += 1;
                }
            },
        )
        .detach();
    });
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    check_disk(&document, cx);
    document.update(cx, |d, cx| d.close_deleted(cx));
    assert_eq!(*closes.borrow(), 1);
}

mod workspace_events {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use vitric_vault::{EntryKind, VaultEvent};

    use super::super::*;
    use crate::document::DocumentState;
    use crate::workspace::Workspace;

    fn open(workspace: &Entity<Workspace>, path: &str, cx: &mut VisualTestContext) {
        let path = vp(path);
        workspace.update_in(cx, |w, window, cx| w.open_note(path, window, cx));
        cx.run_until_parked();
    }

    fn event(workspace: &Entity<Workspace>, event: VaultEvent, cx: &mut VisualTestContext) {
        workspace.update_in(cx, |w, window, cx| w.on_vault_event(event, window, cx));
        cx.run_until_parked();
    }

    fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<Document> {
        workspace.read_with(cx, |w, _| w.active_document().unwrap())
    }

    fn kind(
        workspace: &Entity<Workspace>,
        path: &str,
        cx: &mut VisualTestContext,
    ) -> Option<EntryKind> {
        let path = vp(path);
        workspace.read_with(cx, |w, cx| {
            w.file_tree().read(cx).tree().unwrap().get(&path)
        })
    }

    fn tab_paths(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
        workspace.read_with(cx, |w, cx| {
            w.tabs().iter().map(|t| t.path(cx).to_string()).collect()
        })
    }

    #[gpui::test]
    fn a_modified_event_reloads_an_open_clean_note(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[("n.md", b"old")]);
        let (workspace, cx) = open_workspace(cx, &vault);
        open(&workspace, "n.md", cx);
        dir.write("n.md", b"new");
        event(&workspace, VaultEvent::Modified(vp("n.md")), cx);
        let document = active(&workspace, cx);
        assert_eq!(
            document.read_with(cx, |d, cx| d.editor().read(cx).text()),
            "new"
        );
    }

    #[gpui::test]
    fn created_and_removed_events_update_the_tree(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[]);
        let (workspace, cx) = open_workspace(cx, &vault);
        dir.write("f/new.md", b"");
        event(&workspace, VaultEvent::Created(vp("f/new.md")), cx);
        assert_eq!(kind(&workspace, "f/new.md", cx), Some(EntryKind::Note));
        std::fs::remove_dir_all(dir.path().join("f")).unwrap();
        event(&workspace, VaultEvent::Removed(vp("f")), cx);
        assert_eq!(kind(&workspace, "f", cx), None);
    }

    #[gpui::test]
    fn a_removed_event_marks_the_open_note_deleted(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[("f/n.md", b"text")]);
        let (workspace, cx) = open_workspace(cx, &vault);
        open(&workspace, "f/n.md", cx);
        std::fs::remove_dir_all(dir.path().join("f")).unwrap();
        event(&workspace, VaultEvent::Removed(vp("f")), cx);
        let document = active(&workspace, cx);
        assert_eq!(
            document.read_with(cx, |d, _| d.state()),
            DocumentState::Deleted
        );
        // *[Close]* on the banner closes the tab without a save.
        document.update(cx, |d, cx| d.close_deleted(cx));
        cx.run_until_parked();
        assert!(tab_paths(&workspace, cx).is_empty());
        assert!(!dir.path().join("f").exists());
    }

    #[gpui::test]
    fn a_renamed_event_moves_the_tab(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[("a/n.md", b"")]);
        let (workspace, cx) = open_workspace(cx, &vault);
        open(&workspace, "a/n.md", cx);
        std::fs::rename(dir.path().join("a"), dir.path().join("b")).unwrap();
        event(
            &workspace,
            VaultEvent::Renamed {
                from: vp("a"),
                to: vp("b"),
            },
            cx,
        );
        assert_eq!(tab_paths(&workspace, cx), vec!["b/n.md"]);
        assert_eq!(kind(&workspace, "b/n.md", cx), Some(EntryKind::Note));
        let document = active(&workspace, cx);
        assert_eq!(
            document.read_with(cx, |d, _| d.state()),
            DocumentState::Clean
        );
    }

    #[gpui::test]
    fn a_rescan_rebuilds_the_tree_and_checks_the_open_notes(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[("n.md", b"old")]);
        let (workspace, cx) = open_workspace(cx, &vault);
        open(&workspace, "n.md", cx);
        dir.write("n.md", b"new");
        dir.write("other.md", b"");
        event(&workspace, VaultEvent::Rescan, cx);
        assert_eq!(kind(&workspace, "other.md", cx), Some(EntryKind::Note));
        let document = active(&workspace, cx);
        assert_eq!(
            document.read_with(cx, |d, cx| d.editor().read(cx).text()),
            "new"
        );
    }

    #[gpui::test]
    fn closing_a_tab_with_a_conflict_asks_first(cx: &mut TestAppContext) {
        let (dir, vault) = temp_vault(&[("n.md", b"base")]);
        let (workspace, cx) = open_workspace(cx, &vault);
        open(&workspace, "n.md", cx);
        let document = active(&workspace, cx);
        cx.update(|window, cx| {
            let focus = document.read(cx).editor().focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input("mine ");
        dir.write("n.md", b"theirs");
        event(&workspace, VaultEvent::Modified(vp("n.md")), cx);
        assert_eq!(
            document.read_with(cx, |d, _| d.state()),
            DocumentState::Conflict
        );

        workspace.update_in(cx, |w, window, cx| w.close_tab(0, window, cx));
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(tab_paths(&workspace, cx), vec!["n.md"]);

        workspace.update_in(cx, |w, window, cx| w.close_tab(0, window, cx));
        cx.run_until_parked();
        cx.simulate_prompt_answer("Close without my changes");
        cx.run_until_parked();
        assert!(tab_paths(&workspace, cx).is_empty());
        assert_eq!(disk(&dir, "n.md"), b"theirs");
    }
}
