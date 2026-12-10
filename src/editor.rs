//! Source editor with a line-number gutter and syntax-colored text.
//!
//! CPUI's text area only paints a background behind a byte range, so the buffer
//! is drawn here and edited from a custom area.

use crate::project::OpenFile;
use crate::verilog_highlighter;
use cpui::{Color, CursorIcon, Font, FontSystem, Frame, Key, Rect, Response, Sizing, Ui};
use std::borrow::Cow;
use std::ops::Range;
use std::time::{Duration, Instant};

/// Tag passed to [`cpui::App::paint`] for the source editor.
pub const TAG: u32 = 1;

const PAD_X: f32 = 8.0;
const PAD_Y: f32 = 4.0;
const GUTTER_PAD: f32 = 10.0;
const BAR: f32 = 12.0;
const HL_LIMIT: usize = 400_000;
const INDENT: &str = "    ";
const UNDO_LIMIT: usize = 80;
const JOIN: Duration = Duration::from_millis(800);

/// Byte offset of the first character on a 1-based `line`.
pub fn line_byte(content: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    let mut current = 1usize;
    for (index, ch) in content.char_indices() {
        if ch == '\n' {
            current += 1;
            if current == line {
                return (index + ch.len_utf8()).min(content.len());
            }
        }
    }
    content.len()
}

/// Byte offset `cursor` as a 1-based line and column.
pub fn cursor_line_col(content: &str, cursor: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    let cursor = cursor.min(content.len());
    for (index, ch) in content.char_indices() {
        if index >= cursor {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Type,
    Delete,
    Other,
}

struct Snap {
    content: String,
    cursor: usize,
    anchor: usize,
}

struct Burst {
    kind: EditKind,
    at: Instant,
    caret: usize,
}

/// Scroll, selection anchor, and undo for one open buffer.
pub struct Session {
    scroll_x: f32,
    scroll_y: f32,
    anchor: usize,
    preferred_x: Option<f32>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    join: Option<Burst>,
    rev: u64,
    seen: bool,
    stamp: u64,
    spans: Vec<(Range<usize>, Color)>,
    span_rev: u64,
    starts: Vec<usize>,
    layout_rev: u64,
    max_width: f32,
    reveal: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            scroll_x: 0.0,
            scroll_y: 0.0,
            anchor: 0,
            preferred_x: None,
            undo: Vec::new(),
            redo: Vec::new(),
            join: None,
            rev: 1,
            seen: false,
            stamp: 0,
            spans: Vec::new(),
            span_rev: 0,
            starts: vec![0],
            layout_rev: 0,
            max_width: 0.0,
            reveal: false,
        }
    }
}

/// What the pointer is doing in the editor.
#[derive(Clone, Copy, PartialEq)]
pub enum Gesture {
    None,
    /// `word` is the word the drag started in, after a double click.
    Text {
        word: Option<(usize, usize)>,
    },
    Lines {
        origin: usize,
    },
    VScroll {
        grab: f32,
    },
    HScroll {
        grab: f32,
    },
}

impl Default for Gesture {
    fn default() -> Self {
        Self::None
    }
}

/// Colors and font metrics for one paint of the editor.
#[derive(Clone)]
pub struct FrameView {
    focused: bool,
    preedit: String,
    preedit_at: usize,
    font_size: f32,
    gutter: f32,
    cell: f32,
    ascent: f32,
    descent: f32,
    advance: f32,
    fg: Color,
    muted_fg: Color,
    gutter_bg: Color,
    bg: Color,
    border: Color,
    selection: Color,
    caret: Color,
    current: Color,
    track: Color,
    thumb: Color,
    preedit_bg: Color,
}

struct Bars {
    gutter: f32,
    text_w: f32,
    text_h: f32,
    max_x: f32,
    max_y: f32,
    advance: f32,
    vtrack: Option<Rect>,
    htrack: Option<Rect>,
    vthumb: Option<Rect>,
    hthumb: Option<Rect>,
}

