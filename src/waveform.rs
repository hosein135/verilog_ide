//! In-IDE waveform viewer powered by [wellen](https://github.com/ekiwi/wellen),
//! the VCD/FST/GHW engine from [Surfer](https://gitlab.com/surfer-project/surfer).
//!
//! Wellen is compiled with the rest of the crate (same pattern as xezim). Surfer's
//! own GUI is egui, so traces are drawn here with [CPUI](https://github.com/DEEIX-AI/cpui).

use cpui::{Color, Font, Painter, Rect};
use std::path::Path;

pub const NAME_COL_WIDTH: f32 = 200.0;
pub const RULER_HEIGHT: f32 = 26.0;
pub const TRACE_HEIGHT: f32 = 28.0;
const TRACE_PAD: f32 = 5.0;
const LINE: f32 = 2.0;

const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

const BG: Color = rgb(0.99, 0.992, 0.996);
const BG_NAME: Color = rgb(0.955, 0.965, 0.975);
const GRID: Color = rgb(0.82, 0.86, 0.90);
const FG: Color = rgb(0.13, 0.16, 0.20);
const FG_MUTED: Color = rgb(0.36, 0.42, 0.48);
const HIGH: Color = rgb(0.08, 0.52, 0.32);
const LOW: Color = rgb(0.16, 0.36, 0.74);
const UNK: Color = rgb(0.75, 0.40, 0.08);
const BUS: Color = rgb(0.05, 0.45, 0.55);
const CURSOR: Color = rgb(0.80, 0.18, 0.18);
const SELECT: Color = rgb(0.91, 0.94, 0.96);

/// How the IDE should open waveform files (`.vcd` / `.fst` / `.ghw`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ViewMode {
    /// Show the file in the text editor.
    TextEditor,
    /// Draw digital traces (Surfer / wellen).
    #[default]
    Waveform,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    High,
    Low,
    Unknown,
    Bus,
}

#[derive(Clone, Debug)]
struct Change {
    time: u64,
    label: String,
    level: Level,
}

#[derive(Clone, Debug)]
struct Trace {
    name: String,
    width: u32,
    changes: Vec<Change>,
}

#[derive(Clone, Debug)]
pub struct WaveView {
    timescale: String,
    t_min: u64,
    t_max: u64,
    traces: Vec<Trace>,
    view_start: f64,
    view_end: f64,
    cursor: Option<f64>,
    scroll_y: f32,
}

#[derive(Debug, Clone)]
pub enum WaveNav {
    Zoom { factor: f32, anchor_time: f64 },
    Pan { dt: f64 },
    SetCursor { time: f64 },
}

impl WaveView {
    pub fn trace_count(&self) -> usize {
        self.traces.len()
    }

    pub fn content_height(&self) -> f32 {
        RULER_HEIGHT + self.traces.len().max(1) as f32 * TRACE_HEIGHT
    }

    pub fn time_span_label(&self) -> String {
        format!(
            "{}  ·  {} … {}  ·  {} signal{}",
            self.timescale,
            format_ticks(self.t_min, &self.timescale),
            format_ticks(self.t_max, &self.timescale),
            self.traces.len(),
            if self.traces.len() == 1 { "" } else { "s" },
        )
    }

    pub fn cursor_label(&self) -> Option<String> {
        self.cursor
            .map(|t| format!("cursor {}", format_ticks(t.round() as u64, &self.timescale)))
    }

    /// Wheel over the name column. `view_h` is the canvas height.
    pub fn scroll_by(&mut self, delta: f32, view_h: f32) {
        let traces_h = (self.content_height() - RULER_HEIGHT).max(0.0);
        let visible = (view_h - RULER_HEIGHT).max(1.0);
        let max = (traces_h - visible).max(0.0);
        self.scroll_y = (self.scroll_y + delta).clamp(0.0, max);
    }

    pub fn time_at(&self, local_x: f32, canvas_w: f32) -> Option<f64> {
        let name_w = name_width(canvas_w);
        let wave_w = (canvas_w - name_w).max(1.0);
        if local_x < name_w {
            return None;
        }
        let frac = f64::from((local_x - name_w) / wave_w);
        Some(self.view_start + frac.clamp(0.0, 1.0) * self.span())
    }

    pub fn dt_of_dx(&self, dx: f32, canvas_w: f32) -> f64 {
        let wave_w = (canvas_w - name_width(canvas_w)).max(1.0);
        -f64::from(dx) / f64::from(wave_w) * self.span()
    }

    pub fn apply_nav(&mut self, nav: WaveNav) {
        match nav {
            WaveNav::Zoom {
                factor,
                anchor_time,
            } => self.zoom(factor, anchor_time),
            WaveNav::Pan { dt } => self.pan(dt),
            WaveNav::SetCursor { time } => {
                self.cursor = Some(time.clamp(self.t_min as f64, self.t_max.max(self.t_min) as f64));
            }
        }
    }

