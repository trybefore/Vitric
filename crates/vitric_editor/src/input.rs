//! The platform text input: typed text and IME composition.
//!
//! GPUI sends ranges in UTF-16 code units. The buffer uses chars. Ropey converts.

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, px, size,
};

use crate::editor::Editor;
use crate::layout::{char_to_byte, line_content, shape};

/// An IME composition in progress. Each composition update is a buffer edit. When the
/// composition ends, the editor undoes those edits and applies the final text as one edit,
/// so one undo removes the whole composed text.
#[derive(Clone, Debug)]
pub(crate) struct Composition {
    /// The range that the composition replaced, in chars, before the first update.
    pub original: Range<usize>,
    pub steps: usize,
}

impl Editor {
    fn char_to_utf16(&self, chars: usize) -> usize {
        let rope = self.rope();
        rope.char_to_utf16_cu(chars.min(rope.len_chars()))
    }

    fn char_from_utf16(&self, units: usize) -> usize {
        let rope = self.rope();
        rope.utf16_cu_to_char(units.min(rope.len_utf16_cu()))
    }

    fn range_from_utf16_units(&self, range: &Range<usize>) -> Range<usize> {
        self.char_from_utf16(range.start)..self.char_from_utf16(range.end)
    }

    fn range_to_utf16_units(&self, range: &Range<usize>) -> Range<usize> {
        self.char_to_utf16(range.start)..self.char_to_utf16(range.end)
    }

    /// Ends the composition: undoes its steps and applies `text` once.
    fn finish_composition(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(composition) = self.composition.take() else {
            return false;
        };
        self.marked = None;
        for _ in 0..composition.steps {
            self.buffer.undo();
        }
        self.rows.reset(self.rope().len_lines());
        // Undo restores this selection, so it must be the one from before the composition.
        self.selection = vitric_text::Selection {
            anchor: composition.original.start,
            head: composition.original.end,
        };
        self.edit(composition.original, text, cx);
        true
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16_units(&range_utf16);
        actual_range.replace(self.range_to_utf16_units(&range));
        Some(self.rope().slice(range).to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16_units(&self.selection.range()),
            reversed: self.selection.head < self.selection.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.range_from_utf16_units(&range_utf16);
        self.set_selection(
            vitric_text::Selection {
                anchor: range.start,
                head: range.end,
            },
            cx,
        );
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.rope().len_utf16_cu())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|range| self.range_to_utf16_units(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(marked) = self.marked.clone() {
            let text = self.rope().slice(marked).to_string();
            self.finish_composition(&text, cx);
        }
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16_units(&r))
            .or(self.marked.clone())
            .unwrap_or(self.selection.range());
        if self.marked.as_ref() == Some(&range) && self.finish_composition(text, cx) {
            return;
        }
        self.composition = None;
        self.marked = None;
        self.edit(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16_units(&r))
            .or(self.marked.clone())
            .unwrap_or(self.selection.range());
        let composition = self.composition.get_or_insert(Composition {
            original: range.clone(),
            steps: 0,
        });
        composition.steps += 1;
        let start = range.start;
        self.edit(range, text, cx);
        let len = text.chars().count();
        self.marked = (len > 0).then(|| start..start + len);
        if let Some(selected) = new_selected_range_utf16 {
            let base = self.char_to_utf16(start);
            let total = text.encode_utf16().count();
            let anchor = self.char_from_utf16(base + selected.start.min(total));
            let head = self.char_from_utf16(base + selected.end.min(total));
            self.selection = vitric_text::Selection { anchor, head };
        }
        if len == 0 {
            self.composition = None;
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let offset = self.char_from_utf16(range_utf16.start);
        let line = self.rope().char_to_line(offset);
        let text = line_content(self.rope(), line);
        let top = layout.lines.iter().find(|l| l.line == line)?.top;
        let shaped = shape(window, &layout.params, &text, None);
        let local = offset - self.rope().line_to_char(line);
        let pos =
            shaped.position_for_index(char_to_byte(&text, local), layout.params.line_height)?;
        let origin = layout.text_bounds.origin + point(pos.x, top + pos.y - self.scroll_y);
        Some(Bounds::new(origin, size(px(2.), layout.params.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.offset_at(position)
            .map(|offset| self.char_to_utf16(offset))
    }
}
