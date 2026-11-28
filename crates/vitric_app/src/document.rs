//! One open note: its editor, its save state and its autosave (spec sections 5.4 and 6.1).

use std::time::Duration;

use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, rgb,
};
use vitric_editor::{Editor, EditorEvent};
use vitric_text::Buffer;
use vitric_vault::{NoteFile, RecoveryStore, Vault, VaultError, VaultPath, WriteStamp};

use crate::theme;
use crate::workspace::button;

/// Autosave runs this long after the last edit.
pub const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
/// After a failed save, Vitric tries again after this time, also without a new edit.
pub const RETRY_DELAY: Duration = Duration::from_secs(5);
/// After this many failed saves in sequence, a banner shows the error.
pub const FAILURES_BEFORE_BANNER: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentState {
    /// The file on disk has the text of the editor.
    Clean,
    /// The editor has changes that are not saved yet.
    Dirty,
    /// A save is in progress.
    Saving,
    /// The file changed on disk while the editor had changes. Autosave stops.
    Conflict,
    /// The file was deleted on disk. Autosave stops.
    Deleted,
    /// The last save failed. The text stays in memory, and Vitric tries again.
    Unsaved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentEvent {
    /// The state or the error changed. The tab bar shows them.
    Changed,
    Saved,
    SaveFailed,
    /// *[Close]* on the banner of a deleted note. The workspace closes the tab without
    /// a save.
    CloseRequested,
}

pub struct Document {
    pub(crate) path: VaultPath,
    pub(crate) vault: Vault,
    /// Where recovery copies go when saves fail. `None` when Vitric has no local data
    /// folder.
    pub(crate) recovery: Option<RecoveryStore>,
    /// A recovery copy of this note exists.
    pub(crate) has_recovery_copy: bool,
    pub(crate) editor: Entity<Editor>,
    pub(crate) state: DocumentState,
    /// The buffer version that the file on disk has. `None` when the disk does not have
    /// the text of the editor.
    pub(crate) saved_version: Option<u64>,
    /// The `content_hash` of the file on disk, as Vitric last read or wrote it.
    pub(crate) disk_hash: u64,
    /// Failed saves in sequence.
    pub(crate) failures: u32,
    pub(crate) last_error: Option<String>,
    pub(crate) autosave: Option<Task<()>>,
    pub(crate) saving: Option<Task<()>>,
    /// A save request that arrived during a save. It runs when that save ends.
    pub(crate) save_queued: bool,
    /// `flush` callers that wait for the end of the saves.
    pub(crate) waiters: Vec<oneshot::Sender<bool>>,
    /// The disk version in `Conflict`, for *[Load theirs]*.
    pub(crate) theirs: Option<NoteFile>,
    /// A watcher event arrived during a save. The check runs when the save ends.
    pub(crate) check_after_save: bool,
    pub(crate) checking: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<DocumentEvent> for Document {}

impl Document {
    /// A document for `note`, which Vitric read from `path`.
    pub fn new(
        path: VaultPath,
        note: NoteFile,
        vault: Vault,
        recovery: Option<RecoveryStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer = Buffer::from_text(&note.text, note.has_bom);
        let version = buffer.version();
        let editor = cx.new(|cx| Editor::full(buffer, cx));
        let subscription = cx.subscribe(&editor, Self::on_editor_event);
        Self {
            path,
            vault,
            recovery,
            has_recovery_copy: false,
            editor,
            state: DocumentState::Clean,
            saved_version: Some(version),
            disk_hash: note.hash,
            failures: 0,
            last_error: None,
            autosave: None,
            saving: None,
            save_queued: false,
            waiters: Vec::new(),
            theirs: None,
            check_after_save: false,
            checking: None,
            _subscription: subscription,
        }
    }

    /// A document with the text of a recovery copy (spec section 6.3). It is `Dirty`, and
    /// autosave writes it. When the file on disk changed after the copy started, or is
    /// different from `base_hash`, it is a `Conflict`.
    pub fn recovered(
        path: VaultPath,
        bytes: &[u8],
        base_hash: u64,
        disk: Option<NoteFile>,
        vault: Vault,
        recovery: Option<RecoveryStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (has_bom, body) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
            Some(body) => (true, body),
            None => (false, bytes),
        };
        let note = NoteFile {
            text: String::from_utf8_lossy(body).into_owned(),
            has_bom,
            hash: base_hash,
        };
        let mut document = Self::new(path, note, vault, recovery, cx);
        document.saved_version = None;
        document.has_recovery_copy = true;
        match disk {
            Some(disk) if disk.hash != base_hash => {
                document.theirs = Some(disk);
                document.state = DocumentState::Conflict;
            }
            _ => {
                document.state = DocumentState::Dirty;
                document.schedule_save(AUTOSAVE_DELAY, cx);
            }
        }
        document
    }

    pub fn path(&self) -> &VaultPath {
        &self.path
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    pub fn state(&self) -> DocumentState {
        self.state
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// After a rename of the note or of a folder above it.
    pub fn set_path(&mut self, path: VaultPath, cx: &mut Context<Self>) {
        self.path = path;
        cx.emit(DocumentEvent::Changed);
        cx.notify();
    }

    /// The note name without `.md`, for the tab.
    pub fn title(&self) -> String {
        note_title(&self.path)
    }

    /// True when the editor has text that the file on disk does not have.
    pub fn needs_save(&self, cx: &App) -> bool {
        self.saved_version != Some(self.editor.read(cx).buffer().version())
    }

    /// True after `FAILURES_BEFORE_BANNER` failed saves in sequence.
    pub fn shows_error_banner(&self) -> bool {
        self.state == DocumentState::Unsaved && self.failures >= FAILURES_BEFORE_BANNER
    }

    /// Saves now, if the editor has changes. Tab switch and window focus loss call this.
    /// During a save, the request waits in one queue slot. In `Conflict` and `Deleted`,
    /// autosave stops, so this does nothing.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, DocumentState::Conflict | DocumentState::Deleted)
            || !self.needs_save(cx)
        {
            return;
        }
        if self.saving.is_some() {
            self.save_queued = true;
            return;
        }
        self.autosave = None;
        let buffer = self.editor.read(cx).buffer();
        let version = buffer.version();
        let snapshot = buffer.snapshot();
        let has_bom = buffer.has_bom();
        let vault = self.vault.clone();
        let path = self.path.clone();
        self.set_state(DocumentState::Saving, cx);
        self.saving = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // A rope clone shares nodes, so the bytes are made here and typing
                    // does not wait.
                    let bytes = vitric_text::rope_to_bytes(&snapshot, has_bom);
                    vault.write_note(&path, &bytes)
                })
                .await;
            this.update(cx, |this, cx| this.finish_save(version, result, cx))
                .ok();
        }));
    }

    /// Saves now, and resolves when no save is in progress: `true` when the file on disk
    /// has the text of the editor.
    pub fn flush(&mut self, cx: &mut Context<Self>) -> impl Future<Output = bool> + use<> {
        self.save(cx);
        let (tx, rx) = oneshot::channel();
        if self.saving.is_some() {
            self.waiters.push(tx);
        } else {
            tx.send(!self.needs_save(cx)).ok();
        }
        async move { rx.await.unwrap_or(false) }
    }

    fn finish_save(
        &mut self,
        version: u64,
        result: Result<WriteStamp, VaultError>,
        cx: &mut Context<Self>,
    ) {
        self.saving = None;
        match result {
            Ok(stamp) => {
                if std::mem::take(&mut self.has_recovery_copy) {
                    self.remove_recovery_copy(cx);
                }
                self.disk_hash = stamp.hash;
                self.saved_version = Some(version);
                self.failures = 0;
                self.last_error = None;
                if matches!(self.state, DocumentState::Saving | DocumentState::Unsaved) {
                    let state = if self.needs_save(cx) {
                        DocumentState::Dirty
                    } else {
                        DocumentState::Clean
                    };
                    self.set_state(state, cx);
                }
                cx.emit(DocumentEvent::Saved);
            }
            Err(error) => {
                self.failures += 1;
                log::warn!("cannot save {}: {error}", self.path);
                self.last_error = Some(error.to_string());
                if self.state == DocumentState::Saving {
                    self.set_state(DocumentState::Unsaved, cx);
                }
                self.schedule_save(RETRY_DELAY, cx);
                if self.failures >= FAILURES_BEFORE_BANNER || !self.vault.root().exists() {
                    self.write_recovery_copy(cx).detach();
                }
                cx.emit(DocumentEvent::SaveFailed);
                cx.notify();
            }
        }
        if std::mem::take(&mut self.save_queued) {
            self.save(cx);
        }
        if self.saving.is_none() && std::mem::take(&mut self.check_after_save) {
            self.check_disk(cx);
        }
        if self.saving.is_none() {
            let saved = !self.needs_save(cx);
            for waiter in self.waiters.drain(..) {
                waiter.send(saved).ok();
            }
        }
    }

    /// Writes the editor text to the recovery copy of this note, outside the vault.
    /// Resolves to `true` when the copy is on disk.
    pub fn write_recovery_copy(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let Some(store) = self.recovery.clone() else {
            return Task::ready(false);
        };
        let buffer = self.editor.read(cx).buffer();
        let snapshot = buffer.snapshot();
        let has_bom = buffer.has_bom();
        let path = self.path.clone();
        let base_hash = self.disk_hash;
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move {
                    let bytes = vitric_text::rope_to_bytes(&snapshot, has_bom);
                    store.save(&path, &bytes, base_hash)
                })
                .await;
            match saved {
                Ok(()) => {
                    this.update(cx, |this, _| this.has_recovery_copy = true)
                        .ok();
                    true
                }
                Err(error) => {
                    log::error!("cannot write the recovery copy: {error}");
                    false
                }
            }
        })
    }

    fn remove_recovery_copy(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.recovery.clone() else {
            return;
        };
        let path = self.path.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = store.remove(&path) {
                    log::warn!("cannot delete the recovery copy of {path}: {error}");
                }
            })
            .detach();
    }

    /// Reads the file again after a watcher event, and compares it with the version that
    /// Vitric last read or wrote (spec section 6.2):
    ///
    /// - the same hash: Vitric wrote it, so nothing happens
    /// - `Clean`: the editor reloads the text as one undoable step
    /// - `Dirty`, `Saving` or `Unsaved`: `Conflict`, and autosave stops
    /// - the file is gone: `Deleted`, and autosave stops
    ///
    /// During a save, the check waits until the save ends.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            self.check_after_save = true;
            return;
        }
        let vault = self.vault.clone();
        let path = self.path.clone();
        self.checking = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { vault.read_note(&path) })
                .await;
            this.update(cx, |this, cx| this.finish_check(read, cx)).ok();
        }));
    }

    fn finish_check(&mut self, read: Result<NoteFile, VaultError>, cx: &mut Context<Self>) {
        self.checking = None;
        if self.saving.is_some() {
            // A save started after the read. Its result decides, so check again after it.
            self.check_after_save = true;
            return;
        }
        match read {
            Ok(note) if note.hash == self.disk_hash => {
                // The file came back with the text that Vitric knows.
                if self.state == DocumentState::Deleted {
                    let state = match self.needs_save(cx) {
                        true => DocumentState::Dirty,
                        false => DocumentState::Clean,
                    };
                    self.set_state(state, cx);
                    if state == DocumentState::Dirty {
                        self.schedule_save(AUTOSAVE_DELAY, cx);
                    }
                }
            }
            Ok(note) => {
                if self.needs_save(cx) {
                    self.theirs = Some(note);
                    self.autosave = None;
                    self.set_state(DocumentState::Conflict, cx);
                    cx.notify();
                } else {
                    self.reload(note, cx);
                }
            }
            Err(VaultError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                if self.vault.root().exists() {
                    self.autosave = None;
                    self.set_state(DocumentState::Deleted, cx);
                } else if self.needs_save(cx) {
                    // The vault folder is gone, for example a removed USB drive, not the
                    // file. The save fails, and the failure writes a recovery copy.
                    self.save(cx);
                }
            }
            Err(error) => log::warn!("cannot read {} again: {error}", self.path),
        }
    }

    /// Replaces the editor text with `note` as one undoable step. The state is `Clean`.
    fn reload(&mut self, note: NoteFile, cx: &mut Context<Self>) {
        let version = self.editor.update(cx, |editor, cx| {
            editor.reload(&note.text, cx);
            editor.buffer().version()
        });
        self.saved_version = Some(version);
        self.disk_hash = note.hash;
        self.theirs = None;
        self.autosave = None;
        self.set_state(DocumentState::Clean, cx);
    }

    /// *[Keep mine]* in a conflict: writes the editor text now.
    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if self.state != DocumentState::Conflict {
            return;
        }
        self.theirs = None;
        self.saved_version = None;
        self.set_state(DocumentState::Dirty, cx);
        self.save(cx);
    }

    /// *[Load theirs]* in a conflict: reloads the disk version as one undoable step.
    pub fn load_theirs(&mut self, cx: &mut Context<Self>) {
        if self.state != DocumentState::Conflict {
            return;
        }
        if let Some(note) = self.theirs.take() {
            self.reload(note, cx);
        }
    }

    /// *[Save again]* for a deleted note: writes the editor text to the same path.
    pub fn save_again(&mut self, cx: &mut Context<Self>) {
        if self.state != DocumentState::Deleted {
            return;
        }
        self.saved_version = None;
        self.set_state(DocumentState::Dirty, cx);
        self.save(cx);
    }

    /// *[Close]* for a deleted note.
    pub fn close_deleted(&mut self, cx: &mut Context<Self>) {
        cx.emit(DocumentEvent::CloseRequested);
    }

    /// Starts the autosave timer again. A running timer stops.
    fn schedule_save(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| this.save(cx)).ok();
        }));
    }

    fn on_editor_event(&mut self, _: Entity<Editor>, event: &EditorEvent, cx: &mut Context<Self>) {
        if *event != EditorEvent::Edited {
            return;
        }
        match self.state {
            DocumentState::Conflict | DocumentState::Deleted => return,
            DocumentState::Clean => self.set_state(DocumentState::Dirty, cx),
            DocumentState::Dirty | DocumentState::Saving | DocumentState::Unsaved => {}
        }
        self.schedule_save(AUTOSAVE_DELAY, cx);
    }

    pub(crate) fn set_state(&mut self, state: DocumentState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.emit(DocumentEvent::Changed);
            cx.notify();
        }
    }
}

