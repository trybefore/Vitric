use std::time::Instant;

use ropey::Rope;

use crate::history::History;
use crate::transaction::{Edit, Selection, Transaction};

const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The line ending that Enter inserts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

/// The text of one note.
///
/// The rope keeps the text exactly as the file has it, `\r\n` included. Only the BOM is
/// kept outside the rope, as a flag. See `docs/adr/0002-exact-bytes-no-line-ending-conversion.md`.
pub struct Buffer {
    rope: Rope,
    has_bom: bool,
    line_ending: LineEnding,
    history: History,
    version: u64,
}

impl Buffer {
    /// `text` is the file text without the BOM.
    pub fn from_text(text: &str, has_bom: bool) -> Self {
        Self {
            rope: Rope::from_str(text),
            has_bom,
            line_ending: detect_line_ending(text),
            history: History::default(),
            version: 0,
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// A cheap copy of the text. Ropey clones share their nodes.
    pub fn snapshot(&self) -> Rope {
        self.rope.clone()
    }

    /// Increases by one on each apply, undo and redo.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn has_bom(&self) -> bool {
        self.has_bom
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// The exact bytes to write to disk, BOM included.
    pub fn to_bytes(&self) -> Vec<u8> {
        rope_to_bytes(&self.rope, self.has_bom)
    }

    pub fn apply(&mut self, tx: Transaction) {
        self.apply_at(tx, Instant::now());
    }

    /// Same as `apply`, with the time given. Tests use it to control undo grouping.
    pub fn apply_at(&mut self, tx: Transaction, now: Instant) {
        let inverse = apply_edits(&mut self.rope, &tx.edits);
        self.history.push(tx, inverse, now);
        self.version += 1;
    }

    /// Undoes one step. Returns the selection from before that step.
    pub fn undo(&mut self) -> Option<Selection> {
        let step = self.history.pop_undo()?;
        apply_edits(&mut self.rope, &step.inverse);
        let selection = step.forward.before;
        self.history.push_redo(step);
        self.version += 1;
        Some(selection)
    }

    /// Redoes one step. Returns the selection from after that step.
    pub fn redo(&mut self) -> Option<Selection> {
        let step = self.history.pop_redo()?;
        apply_edits(&mut self.rope, &step.forward.edits);
        let selection = step.forward.after;
        self.history.push_undo_after_redo(step);
        self.version += 1;
        Some(selection)
    }
}

/// The exact bytes of `rope`, with a BOM first when `has_bom` is true.
pub fn rope_to_bytes(rope: &Rope, has_bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(rope.len_bytes() + BOM.len());
    if has_bom {
        out.extend_from_slice(BOM);
    }
    for chunk in rope.chunks() {
        out.extend_from_slice(chunk.as_bytes());
    }
    out
}

/// CRLF when the text has more `\r\n` than lone `\n`. LF in all other cases,
/// including text with no line break.
fn detect_line_ending(text: &str) -> LineEnding {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

/// Applies `edits` to `rope` and returns the edits that undo them.
fn apply_edits(rope: &mut Rope, edits: &[Edit]) -> Vec<Edit> {
    let mut previous_end = 0;
    for edit in edits {
        assert!(
            edit.range.start >= previous_end
                && edit.range.start <= edit.range.end
                && edit.range.end <= rope.len_chars(),
            "edits must be sorted, must not overlap, and must be inside the text"
        );
        previous_end = edit.range.end;
    }

    let mut inverse = Vec::with_capacity(edits.len());
    let mut delta: isize = 0;
    for edit in edits {
        let removed = rope.slice(edit.range.clone()).to_string();
        let start = edit
            .range
            .start
            .checked_add_signed(delta)
            .expect("offset fits");
        let inserted = edit.text.chars().count();
        inverse.push(Edit::replace(start..start + inserted, removed));
        delta += inserted as isize - edit.range.len() as isize;
    }

    for edit in edits.iter().rev() {
        rope.remove(edit.range.clone());
        rope.insert(edit.range.start, &edit.text);
    }
    inverse
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn insert(at: usize, text: &str) -> Transaction {
        let len = text.chars().count();
        Transaction::new(
            vec![Edit::insert(at, text)],
            Selection::cursor(at),
            Selection::cursor(at + len),
        )
    }

    #[test]
    fn unedited_text_round_trips_exactly() {
        for text in ["a\nb\n", "a\r\nb\r\n", "a\r\nb\nc\r", "", "no line break"] {
            assert_eq!(Buffer::from_text(text, false).to_bytes(), text.as_bytes());
        }
    }

    #[test]
    fn bom_is_written_back() {
        let buffer = Buffer::from_text("hi", true);
        assert_eq!(buffer.to_bytes(), b"\xEF\xBB\xBFhi");
        assert!(buffer.has_bom());
    }

    #[test]
    fn line_ending_is_the_dominant_style() {
        assert_eq!(
            Buffer::from_text("a\r\nb\r\nc\n", false).line_ending(),
            LineEnding::CrLf
        );
        assert_eq!(
            Buffer::from_text("a\nb\nc\r\n", false).line_ending(),
            LineEnding::Lf
        );
        assert_eq!(
            Buffer::from_text("a\r\nb\n", false).line_ending(),
            LineEnding::Lf
        );
        assert_eq!(
            Buffer::from_text("no break", false).line_ending(),
            LineEnding::Lf
        );
        assert_eq!(LineEnding::CrLf.as_str(), "\r\n");
    }

    #[test]
    fn apply_edits_in_one_transaction() {
        let mut buffer = Buffer::from_text("hello world", false);
        buffer.apply(Transaction::new(
            vec![
                Edit::replace(0..5, "HELLO"),
                Edit::delete(5..6),
                Edit::insert(11, "!"),
            ],
            Selection::cursor(0),
            Selection::cursor(11),
        ));
        assert_eq!(buffer.rope().to_string(), "HELLOworld!");
        assert_eq!(buffer.version(), 1);
    }

    #[test]
    #[should_panic(expected = "edits must be sorted")]
    fn overlapping_edits_panic() {
        let mut buffer = Buffer::from_text("hello", false);
        buffer.apply(Transaction::new(
            vec![Edit::delete(0..3), Edit::delete(2..4)],
            Selection::cursor(0),
            Selection::cursor(0),
        ));
    }

    #[test]
    fn undo_and_redo_restore_text_and_selection() {
        let mut buffer = Buffer::from_text("ab", false);
        let t0 = Instant::now();
        buffer.apply_at(insert(1, "X"), t0);
        buffer.apply_at(insert(0, "Y"), t0 + Duration::from_secs(2));
        assert_eq!(buffer.rope().to_string(), "YaXb");

        assert_eq!(buffer.undo(), Some(Selection::cursor(0)));
        assert_eq!(buffer.rope().to_string(), "aXb");
        assert_eq!(buffer.undo(), Some(Selection::cursor(1)));
        assert_eq!(buffer.rope().to_string(), "ab");
        assert_eq!(buffer.undo(), None);

        assert_eq!(buffer.redo(), Some(Selection::cursor(2)));
        assert_eq!(buffer.rope().to_string(), "aXb");
        assert_eq!(buffer.version(), 5);
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut buffer = Buffer::from_text("", false);
        buffer.apply(insert(0, "a"));
        buffer.undo();
        buffer.apply(insert(0, "b"));
        assert_eq!(buffer.redo(), None);
        assert_eq!(buffer.rope().to_string(), "b");
    }

    #[test]
    fn fast_typing_is_one_undo_step() {
        let mut buffer = Buffer::from_text("", false);
        let t0 = Instant::now();
        for (i, ch) in ["h", "é", "👍"].iter().enumerate() {
            buffer.apply_at(insert(i, ch), t0 + Duration::from_millis(100 * i as u64));
        }
        assert_eq!(buffer.rope().to_string(), "hé👍");
        assert_eq!(buffer.undo(), Some(Selection::cursor(0)));
        assert_eq!(buffer.rope().to_string(), "");
        assert_eq!(buffer.redo(), Some(Selection::cursor(3)));
        assert_eq!(buffer.rope().to_string(), "hé👍");
    }

    #[test]
    fn typing_groups_break_on_pause_jump_and_newline() {
        let mut buffer = Buffer::from_text("", false);
        let t0 = Instant::now();
        buffer.apply_at(insert(0, "a"), t0);
        buffer.apply_at(insert(1, "b"), t0 + Duration::from_millis(600)); // pause
        buffer.apply_at(insert(0, "c"), t0 + Duration::from_millis(700)); // jump
        buffer.apply_at(insert(3, "\n"), t0 + Duration::from_millis(800)); // newline
        buffer.apply_at(insert(4, "d"), t0 + Duration::from_millis(900));
        assert_eq!(buffer.rope().to_string(), "cab\nd");
        let mut steps = 0;
        while buffer.undo().is_some() {
            steps += 1;
        }
        assert_eq!(steps, 5);
    }

    #[test]
    fn crlf_survives_an_edit_elsewhere() {
        let mut buffer = Buffer::from_text("a\r\nb\r\n", false);
        buffer.apply(insert(3, "X"));
        assert_eq!(buffer.to_bytes(), b"a\r\nXb\r\n");
    }
}
