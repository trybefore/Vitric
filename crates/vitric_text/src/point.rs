use ropey::Rope;

/// A line and a column, both zero-based. `column` counts chars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub line: usize,
    pub column: usize,
}

/// The line and column of a char offset. Offsets past the end are clamped.
pub fn point_of(rope: &Rope, offset: usize) -> Point {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    Point {
        line,
        column: offset - rope.line_to_char(line),
    }
}

/// The char offset of a point. A line past the end clamps to the last line, and a column
/// past the end of the line clamps to the end of the line text, before its line ending.
pub fn offset_of(rope: &Rope, point: Point) -> usize {
    let line = point.line.min(rope.len_lines() - 1);
    rope.line_to_char(line) + point.column.min(line_content_len(rope, line))
}

/// The number of chars in a line, without its line ending.
pub(crate) fn line_content_len(rope: &Rope, line: usize) -> usize {
    let slice = rope.line(line);
    let n = slice.len_chars();
    if n >= 2 && slice.char(n - 2) == '\r' && slice.char(n - 1) == '\n' {
        n - 2
    } else if n >= 1 && matches!(slice.char(n - 1), '\n' | '\r') {
        n - 1
    } else {
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_and_offset_round_trip() {
        let rope = Rope::from_str("ab\r\ncdé\nf");
        assert_eq!(point_of(&rope, 0), Point { line: 0, column: 0 });
        assert_eq!(point_of(&rope, 4), Point { line: 1, column: 0 });
        assert_eq!(point_of(&rope, 7), Point { line: 1, column: 3 });
        assert_eq!(point_of(&rope, 99), Point { line: 2, column: 1 });
        for offset in [0, 1, 2, 4, 5, 6, 7, 8, 9] {
            assert_eq!(offset_of(&rope, point_of(&rope, offset)), offset);
        }
    }

    #[test]
    fn offset_of_clamps() {
        let rope = Rope::from_str("ab\r\ncd");
        assert_eq!(
            offset_of(
                &rope,
                Point {
                    line: 0,
                    column: 10
                }
            ),
            2
        );
        assert_eq!(offset_of(&rope, Point { line: 9, column: 1 }), 5);
    }

    #[test]
    fn line_content_len_excludes_each_line_ending() {
        let rope = Rope::from_str("ab\r\ncd\nef\rgh");
        let lens: Vec<_> = (0..rope.len_lines())
            .map(|l| line_content_len(&rope, l))
            .collect();
        assert_eq!(lens, vec![2, 2, 2, 2]);
    }
}
