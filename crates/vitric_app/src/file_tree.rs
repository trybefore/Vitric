//! The file tree panel: folders, notes and other files of the vault (spec section 4).
//!
//! The panel shows the `Tree` that the workspace gives it. It does no file I/O. A click or
//! a menu item sends a `FileTreeEvent`, and the workspace does the work.

use std::collections::HashSet;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, actions, anchored, deferred, div, prelude::*, px, rgb,
    uniform_list,
};
use vitric_editor::{Editor, EditorEvent};
use vitric_text::Selection;
use vitric_vault::{EntryKind, Tree, VaultPath};

use crate::theme;

actions!(file_tree, [RenameSelected, DeleteSelected]);

const ROW_HEIGHT: f32 = 24.;
const INDENT: f32 = 14.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTreeEvent {
    /// A click on a note.
    Open(VaultPath),
    /// A click on another file. The workspace opens it in the default OS app.
    OpenOther(VaultPath),
    /// A new note in this folder.
    NewNote(VaultPath),
    /// A new folder in this folder.
    NewFolder(VaultPath),
    /// The user confirmed a new name. The field stays open until the workspace calls
    /// `finish_rename` or `set_rename_error`.
    Rename {
        from: VaultPath,
        new_name: String,
    },
    Delete(VaultPath),
}

/// One visible line of the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: VaultPath,
    pub kind: EntryKind,
    pub depth: usize,
}

struct RenameField {
    path: VaultPath,
    editor: Entity<Editor>,
    /// The extension that the field does not show, for example `.md`.
    hidden_extension: String,
    error: Option<String>,
    /// A `Rename` event is out, and the workspace has not answered yet.
    pending: bool,
    _subscriptions: [Subscription; 2],
}

pub struct FileTree {
    /// `None` until the first scan is complete.
    tree: Option<Tree>,
    expanded: HashSet<VaultPath>,
    selected: Option<VaultPath>,
    rows: Vec<Row>,
    rename: Option<RenameField>,
    context_menu: Option<(Point<Pixels>, VaultPath)>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl FileTree {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tree: None,
            expanded: HashSet::new(),
            selected: None,
            rows: Vec::new(),
            rename: None,
            context_menu: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn selected(&self) -> Option<&VaultPath> {
        self.selected.as_ref()
    }

    pub fn rename_field(&self) -> Option<&Entity<Editor>> {
        self.rename.as_ref().map(|r| &r.editor)
    }

    pub fn rename_error(&self) -> Option<&str> {
        self.rename.as_ref().and_then(|r| r.error.as_deref())
    }

    /// Shows `tree`, for example after a scan.
    pub fn set_tree(&mut self, tree: Tree, cx: &mut Context<Self>) {
        self.tree = Some(tree);
        self.refresh(cx);
    }

    /// Changes the tree, for example with a watcher event or the result of a file action.
    pub fn update_tree(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Tree)) {
        if let Some(tree) = self.tree.as_mut() {
            change(tree);
            self.refresh(cx);
        }
    }

    /// Opens the parent folders of `path` and selects it.
    pub fn reveal(&mut self, path: &VaultPath, cx: &mut Context<Self>) {
        let mut parent = path.parent();
        while let Some(folder) = parent.filter(|p| !p.is_root()) {
            parent = folder.parent();
            self.expanded.insert(folder);
        }
        self.selected = Some(path.clone());
        self.refresh(cx);
        if let Some(ix) = self.rows.iter().position(|r| r.path == *path) {
            self.scroll
                .scroll_to_item(ix, gpui::ScrollStrategy::Nearest);
        }
    }

