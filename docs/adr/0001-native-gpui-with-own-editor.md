# Native GPUI UI with an editor that we write

Vitric uses GPUI (Zed's Rust UI framework) for all UI, and it has its own text editor on GPUI primitives. Live preview is the main feature, and it needs full control of how text shows near the cursor. Vitric also has no Electron and no web view.

**Considered options**
- Electron or Tauri with CodeMirror 6: CodeMirror 6 is the editor that Obsidian uses for Live Preview. Rejected: Vitric is a native app with no web runtime.
- The gpui-component editor: it adds tree-sitter and LSP code that a notes editor does not need. Its docs (November 2026) show no markdown live-edit mode.
- The small `gpui-editor` crate: useful to read for ideas, but too young to be a dependency.

**Consequences**
- Vitric must implement cursor movement, selection, undo, IME, soft wrap and virtual layout. The stage 1 scope is small so that this work can be done well.
- GPUI is pre-1.0 and changes often. Vitric pins it to one commit and updates the pin only on purpose.
