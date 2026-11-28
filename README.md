# Vitric

Vitric is a local-first markdown editor for the desktop, written in Rust with
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui). Your notes are plain `.md`
files in a folder (a "vault"). There is no Electron and no web view.

**Status: early.** Stage 1 has a file tree, tabs, a plain-text source editor, find in the current
file, and autosave with recovery copies. Live preview, wikilinks, search and themes come later.
[docs/design.md](docs/design.md) has the design and the planned stages.

## Build

You need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml`
names.

- **Windows:** Visual Studio Build Tools with the C++ workload and the Windows SDK. A release
  build needs `fxc.exe` from the SDK.
- **Linux:** the packages that [ci.yml](.github/workflows/ci.yml) installs.
- **macOS:** CI builds it, but development is on Windows.

```
cargo run --release -p vitric_app
cargo run --release -p vitric_app -- --vault path/to/notes
cargo test --workspace
```

## Documentation

- [docs/design.md](docs/design.md): the design. Comments in the code call it "the spec".
- [docs/adr](docs/adr): why some decisions were made.
- [docs/manual-checklist.md](docs/manual-checklist.md): the checks that CI cannot do.

## License

Copyright 2026 Daniel Boman

[Apache License 2.0](LICENSE)