    fn span(&self) -> f64 {
        (self.view_end - self.view_start).max(1.0)
    }

    fn zoom(&mut self, factor: f32, anchor: f64) {
        let factor = factor.clamp(0.05, 20.0) as f64;
        let span = self.span();
        let new_span = (span * factor).clamp(1.0, ((self.t_max - self.t_min).max(1) as f64) * 4.0);
        let frac = ((anchor - self.view_start) / span).clamp(0.0, 1.0);
        let mut start = anchor - frac * new_span;
        let mut end = start + new_span;
        let min = self.t_min as f64;
        let max = self.t_max.max(self.t_min.saturating_add(1)) as f64;
        if start < min {
            end += min - start;
            start = min;
        }
        if end > max {
            start -= end - max;
            end = max;
            if start < min {
                start = min;
            }
        }
        self.view_start = start;
        self.view_end = end.max(start + 1.0);
    }

    fn pan(&mut self, dt: f64) {
        let span = self.span();
        let min = self.t_min as f64;
        let max = self.t_max.max(self.t_min.saturating_add(1)) as f64;
        let mut start = self.view_start + dt;
        let mut end = start + span;
        if start < min {
            end += min - start;
            start = min;
        }
        if end > max {
            start -= end - max;
            end = max;
            if start < min {
                start = min;
            }
        }
        self.view_start = start;
        self.view_end = end.max(start + 1.0);
    }
}

/// Load a VCD/FST/GHW with wellen and flatten it into draw-ready traces.
pub fn load_wave(path: &Path) -> Result<WaveView, String> {
    let mut waveform = wellen::simple::read(path).map_err(|e| {
        format!(
            "Surfer/wellen could not read {}: {e}",
            path.display()
        )
    })?;

    let var_refs: Vec<wellen::VarRef> = waveform.hierarchy().all_vars().collect();
    let mut meta = Vec::with_capacity(var_refs.len());
    let mut ids = Vec::with_capacity(var_refs.len());
    {
        let hier = waveform.hierarchy();
        for var_ref in var_refs {
            let var = &hier[var_ref];
            let id = var.signal_ref();
            ids.push(id);
            meta.push((
                var.full_name(hier),
                id,
                var.length(hier).unwrap_or(1),
                var.is_1bit(hier),
            ));
        }
    }

    waveform.load_signals(&ids);

    let time_table: Vec<u64> = waveform.time_table().to_vec();
    let t_min = time_table.first().copied().unwrap_or(0);
    let t_max = time_table.last().copied().unwrap_or(t_min);
    let timescale = format_timescale(waveform.hierarchy().timescale());

    let mut traces = Vec::with_capacity(meta.len());
    for (name, id, width, is_bit) in meta {
        let Some(signal) = waveform.get_signal(id) else {
            continue;
        };
        let mut changes = Vec::new();
        for (idx, value) in signal.iter_changes() {
            let time = time_table.get(idx as usize).copied().unwrap_or(t_min);
            changes.push(decode_value(value, width, is_bit, time));
        }
        if changes.is_empty() {
            changes.push(Change {
                time: t_min,
                label: "x".into(),
                level: if is_bit { Level::Unknown } else { Level::Bus },
            });
        }
        traces.push(Trace {
            name,
            width,
            changes,
        });
    }

    let view_end = if t_max > t_min {
        t_max as f64
    } else {
        (t_min as f64) + 1.0
    };

    Ok(WaveView {
        timescale,
        t_min,
        t_max,
        traces,
        view_start: t_min as f64,
        view_end,
        cursor: None,
        scroll_y: 0.0,
    })
}

pub fn name_width(canvas_w: f32) -> f32 {
    NAME_COL_WIDTH.min(canvas_w * 0.45).max(0.0)
}

