# The text and vault crates do not depend on GPUI

The code is in separate crates. `vitric_text` (buffer, undo, movement) and `vitric_vault` (files, watcher, trash, recovery) must not depend on GPUI or on each other. Only `vitric_editor` and `vitric_app` use GPUI.

The reason: most of the hard logic can then have fast unit tests with no window and no GPUI test context. GPUI is pre-1.0, Vitric pins it to a git commit, and Zed may move it to a new repository. A GPUI change then affects only two crates.

**Considered options**
- One crate with modules: a faster start, but GPUI types usually leak into the buffer logic, and later the split does not happen.
- One large GPUI `Editor` entity, as in Zed: it follows Zed's examples, but it is difficult to test in isolation.

**Consequences**
- Live preview (stage 2) adds a display layer between `vitric_text` and `vitric_editor`. It does not change the buffer.
