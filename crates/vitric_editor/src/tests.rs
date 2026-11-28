//! GPUI tests for the editor. They run without a display on GPUI's test platform.
//! Tests dispatch actions, not keys, where the key differs between operating systems.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, ClipboardItem, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext,
    point, px, size,
};
use vitric_text::{Buffer, Selection};

use crate::actions::*;
use crate::editor::{Editor, EditorEvent};
use crate::layout::char_to_byte;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    cx.update(crate::init);
    let text = text.to_owned();
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::full(Buffer::from_text(&text, false), cx));
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
    cx.run_until_parked();
    (editor, cx)
}

fn text(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, _| e.text())
}

fn head(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |e, _| e.selection().head)
}

fn set_cursor(editor: &Entity<Editor>, offset: usize, cx: &mut VisualTestContext) {
    editor.update(cx, |e, cx| e.set_selection(Selection::cursor(offset), cx));
    cx.run_until_parked();
}

/// Counts `Edited` events.
fn count_edits(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Rc<RefCell<usize>> {
    let count = Rc::new(RefCell::new(0));
    let c = count.clone();
    cx.update(|_, cx| {
        cx.subscribe(editor, move |_, event: &EditorEvent, _| {
            if *event == EditorEvent::Edited {
                *c.borrow_mut() += 1;
            }
        })
        .detach();
    });
    count
}

#[gpui::test]
fn typing_goes_through_the_input_handler(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "");
    let edits = count_edits(&editor, cx);
    cx.simulate_input("héllo");
    cx.simulate_keystrokes("left backspace enter");
    assert_eq!(text(&editor, cx), "hél\no");
    assert_eq!(*edits.borrow(), 7);
}

#[gpui::test]
fn enter_inserts_the_file_line_ending(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "a\r\nb");
    cx.simulate_keystrokes("right enter");
    assert_eq!(text(&editor, cx), "a\r\n\r\nb");
}

#[gpui::test]
fn left_and_right_never_stop_inside_crlf_or_an_emoji(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "a\r\n👍🏽");
    let mut stops = vec![head(&editor, cx)];
    for _ in 0..4 {
        cx.dispatch_action(MoveRight);
        stops.push(head(&editor, cx));
    }
    assert_eq!(stops, vec![0, 1, 3, 5, 5]);
}

#[gpui::test]
fn word_line_and_document_movement(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "foo bar\nbaz");
    cx.dispatch_action(MoveWordRight);
    assert_eq!(head(&editor, cx), 3);
    cx.dispatch_action(MoveToLineEnd);
    assert_eq!(head(&editor, cx), 7);
    cx.dispatch_action(MoveToEnd);
    assert_eq!(head(&editor, cx), 11);
    cx.dispatch_action(MoveWordLeft);
    assert_eq!(head(&editor, cx), 8);
    cx.dispatch_action(MoveToLineStart);
    assert_eq!(head(&editor, cx), 8);
    cx.dispatch_action(MoveToStart);
    assert_eq!(head(&editor, cx), 0);
}

#[gpui::test]
fn typing_replaces_the_selection(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "hello world");
    cx.simulate_keystrokes("shift-right shift-right shift-right shift-right shift-right");
    cx.simulate_input("HOWDY");
    assert_eq!(text(&editor, cx), "HOWDY world");
    cx.dispatch_action(SelectAll);
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&editor, cx), "");
}

#[gpui::test]
fn left_on_a_selection_goes_to_its_start(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "abcdef");
    set_cursor(&editor, 2, cx);
    cx.dispatch_action(SelectRight);
    cx.dispatch_action(SelectRight);
    cx.dispatch_action(MoveLeft);
    assert_eq!(
        editor.read_with(cx, |e, _| e.selection()),
        Selection::cursor(2)
    );
}

#[gpui::test]
fn undo_and_redo_with_the_keyboard(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "base");
    cx.dispatch_action(MoveToEnd);
    cx.simulate_input(" text");
    let edits = count_edits(&editor, cx);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&editor, cx), "base");
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(text(&editor, cx), "base text");
    assert_eq!(*edits.borrow(), 2);
}