/// Draw `view` into a CPUI canvas. The ruler stays pinned; traces scroll with `scroll_y`.
pub fn paint(p: &mut Painter, view: &WaveView) {
    let (w, h) = p.size();
    if w < 2.0 || h < 2.0 {
        return;
    }
    p.rect(Rect::new(0.0, 0.0, w, h), BG);
    p.opaque();

    let name_w = name_width(w);
    p.rect(Rect::new(0.0, 0.0, name_w, h), BG_NAME);

    let wave_x = name_w;
    let wave_w = (w - name_w).max(1.0);
    let scroll = view.scroll_y;
    let span = view.span();
    let t0 = view.view_start;

    for (i, trace) in view.traces.iter().enumerate() {
        let y = RULER_HEIGHT + i as f32 * TRACE_HEIGHT - scroll;
        if y + TRACE_HEIGHT < RULER_HEIGHT || y > h {
            continue;
        }
        if i % 2 == 1 {
            p.rect(
                Rect::new(0.0, y, w, TRACE_HEIGHT),
                Color {
                    r: 0.91,
                    g: 0.94,
                    b: 0.96,
                    a: 0.55,
                },
            );
        }
        let label = if trace.width > 1 {
            format!("{} [{}]", trace.name, trace.width)
        } else {
            trace.name.clone()
        };
        p.text(Font::ui(12.0), (8.0, y + 6.0), label, FG);
        draw_trace(p, trace, view, wave_x, wave_w, y);
    }

    p.rect(Rect::new(0.0, 0.0, w, RULER_HEIGHT), SELECT);
    p.text(Font::ui(12.0), (8.0, 5.0), "Signal", FG_MUTED);

    for t in nice_ticks(t0, t0 + span, 8) {
        let x = time_to_x(t, t0, span, wave_x, wave_w);
        if x < wave_x || x > wave_x + wave_w {
            continue;
        }
        p.rect(
            Rect::new(x, RULER_HEIGHT, 1.0, (h - RULER_HEIGHT).max(0.0)),
            GRID,
        );
        p.text(
            Font::mono(11.0),
            (x + 3.0, 6.0),
            format_ticks(t.round() as u64, &view.timescale),
            FG_MUTED,
        );
    }

    if let Some(cursor) = view.cursor {
        if cursor >= t0 && cursor <= t0 + span {
            let x = time_to_x(cursor, t0, span, wave_x, wave_w);
            p.rect(
                Rect::new(x, RULER_HEIGHT, 1.5, (h - RULER_HEIGHT).max(0.0)),
                CURSOR,
            );
        }
    }

    p.rect(Rect::new((name_w - 1.0).max(0.0), 0.0, 1.0, h), GRID);
}

fn draw_trace(
    p: &mut Painter,
    trace: &Trace,
    view: &WaveView,
    wave_x: f32,
    wave_w: f32,
    y: f32,
) {
    let t0 = view.view_start;
    let span = view.span();
    let t1 = t0 + span;
    let high_y = y + TRACE_PAD;
    let low_y = y + TRACE_HEIGHT - TRACE_PAD - LINE;
    let mid_y = y + TRACE_HEIGHT * 0.5;
    let wave_right = wave_x + wave_w;

    let start_idx = trace
        .changes
        .partition_point(|c| (c.time as f64) <= t0)
        .saturating_sub(1);

    for i in start_idx..trace.changes.len() {
        let ch = &trace.changes[i];
        let next_t = trace
            .changes
            .get(i + 1)
            .map(|c| c.time as f64)
            .unwrap_or(view.t_max.max(view.t_min.saturating_add(1)) as f64);
        let seg_start = (ch.time as f64).max(t0);
        let seg_end = next_t.min(t1);
        if seg_end <= t0 {
            continue;
        }
        if seg_start >= t1 {
            break;
        }

        let x0 = time_to_x(seg_start, t0, span, wave_x, wave_w).max(wave_x);
        let x1 = time_to_x(seg_end, t0, span, wave_x, wave_w).min(wave_right);
        if x1 - x0 < 0.5 {
            continue;
        }

        match ch.level {
            Level::High | Level::Low | Level::Unknown => {
                let (yy, color) = match ch.level {
                    Level::High => (high_y, HIGH),
                    Level::Low => (low_y, LOW),
                    _ => (mid_y - LINE * 0.5, UNK),
                };
                hline(p, x0, x1, yy, color);
                if i > start_idx {
                    let prev = &trace.changes[i.saturating_sub(1)];
                    let prev_y = match prev.level {
                        Level::High => high_y,
                        Level::Low => low_y,
                        _ => mid_y - LINE * 0.5,
                    };
                    if (prev_y - yy).abs() > 0.5 {
                        vline(p, x0, prev_y.min(yy), prev_y.max(yy) + LINE, color);
                    }
                }
            }
            Level::Bus => {
                p.rect(
                    Rect::new(x0, high_y, (x1 - x0).max(1.0), (low_y - high_y).max(LINE)),
                    Color {
                        r: BUS.r,
                        g: BUS.g,
                        b: BUS.b,
                        a: 0.18,
                    },
                );
                hline(p, x0, x1, high_y, BUS);
                hline(p, x0, x1, low_y, BUS);
                vline(p, x0, high_y, low_y + LINE, BUS);
                vline(p, x1 - LINE, high_y, low_y + LINE, BUS);
                if x1 - x0 > 36.0 {
                    p.text(Font::mono(11.0), (x0 + 6.0, y + 6.0), &ch.label, BUS);
                }
            }
        }
    }
}

