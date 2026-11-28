use std::ops::Range;

/// The number of rows (wrapped visual lines) of each logical line.
///
/// Only lines that the editor has shaped have a known row count. Other lines count as one
/// row. So the scroll height is an estimate until the user has scrolled past each line.
/// All rows have the same height in stage 1, so a row index times the line height is a y
/// position.
#[derive(Debug, Default)]
pub(crate) struct LineRows {
    rows: Vec<Option<u32>>,
    /// `prefix[i]` is the first row of line `i`. It has one more entry than `rows`.
    prefix: Vec<u64>,
    prefix_valid: bool,
}

impl LineRows {
    pub fn new(line_count: usize) -> Self {
        let mut rows = Self::default();
        rows.reset(line_count);
        rows
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Forgets all measurements, for example after a width change or an undo.
    pub fn reset(&mut self, line_count: usize) {
        self.rows = vec![None; line_count.max(1)];
        self.prefix_valid = false;
    }

    /// Replaces the lines in `old` with `new_count` lines that are not measured yet.
    pub fn splice(&mut self, old: Range<usize>, new_count: usize) {
        let old = old.start.min(self.rows.len())..old.end.min(self.rows.len());
        self.rows.splice(old, std::iter::repeat_n(None, new_count));
        if self.rows.is_empty() {
            self.rows.push(None);
        }
        self.prefix_valid = false;
    }

    pub fn set(&mut self, line: usize, rows: u32) {
        if let Some(slot) = self.rows.get_mut(line)
            && *slot != Some(rows)
        {
            *slot = Some(rows);
            self.prefix_valid = false;
        }
    }

    #[cfg(test)]
    pub fn is_measured(&self, line: usize) -> bool {
        self.rows.get(line).is_some_and(Option::is_some)
    }

    pub fn rows_of(&self, line: usize) -> u32 {
        self.rows.get(line).copied().flatten().unwrap_or(1)
    }

    fn ensure_prefix(&mut self) {
        if self.prefix_valid {
            return;
        }
        self.prefix.clear();
        self.prefix.reserve(self.rows.len() + 1);
        let mut total = 0u64;
        self.prefix.push(0);
        for rows in &self.rows {
            total += u64::from(rows.unwrap_or(1));
            self.prefix.push(total);
        }
        self.prefix_valid = true;
    }

    pub fn total_rows(&mut self) -> u64 {
        self.ensure_prefix();
        self.prefix.last().copied().unwrap_or(0)
    }

    /// The first row of `line`.
    pub fn row_start(&mut self, line: usize) -> u64 {
        self.ensure_prefix();
        self.prefix[line.min(self.rows.len())]
    }

    /// The line that contains `row`, and the row inside that line. A row past the end gives
    /// the last row of the last line.
    pub fn line_at_row(&mut self, row: u64) -> (usize, u32) {
        self.ensure_prefix();
        let last = self.rows.len() - 1;
        let total = self.prefix[self.rows.len()];
        if row >= total {
            return (last, self.rows_of(last) - 1);
        }
        // The last line whose first row is <= row.
        let line = self.prefix.partition_point(|start| *start <= row) - 1;
        (line, (row - self.prefix[line]) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmeasured_lines_count_as_one_row() {
        let mut rows = LineRows::new(3);
        assert_eq!(rows.total_rows(), 3);
        rows.set(1, 4);
        assert_eq!(rows.total_rows(), 6);
        assert_eq!(rows.row_start(2), 5);
        assert!(rows.is_measured(1));
        assert!(!rows.is_measured(0));
    }

    #[test]
    fn line_at_row_finds_the_line_and_the_row_inside_it() {
        let mut rows = LineRows::new(3);
        rows.set(1, 3);
        assert_eq!(rows.line_at_row(0), (0, 0));
        assert_eq!(rows.line_at_row(1), (1, 0));
        assert_eq!(rows.line_at_row(3), (1, 2));
        assert_eq!(rows.line_at_row(4), (2, 0));
        assert_eq!(rows.line_at_row(99), (2, 0));
    }

    #[test]
    fn splice_replaces_lines_with_unmeasured_ones() {
        let mut rows = LineRows::new(4);
        for line in 0..4 {
            rows.set(line, 2);
        }
        rows.splice(1..3, 3);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows.total_rows(), 2 + 3 + 2);
        assert!(rows.is_measured(0) && !rows.is_measured(1) && rows.is_measured(4));
    }

    #[test]
    fn there_is_always_one_line() {
        let mut rows = LineRows::new(0);
        assert_eq!(rows.len(), 1);
        rows.splice(0..1, 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.line_at_row(0), (0, 0));
    }
}
