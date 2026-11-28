//! The Vitric text editor component, on GPUI.
//!
//! `Editor` is a GPUI entity. A full editor edits one note, with soft wrap and a find bar.
//! A single-line editor is a text field, for example the find query.
//! Call `init` once at startup to bind the default keys.

mod actions;
mod editor;
mod element;
mod input;
mod layout;
mod rows;

#[cfg(test)]
mod tests;

pub use actions::*;
pub use editor::{Editor, EditorEvent, Mode};

/// Binds the default editor keys.
pub fn init(cx: &mut gpui::App) {
    let bindings = key_bindings(cx);
    cx.bind_keys(bindings);
}
