//! Runs the whole app in a real window, on the real platform and GPU backend. CI runs it
//! on Linux under Xvfb.
//!
//! It makes a vault in the system temp folder, and uses temp config and data folders, so
//! it does not touch the user's files. Then it:
//!
//! 1. opens the vault, opens a CRLF note, and types into it with key events
//! 2. waits for autosave, and checks the exact bytes on disk
//! 3. changes the file from outside, and waits until the real file watcher reloads it
//! 4. types again, closes the window with the quit steps, and checks the bytes on disk
//!
//! It exits with code 0, or with code 1 on a failure or after 60 s.
//!
//! Run with: `cargo run -p vitric_app --example app_check`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Entity, Keystroke, QuitMode, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use vitric_app::dirs::AppDirs;
use vitric_app::root::Root;
use vitric_app::workspace::Workspace;
use vitric_vault::VaultPath;

const NOTE: &str = "Note.md";
const START_TEXT: &[u8] = b"Hello\r\nVitric";
const KEYS: &str = "end space w o r l d enter n e w backspace";
const AFTER_TYPING: &[u8] = b"Hello world\r\nne\r\nVitric";
const OUTSIDE_TEXT: &[u8] = b"Changed outside\n";
const AFTER_QUIT: &[u8] = b"Changed outside\nx";

fn main() {
    let base = std::env::temp_dir().join(format!("vitric-app-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let vault = base.join("vault");
    if let Err(error) =
        std::fs::create_dir_all(&vault).and_then(|()| std::fs::write(vault.join(NOTE), START_TEXT))
    {
        eprintln!("app_check: cannot make the test vault: {error}");
        std::process::exit(1);
    }
    let dirs = AppDirs {
        config: base.join("config"),
        data: base.join("data"),
    };

    gpui_platform::application().run(move |cx: &mut App| {
        vitric_app::init(cx);
        // The check reads the disk after the window closes, so the app must not quit then.
        cx.set_quit_mode(QuitMode::Explicit);
        let watchdog = cx.background_executor().clone();
        cx.spawn(async move |_| {
            watchdog.timer(Duration::from_secs(60)).await;
            eprintln!("app_check: no result after 60 s");
            std::process::exit(1);
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let root_vault = vault.clone();
        let window = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Root::new(Some(dirs), Some(root_vault), true, window, cx))
        });
        let window = match window {
            Ok(window) => window,
            Err(error) => {
                eprintln!("app_check: cannot open a window: {error:#}");
                std::process::exit(1);
            }
        };
        cx.activate(true);
        cx.spawn(async move |cx| {
            let result = run(window, &vault, cx).await;
            let _ = std::fs::remove_dir_all(&base);
            match result {
                Ok(()) => {
                    println!("app_check: ok");
                    cx.update(|cx| cx.quit());
                }
                Err(error) => {
                    eprintln!("app_check failed: {error}");
                    std::process::exit(1);
                }
            }
        })
        .detach();
    });
}

async fn run(window: WindowHandle<Root>, vault: &Path, cx: &mut AsyncApp) -> Result<(), String> {
    let workspace = wait_for("the workspace and its tree", cx, |cx| {
        let workspace = window.read(cx).ok()?.workspace()?.clone();
        workspace.read(cx).file_tree().read(cx).tree()?;
        Some(workspace)
    })
    .await?;

    let note = VaultPath::new(NOTE).map_err(|e| e.to_string())?;
    window
        .update(cx, |_, window, cx| {
            workspace.update(cx, |w, cx| w.open_note(note, window, cx))
        })
        .map_err(|e| e.to_string())?;
    wait_for("the note tab", cx, |cx| {
        workspace.read(cx).active_document()
    })
    .await?;

    type_keys(window, KEYS, cx)?;
    wait_for_disk(&vault.join(NOTE), AFTER_TYPING, "autosave", cx).await?;

    std::fs::write(vault.join(NOTE), OUTSIDE_TEXT).map_err(|e| e.to_string())?;
    let outside = String::from_utf8_lossy(OUTSIDE_TEXT).into_owned();
    wait_for("the reload after a change outside Vitric", cx, |cx| {
        (editor_text(&workspace, cx)? == outside).then_some(())
    })
    .await?;

    // Ctrl+End, then "x": the quit steps must save it although autosave has not run.
    type_keys(window, "ctrl-end x", cx)?;
    window
        .update(cx, |root, window, cx| {
            if root.request_close(window, cx) {
                window.remove_window();
            }
        })
        .map_err(|e| e.to_string())?;
    wait_for("the quit steps", cx, |cx| {
        cx.windows().is_empty().then_some(())
    })
    .await?;
    let bytes = std::fs::read(vault.join(NOTE)).map_err(|e| e.to_string())?;
    if bytes != AFTER_QUIT {
        return Err(format!(
            "after quit, expected {:?}, got {:?}",
            String::from_utf8_lossy(AFTER_QUIT),
            String::from_utf8_lossy(&bytes)
        ));
    }
    Ok(())
}

fn editor_text(workspace: &Entity<Workspace>, cx: &App) -> Option<String> {
    let document = workspace.read(cx).active_document()?;
    Some(document.read(cx).editor().read(cx).text())
}

/// Dispatches key events. It uses the plain window handle: `WindowHandle::update` holds
/// the `Root` entity, and a key event can draw `Root`.
fn type_keys(window: WindowHandle<Root>, keys: &str, cx: &mut AsyncApp) -> Result<(), String> {
    cx.update_window(window.into(), |_, window, cx| {
        let os = cx.platform_info().os;
        for key in keys.split(' ') {
            let keystroke = Keystroke::parse_with_os(key, os).map_err(|e| format!("{e:?}"))?;
            window.dispatch_keystroke(keystroke, cx);
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?
}

/// Checks `check` every 50 ms, for a maximum of 10 s.
async fn wait_for<T>(
    what: &str,
    cx: &mut AsyncApp,
    mut check: impl FnMut(&App) -> Option<T>,
) -> Result<T, String> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        if let Some(value) = cx.update(|cx| check(cx)) {
            return Ok(value);
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
    Err(format!("no {what} after 10 s"))
}

async fn wait_for_disk(
    path: &PathBuf,
    expected: &[u8],
    what: &str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let result = wait_for(what, cx, |_| {
        (std::fs::read(path).ok()? == expected).then_some(())
    })
    .await;
    result.map_err(|error| {
        let got = std::fs::read(path).unwrap_or_default();
        format!(
            "{error}: expected {:?}, got {:?}",
            String::from_utf8_lossy(expected),
            String::from_utf8_lossy(&got)
        )
    })
}
