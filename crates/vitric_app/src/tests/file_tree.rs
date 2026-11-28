use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use vitric_vault::{EntryKind, Tree};

use super::*;
use crate::file_tree::{FileTree, FileTreeEvent};

fn tree_of(paths: &[(&str, EntryKind)]) -> Tree {
    let mut tree = Tree::default();
    for (path, kind) in paths {
        tree.insert(vp(path), *kind);
    }
    tree
}

fn setup(cx: &mut TestAppContext) -> (Entity<FileTree>, &mut VisualTestContext) {
    cx.update(crate::init);
    let tree = tree_of(&[
        ("b.md", EntryKind::Note),
        ("a/inner.md", EntryKind::Note),
        ("a/deep/x.png", EntryKind::Other),
        ("c.pdf", EntryKind::Other),
    ]);
    let (file_tree, cx) = cx.add_window_view(|_, cx| {
        let mut file_tree = FileTree::new(cx);
        file_tree.set_tree(tree, cx);
        file_tree
    });
    cx.run_until_parked();
    (file_tree, cx)
}

fn rows(file_tree: &Entity<FileTree>, cx: &mut VisualTestContext) -> Vec<String> {
    file_tree.read_with(cx, |t, _| {
        t.rows()
            .iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.path.file_name()))
            .collect()
    })
}

fn events(
    file_tree: &Entity<FileTree>,
    cx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<FileTreeEvent>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(file_tree, move |_, event: &FileTreeEvent, _| {
            sink.borrow_mut().push(event.clone());
        })
        .detach();
    });
    events
}

#[gpui::test]
fn folders_start_closed_and_open_on_click(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    assert_eq!(rows(&file_tree, cx), vec!["a", "b.md", "c.pdf"]);
    file_tree.update_in(cx, |t, window, cx| t.click_row(0, window, cx));
    assert_eq!(
        rows(&file_tree, cx),
        vec!["a", "  deep", "  inner.md", "b.md", "c.pdf"]
    );
    file_tree.update_in(cx, |t, window, cx| t.click_row(1, window, cx));
    assert_eq!(
        rows(&file_tree, cx),
        vec!["a", "  deep", "    x.png", "  inner.md", "b.md", "c.pdf"]
    );
    file_tree.update_in(cx, |t, window, cx| t.click_row(0, window, cx));
    assert_eq!(rows(&file_tree, cx), vec!["a", "b.md", "c.pdf"]);
}

#[gpui::test]
fn a_click_on_a_file_opens_it(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    let events = events(&file_tree, cx);
    file_tree.update_in(cx, |t, window, cx| {
        t.click_row(1, window, cx);
        t.click_row(2, window, cx);
    });
    assert_eq!(
        *events.borrow(),
        vec![
            FileTreeEvent::Open(vp("b.md")),
            FileTreeEvent::OpenOther(vp("c.pdf"))
        ]
    );
    assert_eq!(
        file_tree.read_with(cx, |t, _| t.selected().cloned()),
        Some(vp("c.pdf"))
    );
}

#[gpui::test]
fn reveal_opens_the_parent_folders_and_selects(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    file_tree.update(cx, |t, cx| t.reveal(&vp("a/deep/x.png"), cx));
    assert_eq!(
        rows(&file_tree, cx),
        vec!["a", "  deep", "    x.png", "  inner.md", "b.md", "c.pdf"]
    );
    assert_eq!(
        file_tree.read_with(cx, |t, _| t.selected().cloned()),
        Some(vp("a/deep/x.png"))
    );
}

#[gpui::test]
fn new_items_go_into_the_selected_folder(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    let events = events(&file_tree, cx);
    file_tree.update(cx, |t, cx| t.new_note(cx));
    file_tree.update(cx, |t, cx| t.reveal(&vp("a/inner.md"), cx));
    file_tree.update(cx, |t, cx| t.new_folder(cx));
    file_tree.update(cx, |t, cx| t.reveal(&vp("a/deep"), cx));
    file_tree.update(cx, |t, cx| t.new_note(cx));
    assert_eq!(
        *events.borrow(),
        vec![
            FileTreeEvent::NewNote(VaultPath::root()),
            FileTreeEvent::NewFolder(vp("a")),
            FileTreeEvent::NewNote(vp("a/deep")),
        ]
    );
}

