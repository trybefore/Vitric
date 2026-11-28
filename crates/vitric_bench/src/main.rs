//! Performance checks for Vitric. Run with `--release`.
//!
//! `cargo run --release -p vitric_bench -- vault-open` makes a vault with 10,000 notes in
//! the system temp folder, and measures the time to open and scan it. The target is less
//! than 1 s (spec section 4, success criterion 1).

use std::path::PathBuf;
use std::time::Instant;

use vitric_vault::Vault;

const NOTES: usize = 10_000;
const FOLDERS: usize = 100;
const TARGET_MS: u128 = 1000;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("vault-open") => vault_open(),
        _ => {
            eprintln!("usage: vitric_bench vault-open");
            std::process::exit(2);
        }
    }
}

fn vault_open() {
    let root = std::env::temp_dir().join(format!("vitric-bench-{}", std::process::id()));
    make_vault(&root);

    let start = Instant::now();
    let result = Vault::open(&root).and_then(|vault| vault.scan());
    let elapsed = start.elapsed();
    let _ = std::fs::remove_dir_all(&root);

    match result {
        Ok(tree) => {
            let ms = elapsed.as_millis();
            let verdict = if ms < TARGET_MS { "PASS" } else { "SLOW" };
            println!(
                "vault-open: {} notes in {ms} ms (target < {TARGET_MS} ms) {verdict}",
                tree.notes().count()
            );
        }
        Err(error) => {
            eprintln!("vault-open failed: {error}");
            std::process::exit(1);
        }
    }
}

fn make_vault(root: &PathBuf) {
    let _ = std::fs::remove_dir_all(root);
    for folder in 0..FOLDERS {
        let dir = root.join(format!("folder {folder:03}"));
        if let Err(error) = std::fs::create_dir_all(&dir) {
            eprintln!("cannot create {}: {error}", dir.display());
            std::process::exit(1);
        }
        for note in 0..NOTES / FOLDERS {
            let text = format!("# Note {folder}-{note}\n\nSome text for the benchmark.\n");
            if let Err(error) = std::fs::write(dir.join(format!("note {note:03}.md")), text) {
                eprintln!("cannot write a note: {error}");
                std::process::exit(1);
            }
        }
    }
}
