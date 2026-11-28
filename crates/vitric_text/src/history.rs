use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;

use crate::transaction::{Edit, Transaction};

/// Typing inserts that come less than this time apart go into one undo step.
const GROUP_WINDOW: Duration = Duration::from_millis(500);

pub(crate) struct Step {
    pub forward: Transaction,
    pub inverse: Vec<Edit>,
    /// The char offset after the last typed grapheme, when this step is a typing group.
    typing_end: Option<usize>,
    time: Instant,
}

#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl History {
    /// Records an applied transaction. A typing insert merges into the previous step when
    /// it starts where that step ended, and less than `GROUP_WINDOW` passed.
    pub fn push(&mut self, forward: Transaction, inverse: Vec<Edit>, now: Instant) {
        self.redo.clear();
        let typing = typing_insert(&forward);
        if let (Some((start, len)), Some(last)) = (typing, self.undo.last_mut())
            && last.typing_end == Some(start)
            && now.saturating_duration_since(last.time) < GROUP_WINDOW
        {
            last.forward.edits[0].text.push_str(&forward.edits[0].text);
            last.forward.after = forward.after;
            last.inverse[0].range.end += len;
            last.typing_end = Some(start + len);
            last.time = now;
            return;
        }
        self.undo.push(Step {
            forward,
            inverse,
            typing_end: typing.map(|(start, len)| start + len),
            time: now,
        });
    }

    pub fn pop_undo(&mut self) -> Option<Step> {
        self.undo.pop()
    }

    pub fn push_redo(&mut self, step: Step) {
        self.redo.push(step);
    }

    pub fn pop_redo(&mut self) -> Option<Step> {
        self.redo.pop()
    }

    /// Puts a redone step back on the undo stack. New typing never merges into it.
    pub fn push_undo_after_redo(&mut self, mut step: Step) {
        step.typing_end = None;
        self.undo.push(step);
    }
}

/// Returns `(start, char count)` when the transaction inserts exactly one grapheme,
/// with no line break, and removes nothing.
fn typing_insert(tx: &Transaction) -> Option<(usize, usize)> {
    let [edit] = tx.edits.as_slice() else {
        return None;
    };
    if !edit.range.is_empty()
        || edit.text.contains(['\n', '\r'])
        || edit.text.graphemes(true).count() != 1
    {
        return None;
    }
    Some((edit.range.start, edit.text.chars().count()))
}
