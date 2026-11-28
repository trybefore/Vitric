# Manual checklist for stage 1

These checks need a real Windows machine, so CI cannot do them (spec section 8.4). Do them before stage 1 is marked done. Use a release build:

```
cargo build --release -p vitric_app
```

Write the date, the Windows version and the result of each check in the PR or the release notes.

## 1. Windows IME

Do these steps in a note:

1. Add the Japanese input method (Microsoft IME) in Windows settings.
2. Select the Japanese input method. Type `nihongo` and press Space.
3. Make sure that the candidate window shows next to the cursor.
4. Press Enter. Make sure that the note shows `日本語`.
5. Press Ctrl+Z one time. Make sure that all of `日本語` goes away.
6. Do steps 1 to 5 again with the Chinese input method (Microsoft Pinyin). Type `zhongwen` and select `中文`.
7. Press Win + . to open the emoji picker. Select an emoji.
8. Make sure that the note shows the emoji, and that Left and Right move over it in one step.

## 2. Remove a USB vault during typing

1. Open a vault on a USB drive.
2. Type in a note.
3. Remove the USB drive while you type.
4. Make sure that the banner "The vault folder is not available" shows, and that the text stays in the tab.
5. Type more text.
6. Put the USB drive back.
7. Make sure that the banner goes away in a few seconds, and that the note on the drive has all the text.
8. Do steps 1 to 3 again. Then close Vitric before you put the drive back.
9. Make sure that Vitric asks "1 note could not be saved". Click *Quit and keep recovery copies*.
10. Put the drive back and start Vitric.
11. Make sure that the banner "Unsaved changes recovered for 1 note" shows. Click *Restore*, and make sure that the note has all the text.

## 3. Performance on Windows

The spec (section 4) has 3 performance targets. Measure them on the Windows machine:

| Target | Command | Pass |
|---|---|---|
| A vault with 10,000 notes opens in less than 1 s | `cargo run --release -p vitric_bench -- vault-open` | the line ends with `PASS` |
| One keystroke in a 1 MB note takes less than 16 ms | `cargo run --release -p vitric_editor --example editor_check -- --bench` | the line ends with `PASS` |
| The first usable window shows in less than 500 ms | `target\release\vitric.exe --vault <a vault> --measure-startup` | `first frame` is less than 500 ms |

Do the startup measure 3 times, and write the slowest result. Restart Windows before the vault open benchmark, so the files are not in memory.

## 4. Case-only rename on NTFS

1. Make a note `note.md`.
2. Rename it to `Note` in the file tree.
3. Make sure that Explorer shows `Note.md`, and that the tab title is `Note`.
