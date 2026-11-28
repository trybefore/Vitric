use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use vitric_text::Selection;

use super::*;
use crate::document::{AUTOSAVE_DELAY, DocumentEvent, DocumentState, RETRY_DELAY};

fn state(document: &Entity<Document>, cx: &mut VisualTestContext) -> DocumentState {
    document.read_with(cx, |d, _| d.state())
}

fn cursor_at_end(document: &Entity<Document>, cx: &mut VisualTestContext) {
    document.update(cx, |d, cx| {
        d.editor().update(cx, |e, cx| {
            let end = e.buffer().len_chars();
            e.set_selection(Selection::cursor(end), cx);
        })
    });
}

fn advance(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

#[gpui::test]
fn typing_makes_the_note_dirty_and_autosave_writes_it_after_one_second(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"Hello")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    assert_eq!(state(&document, cx), DocumentState::Clean);
    cursor_at_end(&document, cx);
    cx.simulate_input("!");
    assert_eq!(state(&document, cx), DocumentState::Dirty);

    advance(cx, AUTOSAVE_DELAY - Duration::from_millis(10));
    assert_eq!(disk(&dir, "n.md"), b"Hello");

    advance(cx, Duration::from_millis(10));
    assert_eq!(disk(&dir, "n.md"), b"Hello!");
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn each_edit_starts_the_autosave_timer_again(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let (_document, cx) = open_document(cx, &vault, "n.md");
    for key in ["a", "b", "c"] {
        cx.simulate_input(key);
        advance(cx, Duration::from_millis(600));
    }
    assert_eq!(disk(&dir, "n.md"), b"");
    advance(cx, Duration::from_millis(400));
    assert_eq!(disk(&dir, "n.md"), b"abc");
}

#[gpui::test]
fn the_bom_and_crlf_line_endings_stay_the_same(cx: &mut TestAppContext) {
    let bytes: &[u8] = b"\xEF\xBB\xBFa\r\nb";
    let (dir, vault) = temp_vault(&[("n.md", bytes)]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cursor_at_end(&document, cx);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("c");
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(disk(&dir, "n.md"), b"\xEF\xBB\xBFa\r\nb\r\nc");
}

#[gpui::test]
fn a_clean_note_is_never_written(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"mine")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    // Another app changes the file. Vitric has no edit, so it must not write.
    dir.write("n.md", b"theirs");
    document.update(cx, |d, cx| d.save(cx));
    advance(cx, AUTOSAVE_DELAY * 2);
    assert_eq!(disk(&dir, "n.md"), b"theirs");
}

#[gpui::test]
fn an_edit_during_a_save_keeps_the_note_dirty_and_saves_again(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("a");
    document.update(cx, |d, cx| d.save(cx));
    assert_eq!(state(&document, cx), DocumentState::Saving);
    // This edit arrives after the snapshot, so the first write does not have it.
    cx.simulate_input("b");
    cx.run_until_parked();
    assert_eq!(disk(&dir, "n.md"), b"a");
    assert_eq!(state(&document, cx), DocumentState::Dirty);
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(disk(&dir, "n.md"), b"ab");
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn a_save_request_during_a_save_waits_in_the_queue(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "n.md");
    cx.simulate_input("a");
    document.update(cx, |d, cx| d.save(cx));
    cx.simulate_input("b");
    document.update(cx, |d, cx| d.save(cx));
    document.update(cx, |d, cx| d.save(cx));
    document.read_with(cx, |d, _| {
        assert!(d.saving.is_some());
        assert!(d.save_queued);
    });
    // No timer runs here: the queued save starts when the first one ends.
    cx.run_until_parked();
    assert_eq!(disk(&dir, "n.md"), b"ab");
    assert_eq!(state(&document, cx), DocumentState::Clean);
}

#[gpui::test]
fn failed_saves_keep_the_text_and_try_again(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("sub/n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "sub/n.md");
    let failures = Rc::new(RefCell::new(0));
    let counter = failures.clone();
    cx.update(|_, cx| {
        cx.subscribe(&document, move |_, event: &DocumentEvent, _| {
            if matches!(event, DocumentEvent::SaveFailed) {
                *counter.borrow_mut() += 1;
            }
        })
        .detach();
    });
    std::fs::remove_dir_all(dir.path().join("sub")).unwrap();

    cx.simulate_input("x");
    advance(cx, AUTOSAVE_DELAY);
    assert_eq!(state(&document, cx), DocumentState::Unsaved);
    assert!(!document.read_with(cx, |d, _| d.shows_error_banner()));

    advance(cx, RETRY_DELAY);
    advance(cx, RETRY_DELAY);
    assert_eq!(*failures.borrow(), 3);
    assert!(document.read_with(cx, |d, _| d.shows_error_banner()));
    assert!(document.read_with(cx, |d, _| d.last_error().is_some()));
    assert_eq!(
        document.read_with(cx, |d, cx| d.editor().read(cx).text()),
        "x"
    );

    std::fs::create_dir(dir.path().join("sub")).unwrap();
    advance(cx, RETRY_DELAY);
    assert_eq!(disk(&dir, "sub/n.md"), b"x");
    assert_eq!(state(&document, cx), DocumentState::Clean);
    assert!(!document.read_with(cx, |d, _| d.shows_error_banner()));
}

#[gpui::test]
fn flush_saves_now_and_reports_the_result(cx: &mut TestAppContext) {
    let (dir, vault) = temp_vault(&[("sub/n.md", b"")]);
    let (document, cx) = open_document(cx, &vault, "sub/n.md");
    cx.simulate_input("1");
    let saved = document.update(cx, |d, cx| d.flush(cx));
    cx.run_until_parked();
    assert!(futures::executor::block_on(saved));
    assert_eq!(disk(&dir, "sub/n.md"), b"1");

    let clean = document.update(cx, |d, cx| d.flush(cx));
    assert!(futures::executor::block_on(clean));

    std::fs::remove_dir_all(dir.path().join("sub")).unwrap();
    cx.simulate_input("2");
    let failed = document.update(cx, |d, cx| d.flush(cx));
    cx.run_until_parked();
    assert!(!futures::executor::block_on(failed));
}
