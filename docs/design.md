# Vitric design

This document says how Vitric works now, in stage 1. Comments in the code call it "the spec" and refer to its section numbers, so keep the numbers when you change it. Section 2 has the plan for later stages. Section 9 lists where the code does not do what it should.

## 1. Purpose

Vitric is a local-first, open-source markdown editor for the desktop. It has the same idea as Obsidian: notes are plain `.md` files in a folder (a "vault"). Vitric is native Rust with GPUI. It does not use Electron or a web view.

Vitric and GPUI both use the Apache-2.0 license.

## 2. Product decisions

- **Platform:** desktop. Development and manual tests are on Windows first. CI runs on Windows, Linux and macOS.
- **Storage:** plain `.md` files in a vault folder. The files are the only source of truth. Stage 1 has no index. A later index (search, backlinks, tags) must be a cache that Vitric can rebuild from the files.
- **Obsidian compatibility:** the goal is the same markdown syntax as Obsidian, so users can switch with their vault. Stage 1 does not parse markdown. Vitric keeps its own state in `.vitric/`, and never reads or writes `.obsidian/`.
- **Editor:** Vitric has its own editor on GPUI. See ADR 0001.
- **Stages:**
  1. Skeleton: vault, file tree, tabs, editor in source mode, autosave. **This is what exists now.**
  2. Live Preview, and a toggle between it and Source mode per tab.
  3. Wikilinks with autocomplete, quick switcher, backlinks.
  4. Full-text search, tags, daily notes.
  5. Settings and themes.
  6. Graph view.
  7. Plugin API.
  8. Canvas.
  9. Sync.

## 3. Dependency rule

- GPUI and all crates in the GPUI dependency tree are permitted.
- A crate outside that tree needs a reason. It must be small, maintained, and hard to write correctly ourselves. There are two: `ropey` 1.x (the text rope) and `notify` (file watching).
- The other direct dependencies are in the GPUI tree: `anyhow`, `futures`, `log`, `serde`, `serde_json`, `thiserror` and `unicode-segmentation`, plus `rand` for tests.
- We write these items ourselves: the temp-folder test helper, the file logger, the OS config paths, and the benchmark binary. So there is no `tempfile`, `env_logger`, `dirs` or `criterion`.
- Vitric pins GPUI and `gpui_platform` (the windowing and text backends) to one commit of `zed-industries/zed`. We update the pin only on purpose, in a separate commit. Vitric uses the same Rust version as that commit of Zed.

## 4. Stage 1 scope

- **Vault:** one vault per window. On the first launch, Vitric shows a native folder picker. On later launches, it opens the last vault if the folder still exists.
- **File tree:**
  - It shows folders and `.md` files (in any letter case). Folders come first, and each group is sorted by name without letter case.
  - It shows other files (images, PDFs) in grey. A click opens them in the default OS app.
  - It hides names that start with a dot, for example `.vitric/`, `.trash/`, `.git/` and `.obsidian/`. The scan also skips symbolic links and names that are not valid UTF-8.
  - Actions: new note, new folder, rename, delete. Delete moves the item to `.trash/` in the vault.
- **Tabs:** yes. Splits: no. Each note has a maximum of one tab.
- **Editor:** plain text, with no markdown highlight.
  - One cursor and one selection.
  - Movement by grapheme, word, line and document. Up and Down move by visual row.
  - Selection with the keyboard, Shift+click and a drag.
  - Undo and redo. Fast typing goes into one undo step.
  - Cut, copy, paste, IME input and soft wrap.
  - Find in the current note. It ignores letter case, and there is no replace.
- **Autosave:** 1 s after the last edit, on tab switch, and when the window loses focus.
- **Encoding:** UTF-8 only. Vitric keeps the line endings and the BOM of a file. New notes use LF.

Not in stage 1: Live Preview, markdown highlight, multiple cursors, vim mode, find and replace, splits, drag-and-drop in the tree, a settings UI, themes, and all features of stages 3 to 9.

**Success criteria**

1. A vault with 10,000 notes opens, and the file tree is ready, in less than 1 s.
2. In a 1 MB note, one keystroke (edit and layout) takes less than 16 ms.
3. The time from launch to the first usable window is less than 500 ms.
4. An unedited file is byte-for-byte the same after Vitric opens and saves it.
5. No user text is lost when a save fails, when the vault disappears, or when the user quits. Section 9 has the known exceptions.

