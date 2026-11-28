use std::ops::Range;

use ropey::Rope;

/// A cursor or a selection, in char offsets into the rope.
///
/// `anchor` is where the selection started. `head` is where the cursor is.
/// When `anchor == head`, the selection is a plain cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn cursor(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// Replaces the chars in `range` with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self {
            range: at..at,
            text: text.into(),
        }
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self {
            range,
            text: String::new(),
        }
    }

    pub fn replace(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }
}

/// A group of edits that the buffer applies, undoes and redoes as one step.
///
/// The edit ranges use the char offsets of the text before the transaction.
/// They must be sorted, and they must not overlap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub edits: Vec<Edit>,
    pub before: Selection,
    pub after: Selection,
}

impl Transaction {
    pub fn new(edits: Vec<Edit>, before: Selection, after: Selection) -> Self {
        Self {
            edits,
            before,
            after,
        }
    }

    /// One edit that replaces all of `current` with `text`. A reload from disk uses this,
    /// so that undo can restore the old text.
    pub fn replace_all(
        current: &Rope,
        text: impl Into<String>,
        before: Selection,
        after: Selection,
    ) -> Self {
        Self::new(
            vec![Edit::replace(0..current.len_chars(), text)],
            before,
            after,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_range_is_ordered() {
        let s = Selection { anchor: 7, head: 2 };
        assert_eq!(s.range(), 2..7);
        assert!(!s.is_empty());
        assert!(Selection::cursor(3).is_empty());
    }

    #[test]
    fn replace_all_covers_the_full_text() {
        let rope = Rope::from_str("héllo");
        let tx = Transaction::replace_all(&rope, "new", Selection::cursor(1), Selection::cursor(0));
        assert_eq!(tx.edits, vec![Edit::replace(0..5, "new")]);
    }
}