/// The file name without `.md`.
pub fn note_title(path: &VaultPath) -> String {
    let name = path.file_name();
    match path.is_markdown() {
        true => name[..name.len() - 3].to_owned(),
        false => name.to_owned(),
    }
}

impl Focusable for Document {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for Document {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let banner = match self.state {
            DocumentState::Conflict => Some(
                banner("This note changed on disk, and your changes are not saved.")
                    .child(
                        button("keep-mine", "Keep mine")
                            .on_click(cx.listener(|this, _, _, cx| this.keep_mine(cx))),
                    )
                    .child(
                        button("load-theirs", "Load theirs")
                            .on_click(cx.listener(|this, _, _, cx| this.load_theirs(cx))),
                    ),
            ),
            DocumentState::Deleted => Some(
                banner("This note was deleted on disk.")
                    .child(
                        button("save-again", "Save again")
                            .on_click(cx.listener(|this, _, _, cx| this.save_again(cx))),
                    )
                    .child(
                        button("close-deleted", "Close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_deleted(cx))),
                    ),
            ),
            _ if self.shows_error_banner() => Some(banner(format!(
                "Not saved: {}. Vitric tries again.",
                self.last_error.as_deref().unwrap_or("unknown error")
            ))),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(banner)
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
    }
}

/// A warning line above the editor or the workspace.
pub(crate) fn banner(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .bg(rgb(theme::WARNING_BACKGROUND))
        .border_b_1()
        .border_color(rgb(theme::WARNING_BORDER))
        .text_color(rgb(theme::TEXT))
        .child(message.into())
}