Criteria 1 to 3 are measured by hand on Windows (8.5).

## 5. Architecture

A Cargo workspace. See ADR 0003.

```
crates/
  vitric_text/    rope buffer, selections, transactions, undo, movement, find   (no GPUI)
  vitric_vault/   scan, tree model, read/write, watcher, trash, recovery copies (no GPUI)
  vitric_editor/  GPUI editor: layout, render, input and IME, scroll, find bar
  vitric_app/     the `vitric` binary: window, vault picker, tabs, file tree, autosave
  vitric_bench/   the vault benchmark (8.5)
```

`vitric_app` uses `vitric_editor`, `vitric_text` and `vitric_vault`. `vitric_editor` uses `vitric_text`. `vitric_bench` uses `vitric_vault`. `vitric_text` and `vitric_vault` do not use GPUI, and they do not use each other.

### 5.1 `vitric_text`

- A `Buffer` owns the rope, the BOM flag, the line ending that Enter inserts, the undo history, and a version. The version increases on each apply, undo and redo. Autosave compares versions to know if a note has changes.
- Offsets are char offsets in the rope. A `Transaction` is a group of sorted edits that do not overlap. The buffer applies, undoes and redoes it as one step.
- A snapshot is a rope clone, which shares its nodes. So autosave can make the bytes on a background thread.
- **Exact bytes:** the rope keeps the file text exactly, with `\r\n` included. See ADR 0002.
  - Ropey counts LF, CRLF and a lone CR each as one line break.
  - `\r\n` is one grapheme, so the cursor cannot stop between `\r` and `\n`.
  - Enter inserts CRLF if the text had more CRLF than lone LF when Vitric opened it, and LF in all other cases.
- **Undo grouping:** an insert of one grapheme, with no line break, merges into the previous step if it starts where that step ended and less than 500 ms passed since that step's last insert. A cursor jump, a delete or a line break starts a new step. Nothing merges into a redone step.
- Movement functions are pure functions on a rope and an offset. Movement by visual row needs layout data, so it is in `vitric_editor`.

### 5.2 `vitric_vault`

- **Ownership:** `Vault` does file I/O only. It is cheap to clone, so the app can send it to background threads. The caller owns the `Tree`, and updates it with the paths that the operations return and with `apply_event`.
- **Paths:** a `VaultPath` is relative to the vault root. It rejects `..`, `.`, `\`, empty parts and absolute paths, so it cannot point outside the vault. It does not check names.
- **Names:** `validate_name` checks a name that the user types. It uses the Windows rules on all platforms: no `<>:"/\|?*` or control characters, no reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`), and no dot or space at the end. A name also cannot start with a dot, because the tree hides such names.
- **Atomic write:** write a temp file in the same folder, sync it, then rename it over the original. The temp name starts with a dot, so the tree and the watcher ignore it.
- **Write retry:** a failed write of a note tries again after 250 ms, 500 ms and 1 s. Antivirus, the search indexer and OneDrive can lock a file for a short time. Config, workspace and recovery files have no retry.
- **Hash:** `content_hash` is 64-bit FNV-1a. See ADR 0004.
- **New names:** `Untitled.md`, then `Untitled 1.md`, `Untitled 2.md`, and so on. New folders and `.trash/` collisions use the same suffix rule.
- **Trash:** delete moves the item to `.trash/<relative path>`.
- **Watcher:**
  - It sends events when 50 ms pass without a new event from the OS, and drops repeated `Modified` events for a path in one batch.
  - Hidden paths never appear. A move from a hidden to a visible path (an atomic save) is `Modified`. A move from a visible to a hidden path (a move to `.trash/`) is `Removed`.
  - Windows and Linux send a rename as two events, and the watcher pairs them. A "from" with no "to" becomes `Removed` after at least 100 ms, or when another event comes. macOS sends renames without a direction, so there a rename is `Removed` and `Created`.
  - A watcher error or lost events give `Rescan`.
- **Recovery copies** (6.3): `vitric_vault` reads and writes them. The caller gives the recovery root.

### 5.3 `vitric_editor`

