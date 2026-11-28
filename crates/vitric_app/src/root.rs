//! The window content: the welcome screen with the vault picker, or the workspace of the
//! open vault (spec sections 4 and 6.1).

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AppContext as _, AsyncWindowContext, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, PromptLevel, Render, StatefulInteractiveElement as _,
    Styled as _, Window, actions, div, px, rgb,
};
use vitric_vault::{RecoveryStore, Vault};

use crate::dirs::AppDirs;
use crate::state_files::{self, AppConfig};
use crate::theme;
use crate::workspace::{Workspace, button};

actions!(vitric, [OpenVault, Quit]);

/// At quit, Vitric waits this long for the saves (spec section 6.1).
pub const QUIT_SAVE_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY: &str = "Retry";
const QUIT_WITH_RECOVERY: &str = "Quit and keep recovery copies";

enum Content {
    /// No vault is open. `error` says why the last open failed.
    Welcome {
        error: Option<String>,
    },
    Opening(PathBuf),
    Workspace(Entity<Workspace>),
}

pub struct Root {
    dirs: Option<AppDirs>,
    /// Start the file watcher for each vault. GPUI tests turn it off, because they do not
    /// permit the watcher thread.
    watch_files: bool,
    content: Content,
    /// The quit steps are in progress.
    quitting: bool,
    /// The quit steps are complete, so the window can close.
    may_close: bool,
}