enum Command {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// Shows the editor for `file` and records what [`paint`] should draw.
pub fn edit(
    ui: &mut Ui<'_>,
    file: &mut OpenFile,
    session: &mut Session,
    gesture: &mut Gesture,
    view: &mut Option<FrameView>,
    pending: Option<Range<usize>>,
    grab_focus: bool,
    dialog: bool,
) {
    if !session.seen {
        session.anchor = file.cursor;
    }
    note_content(session, &file.content);
    let theme = ui.theme();
    let font_size = theme.font_size.max(1.0);
    let font = Font::mono(font_size);
    let (cell, ascent, descent, advance, digit) = {
        let fonts = ui.font_system();
        let metrics = fonts.metrics(font);
        let glyphs = (metrics.ascent + metrics.descent).ceil().max(1.0);
        let advance = (font_size * 1.5).max(glyphs).round().max(1.0);
        let digit = fonts.measure(font, "8").max(metrics.cell).max(1.0);
        (
            metrics.cell.max(1.0),
            metrics.ascent,
            metrics.descent,
            advance,
            digit,
        )
    };
    refresh(session, file, cell);
    clamp_caret(&file.content, &mut file.cursor, &mut session.anchor);

    if let Some(range) = pending {
        session.anchor = clamp_point(&file.content, range.end);
        file.cursor = clamp_point(&file.content, range.start);
        session.preferred_x = None;
        session.reveal = true;
    }

    let mut area = ui
        .custom_area(TAG, Sizing::FILL, Sizing::FILL)
        .opaque()
        .keys(&[Key::PageUp, Key::PageDown, Key::Tab]);
    if !dialog {
        area = area.ime();
    }
    let response = area.response();
    if grab_focus {
        ui.focus(&response);
    }

    let widget = response.rect();
    let typing = response.focused() && !dialog;
    if typing {
        let (shift, command, keys) = {
            let input = ui.input();
            (input.shift, input.command, input.keys.clone())
        };
        if let Some(ime) = ui.ime_on(&response) {
            let text = ime.text().to_string();
            if !text.is_empty() && insert(session, file, &text, EditKind::Type) {
                file.dirty = true;
            }
        }
        let page = ((widget.h / advance).floor() as i32 - 1).max(1);
        for key in keys {
            if ui.key_pressed_on(&response, key)
                && apply_key(ui, session, file, font, key, shift, command, page)
            {
                file.dirty = true;
            }
        }
    }

    refresh(session, file, cell);
    clamp_caret(&file.content, &mut file.cursor, &mut session.anchor);

    let gutter = gutter_width(session.starts.len(), digit);
    if !dialog && widget.w >= 2.0 && widget.h >= 2.0 {
        let bars = bars_for(widget.w, widget.h, gutter, session, advance);
        pointer(ui, &response, session, file, gesture, font, &bars, widget);
        if let Some(command) = menu_command(ui, &response) {
            if apply_command(ui, session, file, command) {
                file.dirty = true;
            }
        }
        refresh(session, file, cell);
        clamp_caret(&file.content, &mut file.cursor, &mut session.anchor);
        let bars = bars_for(widget.w, widget.h, gutter, session, advance);
        wheel(ui, &response, session, gesture, &bars);
        clamp_scroll(session, &bars);
    }

    let bars = bars_for(
        widget.w.max(0.0),
        widget.h.max(0.0),
        gutter,
        session,
        advance,
    );
    if session.reveal && bars.text_h > 1.0 {
        reveal(ui, session, file, font, &bars);
        session.reveal = false;
        clamp_scroll(session, &bars);
    }

    let (preedit, preedit_at) = if typing {
        match ui.ime_on(&response) {
            Some(ime) => {
                let preedit = ime.preedit().to_string();
                let at = ime
                    .preedit_cursor()
                    .map(|range| range.start)
                    .unwrap_or(preedit.len())
                    .min(preedit.len());
                (preedit, at)
            }
            None => (String::new(), 0),
        }
    } else {
        (String::new(), 0)
    };
    if response.focused() && widget.h >= 2.0 {
        let caret = caret_local(ui, session, file, font, &bars, &preedit, preedit_at);
        ui.set_ime_caret(&response, caret);
    }
    if response.hovered() {
        if let Some(at) = ui.pointer() {
            let (x, y) = (at.0 - widget.x, at.1 - widget.y);
            let on_bar = bars.vtrack.is_some_and(|rect| rect.contains(x, y))
                || bars.htrack.is_some_and(|rect| rect.contains(x, y));
            if !on_bar {
                ui.set_cursor(CursorIcon::Text);
            }
        }
    }

    session.stamp = stamp(&file.content);
    *view = Some(FrameView {
        focused: response.focused(),
        preedit,
        preedit_at,
        font_size,
        gutter,
        cell,
        ascent,
        descent,
        advance,
        fg: theme.foreground,
        muted_fg: theme.muted_foreground,
        gutter_bg: theme.muted,
        bg: theme.background,
        border: theme.border,
        selection: theme.selection,
        caret: theme.accent,
        current: theme.muted,
        track: theme.border.alpha(0.45),
        thumb: theme.border_strong,
        preedit_bg: theme.accent.alpha(0.16),
    });
}

/// Draws the editor previously shown with [`edit`].
pub fn paint(
    frame: &mut Frame<'_>,
    rect: Rect,
    content: &str,
    cursor: usize,
    session: &Session,
    view: &FrameView,
) {
    if rect.w < 1.0 || rect.h < 1.0 {
        return;
    }
    let font = Font::mono(view.font_size);
    let fallback = [0usize];
    let starts: &[usize] = if session.starts.is_empty() {
        &fallback
    } else {
        &session.starts
    };
    let bars = layout(
        rect.w,
        rect.h,
        view.gutter,
        session.max_width + PAD_X * 2.0 + 2.0,
        PAD_Y * 2.0 + starts.len() as f32 * view.advance,
        view.advance,
        (session.scroll_x, session.scroll_y),
    );
    frame.rect(rect, view.bg);
    frame.rect(
        Rect::new(rect.x, rect.y, view.gutter, rect.h),
        view.gutter_bg,
    );

    let row_clip = Rect::new(rect.x, rect.y, view.gutter + bars.text_w, bars.text_h);
    let text_clip = Rect::new(
        rect.x + view.gutter,
        rect.y,
        bars.text_w.max(0.0),
        bars.text_h.max(0.0),
    );
    let cursor = clamp_point(content, cursor);
    let anchor = clamp_point(content, session.anchor);
    let caret_line = line_at(starts, cursor);
    let caret_body = line_body(content, starts, caret_line);
    let col = (cursor - starts[caret_line]).min(caret_body.len());
    let preedit_w = (!view.preedit.is_empty()).then(|| frame.measure(font, &view.preedit));

    let first = ((session.scroll_y / view.advance).floor() as usize).min(starts.len() - 1);
    let last = (((session.scroll_y + bars.text_h) / view.advance).ceil() as usize)
        .min(starts.len().saturating_sub(1));

    for line in first..=last {
        let top = row_top(rect.y, line, view.advance, session.scroll_y);
        if top + view.advance < row_clip.y || top > row_clip.bottom() || line != caret_line {
            continue;
        }
        frame.rect_clipped(
            Rect::new(rect.x, top, view.gutter + bars.text_w, view.advance),
            0.0,
            view.current,
            row_clip,
        );
    }

    let sel = sel_range(cursor, anchor);
    if !sel.is_empty() {
        for line in first..=last {
            let mark = (line == caret_line).then_some(preedit_w).flatten();
            paint_selection(
                frame,
                font,
                content,
                starts,
                line,
                &sel,
                rect,
                view,
                session.scroll_x,
                session.scroll_y,
                col,
                mark,
                text_clip,
                row_clip,
            );
        }
    }

    let gutter_clip = Rect::new(rect.x, rect.y, view.gutter, bars.text_h);
    for line in first..=last {
        let top = row_top(rect.y, line, view.advance, session.scroll_y);
        if top + view.advance < row_clip.y || top > row_clip.bottom() {
            continue;
        }
        let baseline = snap(
            frame,
            top + (view.advance - (view.ascent + view.descent)) / 2.0 + view.ascent,
        );
        let start = starts[line];
        let body = line_body(content, starts, line);
        let x = text_origin(rect.x, view.gutter, session.scroll_x);
        if line == caret_line && !view.preedit.is_empty() {
            let left = draw_range(
                frame,
                font,
                body,
                0..col,
                x,
                baseline,
                view.fg,
                &session.spans,
                start,
                text_clip,
            );
            let pre_w = preedit_w.unwrap_or(0.0);
            frame.rect_clipped(
                Rect::new(left, top, pre_w, view.advance),
                0.0,
                view.preedit_bg,
                text_clip,
            );
            frame.text(font, (left, baseline), &view.preedit, view.fg, text_clip);
            frame.rect_clipped(
                Rect::new(left, baseline + 2.0, pre_w.max(1.0), 1.0),
                0.0,
                view.caret,
                text_clip,
            );
            draw_range(
                frame,
                font,
                body,
                col..body.len(),
                left + pre_w,
                baseline,
                view.fg,
                &session.spans,
                start,
                text_clip,
            );
        } else if !body.is_empty() {
            draw_range(
                frame,
                font,
                body,
                0..body.len(),
                x,
                baseline,
                view.fg,
                &session.spans,
                start,
                text_clip,
            );
        }

        let label = format!("{}", line + 1);
        let number_w = frame.measure(font, &label);
        let number_x = rect.x + view.gutter - GUTTER_PAD - number_w;
        let number_color = if line == caret_line {
            view.fg
        } else {
            view.muted_fg
        };
        frame.text(
            font,
            (number_x, baseline),
            &label,
            number_color,
            gutter_clip,
        );
    }

    if view.focused {
        let top = row_top(rect.y, caret_line, view.advance, session.scroll_y);
        let into = if view.preedit_at == 0 {
            0.0
        } else {
            frame.measure(
                font,
                &view.preedit[..view.preedit_at.min(view.preedit.len())],
            )
        };
        let x = text_origin(rect.x, view.gutter, session.scroll_x)
            + x_of(frame, font, caret_body, col, None)
            + into;
        let y = top + (view.advance - (view.ascent + view.descent)) / 2.0;
        frame.rect_clipped(
            Rect::new(x, y, 1.5, (view.ascent + view.descent).max(1.0)),
            0.0,
            view.caret,
            text_clip,
        );
    }

    frame.rect(
        Rect::new(rect.x + view.gutter - 1.0, rect.y, 1.0, bars.text_h),
        view.border,
    );
    paint_bar(frame, rect, bars.vtrack, bars.vthumb, view);
    paint_bar(frame, rect, bars.htrack, bars.hthumb, view);
}

fn paint_selection(
    frame: &mut Frame<'_>,
    font: Font,
    content: &str,
    starts: &[usize],
    line: usize,
    sel: &Range<usize>,
    rect: Rect,
    view: &FrameView,
    scroll_x: f32,
    scroll_y: f32,
    col: usize,
    preedit_w: Option<f32>,
    text_clip: Rect,
    row_clip: Rect,
) {
    let top = row_top(rect.y, line, view.advance, scroll_y);
    if top + view.advance < row_clip.y || top > row_clip.bottom() {
        return;
    }
    let start = starts[line];
    let body = line_body(content, starts, line);
    let body_end = start + body.len();
    let line_end = if line + 1 < starts.len() {
        starts[line + 1]
    } else {
        content.len()
    };
    if sel.end <= start || sel.start >= line_end {
        return;
    }
    let from = sel.start.max(start);
    let to = sel.end.min(line_end);
    let glyph_from = from.min(body_end) - start;
    let glyph_to = to.min(body_end).saturating_sub(start);
    let splice = preedit_w.map(|width| (col, width));
    let origin = text_origin(rect.x, view.gutter, scroll_x);
    let x0 = origin + x_of(frame, font, body, glyph_from, splice);
    let mut x1 = origin + x_of(frame, font, body, glyph_to, splice);
    if to > body_end {
        x1 += view.cell * 0.7;
    }
    if x1 <= x0 {
        x1 = x0 + view.cell * 0.7;
    }
    frame.rect_clipped(
        Rect::new(x0, top, x1 - x0, view.advance),
        0.0,
        view.selection,
        text_clip,
    );
}

fn paint_bar(
    frame: &mut Frame<'_>,
    window: Rect,
    track: Option<Rect>,
    thumb: Option<Rect>,
    view: &FrameView,
) {
    let Some(track) = track else {
        return;
    };
    frame.rect(shift(track, window), view.track);
    if let Some(thumb) = thumb {
        frame.rect(shift(thumb, window), view.thumb);
    }
}

fn shift(rect: Rect, window: Rect) -> Rect {
    Rect::new(rect.x + window.x, rect.y + window.y, rect.w, rect.h)
}

fn text_origin(rect_x: f32, gutter: f32, scroll_x: f32) -> f32 {
    rect_x + gutter + PAD_X - scroll_x
}

fn row_top(rect_y: f32, line: usize, advance: f32, scroll_y: f32) -> f32 {
    rect_y + PAD_Y + line as f32 * advance - scroll_y
}

fn snap(frame: &Frame<'_>, value: f32) -> f32 {
    let scale = frame.scale();
    if scale <= 0.0 {
        value
    } else {
        (value * scale).round() / scale
    }
}

fn draw_range(
    frame: &mut Frame<'_>,
    font: Font,
    line: &str,
    range: Range<usize>,
    mut x: f32,
    baseline: f32,
    fg: Color,
    spans: &[(Range<usize>, Color)],
    origin: usize,
    clip: Rect,
) -> f32 {
    if range.start >= range.end
        || range.end > line.len()
        || !line.is_char_boundary(range.start)
        || !line.is_char_boundary(range.end)
    {
        return x;
    }
    let mut at = range.start;
    let begin = spans.partition_point(|(span, _)| span.end <= origin + range.start);
    for (span, color) in spans.iter().skip(begin) {
        if span.start >= origin + range.end {
            break;
        }
        let local_start = span.start.saturating_sub(origin);
        let local_end = span.end.saturating_sub(origin).min(line.len());
        let a = local_start.max(at).max(range.start);
        let b = local_end.min(range.end);
        if b <= a || !line.is_char_boundary(a) || !line.is_char_boundary(b) {
            continue;
        }
        if a > at {
            x = frame.text_in(font, (x, baseline), line, at..a, fg, clip);
        }
        x = frame.text_in(font, (x, baseline), line, a..b, *color, clip);
        at = b;
    }
    if at < range.end {
        x = frame.text_in(font, (x, baseline), line, at..range.end, fg, clip);
    }
    x
}

fn x_of(
    frame: &mut Frame<'_>,
    font: Font,
    line: &str,
    byte: usize,
    splice: Option<(usize, f32)>,
) -> f32 {
    let byte = clamp_point(line, byte.min(line.len()));
    let mut x = if byte == 0 {
        0.0
    } else {
        frame.measure(font, &line[..byte])
    };
    if let Some((at, width)) = splice {
        if byte > at {
            x += width;
        }
    }
    x
}

fn bars_for(width: f32, height: f32, gutter: f32, session: &Session, advance: f32) -> Bars {
    let lines = session.starts.len().max(1) as f32;
    layout(
        width,
        height,
        gutter,
        session.max_width + PAD_X * 2.0 + 2.0,
        PAD_Y * 2.0 + lines * advance,
        advance,
        (session.scroll_x, session.scroll_y),
    )
}

fn layout(
    width: f32,
    height: f32,
    gutter: f32,
    content_w: f32,
    content_h: f32,
    advance: f32,
    scroll: (f32, f32),
) -> Bars {
    let mut vertical = false;
    let mut horizontal = false;
    let (mut text_w, mut text_h) = (0.0, 0.0);
    for _ in 0..2 {
        text_w = (width - gutter - if vertical { BAR } else { 0.0 }).max(0.0);
        text_h = (height - if horizontal { BAR } else { 0.0 }).max(0.0);
        vertical = content_h > text_h + 0.5;
        horizontal = content_w > text_w + 0.5;
    }
    let max_x = (content_w - text_w).max(0.0);
    let max_y = (content_h - text_h).max(0.0);
    let vtrack = vertical.then(|| Rect::new((width - BAR).max(0.0), 0.0, BAR.min(width), text_h));
    let htrack =
        horizontal.then(|| Rect::new(gutter, (height - BAR).max(0.0), text_w, BAR.min(height)));
    let vthumb = vtrack.map(|track| thumb_rect(track, content_h, text_h, scroll.1, true));
    let hthumb = htrack.map(|track| thumb_rect(track, content_w, text_w, scroll.0, false));
    Bars {
        gutter,
        text_w,
        text_h,
        max_x,
        max_y,
        advance,
        vtrack,
        htrack,
        vthumb,
        hthumb,
    }
}

fn thumb_geom(span: f32, content: f32, view: f32) -> (f32, f32) {
    let span = span.max(0.0);
    let thumb = (view / content.max(1.0) * span)
        .clamp(20.0, span.max(20.0))
        .min(span);
    (thumb, (span - thumb).max(1.0))
}

fn thumb_rect(track: Rect, content: f32, view: f32, scroll: f32, vertical: bool) -> Rect {
    let span = if vertical { track.h } else { track.w };
    let (thumb, travel) = thumb_geom(span, content, view);
    let max = (content - view).max(0.0);
    let pos = if max <= 0.0 {
        0.0
    } else {
        (scroll / max).clamp(0.0, 1.0) * travel
    };
    if vertical {
        Rect::new(
            track.x + 2.0,
            track.y + pos,
            (track.w - 4.0).max(1.0),
            thumb,
        )
    } else {
        Rect::new(
            track.x + pos,
            track.y + 2.0,
            thumb,
            (track.h - 4.0).max(1.0),
        )
    }
}

fn gutter_width(lines: usize, digit: f32) -> f32 {
    let digits = lines.max(1).to_string().len().max(2) as f32;
    digits * digit + GUTTER_PAD * 2.0
}

fn note_content(session: &mut Session, content: &str) {
    let next = stamp(content);
    if !session.seen {
        session.seen = true;
        session.stamp = next;
        return;
    }
    if session.stamp != next {
        session.undo.clear();
        session.redo.clear();
        session.join = None;
        session.stamp = next;
        session.rev = session.rev.wrapping_add(1);
    }
}

fn refresh(session: &mut Session, file: &OpenFile, cell: f32) {
    if session.layout_rev != session.rev {
        session.starts = line_starts(&file.content);
        session.max_width = max_width(&file.content, &session.starts, cell);
        session.layout_rev = session.rev;
    }
    if session.span_rev != session.rev {
        session.spans = syntax_spans(&file.content, &file.path);
        session.span_rev = session.rev;
    }
}

fn syntax_spans(content: &str, path: &std::path::Path) -> Vec<(Range<usize>, Color)> {
    if content.len() > HL_LIMIT || !verilog_highlighter::syntax_enabled_for_path(path) {
        Vec::new()
    } else {
        verilog_highlighter::highlight_spans(
            content,
            verilog_highlighter::vhdl_syntax_for_path(path),
        )
    }
}

fn stamp(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut hash = bytes.len() as u64;
    let mut index = 0;
    while index < bytes.len() {
        hash = hash.wrapping_mul(16777619) ^ bytes[index] as u64;
        index += 64;
    }
    if let Some(last) = bytes.last() {
        hash ^= *last as u64;
    }
    hash
}

fn pointer(
    ui: &mut Ui<'_>,
    response: &Response,
    session: &mut Session,
    file: &mut OpenFile,
    gesture: &mut Gesture,
    font: Font,
    bars: &Bars,
    widget: Rect,
) {
    let (shift, down, pressed, at) = {
        let input = ui.input();
        (input.shift, input.down, input.pressed, input.pointer)
    };
    let clicks = response.clicks();
    let secondary = response.secondary_clicked();
    let Some(at) = at else {
        if !down {
            *gesture = Gesture::None;
        }
        return;
    };
    let local = (at.0 - widget.x, at.1 - widget.y);
    if pressed {
        if on_track(bars.vtrack, local) {
            begin_scroll(session, gesture, bars, true, local);
        } else if on_track(bars.htrack, local) {
            begin_scroll(session, gesture, bars, false, local);
        } else if local.0 < bars.gutter {
            let line = line_index(
                local.1,
                session.scroll_y,
                bars.advance,
                session.starts.len(),
            );
            session.anchor = session.starts[line];
            file.cursor = line_end(&file.content, &session.starts, line, true);
            *gesture = Gesture::Lines { origin: line };
            session.preferred_x = None;
        } else {
            let pos = hit(ui, font, file, session, bars, local);
            if !shift {
                session.anchor = pos;
            }
            file.cursor = pos;
            *gesture = Gesture::Text { word: None };
            session.preferred_x = None;
        }
    } else if down {
        match *gesture {
            Gesture::Text { word } => {
                autoscroll(session, bars, local);
                let pos = hit(ui, font, file, session, bars, local);
                if let Some((start, end)) = word {
                    let at = word_at(&file.content, pos);
                    if at.start < start {
                        session.anchor = end;
                        file.cursor = at.start;
                    } else {
                        session.anchor = start;
                        file.cursor = at.end;
                    }
                } else {
                    file.cursor = pos;
                }
            }
            Gesture::Lines { origin } => {
                autoscroll(session, bars, local);
                let line = line_index(
                    local.1,
                    session.scroll_y,
                    bars.advance,
                    session.starts.len(),
                );
                let (top, bottom) = if line >= origin {
                    (origin, line)
                } else {
                    (line, origin)
                };
                session.anchor = session.starts[top];
                file.cursor = line_end(&file.content, &session.starts, bottom, true);
            }
            Gesture::VScroll { grab } => drag_scroll(session, bars, true, local, grab),
            Gesture::HScroll { grab } => drag_scroll(session, bars, false, local, grab),
            Gesture::None => {}
        }
    } else if secondary {
        let pos = hit(ui, font, file, session, bars, local);
        let sel = sel_range(file.cursor, session.anchor);
        if pos < sel.start || pos >= sel.end {
            file.cursor = pos;
            session.anchor = pos;
            session.preferred_x = None;
        }
    }
    if matches!(*gesture, Gesture::Text { .. } | Gesture::Lines { .. }) {
        if clicks >= 3 {
            let line = line_index(
                local.1,
                session.scroll_y,
                bars.advance,
                session.starts.len(),
            );
            session.anchor = session.starts[line];
            file.cursor = line_end(&file.content, &session.starts, line, true);
            *gesture = Gesture::Lines { origin: line };
        } else if clicks == 2 {
            let pos = hit(ui, font, file, session, bars, local);
            let word = word_at(&file.content, pos);
            session.anchor = word.start;
            file.cursor = word.end;
            *gesture = Gesture::Text {
                word: Some((word.start, word.end)),
            };
        }
    }
    if !down {
        *gesture = Gesture::None;
    }
}

fn on_track(track: Option<Rect>, local: (f32, f32)) -> bool {
    track.is_some_and(|rect| rect.contains(local.0, local.1))
}

fn begin_scroll(
    session: &mut Session,
    gesture: &mut Gesture,
    bars: &Bars,
    vertical: bool,
    local: (f32, f32),
) {
    let Some(_track) = (if vertical { bars.vtrack } else { bars.htrack }) else {
        return;
    };
    let thumb = if vertical { bars.vthumb } else { bars.hthumb };
    let along = if vertical { local.1 } else { local.0 };
    let thumb_start = thumb
        .map(|rect| if vertical { rect.y } else { rect.x })
        .unwrap_or(along);
    let thumb_size = thumb
        .map(|rect| if vertical { rect.h } else { rect.w })
        .unwrap_or(20.0);
    let on_thumb = thumb.is_some_and(|rect| rect.contains(local.0, local.1));
    let grab = if on_thumb {
        along - thumb_start
    } else {
        thumb_size / 2.0
    };
    if !on_thumb {
        drag_scroll(session, bars, vertical, local, grab);
    }
    *gesture = if vertical {
        Gesture::VScroll { grab }
    } else {
        Gesture::HScroll { grab }
    };
}

fn drag_scroll(session: &mut Session, bars: &Bars, vertical: bool, local: (f32, f32), grab: f32) {
    let Some(track) = (if vertical { bars.vtrack } else { bars.htrack }) else {
        return;
    };
    let along = if vertical { local.1 } else { local.0 };
    let origin = if vertical { track.y } else { track.x };
    let span = if vertical { track.h } else { track.w };
    let (view, max) = if vertical {
        (bars.text_h, bars.max_y)
    } else {
        (bars.text_w, bars.max_x)
    };
    let content = max + view;
    let (_, travel) = thumb_geom(span, content, view);
    let pos = ((along - grab - origin) / travel * max).clamp(0.0, max);
    if vertical {
        session.scroll_y = pos;
    } else {
        session.scroll_x = pos;
    }
}

fn autoscroll(session: &mut Session, bars: &Bars, local: (f32, f32)) {
    if local.1 < 0.0 {
        session.scroll_y -= bars.advance;
    } else if local.1 > bars.text_h {
        session.scroll_y += bars.advance;
    }
    clamp_scroll(session, bars);
}

fn hit(
    ui: &Ui<'_>,
    font: Font,
    file: &OpenFile,
    session: &Session,
    bars: &Bars,
    local: (f32, f32),
) -> usize {
    let line = line_index(
        local.1,
        session.scroll_y,
        bars.advance,
        session.starts.len(),
    );
    let body = line_body(&file.content, &session.starts, line);
    let x = local.0 - bars.gutter - PAD_X + session.scroll_x;
    session.starts[line] + caret_in_line(ui.font_system(), font, body, x)
}

fn line_index(local_y: f32, scroll_y: f32, advance: f32, count: usize) -> usize {
    if count == 0 || advance <= 0.0 {
        return 0;
    }
    let y = local_y - PAD_Y + scroll_y;
    (y / advance).floor().clamp(0.0, (count - 1) as f32) as usize
}

fn menu_command(ui: &mut Ui<'_>, response: &Response) -> Option<Command> {
    let mut command = None;
    ui.context_menu(response).children(|ui| {
        if ui.menu_item("Cut").clicked() {
            command = Some(Command::Cut);
        }
        if ui.menu_item("Copy").clicked() {
            command = Some(Command::Copy);
        }
        if ui.menu_item("Paste").clicked() {
            command = Some(Command::Paste);
        }
        if ui.menu_item("Select All").clicked() {
            command = Some(Command::SelectAll);
        }
    });
    command
}

fn apply_command(
    ui: &mut Ui<'_>,
    session: &mut Session,
    file: &mut OpenFile,
    command: Command,
) -> bool {
    match command {
        Command::Copy => {
            copy_selection(ui, file, session.anchor);
            false
        }
        Command::Cut => cut_selection(ui, session, file),
        Command::Paste => match ui.clipboard_text() {
            Some(text) if !text.is_empty() => insert(session, file, &text, EditKind::Other),
            _ => false,
        },
        Command::SelectAll => {
            session.anchor = 0;
            file.cursor = file.content.len();
            session.reveal = true;
            false
        }
    }
}

fn apply_key(
    ui: &mut Ui<'_>,
    session: &mut Session,
    file: &mut OpenFile,
    font: Font,
    key: Key,
    shift: bool,
    command: bool,
    page: i32,
) -> bool {
    match key {
        Key::Backspace => delete_span(session, file, true, command),
        Key::Delete => delete_span(session, file, false, command),
        Key::Enter => insert(session, file, "\n", EditKind::Type),
        Key::Tab => tab_key(session, file, shift),
        Key::Left | Key::Right | Key::WordLeft | Key::WordRight | Key::Home | Key::End => {
            horizontal(session, file, key, shift, command);
            false
        }
        Key::Up => {
            vertical(ui, session, file, font, -1, shift);
            false
        }
        Key::Down => {
            vertical(ui, session, file, font, 1, shift);
            false
        }
        Key::PageUp => {
            vertical(ui, session, file, font, -page, shift);
            false
        }
        Key::PageDown => {
            vertical(ui, session, file, font, page, shift);
            false
        }
        Key::SelectAll => {
            session.anchor = 0;
            file.cursor = file.content.len();
            session.reveal = true;
            false
        }
        Key::Copy => {
            copy_selection(ui, file, session.anchor);
            false
        }
        Key::Cut => cut_selection(ui, session, file),
        Key::Undo => undo(session, file),
        Key::Redo => redo(session, file),
        _ => false,
    }
}

fn horizontal(session: &mut Session, file: &mut OpenFile, key: Key, shift: bool, command: bool) {
    let pos = match key {
        Key::Left if !shift && file.cursor != session.anchor => {
            sel_range(file.cursor, session.anchor).start
        }
        Key::Right if !shift && file.cursor != session.anchor => {
            sel_range(file.cursor, session.anchor).end
        }
        Key::Left => prev_boundary(&file.content, file.cursor),
        Key::Right => next_boundary(&file.content, file.cursor),
        Key::WordLeft => prev_word(&file.content, file.cursor),
        Key::WordRight => next_word(&file.content, file.cursor),
        Key::Home if command => 0,
        Key::End if command => file.content.len(),
        Key::Home => home_byte(&file.content, &session.starts, file.cursor),
        Key::End => end_byte(&file.content, &session.starts, file.cursor),
        _ => file.cursor,
    };
    place(session, file, pos, shift);
}

fn place(session: &mut Session, file: &mut OpenFile, pos: usize, shift: bool) {
    if !shift {
        session.anchor = pos;
    }
    file.cursor = pos;
    session.preferred_x = None;
    session.reveal = true;
}

fn vertical(
    ui: &Ui<'_>,
    session: &mut Session,
    file: &mut OpenFile,
    font: Font,
    delta: i32,
    shift: bool,
) {
    let line = line_at(&session.starts, file.cursor);
    let start = session.starts.get(line).copied().unwrap_or(0);
    let body = line_body(&file.content, &session.starts, line).to_string();
    let col = (file.cursor - start).min(body.len());
    let count = session.starts.len().max(1);
    let target = match session.preferred_x {
        Some(x) => x,
        None => {
            let x = ui.font_system().measure(font, &body[..col]);
            session.preferred_x = Some(x);
            x
        }
    };
    let pos = if delta < 0 && line == 0 {
        0
    } else if delta > 0 && line + 1 >= count {
        file.content.len()
    } else {
        let next = (line as i32 + delta).clamp(0, count as i32 - 1) as usize;
        let next_body = line_body(&file.content, &session.starts, next);
        session.starts[next] + caret_in_line(ui.font_system(), font, next_body, target)
    };
    if !shift {
        session.anchor = pos;
    }
    file.cursor = pos;
    session.reveal = true;
}

fn copy_selection(ui: &mut Ui<'_>, file: &OpenFile, anchor: usize) {
    let sel = sel_range(file.cursor, anchor);
    if !sel.is_empty() {
        ui.copy_text(&file.content[sel]);
    }
}

fn cut_selection(ui: &mut Ui<'_>, session: &mut Session, file: &mut OpenFile) -> bool {
    let sel = sel_range(file.cursor, session.anchor);
    if sel.is_empty() {
        return false;
    }
    let text = file.content[sel.clone()].to_string();
    ui.copy_text(&text);
    replace(session, file, sel, "", EditKind::Other)
}

fn insert(session: &mut Session, file: &mut OpenFile, text: &str, kind: EditKind) -> bool {
    let text = normalize(text);
    let sel = sel_range(file.cursor, session.anchor);
    replace(session, file, sel, &text, kind)
}

fn replace(
    session: &mut Session,
    file: &mut OpenFile,
    range: Range<usize>,
    text: &str,
    kind: EditKind,
) -> bool {
    if range.start == range.end && text.is_empty() {
        return false;
    }
    checkpoint(session, &file.content, file.cursor, kind);
    file.content.replace_range(range.clone(), text);
    let at = range.start + text.len();
    file.cursor = at;
    session.anchor = at;
    finish_edit(session, at);
    true
}

fn checkpoint(session: &mut Session, content: &str, cursor: usize, kind: EditKind) {
    let now = Instant::now();
    let join = session.join.as_ref().is_some_and(|burst| {
        burst.kind == kind
            && now.saturating_duration_since(burst.at) < JOIN
            && burst.caret == cursor
            && cursor == session.anchor
    });
    if !join {
        session.redo.clear();
        session.undo.push(Snap {
            content: content.to_string(),
            cursor,
            anchor: session.anchor,
        });
        if session.undo.len() > UNDO_LIMIT {
            session.undo.remove(0);
        }
    }
    session.join = Some(Burst {
        kind,
        at: now,
        caret: cursor,
    });
}

fn finish_edit(session: &mut Session, caret: usize) {
    session.rev = session.rev.wrapping_add(1);
    session.preferred_x = None;
    session.reveal = true;
    if let Some(burst) = session.join.as_mut() {
        burst.caret = caret;
        burst.at = Instant::now();
    }
}

fn undo(session: &mut Session, file: &mut OpenFile) -> bool {
    let Some(snap) = session.undo.pop() else {
        return false;
    };
    session.redo.push(Snap {
        content: std::mem::replace(&mut file.content, snap.content),
        cursor: file.cursor,
        anchor: session.anchor,
    });
    file.cursor = snap.cursor;
    session.anchor = snap.anchor;
    session.join = None;
    session.rev = session.rev.wrapping_add(1);
    session.preferred_x = None;
    session.reveal = true;
    true
}

fn redo(session: &mut Session, file: &mut OpenFile) -> bool {
    let Some(snap) = session.redo.pop() else {
        return false;
    };
    session.undo.push(Snap {
        content: std::mem::replace(&mut file.content, snap.content),
        cursor: file.cursor,
        anchor: session.anchor,
    });
    file.cursor = snap.cursor;
    session.anchor = snap.anchor;
    session.join = None;
    session.rev = session.rev.wrapping_add(1);
    session.preferred_x = None;
    session.reveal = true;
    true
}

fn delete_span(session: &mut Session, file: &mut OpenFile, backward: bool, word: bool) -> bool {
    let range = if file.cursor != session.anchor {
        sel_range(file.cursor, session.anchor)
    } else if backward {
        if file.cursor == 0 {
            return false;
        }
        let from = if word {
            prev_word(&file.content, file.cursor)
        } else {
            prev_boundary(&file.content, file.cursor)
        };
        from..file.cursor
    } else if file.cursor >= file.content.len() {
        return false;
    } else if word {
        file.cursor..next_word(&file.content, file.cursor)
    } else {
        file.cursor..next_boundary(&file.content, file.cursor)
    };
    replace(session, file, range, "", EditKind::Delete)
}

fn tab_key(session: &mut Session, file: &mut OpenFile, outdent: bool) -> bool {
    let sel = sel_range(file.cursor, session.anchor);
    if sel.is_empty() {
        return if outdent {
            outdent_cursor(session, file)
        } else {
            insert(session, file, INDENT, EditKind::Other)
        };
    }
    indent_lines(session, file, sel, outdent)
}

fn outdent_cursor(session: &mut Session, file: &mut OpenFile) -> bool {
    let line = line_at(&session.starts, file.cursor);
    let start = session.starts.get(line).copied().unwrap_or(0);
    let count = leading_indent(&file.content[start..]);
    if count == 0 {
        return false;
    }
    checkpoint(session, &file.content, file.cursor, EditKind::Other);
    file.content.replace_range(start..start + count, "");
    file.cursor = shift_index(file.cursor, start, count);
    session.anchor = shift_index(session.anchor, start, count);
    finish_edit(session, file.cursor);
    true
}

fn indent_lines(
    session: &mut Session,
    file: &mut OpenFile,
    sel: Range<usize>,
    outdent: bool,
) -> bool {
    let starts = line_starts(&file.content);
    let span = lines_touched(&starts, &sel);
    if outdent
        && !(span.start..span.end).any(|line| leading_indent(&file.content[starts[line]..]) > 0)
    {
        return false;
    }
    checkpoint(session, &file.content, file.cursor, EditKind::Other);
    let mut cursor = file.cursor;
    let mut anchor = session.anchor;
    for line in (span.start..span.end).rev() {
        let start = starts[line];
        if outdent {
            let count = leading_indent(&file.content[start..]);
            if count == 0 {
                continue;
            }
            file.content.replace_range(start..start + count, "");
            cursor = shift_index(cursor, start, count);
            anchor = shift_index(anchor, start, count);
        } else {
            file.content.insert_str(start, INDENT);
            if cursor >= start {
                cursor += INDENT.len();
            }
            if anchor >= start {
                anchor += INDENT.len();
            }
        }
    }
    file.cursor = cursor;
    session.anchor = anchor;
    finish_edit(session, cursor);
    true
}

fn lines_touched(starts: &[usize], sel: &Range<usize>) -> Range<usize> {
    let first = line_at(starts, sel.start);
    let mut last = line_at(starts, sel.end);
    if sel.end > sel.start && last > first && starts.get(last).copied() == Some(sel.end) {
        last -= 1;
    }
    first..last + 1
}

fn leading_indent(text: &str) -> usize {
    let bytes = text.as_bytes();
    if bytes.first() == Some(&b'\t') {
        return 1;
    }
    bytes
        .iter()
        .take(4)
        .take_while(|byte| **byte == b' ')
        .count()
}

fn shift_index(pos: usize, start: usize, count: usize) -> usize {
    if pos >= start + count {
        pos - count
    } else if pos > start {
        start
    } else {
        pos
    }
}

fn caret_local(
    ui: &Ui<'_>,
    session: &Session,
    file: &OpenFile,
    font: Font,
    bars: &Bars,
    preedit: &str,
    preedit_at: usize,
) -> Rect {
    let line = line_at(&session.starts, file.cursor);
    let start = session.starts.get(line).copied().unwrap_or(0);
    let body = line_body(&file.content, &session.starts, line);
    let col = (file.cursor - start).min(body.len());
    let fonts = ui.font_system();
    let into = if preedit_at == 0 {
        0.0
    } else {
        fonts.measure(font, &preedit[..preedit_at.min(preedit.len())])
    };
    let x = bars.gutter + PAD_X - session.scroll_x + fonts.measure(font, &body[..col]) + into;
    let y = PAD_Y + line as f32 * bars.advance - session.scroll_y;
    Rect::new(x, y, 1.5, bars.advance)
}

fn reveal(ui: &Ui<'_>, session: &mut Session, file: &OpenFile, font: Font, bars: &Bars) {
    let line = line_at(&session.starts, file.cursor);
    let start = session.starts.get(line).copied().unwrap_or(0);
    let body = line_body(&file.content, &session.starts, line);
    let col = (file.cursor - start).min(body.len());
    let x = PAD_X + ui.font_system().measure(font, &body[..col]);
    let y = PAD_Y + line as f32 * bars.advance;
    if y < session.scroll_y {
        session.scroll_y = y;
    } else if y + bars.advance > session.scroll_y + bars.text_h {
        session.scroll_y = y + bars.advance - bars.text_h;
    }
    if x < session.scroll_x {
        session.scroll_x = x;
    } else if x + 2.0 > session.scroll_x + bars.text_w {
        session.scroll_x = x + 2.0 - bars.text_w;
    }
}

fn wheel(ui: &Ui<'_>, response: &Response, session: &mut Session, gesture: &Gesture, bars: &Bars) {
    if !response.hovered() || *gesture != Gesture::None {
        return;
    }
    let input = ui.input();
    if input.scroll == 0.0 && input.scroll_x == 0.0 {
        return;
    }
    if input.shift {
        let delta = if input.scroll_x.abs() >= input.scroll.abs() {
            input.scroll_x
        } else {
            input.scroll
        };
        session.scroll_x += delta;
    } else {
        session.scroll_y += input.scroll;
        session.scroll_x += input.scroll_x;
    }
    clamp_scroll(session, bars);
}

fn clamp_scroll(session: &mut Session, bars: &Bars) {
    session.scroll_x = session.scroll_x.clamp(0.0, bars.max_x);
    session.scroll_y = session.scroll_y.clamp(0.0, bars.max_y);
}

fn caret_in_line(fonts: &FontSystem, font: Font, line: &str, x: f32) -> usize {
    if line.is_empty() || x <= 0.0 {
        return 0;
    }
    if fonts.measure(font, line) <= x {
        return line.len();
    }
    let mut marks = Vec::new();
    marks.extend(line.char_indices().map(|(index, _)| index));
    marks.push(line.len());
    let mut lo = 0usize;
    let mut hi = marks.len() - 1;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if fonts.measure(font, &line[..marks[mid]]) <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let left = fonts.measure(font, &line[..marks[lo]]);
    let right = fonts.measure(font, &line[..marks[hi]]);
    if x - left <= right - x {
        marks[lo]
    } else {
        marks[hi]
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn line_body<'a>(text: &'a str, starts: &[usize], line: usize) -> &'a str {
    if starts.is_empty() {
        return "";
    }
    let line = line.min(starts.len() - 1);
    let start = starts[line].min(text.len());
    let end = if line + 1 < starts.len() {
        starts[line + 1].saturating_sub(1)
    } else {
        text.len()
    };
    let end = end.max(start).min(text.len());
    &text[start..end]
}

fn line_at(starts: &[usize], cursor: usize) -> usize {
    if starts.is_empty() {
        return 0;
    }
    match starts.binary_search(&cursor) {
        Ok(index) => index.min(starts.len() - 1),
        Err(index) => index.saturating_sub(1),
    }
}

fn line_end(content: &str, starts: &[usize], line: usize, include_break: bool) -> usize {
    if starts.is_empty() {
        return 0;
    }
    let line = line.min(starts.len() - 1);
    if include_break && line + 1 < starts.len() {
        starts[line + 1]
    } else {
        starts[line] + line_body(content, starts, line).len()
    }
}

fn sel_range(cursor: usize, anchor: usize) -> Range<usize> {
    cursor.min(anchor)..cursor.max(anchor)
}

fn clamp_point(text: &str, mut index: usize) -> usize {
    if index > text.len() {
        index = text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn clamp_caret(text: &str, cursor: &mut usize, anchor: &mut usize) {
    *cursor = clamp_point(text, *cursor);
    *anchor = clamp_point(text, *anchor);
}

fn prev_boundary(text: &str, index: usize) -> usize {
    if index == 0 {
        return 0;
    }
    let mut index = index - 1;
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn next_boundary(text: &str, index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    let mut index = index + 1;
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

fn word_at(text: &str, pos: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let pos = clamp_point(text, pos);
    let mut index = if pos >= text.len() {
        prev_boundary(text, pos)
    } else {
        pos
    };
    let Some(ch) = text[index..].chars().next() else {
        return index..index;
    };
    if !is_word(ch) {
        return index..next_boundary(text, index);
    }
    while index > 0 {
        let prev = prev_boundary(text, index);
        if !text[prev..].chars().next().is_some_and(is_word) {
            break;
        }
        index = prev;
    }
    let mut end = index;
    while end < text.len() && text[end..].chars().next().is_some_and(is_word) {
        end = next_boundary(text, end);
    }
    index..end
}

fn next_word(text: &str, mut index: usize) -> usize {
    index = clamp_point(text, index);
    if index < text.len() && text[index..].chars().next().is_some_and(is_word) {
        while index < text.len() && text[index..].chars().next().is_some_and(is_word) {
            index = next_boundary(text, index);
        }
    }
    while index < text.len() && !text[index..].chars().next().is_some_and(is_word) {
        index = next_boundary(text, index);
    }
    index
}

fn prev_word(text: &str, mut index: usize) -> usize {
    index = clamp_point(text, index);
    if index == 0 {
        return 0;
    }
    index = prev_boundary(text, index);
    while index > 0 && !text[index..].chars().next().is_some_and(is_word) {
        index = prev_boundary(text, index);
    }
    while index > 0 {
        let prev = prev_boundary(text, index);
        if !text[prev..].chars().next().is_some_and(is_word) {
            break;
        }
        index = prev;
    }
    index
}

fn home_byte(content: &str, starts: &[usize], cursor: usize) -> usize {
    let line = line_at(starts, cursor);
    let start = starts.get(line).copied().unwrap_or(0);
    let body = line_body(content, starts, line);
    let mut indent = 0;
    for ch in body.chars() {
        if ch == ' ' || ch == '\t' {
            indent += ch.len_utf8();
        } else {
            break;
        }
    }
    if cursor.saturating_sub(start) == indent {
        start
    } else {
        start + indent.min(body.len())
    }
}

fn end_byte(content: &str, starts: &[usize], cursor: usize) -> usize {
    line_end(content, starts, line_at(starts, cursor), false)
}

fn normalize(text: &str) -> Cow<'_, str> {
    if !text.as_bytes().contains(&b'\r') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

fn max_width(content: &str, starts: &[usize], cell: f32) -> f32 {
    let mut max: f32 = 0.0;
    for line in 0..starts.len() {
        max = max.max(approx_width(line_body(content, starts, line), cell));
    }
    max
}

fn approx_width(line: &str, cell: f32) -> f32 {
    let mut x = 0.0;
    for ch in line.chars() {
        if ch == '\t' {
            x = tab_stop(x, cell);
        } else if ch.is_ascii() {
            x += cell;
        } else {
            x += cell * 2.0;
        }
    }
    x
}

fn tab_stop(x: f32, digit: f32) -> f32 {
    let tab = 4.0 * digit;
    if tab > 0.0 {
        (((x + digit * 0.5) / tab).floor() + 1.0) * tab
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cursor_line_col, end_byte, home_byte, indent_lines, insert, leading_indent, line_at,
        line_body, line_byte, line_starts, normalize, sel_range, undo, word_at, EditKind, Session,
    };
    use crate::project::OpenFile;
    use std::path::PathBuf;

    fn file(content: &str) -> OpenFile {
        OpenFile {
            path: PathBuf::from("sample.v"),
            content: content.to_string(),
            dirty: false,
            cursor: content.len(),
            view: crate::project::FileView::Text,
        }
    }

    #[test]
    fn lines_keep_a_trailing_break() {
        let starts = line_starts("a\nb\n");
        assert_eq!(starts, vec![0, 2, 4]);
        assert_eq!(line_body("a\nb\n", &starts, 0), "a");
        assert_eq!(line_body("a\nb\n", &starts, 2), "");
        assert_eq!(line_at(&starts, 2), 1);
        assert_eq!(line_at(&starts, 1), 0);
    }

    #[test]
    fn line_byte_finds_the_third_line() {
        let text = "a\nbc\ndef";
        assert_eq!(line_byte(text, 1), 0);
        assert_eq!(line_byte(text, 2), 2);
        assert_eq!(line_byte(text, 3), 5);
        assert_eq!(line_byte(text, 9), text.len());
    }

    #[test]
    fn cursor_reports_line_and_column() {
        assert_eq!(cursor_line_col("ab\ncd", 0), (1, 1));
        assert_eq!(cursor_line_col("ab\ncd", 3), (2, 1));
    }

    #[test]
    fn typing_joins_and_undoes_as_one_step() {
        let mut session = Session::default();
        let mut file = file("hi");
        file.cursor = 2;
        assert!(insert(&mut session, &mut file, "!", EditKind::Type));
        assert!(insert(&mut session, &mut file, "?", EditKind::Type));
        assert_eq!(file.content, "hi!?");
        assert!(undo(&mut session, &mut file));
        assert_eq!(file.content, "hi");
        assert_eq!(file.cursor, 2);
    }

    #[test]
    fn tab_indents_each_selected_line() {
        let mut session = Session::default();
        let mut file = file("a\nb");
        session.starts = line_starts(&file.content);
        session.anchor = 0;
        file.cursor = file.content.len();
        assert!(indent_lines(
            &mut session,
            &mut file,
            sel_range(file.cursor, session.anchor),
            false
        ));
        assert_eq!(file.content, "    a\n    b");
    }

    #[test]
    fn shift_tab_removes_one_indent_level() {
        assert_eq!(leading_indent("    wire"), 4);
        assert_eq!(leading_indent("\twire"), 1);
        assert_eq!(leading_indent("  x"), 2);
        let starts = line_starts("    wire");
        assert_eq!(home_byte("    wire", &starts, 8), 4);
        assert_eq!(home_byte("    wire", &starts, 4), 0);
        assert_eq!(end_byte("    wire", &starts, 4), 8);
    }

    #[test]
    fn words_and_newlines_normalize() {
        assert_eq!(word_at("ab_c + d", 1), 0..4);
        assert_eq!(normalize("a\r\nb\rc"), "a\nb\nc");
    }
}
