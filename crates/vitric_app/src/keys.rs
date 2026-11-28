//! The default keys of the app. The editor binds its own keys in `vitric_editor::init`.

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

use crate::file_tree::{DeleteSelected, RenameSelected};
use crate::root::{OpenVault, Quit};
use crate::workspace::{CloseTab, NewNote, NextTab, PreviousTab};

/// One key binding. `KeyBinding::new` cannot resolve `secondary-`, so this uses
/// `KeyBinding::load` with the host OS, as `vitric_editor` does.
fn bind<A: Action>(cx: &App, keys: &str, action: A, context: &str) -> KeyBinding {
    let predicate = Rc::new(KeyBindingContextPredicate::parse(context).expect("valid key context"));
    KeyBinding::load(keys, Box::new(action), Some(predicate), false, None, cx)
        .expect("valid keystroke")
}

pub fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    vec![
        bind(cx, "secondary-o", OpenVault, "Root"),
        bind(cx, "secondary-q", Quit, "Root"),
        bind(cx, "f2", RenameSelected, "FileTree"),
        bind(cx, "delete", DeleteSelected, "FileTree"),
        bind(cx, "secondary-n", NewNote, "Workspace"),
        bind(cx, "secondary-w", CloseTab, "Workspace"),
        bind(cx, "ctrl-tab", NextTab, "Workspace"),
        bind(cx, "ctrl-shift-tab", PreviousTab, "Workspace"),
    ]
}
