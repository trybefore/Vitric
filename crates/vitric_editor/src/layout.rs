//! Text shaping helpers. GPUI works in byte offsets of the shaped string. The buffer works
//! in char offsets. These helpers convert between the two for one logical line.

use std::ops::Range;

use gpui::{Font, Hsla, Pixels, SharedString, TextRun, UnderlineStyle, Window, WrappedLine, px};
use vitric_text::Rope;

/// The text style values that the editor needs to shape and place lines.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextParams {
    pub font: Font,
    pub font_size: Pixels,
    pub color: Hsla,
    pub line_height: Pixels,
    /// `None` in a single-line editor: no soft wrap.
    pub wrap_width: Option<Pixels>,
}

impl TextParams {
    pub fn from_window(window: &Window, wrap_width: Option<Pixels>) -> Self {
        let style = window.text_style();
        Self {
            font: style.font(),
            font_size: style.font_size.to_pixels(window.rem_size()),
            color: style.color,
            line_height: window.line_height(),
            wrap_width: wrap_width.map(|w| w.max(px(1.))),
        }
    }
}

/// The text of a logical line, without its line ending.
pub(crate) fn line_content(rope: &Rope, line: usize) -> String {
    let mut text = rope.line(line).to_string();
    while text.ends_with(['\n', '\r']) {
        text.pop();
    }
    text
}

pub(crate) fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

pub(crate) fn byte_to_char(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    let mut byte = byte;
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].chars().count()
}

/// Shapes one logical line. `underline` is a byte range, for IME composition text.
pub(crate) fn shape(
    window: &Window,
    params: &TextParams,
    text: &str,
    underline: Option<Range<usize>>,
) -> WrappedLine {
    let base = TextRun {
        len: text.len(),
        font: params.font.clone(),
        color: params.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = match underline {
        Some(marked) if !marked.is_empty() && marked.end <= text.len() => vec![
            TextRun {
                len: marked.start,
                ..base.clone()
            },
            TextRun {
                len: marked.len(),
                underline: Some(UnderlineStyle {
                    color: Some(params.color),
                    thickness: px(1.),
                    wavy: false,
                }),
                ..base.clone()
            },
            TextRun {
                len: text.len() - marked.end,
                ..base
            },
        ],
        _ => vec![base],
    };
    window
        .text_system()
        .shape_text(
            SharedString::from(text.to_owned()),
            params.font_size,
            &runs,
            params.wrap_width,
            None,
        )
        .ok()
        .and_then(|lines| lines.into_iter().next())
        .unwrap_or_default()
}

/// The number of rows of a shaped line.
pub(crate) fn rows_in(line: &WrappedLine) -> u32 {
    line.wrap_boundaries().len() as u32 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_and_byte_offsets_round_trip() {
        let text = "aé👍b";
        assert_eq!(char_to_byte(text, 0), 0);
        assert_eq!(char_to_byte(text, 2), 3);
        assert_eq!(char_to_byte(text, 3), 7);
        assert_eq!(char_to_byte(text, 9), text.len());
        for chars in 0..=4 {
            assert_eq!(byte_to_char(text, char_to_byte(text, chars)), chars);
        }
        // A byte inside a char rounds down to that char.
        assert_eq!(byte_to_char(text, 2), 1);
    }

    #[test]
    fn line_content_drops_each_line_ending() {
        let rope = Rope::from_str("a\r\nb\nc");
        assert_eq!(line_content(&rope, 0), "a");
        assert_eq!(line_content(&rope, 1), "b");
        assert_eq!(line_content(&rope, 2), "c");
    }
}
