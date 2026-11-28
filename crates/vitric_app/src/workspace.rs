//! The workspace of one vault: the file tree panel, the tabs and the active tab
//! (spec sections 5.4 and 6.1).

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use futures::StreamExt as _;
use futures::future::join_all;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PromptLevel, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, actions, div,
    prelude::*, px, rgb,
};
use vitric_vault::{
    EntryKind, NoteFile, RecoveryEntry, RecoveryStore, Vault, VaultError, VaultEvent, VaultPath,
    validate_name,
};

use crate::document::{Document, DocumentEvent, DocumentState, banner};
use crate::file_tree::{FileTree, FileTreeEvent};
use crate::state_files::{self, WorkspaceFile};
use crate::theme;

actions!(workspace, [NewNote, CloseTab, NextTab, PreviousTab]);

const CLOSE_WITHOUT_CHANGES: &str = "Close without my changes";

/// While the vault folder is missing, Vitric looks for it this often.
pub const VAULT_POLL_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Not UTF-8, or larger than 20 MB. The tab offers the default OS app.
    NotText,
    /// The read failed, for example permission denied or a locked file. The tab offers
    /// a retry.
    Io,
}

/// A tab for a note that Vitric could not open (spec section 7.1). It has no buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorTab {
    pub path: VaultPath,
    pub message: String,
    pub kind: ErrorKind,
}

pub enum Tab {
    Note(Entity<Document>),
    Error(ErrorTab),
}

impl Tab {
    pub fn path(&self, cx: &App) -> VaultPath {
        match self {
            Tab::Note(document) => document.read(cx).path().clone(),
            Tab::Error(error) => error.path.clone(),
        }
    }
}