fn format_timescale(ts: Option<wellen::Timescale>) -> String {
    let Some(ts) = ts else {
        return "ticks".into();
    };
    let unit = match ts.unit {
        wellen::TimescaleUnit::ZeptoSeconds => "zs",
        wellen::TimescaleUnit::AttoSeconds => "as",
        wellen::TimescaleUnit::FemtoSeconds => "fs",
        wellen::TimescaleUnit::PicoSeconds => "ps",
        wellen::TimescaleUnit::NanoSeconds => "ns",
        wellen::TimescaleUnit::MicroSeconds => "us",
        wellen::TimescaleUnit::MilliSeconds => "ms",
        wellen::TimescaleUnit::Seconds => "s",
        wellen::TimescaleUnit::Unknown => return "ticks".into(),
    };
    format!("{}{unit}", ts.factor.max(1))
}

fn format_ticks(ticks: u64, timescale: &str) -> String {
    let Some((factor, unit)) = split_timescale(timescale) else {
        return ticks.to_string();
    };
    const UNITS: [&str; 8] = ["zs", "as", "fs", "ps", "ns", "us", "ms", "s"];
    let Some(mut idx) = UNITS.iter().position(|name| *name == unit) else {
        return format!("{ticks}{timescale}");
    };
    let mut value = u128::from(ticks) * u128::from(factor.max(1));
    while value >= 1000 && value.is_multiple_of(1000) && idx + 1 < UNITS.len() {
        value /= 1000;
        idx += 1;
    }
    format!("{value}{}", UNITS[idx])
}

fn split_timescale(timescale: &str) -> Option<(u64, &'static str)> {
    const UNITS: [&str; 8] = ["zs", "as", "fs", "ps", "ns", "us", "ms", "s"];
    let text = timescale.trim();
    let unit = UNITS.into_iter().find(|unit| text.ends_with(unit))?;
    let factor = text[..text.len() - unit.len()].trim().parse().ok()?;
    Some((factor, unit))
}

fn decode_value(
    value: wellen::SignalValueRef<'_>,
    width: u32,
    is_bit: bool,
    time: u64,
) -> Change {
    match value {
        wellen::SignalValueRef::BitVec(bits) => {
            let text = bits.bit_string();
            if is_bit || width <= 1 {
                Change {
                    time,
                    level: bit_level(text.chars().next()),
                    label: text,
                }
            } else {
                Change {
                    time,
                    level: Level::Bus,
                    label: bus_label(&text),
                }
            }
        }
        wellen::SignalValueRef::Real(value) => Change {
            time,
            level: Level::Bus,
            label: format!("{value}"),
        },
        wellen::SignalValueRef::String(value) => Change {
            time,
            level: Level::Bus,
            label: value.to_string(),
        },
        wellen::SignalValueRef::Event => Change {
            time,
            level: Level::Unknown,
            label: "event".into(),
        },
    }
}

fn bit_level(bit: Option<char>) -> Level {
    match bit {
        Some('1' | 'h' | 'H') => Level::High,
        Some('0' | 'l' | 'L') => Level::Low,
        _ => Level::Unknown,
    }
}

fn bus_label(bits: &str) -> String {
    if bits.is_empty()
        || bits.len() > 128
        || !bits.bytes().all(|byte| byte == b'0' || byte == b'1')
    {
        return bits.to_string();
    }
    let mut value: u128 = 0;
    for byte in bits.bytes() {
        value = (value << 1) | u128::from(byte == b'1');
    }
    format!("{value:#x}")
}

fn time_to_x(t: f64, t0: f64, span: f64, wave_x: f32, wave_w: f32) -> f32 {
    wave_x + (((t - t0) / span).clamp(0.0, 1.0) as f32) * wave_w
}

fn nice_ticks(start: f64, end: f64, target: usize) -> Vec<f64> {
    let span = (end - start).max(1.0);
    let raw = span / target.max(2) as f64;
    let mag = 10_f64.powf(raw.log10().floor());
    let mut step = mag;
    for m in [1.0, 2.0, 5.0, 10.0] {
        if mag * m >= raw * 0.6 {
            step = mag * m;
            break;
        }
    }
    let mut t = (start / step).floor() * step;
    let mut out = Vec::new();
    while t <= end + step * 0.01 {
        if t >= start - step * 0.01 {
            out.push(t);
        }
        t += step;
        if out.len() > 32 {
            break;
        }
    }
    out
}

fn hline(p: &mut Painter, x0: f32, x1: f32, y: f32, color: Color) {
    p.rect(Rect::new(x0, y, (x1 - x0).max(1.0), LINE), color);
}

fn vline(p: &mut Painter, x: f32, y0: f32, y1: f32, color: Color) {
    p.rect(Rect::new(x, y0, LINE, (y1 - y0).max(1.0)), color);
}