#[gpui::test]
fn copy_cut_and_paste(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "abc");
    cx.dispatch_action(SelectAll);
    cx.dispatch_action(Copy);
    cx.dispatch_action(MoveToEnd);
    cx.dispatch_action(Paste);
    assert_eq!(text(&editor, cx), "abcabc");
    cx.dispatch_action(SelectLeft);
    cx.dispatch_action(Cut);
    assert_eq!(text(&editor, cx), "abcab");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("c")
    );
}

#[gpui::test]
fn paste_uses_the_file_line_ending(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "x\r\ny");
    cx.write_to_clipboard(ClipboardItem::new_string("1\n2\r\n3".into()));
    cx.dispatch_action(Paste);
    assert_eq!(text(&editor, cx), "1\r\n2\r\n3x\r\ny");
}

#[gpui::test]
fn ime_composition_is_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "x");
    cx.dispatch_action(MoveToEnd);
    editor.update_in(cx, |e, window, cx| {
        use gpui::EntityInputHandler;
        e.replace_and_mark_text_in_range(None, "に", None, window, cx);
        e.replace_and_mark_text_in_range(None, "にほ", None, window, cx);
        assert_eq!(e.marked, Some(1..3));
        e.replace_text_in_range(None, "日本", window, cx);
        assert_eq!(e.marked, None);
    });
    assert_eq!(text(&editor, cx), "x日本");
    cx.dispatch_action(Undo);
    assert_eq!(text(&editor, cx), "x");
}

#[gpui::test]
fn ime_ranges_are_utf16(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "a👍b");
    editor.update_in(cx, |e, window, cx| {
        use gpui::EntityInputHandler;
        let mut actual = None;
        assert_eq!(
            e.text_for_range(1..3, &mut actual, window, cx).as_deref(),
            Some("👍")
        );
        assert_eq!(e.text_length_utf16(window, cx), Some(4));
        e.replace_text_in_range(Some(3..4), "c", window, cx);
    });
    assert_eq!(text(&editor, cx), "a👍c");
}

#[gpui::test]
fn up_and_down_keep_the_column(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "abcdef\nab\nabcdef");
    set_cursor(&editor, 5, cx);
    cx.dispatch_action(MoveDown);
    assert_eq!(head(&editor, cx), 9, "end of the short line");
    cx.dispatch_action(MoveDown);
    assert_eq!(head(&editor, cx), 15, "back to column 5");
    cx.dispatch_action(MoveUp);
    cx.dispatch_action(MoveUp);
    assert_eq!(head(&editor, cx), 5);
}

#[gpui::test]
fn down_moves_by_wrapped_row(cx: &mut TestAppContext) {
    let long = "word ".repeat(400);
    let (editor, cx) = setup(cx, &format!("{long}\nend"));
    cx.dispatch_action(MoveDown);
    let head = head(&editor, cx);
    assert!(
        head > 0 && head < long.len(),
        "still on the first logical line, got {head}"
    );
}

#[gpui::test]
fn move_to_end_scrolls_the_cursor_into_view(cx: &mut TestAppContext) {
    let doc: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let (editor, cx) = setup(cx, &doc);
    cx.dispatch_action(MoveToEnd);
    cx.run_until_parked();
    editor.read_with(cx, |e, _| {
        assert!(e.scroll_y > px(0.));
        let layout = e.layout.as_ref().expect("painted");
        let last = layout.lines.last().expect("visible lines");
        assert_eq!(last.line, 500);
        assert!(e.last_frame_cost().is_some());
    });
}

#[gpui::test]
fn click_puts_the_cursor_at_the_char(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "hello world");
    let target = editor.read_with(cx, |e, _| {
        let layout = e.layout.as_ref().expect("painted");
        let line = &layout.lines[0];
        let lh = layout.params.line_height;
        let p = line
            .shaped
            .position_for_index(char_to_byte(&line.text, 6), lh)
            .expect("position");
        layout.text_bounds.origin + point(p.x + px(1.), p.y + lh / 2.)
    });
    cx.simulate_click(target, Modifiers::default());
    assert_eq!(head(&editor, cx), 6);
}

