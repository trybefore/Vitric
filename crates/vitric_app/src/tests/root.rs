use std::path::PathBuf;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::*;
use crate::dirs::AppDirs;
use crate::root::Root;
use crate::state_files::{self, AppConfig};

fn app_dirs(dir: &TempDir) -> AppDirs {
    AppDirs {
        config: dir.path().join("config"),
        data: dir.path().join("data"),
    }
}

fn open_root(
    cx: &mut TestAppContext,
    dirs: AppDirs,
    vault: Option<PathBuf>,
) -> (Entity<Root>, &mut VisualTestContext) {
    cx.update(crate::init);
    let (root, cx) =
        cx.add_window_view(|window, cx| Root::new(Some(dirs), vault, false, window, cx));
    cx.run_until_parked();
    (root, cx)
}

#[gpui::test]
fn a_vault_path_opens_the_workspace_and_is_kept_in_the_config(cx: &mut TestAppContext) {
    let (vault_dir, _) = temp_vault(&[("a.md", b"")]);
    let app_dir = TempDir::new();
    let dirs = app_dirs(&app_dir);
    let (root, cx) = open_root(cx, dirs.clone(), Some(vault_dir.path().to_owned()));
    let root_path = root.read_with(cx, |r, cx| {
        r.workspace().map(|w| w.read(cx).vault().root().to_owned())
    });
    assert_eq!(root_path.as_deref(), Some(vault_dir.path()));
    let config: AppConfig = state_files::load(&dirs.config_file());
    assert_eq!(config.last_vault.as_deref(), Some(vault_dir.path()));
}

#[gpui::test]
fn without_a_vault_the_picker_shows(cx: &mut TestAppContext) {
    let (vault_dir, _) = temp_vault(&[]);
    let app_dir = TempDir::new();
    let (root, cx) = open_root(cx, app_dirs(&app_dir), None);
    assert!(cx.did_prompt_for_paths());
    let picked = vault_dir.path().to_owned();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![picked])
    });
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.workspace().is_some()));
}

#[gpui::test]
fn a_cancelled_picker_shows_the_welcome_screen(cx: &mut TestAppContext) {
    let app_dir = TempDir::new();
    let (root, cx) = open_root(cx, app_dirs(&app_dir), None);
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.workspace().is_none()));
    assert_eq!(
        root.read_with(cx, |r, _| r.error().map(str::to_owned)),
        None
    );
}

#[gpui::test]
fn a_vault_that_cannot_open_shows_the_error(cx: &mut TestAppContext) {
    let app_dir = TempDir::new();
    let missing = app_dir.path().join("missing");
    let (root, cx) = open_root(cx, app_dirs(&app_dir), Some(missing));
    assert!(root.read_with(cx, |r, _| r.workspace().is_none()));
    assert!(root.read_with(cx, |r, _| r.error().is_some()));
}
