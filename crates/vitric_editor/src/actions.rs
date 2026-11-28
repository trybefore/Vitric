use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, actions};

actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveWordLeft,
        MoveWordRight,
        MoveToLineStart,
        MoveToLineEnd,
        MoveToStart,
        MoveToEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectToLineStart,
        SelectToLineEnd,
        SelectToStart,
        SelectToEnd,
        SelectAll,
        Backspace,
        Delete,
        Newline,
        InsertTab,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        Find,
        FindNext,
        FindPrevious,
        /// Enter in a single-line editor.
        Confirm,
        /// Shift+Enter in a single-line editor.
        ConfirmPrevious,
        /// Escape: closes the find bar, or cancels a single-line editor.
        Cancel,
    ]
);

/// The key context of a full editor.
pub const FULL: &str = "Editor && mode == full";
/// The key context of a single-line editor.
pub const SINGLE_LINE: &str = "Editor && mode == single_line";

/// One key binding. `KeyBinding::new` cannot resolve `secondary-`, so this uses
/// `KeyBinding::load` with the host OS.
fn bind<A: Action>(cx: &App, keys: &str, action: A, context: Option<&str>) -> KeyBinding {
    let predicate =
        context.map(|c| Rc::new(KeyBindingContextPredicate::parse(c).expect("valid key context")));
    KeyBinding::load(keys, Box::new(action), predicate, false, None, cx).expect("valid keystroke")
}

/// The default key bindings. `secondary` is Cmd on macOS and Ctrl on Windows and Linux.
pub fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    let editor = Some("Editor");
    let mut bindings = vec![
        bind(cx, "left", MoveLeft, editor),
        bind(cx, "right", MoveRight, editor),
        bind(cx, "up", MoveUp, Some(FULL)),
        bind(cx, "down", MoveDown, Some(FULL)),
        bind(cx, "home", MoveToLineStart, editor),
        bind(cx, "end", MoveToLineEnd, editor),
        bind(cx, "shift-left", SelectLeft, editor),
        bind(cx, "shift-right", SelectRight, editor),
        bind(cx, "shift-up", SelectUp, Some(FULL)),
        bind(cx, "shift-down", SelectDown, Some(FULL)),
        bind(cx, "shift-home", SelectToLineStart, editor),
        bind(cx, "shift-end", SelectToLineEnd, editor),
        bind(cx, "secondary-a", SelectAll, editor),
        bind(cx, "backspace", Backspace, editor),
        bind(cx, "shift-backspace", Backspace, editor),
        bind(cx, "delete", Delete, editor),
        bind(cx, "enter", Newline, Some(FULL)),
        bind(cx, "shift-enter", Newline, Some(FULL)),
        bind(cx, "tab", InsertTab, Some(FULL)),
        bind(cx, "secondary-z", Undo, editor),
        bind(cx, "secondary-shift-z", Redo, editor),
        bind(cx, "secondary-x", Cut, editor),
        bind(cx, "secondary-c", Copy, editor),
        bind(cx, "secondary-v", Paste, editor),
        bind(cx, "secondary-f", Find, Some(FULL)),
        bind(cx, "f3", FindNext, Some(FULL)),
        bind(cx, "shift-f3", FindPrevious, Some(FULL)),
        bind(cx, "escape", Cancel, editor),
        bind(cx, "enter", Confirm, Some(SINGLE_LINE)),
        bind(cx, "shift-enter", ConfirmPrevious, Some(SINGLE_LINE)),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            bind(cx, "alt-left", MoveWordLeft, editor),
            bind(cx, "alt-right", MoveWordRight, editor),
            bind(cx, "cmd-left", MoveToLineStart, editor),
            bind(cx, "cmd-right", MoveToLineEnd, editor),
            bind(cx, "cmd-up", MoveToStart, Some(FULL)),
            bind(cx, "cmd-down", MoveToEnd, Some(FULL)),
            bind(cx, "alt-shift-left", SelectWordLeft, editor),
            bind(cx, "alt-shift-right", SelectWordRight, editor),
            bind(cx, "cmd-shift-left", SelectToLineStart, editor),
            bind(cx, "cmd-shift-right", SelectToLineEnd, editor),
            bind(cx, "cmd-shift-up", SelectToStart, Some(FULL)),
            bind(cx, "cmd-shift-down", SelectToEnd, Some(FULL)),
            bind(cx, "cmd-g", FindNext, Some(FULL)),
            bind(cx, "cmd-shift-g", FindPrevious, Some(FULL)),
        ]);
    } else {
        bindings.extend([
            bind(cx, "ctrl-left", MoveWordLeft, editor),
            bind(cx, "ctrl-right", MoveWordRight, editor),
            bind(cx, "ctrl-home", MoveToStart, Some(FULL)),
            bind(cx, "ctrl-end", MoveToEnd, Some(FULL)),
            bind(cx, "ctrl-shift-left", SelectWordLeft, editor),
            bind(cx, "ctrl-shift-right", SelectWordRight, editor),
            bind(cx, "ctrl-shift-home", SelectToStart, Some(FULL)),
            bind(cx, "ctrl-shift-end", SelectToEnd, Some(FULL)),
            bind(cx, "ctrl-y", Redo, editor),
        ]);
    }
    bindings
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    /// `KeyBinding::load` fails on a bad key string, so this catches typos in the list.
    #[gpui::test]
    fn default_bindings_load_on_this_os(cx: &mut TestAppContext) {
        let count = cx.update(|cx| super::key_bindings(cx).len());
        assert!(count > 30, "only {count} bindings");
        cx.update(crate::init);
    }
}