    /// A click on a row: a folder opens or closes, a file opens.
    pub fn click_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        self.context_menu = None;
        self.selected = Some(row.path.clone());
        window.focus(&self.focus_handle, cx);
        match row.kind {
            EntryKind::Folder => {
                if !self.expanded.remove(&row.path) {
                    self.expanded.insert(row.path);
                }
                self.refresh(cx);
            }
            EntryKind::Note => cx.emit(FileTreeEvent::Open(row.path)),
            EntryKind::Other => cx.emit(FileTreeEvent::OpenOther(row.path)),
        }
        cx.notify();
    }

    /// The folder for a new item: the selected folder, the folder of the selected file,
    /// or the vault root.
    fn target_folder(&self) -> VaultPath {
        let Some(selected) = &self.selected else {
            return VaultPath::root();
        };
        match self.tree.as_ref().and_then(|t| t.get(selected)) {
            Some(EntryKind::Folder) => selected.clone(),
            _ => selected.parent().unwrap_or_default(),
        }
    }

    pub fn new_note(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.emit(FileTreeEvent::NewNote(self.target_folder()));
    }

    pub fn new_folder(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.emit(FileTreeEvent::NewFolder(self.target_folder()));
    }

    /// Shows a name field on the row of `path`. A note shows its name without `.md`.
    pub fn start_rename(&mut self, path: VaultPath, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.reveal(&path, cx);
        let name = path.file_name().to_owned();
        let is_note = self.tree.as_ref().and_then(|t| t.get(&path)) == Some(EntryKind::Note);
        let (shown, hidden_extension) = match is_note {
            true => {
                let (stem, extension) = name.split_at(name.len() - 3);
                (stem.to_owned(), extension.to_owned())
            }
            false => (name, String::new()),
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(cx);
            editor.set_text(&shown, cx);
            editor.set_selection(
                Selection {
                    anchor: 0,
                    head: shown.chars().count(),
                },
                cx,
            );
            editor
        });
        let subscriptions = [
            cx.subscribe_in(&editor, window, Self::on_rename_event),
            // A click outside the field confirms the name.
            cx.on_blur(&editor.focus_handle(cx), window, |this, _, cx| {
                this.confirm_rename(cx)
            }),
        ];
        window.focus(&editor.focus_handle(cx), cx);
        self.rename = Some(RenameField {
            path,
            editor,
            hidden_extension,
            error: None,
            pending: false,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Shows an inline error in the rename field. Nothing changed on disk.
    pub fn set_rename_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(rename) = self.rename.as_mut() {
            rename.error = Some(error);
            rename.pending = false;
            cx.notify();
        }
    }

    /// Closes the rename field.
    pub fn finish_rename(&mut self, cx: &mut Context<Self>) {
        self.rename = None;
        cx.notify();
    }

    /// The path that the rename field is for.
    pub fn renaming(&self) -> Option<&VaultPath> {
        self.rename.as_ref().map(|r| &r.path)
    }

    /// Sends the typed name, unless a `Rename` event is already out or the field shows an
    /// error for this name.
    fn confirm_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.rename.as_mut() else {
            return;
        };
        if rename.pending || rename.error.is_some() {
            return;
        }
        rename.pending = true;
        let typed = rename.editor.read(cx).text();
        let new_name = format!("{}{}", typed.trim(), rename.hidden_extension);
        let from = rename.path.clone();
        cx.emit(FileTreeEvent::Rename { from, new_name });
    }

    fn on_rename_event(
        &mut self,
        _: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rename) = self.rename.as_mut() else {
            return;
        };
        match event {
            EditorEvent::Confirm | EditorEvent::ConfirmPrevious => {
                // Enter after an error tries the same name again.
                rename.error = None;
                self.confirm_rename(cx);
            }
            EditorEvent::Cancel => {
                self.rename = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            EditorEvent::Edited => {
                if rename.error.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    fn rename_selected(&mut self, _: &RenameSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected.clone() {
            self.start_rename(path, window, cx);
        }
    }

    fn delete_selected(&mut self, _: &DeleteSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected.clone() {
            self.delete(path, cx);
        }
    }

    fn delete(&mut self, path: VaultPath, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.emit(FileTreeEvent::Delete(path));
    }

    /// Builds the rows again from the tree, the open folders and the selection.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        if let Some(tree) = &self.tree {
            self.expanded
                .retain(|p| tree.get(p) == Some(EntryKind::Folder));
            if self
                .selected
                .as_ref()
                .is_some_and(|p| tree.get(p).is_none())
            {
                self.selected = None;
            }
            let mut stack: Vec<(VaultPath, EntryKind, usize)> = tree
                .children(&VaultPath::root())
                .into_iter()
                .rev()
                .map(|(p, k)| (p, k, 0))
                .collect();
            while let Some((path, kind, depth)) = stack.pop() {
                if kind == EntryKind::Folder && self.expanded.contains(&path) {
                    stack.extend(
                        tree.children(&path)
                            .into_iter()
                            .rev()
                            .map(|(p, k)| (p, k, depth + 1)),
                    );
                }
                self.rows.push(Row { path, kind, depth });
            }
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[ix];
        let selected = self.selected.as_ref() == Some(&row.path);
        let label: SharedString = match row.kind {
            EntryKind::Folder if self.expanded.contains(&row.path) => {
                format!("▾ {}", row.path.file_name()).into()
            }
            EntryKind::Folder => format!("▸ {}", row.path.file_name()).into(),
            EntryKind::Note => crate::document::note_title(&row.path).into(),
            EntryKind::Other => row.path.file_name().to_owned().into(),
        };
        let path = row.path.clone();
        div()
            .id(ix)
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .pl(px(8. + INDENT * row.depth as f32))
            .pr_2()
            .when(row.kind == EntryKind::Other, |d| {
                d.text_color(rgb(theme::MUTED_TEXT))
            })
            .when(selected, |d| d.bg(rgb(theme::SELECTED)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(theme::HOVER))))
            .on_click(cx.listener(move |this, _, window, cx| this.click_row(ix, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.selected = Some(path.clone());
                    this.context_menu = Some((event.position, path.clone()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(div().truncate().child(label))
    }

    fn render_context_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (position, path) = self.context_menu.clone()?;
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .hover(|s| s.bg(rgb(theme::HOVER)))
                .child(label)
        };
        let rename_path = path.clone();
        let menu = div()
            .flex()
            .flex_col()
            .py_1()
            .min_w(px(160.))
            .bg(rgb(theme::BACKGROUND))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
            .child(
                item("menu-new-note", "New note")
                    .on_click(cx.listener(|this, _, _, cx| this.new_note(cx))),
            )
            .child(
                item("menu-new-folder", "New folder")
                    .on_click(cx.listener(|this, _, _, cx| this.new_folder(cx))),
            )
            .child(item("menu-rename", "Rename").on_click(cx.listener(
                move |this, _, window, cx| this.start_rename(rename_path.clone(), window, cx),
            )))
            .child(
                item("menu-delete", "Delete")
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(path.clone(), cx))),
            );
        Some(deferred(anchored().position(position).child(menu)).with_priority(1))
    }
}

impl Focusable for FileTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .rounded_sm()
                .hover(|s| s.bg(rgb(theme::HOVER)))
                .child(label)
        };
        let body = match &self.tree {
            None => div()
                .p_2()
                .text_color(rgb(theme::MUTED_TEXT))
                .child("Reading the vault…")
                .into_any_element(),
            Some(_) => uniform_list(
                "file-tree-rows",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element(),
        };
        // The rename field is taller than a row, so it shows above the list. The row
        // stays selected.
        let rename = self.rename.as_ref().map(|rename| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_b_1()
                .border_color(rgb(theme::BORDER))
                .child(format!("Rename {}", rename.path.file_name()))
                .child(
                    div()
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .child(rename.editor.clone()),
                )
                .children(
                    rename
                        .error
                        .clone()
                        .map(|error| div().text_color(rgb(theme::ERROR_TEXT)).child(error)),
                )
        });
        div()
            .key_context("FileTree")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::rename_selected))
            .on_action(cx.listener(Self::delete_selected))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::PANEL))
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .px_1()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .child(
                        header_button("new-note", "+ Note")
                            .on_click(cx.listener(|this, _, _, cx| this.new_note(cx))),
                    )
                    .child(
                        header_button("new-folder", "+ Folder")
                            .on_click(cx.listener(|this, _, _, cx| this.new_folder(cx))),
                    ),
            )
            .children(rename)
            .child(body)
            .children(self.render_context_menu(cx))
    }
}