#[gpui::test]
fn rename_edits_the_note_name_without_the_extension(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    let events = events(&file_tree, cx);
    file_tree.update_in(cx, |t, window, cx| t.start_rename(vp("b.md"), window, cx));
    let field = file_tree.read_with(cx, |t, _| t.rename_field().unwrap().clone());
    assert_eq!(field.read_with(cx, |e, _| e.text()), "b");
    cx.simulate_input("New name");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        *events.borrow(),
        vec![FileTreeEvent::Rename {
            from: vp("b.md"),
            new_name: "New name.md".into()
        }]
    );
    // The field stays open until the workspace reports the result.
    file_tree.update(cx, |t, cx| {
        t.set_rename_error("the name is taken".into(), cx)
    });
    assert_eq!(
        file_tree.read_with(cx, |t, _| t.rename_error().map(str::to_owned)),
        Some("the name is taken".into())
    );
    cx.simulate_keystrokes("escape");
    assert!(file_tree.read_with(cx, |t, _| t.rename_field().is_none()));
}

#[gpui::test]
fn rename_keeps_the_full_name_of_folders_and_other_files(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    let events = events(&file_tree, cx);
    file_tree.update_in(cx, |t, window, cx| t.start_rename(vp("c.pdf"), window, cx));
    let field = file_tree.read_with(cx, |t, _| t.rename_field().unwrap().clone());
    assert_eq!(field.read_with(cx, |e, _| e.text()), "c.pdf");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        *events.borrow(),
        vec![FileTreeEvent::Rename {
            from: vp("c.pdf"),
            new_name: "c.pdf".into()
        }]
    );
}

#[gpui::test]
fn a_new_tree_keeps_the_open_folders_that_still_exist(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    file_tree.update(cx, |t, cx| t.reveal(&vp("a/inner.md"), cx));
    file_tree.update(cx, |t, cx| {
        t.update_tree(cx, |tree| tree.insert(vp("a/new.md"), EntryKind::Note))
    });
    assert_eq!(
        rows(&file_tree, cx),
        vec!["a", "  deep", "  inner.md", "  new.md", "b.md", "c.pdf"]
    );
    file_tree.update(cx, |t, cx| t.update_tree(cx, |tree| tree.remove(&vp("a"))));
    assert_eq!(rows(&file_tree, cx), vec!["b.md", "c.pdf"]);
    assert_eq!(file_tree.read_with(cx, |t, _| t.selected().cloned()), None);
}

#[gpui::test]
fn leaving_the_rename_field_confirms_the_name(cx: &mut TestAppContext) {
    let (file_tree, cx) = setup(cx);
    // Focus events need an active window. A test window is not active until a test
    // activates it.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let events = events(&file_tree, cx);
    file_tree.update_in(cx, |t, window, cx| t.start_rename(vp("b.md"), window, cx));
    cx.run_until_parked();
    cx.simulate_input("x");
    file_tree.update_in(cx, |t, window, cx| window.focus(&t.focus_handle(cx), cx));
    cx.run_until_parked();
    let expected = FileTreeEvent::Rename {
        from: vp("b.md"),
        new_name: "x.md".into(),
    };
    assert_eq!(*events.borrow(), vec![expected.clone()]);
    // Enter after the blur does not send the same rename again while it is in progress.
    file_tree.update_in(cx, |t, window, cx| {
        let field = t.rename_field().unwrap().clone();
        window.focus(&field.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    file_tree.update_in(cx, |t, window, cx| window.focus(&t.focus_handle(cx), cx));
    cx.run_until_parked();
    assert_eq!(*events.borrow(), vec![expected]);
}
