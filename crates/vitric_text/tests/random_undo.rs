//! 1,000 random edits, then undo all of them. The text must be the original text.

use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use vitric_text::{Buffer, Edit, Selection, Transaction};

const PIECES: &[&str] = &["a", "b", " ", "é", "👍", "\n", "\r\n", "xyz", ""];

#[test]
fn undo_all_restores_the_original_and_redo_all_restores_the_end() {
    let original = "first line\r\nsecond line\nthird 👍\n";
    let mut buffer = Buffer::from_text(original, false);
    let mut rng = StdRng::seed_from_u64(0x5eed);
    let mut now = Instant::now();

    for _ in 0..1000 {
        let len = buffer.len_chars();
        let start = rng.random_range(0..=len);
        let end = (start + rng.random_range(0..4)).min(len);
        let text = PIECES[rng.random_range(0..PIECES.len())];
        // Some edits come fast, so typing groups also get tested.
        now += Duration::from_millis(rng.random_range(0..1000));
        buffer.apply_at(
            Transaction::new(
                vec![Edit::replace(start..end, text)],
                Selection::cursor(start),
                Selection::cursor(start + text.chars().count()),
            ),
            now,
        );
    }
    let end_text = buffer.rope().to_string();

    while buffer.undo().is_some() {}
    assert_eq!(buffer.rope().to_string(), original);

    while buffer.redo().is_some() {}
    assert_eq!(buffer.rope().to_string(), end_text);
}
