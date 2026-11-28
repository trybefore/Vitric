use std::ops::Range;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyContext,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    Subscription, Window, div, point, prelude::*, px, rgb,
};
use vitric_text::{Buffer, Edit, Point as TextPoint, Rope, Selection, Transaction, movement};

use crate::actions::*;
use crate::element::EditorElement;
use crate::layout::{TextParams, byte_to_char, char_to_byte, line_content, rows_in, shape};
use crate::rows::LineRows;

/// What the editor tells its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// The user changed the text: typing, delete, paste, cut, undo or redo.
    /// Changes that the owner makes with `reload` or `set_text` do not send it.
    Edited,
    /// Enter in a single-line editor.
    Confirm,
    /// Shift+Enter in a single-line editor.
    ConfirmPrevious,
    /// Escape in a single-line editor.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A note editor: many lines, soft wrap, find bar.
    Full,
    /// One line, for example the find query or a rename field. Line breaks become spaces.
    SingleLine,
}

/// The find bar state of a full editor.
pub(crate) struct FindState {
    pub query: Entity<Editor>,
    pub matches: Vec<Range<usize>>,
    pub active: Option<usize>,
    _subscription: Subscription,
}

/// The lines that the last paint showed.
pub(crate) struct VisibleLine {
    pub line: usize,
    /// The char offset of the line start.
    pub start: usize,
    /// The line text without its line ending.
    pub text: String,
    /// The y position of the line top, from the document top.
    pub top: Pixels,
    pub shaped: gpui::WrappedLine,
}

pub(crate) struct LayoutState {
    pub params: TextParams,
    /// Where the text starts on screen, after padding.
    pub text_bounds: Bounds<Pixels>,
    pub lines: Vec<VisibleLine>,
}

