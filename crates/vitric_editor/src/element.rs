//! The element that lays out and paints the visible lines of an editor.

use std::ops::Range;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, DispatchPhase, ElementId, ElementInputHandler, Entity,
    GlobalElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, ScrollEvent, Style, Window, fill, point, prelude::*, px, relative, rgba,
    size,
};

use crate::editor::{Editor, LayoutState, Mode, VisibleLine};
use crate::layout::{TextParams, char_to_byte, line_content, rows_in, shape};

const FULL_PADDING: Pixels = px(12.);
const SINGLE_LINE_PADDING: Pixels = px(4.);
/// The width that a selected line break gets at the end of a row.
const LINE_BREAK_WIDTH: Pixels = px(6.);

const SELECTION: u32 = 0x3d7eff40;
const MATCH: u32 = 0xffd23f66;
const ACTIVE_MATCH: u32 = 0xff9f1cb0;
const CURSOR: u32 = 0x1f5fffff;

pub(crate) struct EditorElement {
    editor: Entity<Editor>,
}

impl EditorElement {
    pub fn new(editor: Entity<Editor>) -> Self {
        Self { editor }
    }
}

pub(crate) struct PrepaintState {
    started: Instant,
    lines: Vec<VisibleLine>,
    /// Selection and find highlights, painted under the text.
    highlights: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    text_bounds: Bounds<Pixels>,
    scroll_y: Pixels,
    line_height: Pixels,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = match self.editor.read(cx).mode {
            Mode::Full => relative(1.).into(),
            Mode::SingleLine => (window.line_height() + SINGLE_LINE_PADDING * 2.).into(),
        };
        style.flex_grow = 1.;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let started = Instant::now();
        let mode = self.editor.read(cx).mode;
        let padding = match mode {
            Mode::Full => FULL_PADDING,
            Mode::SingleLine => SINGLE_LINE_PADDING,
        };
        let text_bounds = Bounds::new(
            bounds.origin + point(padding, padding),
            size(
                (bounds.size.width - padding * 2.).max(px(1.)),
                (bounds.size.height - padding * 2.).max(px(1.)),
            ),
        );
        let wrap_width = (mode == Mode::Full).then_some(text_bounds.size.width);
        let params = TextParams::from_window(window, wrap_width);
        let focused = self.editor.read(cx).focus_handle.is_focused(window);

        self.editor.update(cx, |editor, _| {
            let lh = params.line_height;
            let viewport = text_bounds.size.height;
            if editor.layout.as_ref().map(|l| &l.params) != Some(&params) {
                let lines = editor.rope().len_lines();
                editor.rows.reset(lines);
            }

            if editor.autoscroll && mode == Mode::Full {
                let head = editor.selection.head;
                let line = editor.rope().char_to_line(head);
                let text = line_content(editor.rope(), line);
                let shaped = shape(window, &params, &text, None);
                editor.rows.set(line, rows_in(&shaped));
                let local = (head - editor.rope().line_to_char(line)).min(text.chars().count());
                let row_y = shaped
                    .position_for_index(char_to_byte(&text, local), lh)
                    .map_or(px(0.), |p| p.y);
                let cursor_y = lh * editor.rows.row_start(line) as f32 + row_y;
                if cursor_y < editor.scroll_y {
                    editor.scroll_y = cursor_y;
                } else if cursor_y + lh > editor.scroll_y + viewport {
                    editor.scroll_y = cursor_y + lh - viewport;
                }
            }
            editor.autoscroll = false;

            let max_scroll = (lh * editor.rows.total_rows() as f32 - viewport).max(px(0.));
            editor.scroll_y = editor.scroll_y.clamp(px(0.), max_scroll);

            let first_row = (editor.scroll_y / lh).floor().max(0.) as u64;
            let (mut line, _) = editor.rows.line_at_row(first_row);
            let mut top = lh * editor.rows.row_start(line) as f32;
            let line_count = editor.rope().len_lines();
            let mut lines = Vec::new();
            while line < line_count && top < editor.scroll_y + viewport {
                let start = editor.rope().line_to_char(line);
                let text = line_content(editor.rope(), line);
                let underline = editor.marked.as_ref().and_then(|marked| {
                    let len = text.chars().count();
                    let a = marked.start.max(start).saturating_sub(start).min(len);
                    let b = marked.end.min(start + len).saturating_sub(start);
                    (a < b).then(|| char_to_byte(&text, a)..char_to_byte(&text, b))
                });
                let shaped = shape(window, &params, &text, underline);
                let rows = rows_in(&shaped);
                editor.rows.set(line, rows);
                lines.push(VisibleLine {
                    line,
                    start,
                    text,
                    top,
                    shaped,
                });
                top += lh * rows as f32;
                line += 1;
                if mode == Mode::SingleLine {
                    break;
                }
            }

            let mut highlights = Vec::new();
            let scroll_y = editor.scroll_y;
            if let Some(find) = &editor.find {
                for (i, range) in find.matches.iter().enumerate() {
                    let color = if find.active == Some(i) {
                        ACTIVE_MATCH
                    } else {
                        MATCH
                    };
                    for visible in &lines {
                        for rect in range_rects(visible, range.clone(), lh, text_bounds, scroll_y) {
                            highlights.push(fill(rect, rgba(color)));
                        }
                    }
                }
            }
            if !editor.selection.is_empty() {
                for visible in &lines {
                    for rect in
                        range_rects(visible, editor.selection.range(), lh, text_bounds, scroll_y)
                    {
                        highlights.push(fill(rect, rgba(SELECTION)));
                    }
                }
            }
            let cursor = focused
                .then(|| cursor_rect(&lines, editor.selection.head, lh, text_bounds, scroll_y))
                .flatten()
                .map(|rect| fill(rect, rgba(CURSOR)));

            editor.layout = Some(LayoutState {
                params: params.clone(),
                text_bounds,
                lines: Vec::new(),
            });
            PrepaintState {
                started,
                lines,
                highlights,
                cursor,
                text_bounds,
                scroll_y,
                line_height: lh,
            }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        register_mouse_listeners(&self.editor, bounds, window);

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in state.highlights.drain(..) {
                window.paint_quad(quad);
            }
            for line in &state.lines {
                let origin = state.text_bounds.origin + point(px(0.), line.top - state.scroll_y);
                line.shaped
                    .paint(
                        origin,
                        state.line_height,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            }
            if let Some(cursor) = state.cursor.take() {
                window.paint_quad(cursor);
            }
        });

        let lines = std::mem::take(&mut state.lines);
        let cost = state.started.elapsed();
        self.editor.update(cx, |editor, _| {
            if let Some(layout) = editor.layout.as_mut() {
                layout.lines = lines;
            }
            editor.last_frame_cost = Some(cost);
        });
    }
}