- An `Editor` GPUI entity owns one `Buffer`.
- Each frame shapes the visible lines. `LineRows` keeps the wrapped row count of each line that was shaped, and counts the other lines as one row. So the scroll height is an estimate until the user has scrolled past each line. An edit clears the counts of the lines that it changed. Undo, redo, a reload or a new width clears all of them.
- `EntityInputHandler` gives text input and IME. GPUI uses UTF-16 ranges, and ropey converts them. An IME composition is one undo step: when it ends, the editor undoes the intermediate edits and applies the final text once.
- There are two modes: a full editor for a note, and a single-line editor for text fields (the find query and the rename field). In single-line mode, Enter, Shift+Enter and Escape send `Confirm`, `ConfirmPrevious` and `Cancel`. The key contexts `Editor && mode == full` and `Editor && mode == single_line` keep the keys apart.
- `EditorEvent::Edited` reports user edits, undo and redo. `reload` (an undoable replace from disk that keeps the cursor line and column) and `set_text` do not send it.
- Typed and pasted line breaks become the line ending of the note, or spaces in a single-line editor.
- **Find:** Ctrl+F (Cmd+F on macOS) opens the bar, with the selection as the query if it is on one line. In the bar, Enter and Shift+Enter go to the next and previous match, and Escape closes it. In the note, F3 and Shift+F3 do the same. While the bar is open, each edit searches the whole note again.
- Colors are fixed until themes arrive in stage 5.
- The default keys are in `vitric_editor/src/actions.rs`.

### 5.4 `vitric_app`

- **`Root`:** the window content. It shows the workspace, "Opening…", or a welcome screen with *[Open vault…]*. It runs the quit steps (6.1).
- **`Workspace`:** owns the `Vault`, the file tree panel, the tabs and the workspace banners. A tab is a note, or an error (7.1).
- **`Document`:** one open note, with its editor and its autosave. `DocumentState` is `Clean`, `Dirty`, `Saving`, `Conflict`, `Deleted` or `Unsaved` (the last save failed). The tab shows a dot for `Dirty` and `Saving`, and a label for the last three.
- **`FileTree`:** the panel shows the tree and does no file I/O. A click or a menu item sends an event, and the workspace does the work.
  - Notes show their name without `.md`. The rename field also hides `.md`, and adds it again.
  - Actions: the *+ Note* and *+ Folder* buttons, a right-click menu, F2 (rename) and Delete.
  - A new item goes into the selected folder, or into the folder of the selected file. A new note opens in a tab, and the rename field shows for a new note or folder.
  - The rename field shows above the list, with its error below it. Enter or a click outside the field confirms the name. Escape cancels.
- **Keys:** Ctrl+N new note, Ctrl+W close tab, Ctrl+Q quit, Ctrl+O open a vault from the welcome screen (Cmd on macOS for these four). Ctrl+Tab and Ctrl+Shift+Tab go to the next and previous tab.
- **Command line:** `vitric --vault <folder>` opens a vault without the picker. `--measure-startup` is in 8.5.
- **App folders:** Vitric finds them without a crate. If the environment does not give them, Vitric runs without a config, a log and recovery copies.

  | | Config (`config.json`: the last vault) | Local data (logs and recovery copies) |
  |---|---|---|
  | Windows | `%APPDATA%\Vitric` | `%LOCALAPPDATA%\Vitric` |
  | Linux | `$XDG_CONFIG_HOME/vitric`, else `~/.config/vitric` | `$XDG_DATA_HOME/vitric`, else `~/.local/share/vitric` |
  | macOS | `~/Library/Application Support/Vitric` | the same folder |

- **Vault state:** `.vitric/workspace.json` has the open tabs and the active tab. Vitric writes it when the tabs change and at quit.

## 6. Data flow

### 6.1 Normal flow

**Launch**
1. Open the vault from the command line, or the last vault, or show the picker. `Vault::open` runs on a background thread.
2. Show the workspace and start the watcher. On a background thread, scan the vault, and read `workspace.json` and the recovery copies.
3. Show the tree and open the saved tabs. Skip notes that are not in the tree. Show the recovery copies (6.3).

**Open a note**
- If the note is open, show its tab.
- If not, read the file on a background thread and open a new tab. If the read fails, open an error tab (7.1).

**Edit:** each edit is a `Transaction`. A `Clean` tab changes to `Dirty`, and the autosave timer starts again. In `Conflict` and `Deleted`, autosave stops.

**Autosave**
1. Take a snapshot of the rope, and change to `Saving`.
2. Make the bytes and write them on a background thread.
3. If the buffer version is still the version of the snapshot, change to `Clean`. If not, change to `Dirty`, and the running timer saves again.

