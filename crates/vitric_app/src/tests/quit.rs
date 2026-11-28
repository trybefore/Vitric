//! Quit handling (spec sections 6.1 and 7.2).

use gpui::{Entity, TestAppContext, VisualTestContext};
use vitric_vault::RecoveryStore;

use super::*;
use crate::dirs::AppDirs;
use crate::root::{QUIT_SAVE_TIMEOUT, Root};
use crate::state_files::{self, WorkspaceFile};

struct App<'a> {
    root: Entity<Root>,
    cx: &'a mut VisualTestContext,
    dirs: AppDirs,
}

fn open_app<'a>(
    cx: &'a mut TestAppContext,
    vault: &Vault,
    app_dir: &TempDir,
    note: &str,
) -> App<'a> {
    cx.update(crate::init);
    let dirs = AppDirs {
        config: app_dir.path().join("config"),
        data: app_dir.path().join("data"),
    };
    let root_dirs = dirs.clone();
    let vault_root = vault.root().to_owned();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        Root::new(Some(root_dirs), Some(vault_root), false, window, cx)
    });
    cx.run_until_parked();
    let workspace = root.read_with(cx, |r, _| r.workspace().unwrap().clone());
    // Tests use no write retries, so a failed save fails at once.
    workspace.update(cx, |w, _| {
        w.vault = w.vault.clone().with_write_retries(&[]);
    });
    let path = vp(note);
    workspace.update_in(cx, |w, window, cx| w.open_note(path, window, cx));
    cx.run_until_parked();
    App { root, cx, dirs }
}

fn type_text(app: &mut App, text: &str) {
    let workspace = app
        .root
        .read_with(app.cx, |r, _| r.workspace().unwrap().clone());
    let document = workspace.read_with(app.cx, |w, _| w.active_document().unwrap());
    app.cx.update(|window, cx| {
        let focus = document.read(cx).editor().focus_handle(cx);
        window.focus(&focus, cx);
    });
    app.cx.simulate_input(text);
}

#[gpui::test]
fn closing_the_window_saves_all_notes_and_the_open_tabs(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let app_dir = TempDir::new();
    let mut app = open_app(cx, &vault, &app_dir, "n.md");
    type_text(&mut app, "last words");
    assert!(!app.cx.simulate_close(), "the window waits for the saves");
    app.cx.run_until_parked();
    assert_eq!(disk(&dir, "n.md"), b"last words");
    let file: WorkspaceFile = state_files::load(&state_files::workspace_file_path(dir.path()));
    assert_eq!(file.tabs, vec!["n.md"]);
    assert!(app.root.read_with(app.cx, |r, _| r.may_close()));
}

#[gpui::test]
fn a_failed_save_at_quit_asks_to_retry_or_quit_with_recovery_copies(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("sub/n.md", b"")]);
    let app_dir = TempDir::new();
    let mut app = open_app(cx, &vault, &app_dir, "sub/n.md");
    std::fs::remove_dir_all(dir.path().join("sub")).unwrap();
    type_text(&mut app, "do not lose me");
    assert!(!app.cx.simulate_close());
    app.cx.run_until_parked();
    app.cx.executor().advance_clock(QUIT_SAVE_TIMEOUT);
    app.cx.run_until_parked();
    let (message, _) = app.cx.pending_prompt().expect("a prompt");
    assert_eq!(message, "1 note could not be saved");

    app.cx.simulate_prompt_answer("Retry");
    app.cx.run_until_parked();
    app.cx.executor().advance_clock(QUIT_SAVE_TIMEOUT);
    app.cx.run_until_parked();
    assert!(app.cx.has_pending_prompt());
    assert!(!app.root.read_with(app.cx, |r, _| r.may_close()));

    app.cx
        .simulate_prompt_answer("Quit and keep recovery copies");
    app.cx.run_until_parked();
    assert!(app.root.read_with(app.cx, |r, _| r.may_close()));
    let store = RecoveryStore::new(&app.dirs.recovery(), vault.root());
    let entries = store.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].bytes, b"do not lose me");
}