pub struct Editor {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) buffer: Buffer,
    pub(crate) selection: Selection,
    /// The IME composition range, in chars.
    pub(crate) marked: Option<Range<usize>>,
    pub(crate) composition: Option<crate::input::Composition>,
    pub(crate) mode: Mode,
    /// The x position that up and down keep, so the cursor does not drift on short lines.
    pub(crate) goal_x: Option<Pixels>,
    pub(crate) rows: LineRows,
    pub(crate) scroll_y: Pixels,
    pub(crate) autoscroll: bool,
    pub(crate) layout: Option<LayoutState>,
    pub(crate) find: Option<FindState>,
    pub(crate) selecting: bool,
    /// The time of the last layout and paint, for the keystroke benchmark.
    pub(crate) last_frame_cost: Option<Duration>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Editor {
    /// A full note editor for `buffer`.
    pub fn full(buffer: Buffer, cx: &mut Context<Self>) -> Self {
        Self::new(buffer, Mode::Full, cx)
    }

    /// An empty single-line editor.
    pub fn single_line(cx: &mut Context<Self>) -> Self {
        Self::new(Buffer::from_text("", false), Mode::SingleLine, cx)
    }

    fn new(buffer: Buffer, mode: Mode, cx: &mut Context<Self>) -> Self {
        let rows = LineRows::new(buffer.rope().len_lines());
        Self {
            focus_handle: cx.focus_handle(),
            buffer,
            selection: Selection::cursor(0),
            marked: None,
            composition: None,
            mode,
            goal_x: None,
            rows,
            scroll_y: px(0.),
            autoscroll: true,
            layout: None,
            find: None,
            selecting: false,
            last_frame_cost: None,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> String {
        self.buffer.rope().to_string()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The time of the last layout and paint of this editor.
    pub fn last_frame_cost(&self) -> Option<Duration> {
        self.last_frame_cost
    }

    pub fn set_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let len = self.rope().len_chars();
        self.selection = Selection {
            anchor: selection.anchor.min(len),
            head: selection.head.min(len),
        };
        self.goal_x = None;
        self.autoscroll = true;
        cx.notify();
    }

    /// Replaces all text with `text` from disk, as one undoable step. The cursor keeps its
    /// line and column, clamped to the new text. It does not send `Edited`.
    pub fn reload(&mut self, text: &str, cx: &mut Context<Self>) {
        let point = vitric_text::point_of(self.rope(), self.selection.head);
        let tx = Transaction::replace_all(self.rope(), text, self.selection, self.selection);
        self.buffer.apply(tx);
        let head = vitric_text::offset_of(self.rope(), point);
        self.selection = Selection::cursor(head);
        self.after_change(cx);
    }

    /// Replaces all text, with no undo step and no `Edited`. For single-line editors.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = self.clean_input(text);
        self.buffer = Buffer::from_text(&text, false);
        self.selection = Selection::cursor(self.rope().len_chars());
        self.marked = None;
        self.after_change(cx);
    }

    pub(crate) fn rope(&self) -> &Rope {
        self.buffer.rope()
    }

    /// Line breaks become spaces in a single-line editor, and the file's line ending in a
    /// full editor.
    fn clean_input(&self, text: &str) -> String {
        match self.mode {
            Mode::SingleLine => text.replace("\r\n", " ").replace(['\n', '\r'], " "),
            Mode::Full => {
                let ending = self.buffer.line_ending().as_str();
                let lf = text.replace("\r\n", "\n").replace('\r', "\n");
                if ending == "\n" {
                    lf
                } else {
                    lf.replace('\n', ending)
                }
            }
        }
    }

    /// Replaces `range` with `text` as one undoable step, and puts the cursor after it.
    pub(crate) fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let text = self.clean_input(text);
        let start_line = self.rope().char_to_line(range.start);
        let old_end_line = self.rope().char_to_line(range.end);
        let after = range.start + text.chars().count();
        self.buffer.apply(Transaction::new(
            vec![Edit::replace(range, text)],
            self.selection,
            Selection::cursor(after),
        ));
        let new_end_line = self.rope().char_to_line(after);
        self.rows
            .splice(start_line..old_end_line + 1, new_end_line - start_line + 1);
        self.selection = Selection::cursor(after);
        self.goal_x = None;
        self.autoscroll = true;
        self.refresh_find(cx);
        cx.emit(EditorEvent::Edited);
        cx.notify();
    }

    /// Bookkeeping after a change that can touch any line: undo, redo, reload, set_text.
    fn after_change(&mut self, cx: &mut Context<Self>) {
        self.rows.reset(self.rope().len_lines());
        self.goal_x = None;
        self.autoscroll = true;
        self.refresh_find(cx);
        cx.notify();
    }

    fn move_to(&mut self, head: usize, select: bool, cx: &mut Context<Self>) {
        self.selection = if select {
            Selection {
                anchor: self.selection.anchor,
                head,
            }
        } else {
            Selection::cursor(head)
        };
        self.autoscroll = true;
        cx.notify();
    }

    /// Moves the cursor with `step`. With `select`, the selection grows or shrinks.
    fn step(&mut self, select: bool, step: fn(&Rope, usize) -> usize, cx: &mut Context<Self>) {
        self.goal_x = None;
        let head = step(self.rope(), self.selection.head);
        self.move_to(head, select, cx);
    }

    /// Left on a selection goes to its start, as in most editors.
    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.step(false, movement::prev_grapheme, cx);
        } else {
            self.goal_x = None;
            self.move_to(self.selection.range().start, false, cx);
        }
    }
    /// Right on a selection goes to its end.
    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.step(false, movement::next_grapheme, cx);
        } else {
            self.goal_x = None;
            self.move_to(self.selection.range().end, false, cx);
        }
    }
    fn move_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, movement::prev_word_start, cx);
    }
    fn move_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, movement::next_word_end, cx);
    }
    fn move_to_line_start(&mut self, _: &MoveToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, movement::line_start, cx);
    }
    fn move_to_line_end(&mut self, _: &MoveToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, movement::line_end, cx);
    }
    fn move_to_start(&mut self, _: &MoveToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(0, false, cx);
    }
    fn move_to_end(&mut self, _: &MoveToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(self.rope().len_chars(), false, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, movement::prev_grapheme, cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, movement::next_grapheme, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, movement::prev_word_start, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, movement::next_word_end, cx);
    }
    fn select_to_line_start(
        &mut self,
        _: &SelectToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(true, movement::line_start, cx);
    }
    fn select_to_line_end(&mut self, _: &SelectToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, movement::line_end, cx);
    }
    fn select_to_start(&mut self, _: &SelectToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(0, true, cx);
    }
    fn select_to_end(&mut self, _: &SelectToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(self.rope().len_chars(), true, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selection = Selection {
            anchor: 0,
            head: self.rope().len_chars(),
        };
        cx.notify();
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, false, window, cx);
    }
    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, false, window, cx);
    }
    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, true, window, cx);
    }
    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, true, window, cx);
    }

    /// Moves one row up or down. With soft wrap, a row is a visual line, not a logical line.
    fn move_vertically(
        &mut self,
        down: bool,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(params) = self.layout.as_ref().map(|l| l.params.clone()) else {
            // Not painted yet: move by logical line and column.
            let p = vitric_text::point_of(self.rope(), self.selection.head);
            let line = if down {
                p.line + 1
            } else {
                p.line.saturating_sub(1)
            };
            let head = vitric_text::offset_of(
                self.rope(),
                TextPoint {
                    line,
                    column: p.column,
                },
            );
            self.move_to(head, select, cx);
            return;
        };
        let lh = params.line_height;
        let head = self.selection.head;
        let line = self.rope().char_to_line(head);
        let text = line_content(self.rope(), line);
        let shaped = shape(window, &params, &text, None);
        let local = (head - self.rope().line_to_char(line)).min(text.chars().count());
        let pos = shaped
            .position_for_index(char_to_byte(&text, local), lh)
            .unwrap_or_default();
        let row = (pos.y / lh).round() as u32;
        let goal_x = *self.goal_x.get_or_insert(pos.x);

        let last_line = self.rope().len_lines() - 1;
        let (target_line, target_row) = if down {
            if row + 1 < rows_in(&shaped) {
                (line, row + 1)
            } else if line < last_line {
                (line + 1, 0)
            } else {
                self.move_to(self.rope().len_chars(), select, cx);
                return;
            }
        } else if row > 0 {
            (line, row - 1)
        } else if line > 0 {
            let prev = shape(window, &params, &line_content(self.rope(), line - 1), None);
            (line - 1, rows_in(&prev) - 1)
        } else {
            self.move_to(0, select, cx);
            return;
        };

        let target_text = line_content(self.rope(), target_line);
        let target = shape(window, &params, &target_text, None);
        let y = lh * target_row as f32 + lh / 2.;
        let byte = target
            .closest_index_for_position(point(goal_x, y), lh)
            .unwrap_or_else(|i| i);
        let head = self.rope().line_to_char(target_line) + byte_to_char(&target_text, byte);
        self.move_to(head, select, cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let range = if self.selection.is_empty() {
            let head = self.selection.head;
            movement::prev_grapheme(self.rope(), head)..head
        } else {
            self.selection.range()
        };
        if !range.is_empty() {
            self.edit(range, "", cx);
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let range = if self.selection.is_empty() {
            let head = self.selection.head;
            head..movement::next_grapheme(self.rope(), head)
        } else {
            self.selection.range()
        };
        if !range.is_empty() {
            self.edit(range, "", cx);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        let ending = self.buffer.line_ending().as_str();
        self.edit(self.selection.range(), ending, cx);
    }

    fn insert_tab(&mut self, _: &InsertTab, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(self.selection.range(), "\t", cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selection) = self.buffer.undo() {
            self.selection = selection;
            self.after_change(cx);
            cx.emit(EditorEvent::Edited);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selection) = self.buffer.redo() {
            self.selection = selection;
            self.after_change(cx);
            cx.emit(EditorEvent::Edited);
        }
    }

    fn selected_text(&self) -> String {
        self.rope().slice(self.selection.range()).to_string()
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text()));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text()));
            self.edit(self.selection.range(), "", cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.edit(self.selection.range(), &text, cx);
        }
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Confirm);
    }

    fn confirm_previous(&mut self, _: &ConfirmPrevious, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ConfirmPrevious);
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::SingleLine {
            cx.emit(EditorEvent::Cancel);
        } else if self.find.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- find

    fn find_action(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.selected_text();
        let query = match &self.find {
            Some(find) => find.query.clone(),
            None => {
                let query = cx.new(Editor::single_line);
                let subscription = cx.subscribe_in(&query, window, Self::on_query_event);
                self.find = Some(FindState {
                    query: query.clone(),
                    matches: Vec::new(),
                    active: None,
                    _subscription: subscription,
                });
                query
            }
        };
        if !initial.is_empty() && !initial.contains(['\n', '\r']) {
            query.update(cx, |q, cx| q.set_text(&initial, cx));
            self.refresh_find(cx);
        }
        query.update(cx, |q, cx| {
            let len = q.rope().len_chars();
            q.set_selection(
                Selection {
                    anchor: 0,
                    head: len,
                },
                cx,
            );
        });
        window.focus(&query.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_query_event(
        &mut self,
        _: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorEvent::Edited => {
                self.refresh_find(cx);
                self.select_match(self.first_match_from(self.selection.range().start), cx);
            }
            EditorEvent::Confirm => self.find_step(true, cx),
            EditorEvent::ConfirmPrevious => self.find_step(false, cx),
            EditorEvent::Cancel => {
                self.find = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
        }
    }

    /// Finds all matches again, case-insensitive. The active match stays the same match
    /// when it still exists.
    fn refresh_find(&mut self, cx: &App) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let query = find.query.read(cx).text();
        let active = find.active.and_then(|i| find.matches.get(i).cloned());
        find.matches = vitric_text::find_all(self.buffer.rope(), &query, false);
        find.active = active.and_then(|range| find.matches.iter().position(|m| *m == range));
    }

    fn first_match_from(&self, offset: usize) -> Option<usize> {
        let find = self.find.as_ref()?;
        if find.matches.is_empty() {
            return None;
        }
        Some(
            find.matches
                .iter()
                .position(|m| m.start >= offset)
                .unwrap_or(0),
        )
    }

    fn select_match(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.active = index;
        if let Some(range) = index.and_then(|i| find.matches.get(i)).cloned() {
            self.selection = Selection {
                anchor: range.start,
                head: range.end,
            };
            self.autoscroll = true;
        }
        cx.notify();
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let count = find.matches.len();
        if count == 0 {
            return;
        }
        let next = match find.active {
            Some(i) if forward => (i + 1) % count,
            Some(i) => (i + count - 1) % count,
            None if forward => self.first_match_from(self.selection.head).unwrap_or(0),
            None => count - 1,
        };
        self.select_match(Some(next), cx);
    }

    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, cx);
    }

    fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(false, cx);
    }

    // ---------------------------------------------------------------- mouse and scroll

    /// The char offset at a window position, from the last layout.
    pub(crate) fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let lh = layout.params.line_height;
        let first = layout.lines.first()?;
        let y = position.y - layout.text_bounds.top() + self.scroll_y;
        if y < first.top {
            return Some(first.start);
        }
        let line = layout
            .lines
            .iter()
            .rev()
            .find(|l| l.top <= y)
            .unwrap_or(first);
        let local = point(position.x - layout.text_bounds.left(), y - line.top);
        let byte = line
            .shaped
            .closest_index_for_position(local, lh)
            .unwrap_or_else(|i| i);
        Some(line.start + byte_to_char(&line.text, byte))
    }

    pub(crate) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if let Some(offset) = self.offset_at(event.position) {
            self.selecting = true;
            self.goal_x = None;
            self.move_to(offset, event.modifiers.shift, cx);
        }
    }

    pub(crate) fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting
            && event.pressed_button == Some(MouseButton::Left)
            && let Some(offset) = self.offset_at(event.position)
        {
            self.move_to(offset, true, cx);
        }
    }

    pub(crate) fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    pub(crate) fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lh = self
            .layout
            .as_ref()
            .map_or(px(20.), |l| l.params.line_height);
        let delta = event.delta.pixel_delta(lh);
        self.scroll_y = (self.scroll_y - delta.y).max(px(0.));
        cx.notify();
    }

    fn key_context(&self, cx: &App) -> KeyContext {
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("Editor");
        context.set(
            "mode",
            match self.mode {
                Mode::Full => "full",
                Mode::SingleLine => "single_line",
            },
        );
        context
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find_bar = self.find.as_ref().map(|find| {
            let label = match (find.active, find.matches.len()) {
                (_, 0) => "No results".to_owned(),
                (Some(i), n) => format!("{} of {n}", i + 1),
                (None, n) => format!("{n} results"),
            };
            div()
                .flex()
                .flex_row()
                .gap_2()
                .items_center()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(rgb(0xdddddd))
                .child(
                    div()
                        .w(px(280.))
                        .border_1()
                        .border_color(rgb(0xbbbbbb))
                        .child(find.query.clone()),
                )
                .child(div().text_color(rgb(0x666666)).child(label))
        });
        div()
            .key_context(self.key_context(cx))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::move_to_line_start))
            .on_action(cx.listener(Self::move_to_line_end))
            .on_action(cx.listener(Self::move_to_start))
            .on_action(cx.listener(Self::move_to_end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_to_line_start))
            .on_action(cx.listener(Self::select_to_line_end))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::insert_tab))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::find_action))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::confirm_previous))
            .on_action(cx.listener(Self::cancel))
            // Fixed colors until themes arrive in stage 5.
            .bg(rgb(0xffffff))
            .text_color(rgb(0x1f2328))
            .text_size(px(15.))
            .flex()
            .flex_col()
            .when(self.mode == Mode::Full, |d| d.size_full())
            .when(self.mode == Mode::SingleLine, |d| d.w_full())
            .children(find_bar)
            .child(EditorElement::new(cx.entity()))
    }
}