Each tab has a maximum of one save in progress. A request during a save waits in one queue slot. A tab closes after its note is saved. If the save fails, the tab stays open.

**Quit:** a window close or Ctrl+Q starts these steps. The window stays open until they end.
1. Save all notes that have changes, with a maximum wait of 2 s.
2. Write `.vitric/workspace.json`.
3. If a note still has changes that are not on disk, write its recovery copy and show a prompt (7.2). This includes notes in `Conflict` and `Deleted`.

### 6.2 Changes outside Vitric

A watcher event for an open note starts a background read. Vitric compares the hash with the version that it last read or wrote:

| Condition | Action |
|---|---|
| The hash is the same | Ignore the event. In `Deleted`, the note goes back to `Clean` or `Dirty`. |
| The hash is different, and the editor has no unsaved changes | Reload the text as one undoable step. The cursor keeps its line and column, clamped to the new text. |
| The hash is different, and the editor has unsaved changes | Change to `Conflict`. A banner shows *[Keep mine]* (write now) and *[Load theirs]* (reload as an undoable step). |
| The file is gone, and the vault folder exists | Change to `Deleted`. A banner shows *[Save again]* and *[Close]*. |
| The file is gone, and the vault folder too | Not a delete. If the note has changes, save it, which fails and writes a recovery copy (7.3). |
| The file was renamed, and the watcher paired the two events | The tab follows the new path. |

During a save, the check waits until the save ends. A tab in `Conflict` or `Deleted` with changes asks before it closes: *[Close without my changes]* or *[Cancel]*. The *[Close]* button on the banner of a deleted note does not ask.

Events also update the `Tree`. A thread moves them from the watcher to the GPUI foreground.

**Tree actions on an open note**
- Rename: complete the pending save, rename, and then the tab follows the new path.
- Delete: try to complete the pending save, move the file to `.trash/`, and then close the tab.

### 6.3 Recovery copies

- **When:** a note has 3 failed saves in sequence, or a save fails and the vault folder is missing. After that, each failed save writes the copy again. Quit also writes copies (6.1).
- **Where:** `<local data>/recovery/<vault id>/<relative path>`. The vault id is the hash of the canonical vault path. Next to each copy, `<name>.vitric-recovery.json` keeps the vault path, a timestamp, and the hash of the disk version that the text started from.
- **Not the system temp folder:** Windows Storage Sense can delete temp files automatically.
- **Clean-up:** the next successful save of the note deletes the copy.
- **On launch:** a banner shows "Unsaved changes recovered for N notes". Each note has *[Restore]* and *[Discard]*.
  - *[Restore]* opens the note as `Dirty` with the recovered text. If the disk version is different from the one that the copy started from, the note opens in `Conflict`. If the note is open with unsaved changes, Vitric asks the user to close its tab first.
  - *[Discard]* deletes the copy.
- **Panic:** the panic hook does not write recovery copies.

## 7. Error handling

**Rules**
1. Vitric never loses text that the user typed.
2. Vitric never writes a file that it did not read completely.
3. The UI shows each failure. A log entry alone is not sufficient.
4. No `unwrap` on I/O. `vitric_vault` uses `thiserror`. The app uses `anyhow`.

Section 9 lists where the code breaks these rules.

### 7.1 Read errors

| Condition | Action |
|---|---|
| The file is not valid UTF-8, or is larger than 20 MB | Error tab: "Vitric can only open UTF-8 text", with *[Open in default app]* |
| Other read errors, for example permission denied | Error tab with the OS message and *[Retry]* |

### 7.2 Write errors

- The original file does not change before the rename. If the temp write fails (for example, the disk is full), Vitric deletes the temp file.
- After the retries of one save fail, the tab changes to `Unsaved` and shows "Not saved". The text stays in memory. Vitric saves again after 5 s, or 1 s after the next edit.
- After 3 failed saves in sequence, a banner shows the OS error.
- At quit, the prompt shows "N notes could not be saved", with *[Retry]* and *[Quit and keep recovery copies]*. There is no cancel button.

### 7.3 Vault and watcher errors

- **The vault folder disappears** (USB removed, network drive lost). Vitric notices it when a save or a rescan fails.
  1. A banner shows. The tabs keep their text.
  2. Failed saves write recovery copies.
  3. Vitric looks for the folder every 2 s. When it is back, Vitric scans again, starts the watcher again, and saves all notes.