fn register_mouse_listeners(editor: &Entity<Editor>, bounds: Bounds<Pixels>, window: &mut Window) {
    let e = editor.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && bounds.contains(&event.position)
        {
            e.update(cx, |editor, cx| editor.mouse_down(event, window, cx));
        }
    });
    let e = editor.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            e.update(cx, |editor, cx| editor.mouse_move(event, window, cx));
        }
    });
    let e = editor.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            e.update(cx, |editor, cx| editor.mouse_up(event, window, cx));
        }
    });
    let e = editor.clone();
    window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && bounds.contains(&event.position) {
            e.update(cx, |editor, cx| editor.scroll(event, cx));
        }
    });
}

/// Screen rectangles that cover `range` (chars) on one visible line. A range that goes past
/// the line end also covers the line break, so a selected empty line is visible.
pub(crate) fn range_rects(
    line: &VisibleLine,
    range: Range<usize>,
    lh: Pixels,
    text_bounds: Bounds<Pixels>,
    scroll_y: Pixels,
) -> Vec<Bounds<Pixels>> {
    let len = line.text.chars().count();
    let a = range.start.max(line.start);
    let b = range.end.min(line.start + len + 1);
    if a >= b {
        return Vec::new();
    }
    let (a, b) = (a - line.start, b - line.start);
    let past_end = b > len;
    let b = b.min(len);
    let (Some(mut pa), Some(pb)) = (
        line.shaped
            .position_for_index(char_to_byte(&line.text, a), lh),
        line.shaped
            .position_for_index(char_to_byte(&line.text, b), lh),
    ) else {
        return Vec::new();
    };
    // At a wrap point, GPUI gives the end of the previous row. When the next char is on
    // the next row, the range starts at the start of that row.
    if a < b
        && let Some(next) = line
            .shaped
            .position_for_index(char_to_byte(&line.text, a + 1), lh)
        && next.y > pa.y
    {
        pa = point(px(0.), next.y);
    }
    let extra = if past_end { LINE_BREAK_WIDTH } else { px(0.) };
    let top = text_bounds.top() + line.top - scroll_y;
    let left = text_bounds.left();
    let rect = |y: Pixels, x0: Pixels, x1: Pixels| {
        Bounds::from_corners(point(left + x0, top + y), point(left + x1, top + y + lh))
    };
    if pa.y == pb.y {
        return vec![rect(pa.y, pa.x, pb.x + extra)];
    }
    let mut rects = vec![rect(pa.y, pa.x, text_bounds.size.width)];
    let mut y = pa.y + lh;
    while y < pb.y {
        rects.push(rect(y, px(0.), text_bounds.size.width));
        y += lh;
    }
    rects.push(rect(pb.y, px(0.), pb.x + extra));
    rects
}

fn cursor_rect(
    lines: &[VisibleLine],
    head: usize,
    lh: Pixels,
    text_bounds: Bounds<Pixels>,
    scroll_y: Pixels,
) -> Option<Bounds<Pixels>> {
    let line = lines
        .iter()
        .rev()
        .find(|l| l.start <= head && head <= l.start + l.text.chars().count())?;
    let pos = line
        .shaped
        .position_for_index(char_to_byte(&line.text, head - line.start), lh)?;
    let origin = text_bounds.origin + point(pos.x, line.top - scroll_y + pos.y);
    Some(Bounds::new(origin, size(px(2.), lh)))
}