pub struct Workspace {
    pub(crate) vault: Vault,
    recovery: Option<RecoveryStore>,
    /// Recovery copies found at launch, until the user restores or discards each one.
    recovered: Vec<RecoveryEntry>,
    /// The vault folder is not available, for example a removed USB drive.
    vault_missing: bool,
    vault_poll: Option<Task<()>>,
    /// `watch` was called, so the watcher starts again when the vault comes back.
    watching: bool,
    file_tree: Entity<FileTree>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    /// Notes with a read in progress, so a second click does not open a second tab.
    opening: HashSet<VaultPath>,
    /// A workspace message, for example a failed delete. The user can close it.
    notice: Option<String>,
    /// The watcher did not start, so changes made outside Vitric are not detected.
    watcher_failed: bool,
    _watch_task: Option<Task<()>>,
    document_subscriptions: HashMap<EntityId, Subscription>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// The workspace for `vault`. The scan runs on a background thread. The tree shows
    /// when it is complete, and then the tabs of `.vitric/workspace.json` open again.
    pub fn new(
        vault: Vault,
        recovery: Option<RecoveryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_tree = cx.new(FileTree::new);
        let subscriptions = vec![
            cx.subscribe_in(&file_tree, window, Self::on_file_tree_event),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.save_all(cx);
                }
            }),
        ];
        let scan_vault = vault.clone();
        let store = recovery.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (scan, file, recovered) = cx
                .background_executor()
                .spawn(async move {
                    let file: WorkspaceFile =
                        state_files::load(&state_files::workspace_file_path(scan_vault.root()));
                    let recovered = match store.map(|s| s.list()) {
                        Some(Ok(entries)) => entries,
                        Some(Err(error)) => {
                            log::warn!("cannot read the recovery copies: {error}");
                            Vec::new()
                        }
                        None => Vec::new(),
                    };
                    (scan_vault.scan(), file, recovered)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.recovered = recovered;
                match scan {
                    Ok(tree) => {
                        this.file_tree.update(cx, |t, cx| t.set_tree(tree, cx));
                        this.restore_tabs(file, window, cx);
                    }
                    Err(error) => this.show_notice(format!("Cannot read the vault: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
        Self {
            vault,
            recovery,
            recovered: Vec::new(),
            vault_missing: false,
            vault_poll: None,
            watching: false,
            file_tree,
            tabs: Vec::new(),
            active: None,
            opening: HashSet::new(),
            notice: None,
            watcher_failed: false,
            _watch_task: None,
            document_subscriptions: HashMap::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// Starts the file watcher, or starts it again. When it does not start, a banner says
    /// that changes made outside Vitric are not detected.
    ///
    /// GPUI tests run on one thread and do not permit the watcher thread, so they call
    /// `on_vault_event` directly and do not call this.
    pub fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watching = true;
        self._watch_task = Self::start_watcher(&self.vault, window, cx);
        self.watcher_failed = self._watch_task.is_none();
        cx.notify();
    }

    /// A thread moves the watcher events to the foreground, where `on_vault_event` handles
    /// them. `None` when the watcher does not start.
    fn start_watcher(
        vault: &Vault,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let watcher = match vault.watch() {
            Ok(watcher) => watcher,
            Err(error) => {
                log::warn!("the file watcher did not start: {error}");
                return None;
            }
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let thread = std::thread::Builder::new()
            .name("vitric-watcher-bridge".into())
            .spawn(move || {
                loop {
                    match watcher.events().recv_timeout(Duration::from_secs(1)) {
                        Ok(event) => {
                            if tx.unbounded_send(event).is_err() {
                                return;
                            }
                        }
                        // The workspace is gone when nobody receives.
                        Err(RecvTimeoutError::Timeout) if tx.is_closed() => return,
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
        if let Err(error) = thread {
            log::warn!("the file watcher did not start: {error}");
            return None;
        }
        Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    this.on_vault_event(event, window, cx)
                });
                if handled.is_err() {
                    return;
                }
            }
        }))
    }

    /// Handles one watcher event (spec section 6.2). The tree changes, and each open note
    /// that the event touches reads its file again.
    pub fn on_vault_event(
        &mut self,
        event: VaultEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &event {
            VaultEvent::Rescan => {
                self.rescan(window, cx);
                return;
            }
            VaultEvent::Created(path) | VaultEvent::Modified(path) => {
                let path = path.clone();
                let documents: Vec<_> = self
                    .documents()
                    .filter(|d| d.read(cx).path() == &path)
                    .cloned()
                    .collect();
                for document in documents {
                    document.update(cx, |d, cx| d.check_disk(cx));
                }
            }
            VaultEvent::Removed(path) => {
                for ix in self.tabs_under(path, cx) {
                    if let Tab::Note(document) = &self.tabs[ix] {
                        document.update(cx, |d, cx| d.check_disk(cx));
                    }
                }
            }
            VaultEvent::Renamed { from, to } => self.move_tabs(from, to, cx),
        }
        let vault = self.vault.clone();
        self.file_tree.update(cx, |t, cx| {
            t.update_tree(cx, |tree| {
                if let Err(error) = vault.apply_event(tree, &event) {
                    log::warn!("cannot apply {event:?}: {error}");
                }
            })
        });
    }

    /// Scans the full vault again, and each open note reads its file again. The watcher
    /// asks for this when it lost events.
    pub fn rescan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let scan = cx
                .background_executor()
                .spawn(async move { vault.scan() })
                .await;
            this.update_in(cx, |this, window, cx| {
                match scan {
                    Ok(tree) => this.file_tree.update(cx, |t, cx| t.set_tree(tree, cx)),
                    Err(error) => {
                        log::warn!("cannot scan the vault again: {error}");
                        if !this.vault_missing && !this.vault.root().exists() {
                            this.start_vault_poll(window, cx);
                        }
                    }
                }
                for document in this.documents() {
                    document.update(cx, |d, cx| d.check_disk(cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn on_document_event(
        &mut self,
        document: &Entity<Document>,
        event: &DocumentEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DocumentEvent::CloseRequested => self.remove_document(document, window, cx),
            DocumentEvent::SaveFailed if !self.vault_missing && !self.vault.root().exists() => {
                self.start_vault_poll(window, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn vault_missing(&self) -> bool {
        self.vault_missing
    }

    /// The vault folder is gone (spec section 7.3). A banner shows, the tabs keep their
    /// text, and autosave writes recovery copies. When the folder is back, the tree and
    /// the watcher start again, and the notes save.
    fn start_vault_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::warn!(
            "the vault folder {} is not available",
            self.vault.root().display()
        );
        self.vault_missing = true;
        let root = self.vault.root().to_owned();
        self.vault_poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(VAULT_POLL_DELAY).await;
                let probe = root.clone();
                let back = cx
                    .background_executor()
                    .spawn(async move { probe.is_dir() })
                    .await;
                if back {
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| {
                log::info!("the vault folder is available again");
                this.vault_missing = false;
                this.vault_poll = None;
                this.rescan(window, cx);
                if this.watching {
                    this.watch(window, cx);
                }
                this.save_all(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The recovery copies that the user did not restore or discard yet.
    pub fn recovered(&self) -> &[RecoveryEntry] {
        &self.recovered
    }

    /// *[Restore]*: opens the note with the recovered text, as `Dirty`. If the note is
    /// open and has no changes, its tab closes first.
    pub fn restore_recovered(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.recovered.get(ix).cloned() else {
            return;
        };
        if let Some(tab) = self.tab_index(&entry.path, cx) {
            if let Tab::Note(document) = &self.tabs[tab]
                && document.read(cx).needs_save(cx)
            {
                self.show_notice(
                    format!("Close the tab of {} before you restore it.", entry.path),
                    cx,
                );
                return;
            }
            self.remove_tab(tab, window, cx);
        }
        self.recovered.remove(ix);
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let read_path = entry.path.clone();
            let disk = cx
                .background_executor()
                .spawn(async move { vault.read_note(&read_path).ok() })
                .await;
            this.update_in(cx, |this, window, cx| {
                let vault = this.vault.clone();
                let recovery = this.recovery.clone();
                let document = cx.new(|cx| {
                    Document::recovered(
                        entry.path,
                        &entry.bytes,
                        entry.base_hash,
                        disk,
                        vault,
                        recovery,
                        cx,
                    )
                });
                let ix = this.add_document(document, window, cx);
                this.activate_tab(ix, window, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// *[Discard]*: deletes the recovery copy.
    pub fn discard_recovered(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.recovered.len() {
            return;
        }
        let entry = self.recovered.remove(ix);
        let Some(store) = self.recovery.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let removed = cx
                .background_executor()
                .spawn(async move { store.remove(&entry.path) })
                .await;
            if let Err(error) = removed {
                this.update(cx, |this, cx| {
                    this.show_notice(format!("Cannot delete the recovery copy: {error}"), cx)
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    pub fn file_tree(&self) -> &Entity<FileTree> {
        &self.file_tree
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_tab(&self) -> Option<usize> {
        self.active
    }

    pub fn active_document(&self) -> Option<Entity<Document>> {
        match self.tabs.get(self.active?)? {
            Tab::Note(document) => Some(document.clone()),
            Tab::Error(_) => None,
        }
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn documents(&self) -> impl Iterator<Item = &Entity<Document>> {
        self.tabs.iter().filter_map(|t| match t {
            Tab::Note(document) => Some(document),
            Tab::Error(_) => None,
        })
    }

    fn tab_index(&self, path: &VaultPath, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|t| t.path(cx) == *path)
    }

    /// Shows the tab of `path`. If the note is not open, it reads the file on a background
    /// thread and opens a new tab. A failed read opens an error tab.
    pub fn open_note(&mut self, path: VaultPath, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tab_index(&path, cx) {
            self.activate_tab(ix, window, cx);
            return;
        }
        if !self.opening.insert(path.clone()) {
            return;
        }
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let read_path = path.clone();
            let read = cx
                .background_executor()
                .spawn(async move { vault.read_note(&read_path) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.opening.remove(&path);
                let ix = this.push_tab(path, read, window, cx);
                this.activate_tab(ix, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Reads the note of an error tab again.
    pub fn retry_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tab::Error(error)) = self.tabs.get(ix) else {
            return;
        };
        let path = error.path.clone();
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let read_path = path.clone();
            let read = cx
                .background_executor()
                .spawn(async move { vault.read_note(&read_path) })
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.tab_index(&path, cx) else {
                    return;
                };
                let tab = this.make_tab(path, read, window, cx);
                this.tabs[ix] = tab;
                this.activate_tab(ix, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn make_tab(
        &mut self,
        path: VaultPath,
        read: Result<NoteFile, VaultError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        match read {
            Ok(note) => {
                let vault = self.vault.clone();
                let recovery = self.recovery.clone();
                let document = cx.new(|cx| Document::new(path, note, vault, recovery, cx));
                self.track_document(&document, window, cx);
                Tab::Note(document)
            }
            Err(error) => {
                let (kind, message) = match &error {
                    VaultError::NotUtf8(_) | VaultError::TooLarge { .. } => (
                        ErrorKind::NotText,
                        "Vitric can only open UTF-8 text".to_owned(),
                    ),
                    other => (ErrorKind::Io, other.to_string()),
                };
                log::warn!("cannot open {path}: {error}");
                Tab::Error(ErrorTab {
                    path,
                    message,
                    kind,
                })
            }
        }
    }

    fn track_document(
        &mut self,
        document: &Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.subscribe_in(document, window, Self::on_document_event);
        self.document_subscriptions
            .insert(document.entity_id(), subscription);
    }

    fn add_document(
        &mut self,
        document: Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        self.track_document(&document, window, cx);
        self.tabs.push(Tab::Note(document));
        self.tabs.len() - 1
    }

    fn push_tab(
        &mut self,
        path: VaultPath,
        read: Result<NoteFile, VaultError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let tab = self.make_tab(path, read, window, cx);
        self.tabs.push(tab);
        self.tabs.len() - 1
    }

    /// Opens the tabs of `.vitric/workspace.json`, in order. It skips notes that are not
    /// in the tree.
    fn restore_tabs(&mut self, file: WorkspaceFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.file_tree.read(cx).tree() else {
            return;
        };
        let paths: Vec<VaultPath> = file
            .tab_paths()
            .into_iter()
            .filter(|p| tree.get(p) == Some(EntryKind::Note))
            .collect();
        if paths.is_empty() {
            return;
        }
        let active = file.active_path();
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let reads = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| {
                            let read = vault.read_note(&p);
                            (p, read)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (path, read) in reads {
                    if this.tab_index(&path, cx).is_none() {
                        this.push_tab(path, read, window, cx);
                    }
                }
                let ix = active
                    .and_then(|p| this.tab_index(&p, cx))
                    .unwrap_or(this.tabs.len().saturating_sub(1));
                this.activate_tab(ix, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows the tab at `ix`. The note that was active saves now.
    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        if let Some(previous) = self.active.filter(|p| *p != ix)
            && let Some(Tab::Note(document)) = self.tabs.get(previous)
        {
            document.update(cx, |d, cx| d.save(cx));
        }
        self.active = Some(ix);
        match &self.tabs[ix] {
            Tab::Note(document) => window.focus(&document.focus_handle(cx), cx),
            Tab::Error(_) => window.focus(&self.focus_handle, cx),
        }
        self.persist(cx);
        cx.notify();
    }

    /// Saves the note, then closes its tab. If the save fails, the tab stays open, so no
    /// text is lost.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        match tab {
            Tab::Error(_) => self.remove_tab(ix, window, cx),
            Tab::Note(document)
                if matches!(
                    document.read(cx).state(),
                    DocumentState::Conflict | DocumentState::Deleted
                ) && document.read(cx).needs_save(cx) =>
            {
                // Autosave stopped for this note, so the text would be lost.
                let document = document.clone();
                let title = document.read(cx).title();
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &format!("Close {title} without your changes?"),
                    Some("The file on disk changed, so Vitric did not save your changes."),
                    &[CLOSE_WITHOUT_CHANGES, "Cancel"],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if answer.await == Ok(0) {
                        this.update_in(cx, |this, window, cx| {
                            this.remove_document(&document, window, cx)
                        })
                        .ok();
                    }
                })
                .detach();
            }
            Tab::Note(document) => {
                let document = document.clone();
                let saved = document.update(cx, |d, cx| d.flush(cx));
                cx.spawn_in(window, async move |this, cx| {
                    if saved.await {
                        this.update_in(cx, |this, window, cx| {
                            this.remove_document(&document, window, cx)
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
    }

    pub(crate) fn remove_document(
        &mut self,
        document: &Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = self
            .tabs
            .iter()
            .position(|t| matches!(t, Tab::Note(d) if d == document));
        if let Some(ix) = ix {
            self.remove_tab(ix, window, cx);
        }
    }

    /// Removes the tab at `ix` without a save.
    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Tab::Note(document) = self.tabs.remove(ix) {
            self.document_subscriptions.remove(&document.entity_id());
        }
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        if let Some(active) = self.active {
            self.activate_tab(active, window, cx);
        } else {
            window.focus(&self.focus_handle, cx);
            self.persist(cx);
        }
        cx.notify();
    }

    /// Saves each note that has changes. Window focus loss calls this.
    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        for document in self.documents() {
            document.update(cx, |d, cx| d.save(cx));
        }
    }

    /// The tabs whose path is `path` or is inside it.
    fn tabs_under(&self, path: &VaultPath, cx: &App) -> Vec<usize> {
        (0..self.tabs.len())
            .filter(|ix| self.tabs[*ix].path(cx).starts_with(path))
            .collect()
    }

    /// Saves the notes at `path` or inside it, and resolves when the saves end.
    fn flush_under(
        &mut self,
        path: &VaultPath,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + use<> {
        let documents: Vec<Entity<Document>> = self
            .tabs_under(path, cx)
            .into_iter()
            .filter_map(|ix| match &self.tabs[ix] {
                Tab::Note(document) => Some(document.clone()),
                Tab::Error(_) => None,
            })
            .collect();
        let flushes: Vec<_> = documents
            .iter()
            .map(|d| d.update(cx, |d, cx| d.flush(cx)))
            .collect();
        async move {
            join_all(flushes).await;
        }
    }

    /// Changes the paths of the tabs at `from` or inside it, after a rename to `to`.
    pub(crate) fn move_tabs(&mut self, from: &VaultPath, to: &VaultPath, cx: &mut Context<Self>) {
        for ix in self.tabs_under(from, cx) {
            let Some(new_path) = rebase(&self.tabs[ix].path(cx), from, to) else {
                continue;
            };
            match &mut self.tabs[ix] {
                Tab::Note(document) => document.update(cx, |d, cx| d.set_path(new_path, cx)),
                Tab::Error(error) => error.path = new_path,
            }
        }
        self.persist(cx);
        cx.notify();
    }

    fn on_file_tree_event(
        &mut self,
        _: &Entity<FileTree>,
        event: &FileTreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.clone() {
            FileTreeEvent::Open(path) => self.open_note(path, window, cx),
            FileTreeEvent::OpenOther(path) => cx.open_with_system(&self.vault.abs_path(&path)),
            FileTreeEvent::NewNote(folder) => self.create(folder, EntryKind::Note, window, cx),
            FileTreeEvent::NewFolder(parent) => self.create(parent, EntryKind::Folder, window, cx),
            FileTreeEvent::Rename { from, new_name } => self.rename(from, new_name, window, cx),
            FileTreeEvent::Delete(path) => self.delete(path, window, cx),
        }
    }

    /// Creates `Untitled.md` or the folder `Untitled` in `folder`, and shows the rename
    /// field on it. A new note also opens in a tab.
    fn create(
        &mut self,
        folder: VaultPath,
        kind: EntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let created = cx
                .background_executor()
                .spawn(async move {
                    match kind {
                        EntryKind::Folder => vault.create_folder(&folder),
                        _ => vault.create_note(&folder),
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| match created {
                Ok(path) => {
                    this.file_tree.update(cx, |t, cx| {
                        t.update_tree(cx, |tree| tree.insert(path.clone(), kind))
                    });
                    if kind == EntryKind::Note {
                        let note = NoteFile {
                            text: String::new(),
                            has_bom: false,
                            hash: vitric_vault::content_hash(b""),
                        };
                        let ix = this.push_tab(path.clone(), Ok(note), window, cx);
                        this.activate_tab(ix, window, cx);
                    }
                    this.file_tree
                        .update(cx, |t, cx| t.start_rename(path, window, cx));
                }
                Err(error) => this.show_notice(format!("Cannot create the item: {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Saves the open notes at `from`, renames on disk, and then the tabs follow the new
    /// path. A bad name shows an inline error, and nothing changes on disk.
    fn rename(
        &mut self,
        from: VaultPath,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = validate_name(&new_name) {
            self.file_tree
                .update(cx, |t, cx| t.set_rename_error(error.to_string(), cx));
            return;
        }
        let flushed = self.flush_under(&from, cx);
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            flushed.await;
            let rename_from = from.clone();
            let renamed = cx
                .background_executor()
                .spawn(async move { vault.rename(&rename_from, &new_name) })
                .await;
            this.update_in(cx, |this, window, cx| match renamed {
                Ok(to) => {
                    this.file_tree.update(cx, |t, cx| {
                        t.update_tree(cx, |tree| tree.rename(&from, &to));
                        t.finish_rename(cx);
                        t.reveal(&to, cx);
                    });
                    this.move_tabs(&from, &to, cx);
                    // After a rename of the active note, typing goes to the note.
                    if let Some(document) = this.active_document()
                        && document.read(cx).path() == &to
                    {
                        window.focus(&document.focus_handle(cx), cx);
                    }
                }
                Err(error) => this
                    .file_tree
                    .update(cx, |t, cx| t.set_rename_error(error.to_string(), cx)),
            })
            .ok();
        })
        .detach();
    }

    /// Saves the open notes at `path`, moves `path` to `.trash/`, and closes their tabs.
    fn delete(&mut self, path: VaultPath, window: &mut Window, cx: &mut Context<Self>) {
        let flushed = self.flush_under(&path, cx);
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            flushed.await;
            let trash_path = path.clone();
            let trashed = cx
                .background_executor()
                .spawn(async move { vault.trash(&trash_path) })
                .await;
            this.update_in(cx, |this, window, cx| match trashed {
                Ok(_) => {
                    this.file_tree
                        .update(cx, |t, cx| t.update_tree(cx, |tree| tree.remove(&path)));
                    for ix in this.tabs_under(&path, cx).into_iter().rev() {
                        this.remove_tab(ix, window, cx);
                    }
                }
                Err(error) => this.show_notice(format!("Cannot delete {path}: {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn show_notice(&mut self, message: String, cx: &mut Context<Self>) {
        log::warn!("{message}");
        self.notice = Some(message);
        cx.notify();
    }

    /// Writes `.vitric/workspace.json` on a background thread.
    fn persist(&self, cx: &mut Context<Self>) {
        self.persist_now(cx).detach();
    }

    /// Writes `.vitric/workspace.json` on a background thread, and resolves when it is
    /// written.
    pub fn persist_now(&self, cx: &mut Context<Self>) -> Task<()> {
        let paths: Vec<VaultPath> = self.tabs.iter().map(|t| t.path(cx)).collect();
        let active = self.active.map(|ix| self.tabs[ix].path(cx));
        let file = WorkspaceFile::new(&paths, active.as_ref());
        let target = state_files::workspace_file_path(self.vault.root());
        cx.background_executor().spawn(async move {
            if let Err(error) = state_files::save(&target, &file) {
                log::warn!("{error:#}");
            }
        })
    }

    /// Saves all notes, and resolves when the saves end.
    pub fn flush_all(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        let documents: Vec<_> = self.documents().cloned().collect();
        let flushes: Vec<_> = documents
            .iter()
            .map(|d| d.update(cx, |d, cx| d.flush(cx)))
            .collect();
        async move {
            join_all(flushes).await;
        }
    }

    fn new_note(&mut self, _: &NewNote, _: &mut Window, cx: &mut Context<Self>) {
        self.file_tree.update(cx, |t, cx| t.new_note(cx));
    }

    fn close_active_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.close_tab(ix, window, cx);
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.activate_tab((ix + 1) % self.tabs.len(), window, cx);
        }
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            let len = self.tabs.len();
            self.activate_tab((ix + len - 1) % len, window, cx);
        }
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let (title, marker) = match tab {
                Tab::Note(document) => {
                    let document = document.read(cx);
                    (document.title(), state_marker(document.state()))
                }
                Tab::Error(error) => (crate::document::note_title(&error.path), Some("Error")),
            };
            let active = self.active == Some(ix);
            div()
                .id(("tab", ix))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .py_1()
                .border_r_1()
                .border_color(rgb(theme::BORDER))
                .when(active, |d| d.bg(rgb(theme::BACKGROUND)))
                .when(!active, |d| d.hover(|s| s.bg(rgb(theme::HOVER))))
                .on_click(cx.listener(move |this, _, window, cx| this.activate_tab(ix, window, cx)))
                .child(title)
                .children(marker.map(|m| {
                    div()
                        .text_color(rgb(match m {
                            "●" => theme::MUTED_TEXT,
                            _ => theme::ERROR_TEXT,
                        }))
                        .child(m)
                }))
                .child(
                    div()
                        .id(("close-tab", ix))
                        .px_1()
                        .rounded_sm()
                        .text_color(rgb(theme::MUTED_TEXT))
                        .hover(|s| s.bg(rgb(theme::HOVER)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(ix, window, cx);
                        }))
                        .child("×"),
                )
        });
        div()
            .flex()
            .flex_row()
            .bg(rgb(theme::PANEL))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .text_size(px(13.))
            .children(tabs)
    }

    fn render_recovered(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.recovered.len();
        let title = match count {
            1 => "Unsaved changes recovered for 1 note".to_owned(),
            n => format!("Unsaved changes recovered for {n} notes"),
        };
        let rows = self.recovered.iter().enumerate().map(|(ix, entry)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().min_w(px(200.)).child(entry.path.to_string()))
                .child(button(("restore", ix), "Restore").on_click(
                    cx.listener(move |this, _, window, cx| this.restore_recovered(ix, window, cx)),
                ))
                .child(button(("discard", ix), "Discard").on_click(
                    cx.listener(move |this, _, window, cx| this.discard_recovered(ix, window, cx)),
                ))
        });
        banner(title).flex_col().items_start().children(rows)
    }

    fn render_error_tab(
        &self,
        ix: usize,
        error: &ErrorTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let path = self.vault.abs_path(&error.path);
        let button = match error.kind {
            ErrorKind::NotText => button("error-open-with-system", "Open in default app")
                .on_click(move |_, _, cx| cx.open_with_system(&path)),
            ErrorKind::Io => button("error-retry", "Retry")
                .on_click(cx.listener(move |this, _, window, cx| this.retry_tab(ix, window, cx))),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(
                div()
                    .text_color(rgb(theme::MUTED_TEXT))
                    .child(error.path.to_string()),
            )
            .child(error.message.clone())
            .child(div().flex().flex_row().child(button))
    }
}

/// The new path of `path` after a rename of `from` to `to`.
fn rebase(path: &VaultPath, from: &VaultPath, to: &VaultPath) -> Option<VaultPath> {
    let rest = path.as_str().strip_prefix(from.as_str())?;
    VaultPath::new(&format!("{}{rest}", to.as_str())).ok()
}

/// The mark after a tab title.
fn state_marker(state: DocumentState) -> Option<&'static str> {
    match state {
        DocumentState::Clean => None,
        DocumentState::Dirty | DocumentState::Saving => Some("●"),
        DocumentState::Unsaved => Some("Not saved"),
        DocumentState::Conflict => Some("Conflict"),
        DocumentState::Deleted => Some("Deleted"),
    }
}

/// A small text button.
pub(crate) fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::BUTTON))
        .hover(|s| s.bg(rgb(theme::HOVER)))
        .child(label.into())
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self
            .active
            .and_then(|ix| self.tabs.get(ix).map(|t| (ix, t)))
        {
            Some((_, Tab::Note(document))) => document.clone().into_any_element(),
            Some((ix, Tab::Error(error))) => {
                let error = error.clone();
                self.render_error_tab(ix, &error, cx).into_any_element()
            }
            None => div()
                .p_4()
                .text_color(rgb(theme::MUTED_TEXT))
                .child("Open a note in the file tree.")
                .into_any_element(),
        };
        let notice = self.notice.clone().map(|message| {
            banner(message).child(button("close-notice", "Close").on_click(cx.listener(
                |this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                },
            )))
        });
        let watcher_banner = self
            .watcher_failed
            .then(|| banner("Changes made outside Vitric will not be detected."));
        let missing_banner = self.vault_missing.then(|| {
            banner(
                "The vault folder is not available. Your changes stay open, and Vitric \
                 keeps recovery copies until the folder is back.",
            )
        });
        let recovered_banner = (!self.recovered.is_empty()).then(|| self.render_recovered(cx));
        div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_note))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .flex()
            .flex_row()
            .size_full()
            .bg(rgb(theme::BACKGROUND))
            .text_color(rgb(theme::TEXT))
            .child(
                div()
                    .w(px(260.))
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(rgb(theme::BORDER))
                    .child(self.file_tree.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(missing_banner)
                    .children(recovered_banner)
                    .children(watcher_banner)
                    .children(notice)
                    .child(self.render_tab_bar(cx))
                    .child(div().flex_1().min_h_0().child(content)),
            )
    }
}