- **Rescan:** Vitric scans the full tree again and checks each open note.
- **The watcher does not start:** a banner shows "Changes made outside Vitric will not be detected". The app continues.
- **The vault cannot be opened:** the welcome screen shows the error.

### 7.4 Tree action errors

- An invalid name or a duplicate name shows an inline error in the rename field. Nothing changes on disk.
- A failed create or delete shows a banner that the user can close.
- A rename that only changes letter case (`note.md` to `Note.md`) is permitted. On NTFS the target "exists" because it is the same file, so Vitric skips that check.

### 7.5 Config errors

If `config.json` or `workspace.json` is damaged or cannot be read, Vitric writes a log entry and uses defaults. A missing file gives the defaults with no log entry. These files never contain note text.

### 7.6 Crashes and logs

- The log is `<local data>/logs/vitric.log`, at level Info. When it is larger than 1 MB at launch, it moves to `vitric.old.log`. Debug builds also write to stderr.
- A panic writes `crash-<time>.log` in the same folder.

## 8. Testing

### 8.1 `vitric_text`

Unit tests are next to the code. `tests/random_undo.rs` applies 1,000 seeded random edits, undoes all of them, and redoes all of them.

### 8.2 `vitric_vault`

Tests that need files use real temp folders. Tests of the real watcher wait for a condition, not for a fixed time.

### 8.3 `vitric_editor` and `vitric_app`

`#[gpui::test]` tests use the GPUI test platform and its fake clock. GPUI tests run on one thread and do not permit the watcher thread, so they send `VaultEvent`s to the workspace directly. The real watcher runs in the smoke test (8.6).

### 8.4 Manual checklist

`docs/manual-checklist.md` has the checks that need a real Windows machine: IME, the removal of a USB vault, performance, and a case-only rename on NTFS.

### 8.5 Performance

| Criterion | Command | Measures |
|---|---|---|
| 1 | `cargo run --release -p vitric_bench -- vault-open` | open and scan a vault with 10,000 notes |
| 2 | `cargo run --release -p vitric_editor --example editor_check -- --bench` | 200 keystrokes in a 1 MB note: p50, p95 and max. The target is p95 < 16 ms. |
| 3 | `vitric --measure-startup` | the time to the first frame, and to the first frame with the complete tree |

A keystroke time is the key dispatch plus the editor's own layout and paint. It does not include the wait for the next display refresh. Startup time starts in `main`.

CI reports these numbers, but a slow result does not fail the build, because shared CI machines give noisy times.

### 8.6 CI (GitHub Actions)

- `ci.yml`, on Windows, Linux and macOS: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, and the vault benchmark. Linux also runs the other two benchmarks and the smoke test, in a real window under Xvfb with Mesa's software Vulkan driver.
- **Smoke test** (`cargo run --release -p vitric_app --example app_check`): it opens a vault, types with key events, waits for autosave, changes the file from outside, waits for the reload, types again, closes the window, and checks the bytes on disk. A failure fails the build.
- `audit.yml` runs `cargo deny check advisories sources` each day, and when `Cargo.lock`, `deny.toml` or the workflow changes. A vulnerability fails it. An "unmaintained" advisory fails it only for our direct dependencies, because we cannot change the GPUI tree. `sources` permits only crates.io and the git repositories in `deny.toml`.
- `windows-build.yml` builds `vitric.exe`. It runs only by hand.

## 9. Known gaps

Text can be lost or overwritten in these cases:

1. **Delete of a note that could not be saved.** Delete ignores the result of the save. It moves the old file to `.trash/` and closes the tab, so the unsaved text is lost. A note in `Conflict` always has this problem.
2. **A change outside Vitric just before or during a save.** A save does not read the file first. If the change was not detected yet, the save overwrites it with no `Conflict`.
3. **A failed recovery copy at quit.** The prompt promises recovery copies even if a copy could not be written, or if there is no local data folder.

Other gaps:

4. **BOM and line ending after a reload.** A reload replaces the text but keeps the old BOM flag and the old line ending for Enter. If another program added or removed the BOM, the next save changes it back.
5. **Old recovery copies.** Only *[Discard]* or a successful save deletes a copy. After *[Load theirs]*, the copy stays and can show again at the next launch. After a rename, the copy under the old path stays.
6. **A failed read after a watcher event** (for example, the file is now not UTF-8) is only in the log. This breaks rule 3 of section 7.
7. **Files larger than 20 MB** show the message about UTF-8 text.
