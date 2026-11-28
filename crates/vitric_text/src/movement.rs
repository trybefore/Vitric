//! Cursor movement on a rope. Each function takes a char offset and returns a char offset.
//!
//! Movement uses grapheme boundaries (UAX #29), so the cursor never stops inside an emoji,
//! a combining sequence, or between the `\r` and `\n` of a CRLF line ending.
//! Vertical movement needs layout data, so it is in `vitric_editor`.

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::point::line_content_len;

/// The start offset and the text of a line, line ending included.
fn line_text(rope: &Rope, line: usize) -> (usize, String) {
    (rope.line_to_char(line), rope.line(line).to_string())
}

fn byte_of(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

pub fn next_grapheme(rope: &Rope, offset: usize) -> usize {
    let len = rope.len_chars();
    if offset >= len {
        return len;
    }
    let line = rope.char_to_line(offset);
    let (start, text) = line_text(rope, line);
    let byte = byte_of(&text, offset - start);
    match text[byte..].graphemes(true).next() {
        Some(grapheme) => offset + char_count(grapheme),
        None => offset + 1,
    }
}

pub fn prev_grapheme(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len_chars());
    if offset == 0 {
        return 0;
    }
    let mut line = rope.char_to_line(offset);
    if rope.line_to_char(line) == offset {
        line -= 1;
    }
    let (start, text) = line_text(rope, line);
    let byte = byte_of(&text, offset - start);
    match text[..byte].graphemes(true).next_back() {
        Some(grapheme) => offset - char_count(grapheme),
        None => offset - 1,
    }
}

/// The end of the word at or after `offset`, on the same line. At the end of a line,
/// it moves to the start of the next line.
pub fn next_word_end(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    let (start, text) = line_text(rope, line);
    let content_end = start + line_content_len(rope, line);
    if offset >= content_end {
        return next_grapheme(rope, offset);
    }
    let byte = byte_of(&text, offset - start);
    for (index, segment) in text.split_word_bound_indices() {
        let end = index + segment.len();
        if end > byte && is_word(segment) {
            return start + char_count(&text[..end]);
        }
    }
    content_end
}

/// The start of the word before `offset`, on the same line. At the start of a line,
/// it moves to the end of the previous line.
pub fn prev_word_start(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    let (start, text) = line_text(rope, line);
    if offset == start {
        return prev_grapheme(rope, offset);
    }
    let byte = byte_of(&text, offset - start);
    let mut found = 0;
    for (index, segment) in text.split_word_bound_indices() {
        if index >= byte {
            break;
        }
        if is_word(segment) {
            found = index;
        }
    }
    start + char_count(&text[..found])
}

/// The start of the line that contains `offset`.
pub fn line_start(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len_chars());
    rope.line_to_char(rope.char_to_line(offset))
}

/// The end of the line text that contains `offset`, before the line ending.
pub fn line_end(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    rope.line_to_char(line) + line_content_len(rope, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves from offset 0 with `step` until the offset stops changing.
    fn walk(text: &str, step: fn(&Rope, usize) -> usize, from: usize) -> Vec<usize> {
        let rope = Rope::from_str(text);
        let mut stops = vec![from];
        loop {
            let next = step(&rope, *stops.last().unwrap());
            if next == *stops.last().unwrap() {
                return stops;
            }
            stops.push(next);
        }
    }

    #[test]
    fn graphemes_treat_crlf_emoji_and_combining_marks_as_one() {
        // "e" + combining acute (2 chars), CRLF (2 chars), thumbs up with skin tone (2 chars)
        let text = "e\u{301}\r\n👍🏽x";
        assert_eq!(walk(text, next_grapheme, 0), vec![0, 2, 4, 6, 7]);
        assert_eq!(walk(text, prev_grapheme, 7), vec![7, 6, 4, 2, 0]);
    }

    #[test]
    fn grapheme_moves_across_lf_and_lone_cr() {
        assert_eq!(walk("a\nb\rc", next_grapheme, 0), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(walk("a\nb\rc", prev_grapheme, 5), vec![5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn word_movement_on_one_line() {
        let text = "foo bar_baz, qux";
        assert_eq!(walk(text, next_word_end, 0), vec![0, 3, 11, 16]);
        assert_eq!(walk(text, prev_word_start, 16), vec![16, 13, 4, 0]);
    }

    #[test]
    fn word_movement_crosses_line_endings() {
        let text = "ab\r\ncd";
        assert_eq!(walk(text, next_word_end, 0), vec![0, 2, 4, 6]);
        assert_eq!(walk(text, prev_word_start, 6), vec![6, 4, 2, 0]);
    }

    #[test]
    fn word_movement_from_the_middle_of_a_word() {
        let rope = Rope::from_str("hello world");
        assert_eq!(next_word_end(&rope, 2), 5);
        assert_eq!(prev_word_start(&rope, 8), 6);
    }

    #[test]
    fn line_start_and_end() {
        let rope = Rope::from_str("ab\r\ncde\n");
        assert_eq!(line_start(&rope, 5), 4);
        assert_eq!(line_end(&rope, 5), 7);
        assert_eq!(line_end(&rope, 0), 2);
        assert_eq!(line_start(&rope, 8), 8);
        assert_eq!(line_end(&rope, 8), 8);
    }
}
