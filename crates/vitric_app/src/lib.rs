//! The Vitric desktop app: the window, the file tree, tabs, autosave and the handling of
//! changes made outside Vitric.

pub mod cli;
pub mod dirs;
pub mod document;
pub mod file_tree;
mod keys;
pub mod logger;
pub mod root;
pub mod state_files;
pub mod theme;
pub mod workspace;

#[cfg(test)]
mod tests;

/// Binds the default keys of the editor and the app. Call it once at startup.
pub fn init(cx: &mut gpui::App) {
    vitric_editor::init(cx);
    cx.bind_keys(keys::key_bindings(cx));
}