impl Root {
    /// Opens `vault`, or shows the vault picker when there is none.
    pub fn new(
        dirs: Option<AppDirs>,
        vault: Option<PathBuf>,
        watch_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut root = Self {
            dirs,
            watch_files,
            content: Content::Welcome { error: None },
            quitting: false,
            may_close: false,
        };
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |root, cx| root.request_close(window, cx))
                .unwrap_or(true)
        });
        match vault {
            Some(path) => root.open_vault(path, window, cx),
            None => root.pick_vault(window, cx),
        }
        root
    }

    pub fn workspace(&self) -> Option<&Entity<Workspace>> {
        match &self.content {
            Content::Workspace(workspace) => Some(workspace),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match &self.content {
            Content::Welcome { error } => error.as_deref(),
            _ => None,
        }
    }

    /// Shows the OS folder picker. A selected folder opens as the vault.
    pub fn pick_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open vault".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    log::warn!("the folder picker failed: {error:#}");
                    None
                }
            };
            if let Some(folder) = folder {
                this.update_in(cx, |this, window, cx| this.open_vault(folder, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Opens `path` on a background thread. The window shows "Opening" until then.
    pub fn open_vault(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.content = Content::Opening(path.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move { Vault::open(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match opened {
                Ok(vault) => {
                    let root = vault.root().to_owned();
                    let name = root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| root.display().to_string());
                    window.set_window_title(&format!("{name} - Vitric"));
                    let watch_files = this.watch_files;
                    let dirs = this.dirs.clone();
                    let workspace = cx.new(|cx| {
                        let recovery =
                            dirs.map(|d| RecoveryStore::new(&d.recovery(), vault.root()));
                        let mut workspace = Workspace::new(vault, recovery, window, cx);
                        if watch_files {
                            workspace.watch(window, cx);
                        }
                        workspace
                    });
                    this.content = Content::Workspace(workspace);
                    this.remember_vault(root, cx);
                    cx.notify();
                }
                Err(error) => {
                    log::warn!("cannot open the vault: {error}");
                    this.content = Content::Welcome {
                        error: Some(format!("Cannot open the vault: {error}")),
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Writes the vault to `config.json`, so the next launch opens it.
    fn remember_vault(&self, vault: PathBuf, cx: &mut Context<Self>) {
        let Some(dirs) = &self.dirs else {
            return;
        };
        let path = dirs.config_file();
        cx.background_executor()
            .spawn(async move {
                let config = AppConfig {
                    last_vault: Some(vault),
                };
                if let Err(error) = state_files::save(&path, &config) {
                    log::warn!("{error:#}");
                }
            })
            .detach();
    }

    pub fn may_close(&self) -> bool {
        self.may_close
    }

    /// The window asks to close. The first time, this starts the quit steps and returns
    /// `false`. The window closes when the steps are complete.
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.may_close {
            return true;
        }
        let Some(workspace) = self.workspace().cloned() else {
            return true;
        };
        if !self.quitting {
            self.quitting = true;
            cx.spawn_in(window, async move |this, cx| {
                let close = quit_steps(workspace, cx).await;
                if close {
                    this.update_in(cx, |this, window, _| {
                        this.may_close = true;
                        window.remove_window();
                    })
                    .ok();
                }
            })
            .detach();
        }
        false
    }

    fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(window, cx) {
            window.remove_window();
        }
    }

    fn open_vault_action(&mut self, _: &OpenVault, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace().is_none() {
            self.pick_vault(window, cx);
        }
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .key_context("Root")
            .on_action(cx.listener(Self::open_vault_action))
            .on_action(cx.listener(Self::quit))
            .size_full()
            .bg(rgb(theme::BACKGROUND))
            .text_color(rgb(theme::TEXT))
            .text_size(px(14.));
        match &self.content {
            Content::Workspace(workspace) => root.child(workspace.clone()),
            Content::Opening(path) => root.p_4().child(format!("Opening {}…", path.display())),
            Content::Welcome { error } => root
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(div().text_size(px(22.)).child("Vitric"))
                .child("Select a folder of notes to open as a vault.")
                .children(
                    error
                        .clone()
                        .map(|e| div().text_color(rgb(theme::ERROR_TEXT)).child(e)),
                )
                .child(
                    button("open-vault", "Open vault…")
                        .on_click(cx.listener(|this, _, window, cx| this.pick_vault(window, cx))),
                ),
        }
    }
}

/// The quit steps (spec sections 6.1 and 7.2):
///
/// 1. Save all notes, and wait a maximum of 2 s.
/// 2. Write `.vitric/workspace.json`.
/// 3. If a note is not saved, write its recovery copy, and ask: *[Retry]* or
///    *[Quit and keep recovery copies]*.
///
/// Returns `true` when the window can close.
async fn quit_steps(workspace: Entity<Workspace>, cx: &mut AsyncWindowContext) -> bool {
    loop {
        let flushed = workspace.update(cx, |w, cx| w.flush_all(cx));
        let timeout = cx.background_executor().timer(QUIT_SAVE_TIMEOUT);
        futures::future::select(Box::pin(flushed), Box::pin(timeout)).await;

        let (persisted, unsaved) = workspace.update(cx, |w, cx| {
            let unsaved: Vec<_> = w
                .documents()
                .filter(|d| d.read(cx).needs_save(cx))
                .cloned()
                .collect();
            (w.persist_now(cx), unsaved)
        });
        persisted.await;
        if unsaved.is_empty() {
            return true;
        }

        let copies = cx.update(|_, cx| {
            unsaved
                .iter()
                .map(|d| d.update(cx, |d, cx| d.write_recovery_copy(cx)))
                .collect::<Vec<_>>()
        });
        if let Ok(copies) = copies {
            futures::future::join_all(copies).await;
        }
        let message = match unsaved.len() {
            1 => "1 note could not be saved".to_owned(),
            n => format!("{n} notes could not be saved"),
        };
        let answer = cx.update(|window, cx| {
            window.prompt(
                PromptLevel::Warning,
                &message,
                Some("Vitric keeps the text in recovery copies and shows them at the next launch."),
                &[RETRY, QUIT_WITH_RECOVERY],
                cx,
            )
        });
        let Ok(answer) = answer else {
            return true;
        };
        match answer.await {
            Ok(0) => continue,
            _ => return true,
        }
    }
}