#[gpui::test]
fn find_selects_matches_and_escape_closes_it(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "one two one two one");
    cx.dispatch_action(Find);
    cx.simulate_input("ONE");
    let (count, selection) = editor.read_with(cx, |e, _| {
        (e.find.as_ref().map(|f| f.matches.len()), e.selection())
    });
    assert_eq!(count, Some(3));
    assert_eq!(selection, Selection { anchor: 0, head: 3 });
    cx.simulate_keystrokes("enter");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selection()),
        Selection {
            anchor: 8,
            head: 11
        }
    );
    cx.simulate_keystrokes("shift-enter shift-enter");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selection()),
        Selection {
            anchor: 16,
            head: 19
        }
    );
    cx.simulate_keystrokes("escape");
    let (open, focused) = editor.update_in(cx, |e, window, cx| {
        (e.find.is_some(), e.focus_handle(cx).is_focused(window))
    });
    assert!(!open && focused);
}

#[gpui::test]
fn find_matches_follow_edits(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "cat");
    cx.dispatch_action(Find);
    cx.simulate_input("cat");
    editor.update_in(cx, |e, window, cx| window.focus(&e.focus_handle(cx), cx));
    cx.dispatch_action(MoveToEnd);
    cx.simulate_input(" cat");
    assert_eq!(
        editor.read_with(cx, |e, _| e.find.as_ref().map(|f| f.matches.len())),
        Some(2)
    );
}

#[gpui::test]
fn reload_keeps_the_cursor_and_can_be_undone(cx: &mut TestAppContext) {
    let (editor, cx) = setup(cx, "line one\nline two");
    set_cursor(&editor, 14, cx); // line 1, column 5
    let edits = count_edits(&editor, cx);
    editor.update(cx, |e, cx| e.reload("first\nsecond line\nthird", cx));
    assert_eq!(text(&editor, cx), "first\nsecond line\nthird");
    assert_eq!(head(&editor, cx), 11, "line 1, column 5");
    assert_eq!(*edits.borrow(), 0);
    cx.dispatch_action(Undo);
    assert_eq!(text(&editor, cx), "line one\nline two");
}

#[gpui::test]
fn single_line_editor_events(cx: &mut TestAppContext) {
    cx.update(crate::init);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::single_line(cx));
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let e2 = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            e2.borrow_mut().push(event.clone())
        })
        .detach();
    });
    cx.write_to_clipboard(ClipboardItem::new_string("a\nb".into()));
    cx.dispatch_action(Paste);
    cx.simulate_keystrokes("enter shift-enter escape");
    assert_eq!(text(&editor, cx), "a b");
    assert_eq!(
        *events.borrow(),
        vec![
            EditorEvent::Edited,
            EditorEvent::Confirm,
            EditorEvent::ConfirmPrevious,
            EditorEvent::Cancel
        ]
    );
}

#[gpui::test]
fn resize_rewraps(cx: &mut TestAppContext) {
    let long = "word ".repeat(100);
    let (editor, cx) = setup(cx, &long);
    let rows = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| {
            crate::layout::rows_in(&e.layout.as_ref().unwrap().lines[0].shaped)
        })
    };
    cx.simulate_resize(size(px(2000.), px(600.)));
    cx.run_until_parked();
    let wide = rows(cx);
    cx.simulate_resize(size(px(300.), px(600.)));
    cx.run_until_parked();
    let narrow = rows(cx);
    assert!(narrow > wide, "narrow {narrow} rows, wide {wide} rows");
}

#[gpui::test]
fn new_entity_starts_with_the_cursor_at_the_start(cx: &mut TestAppContext) {
    let editor = cx.new(|cx| Editor::full(Buffer::from_text("abc", true), cx));
    editor.read_with(cx, |e, _| {
        assert_eq!(e.selection(), Selection::cursor(0));
        assert!(e.buffer().has_bom());
    });
}

#[gpui::test]
fn one_char_never_covers_two_rows(cx: &mut TestAppContext) {
    let long = "word ".repeat(200);
    let (editor, cx) = setup(cx, &long);
    cx.simulate_resize(size(px(400.), px(600.)));
    cx.run_until_parked();
    editor.read_with(cx, |e, _| {
        let layout = e.layout.as_ref().expect("painted");
        let line = &layout.lines[0];
        assert!(
            crate::layout::rows_in(&line.shaped) > 1,
            "the line must wrap"
        );
        for i in 0..long.chars().count() - 1 {
            let rects = crate::element::range_rects(
                line,
                i..i + 1,
                layout.params.line_height,
                layout.text_bounds,
                e.scroll_y,
            );
            assert_eq!(rects.len(), 1, "char {i} gives {} rectangles", rects.len());
        }
    });
}
