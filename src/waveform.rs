//! In-IDE waveform viewer powered by [wellen](https://github.com/ekiwi/wellen),
//! the VCD/FST/GHW engine from [Surfer](https://gitlab.com/surfer-project/surfer).
//!
//! Wellen is compiled with the rest of the crate. Surfer's own window is egui, so
//! the traces, overview, and scope tree are drawn here with CPUI. Interaction
//! follows Surfer: scroll zooms, drag pans, Ctrl-drag zooms to a range, Shift-drag
//! measures, and a middle-button drag runs the compass gestures. The bottom bar
//! is the time scrollbar; the signal list and scope tree each have a vertical one.

use cpui::{Color, CursorIcon, Font, IconName, Key, KeyCode, Painter, Rect, Shortcut};
use std::mem;
use std::path::Path;

pub const WAVE_KEYS: &[Key] = &[
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Down,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
    Key::Delete,
    Key::Space,
    Key::Escape,
    Key::Copy,
];

const RULER_H: f32 = 26.0;
const OVERVIEW_H: f32 = 26.0;
const BAR_W: f32 = 10.0;
const THUMB_MIN: f32 = 28.0;
const EDGE_W: f32 = 7.0;
const ROW_H: f32 = 26.0;
const SCOPE_H: f32 = 22.0;
const VALUE_W: f32 = 78.0;
const SPLIT: f32 = 4.0;
const NAME_MIN: f32 = 120.0;
const NAME_MAX: f32 = 460.0;
const SCOPE_MIN: f32 = 96.0;
const SCOPE_MAX: f32 = 360.0;

const UNITS: [&str; 8] = ["zs", "as", "fs", "ps", "ns", "us", "ms", "s"];

const TRACE_COLORS: [Color; 8] = [
    rgb(0.13, 0.62, 0.42),
    rgb(0.20, 0.46, 0.86),
    rgb(0.55, 0.36, 0.78),
    rgb(0.84, 0.46, 0.14),
    rgb(0.05, 0.55, 0.62),
    rgb(0.78, 0.24, 0.36),
    rgb(0.42, 0.52, 0.16),
    rgb(0.16, 0.40, 0.58),
];

const MARKER_COLORS: [Color; 10] = [
    rgb(0.85, 0.55, 0.12),
    rgb(0.20, 0.55, 0.72),
    rgb(0.62, 0.32, 0.70),
    rgb(0.20, 0.58, 0.38),
    rgb(0.75, 0.32, 0.28),
    rgb(0.45, 0.40, 0.16),
    rgb(0.15, 0.40, 0.62),
    rgb(0.70, 0.40, 0.55),
    rgb(0.35, 0.35, 0.40),
    rgb(0.55, 0.28, 0.16),
];

const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

/// How the IDE should open waveform files (`.vcd` / `.fst` / `.ghw`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ViewMode {
    /// Show the file in the text editor.
    TextEditor,
    /// Draw digital traces.
    #[default]
    Waveform,
}

/// Number format for a multi-bit signal, matching Surfer's numeric translators.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Radix {
    Hex,
    Bin,
    Oct,
    Unsigned,
    Signed,
    Ascii,
}

impl Radix {
    pub const ALL: [Radix; 6] = [
        Radix::Hex,
        Radix::Bin,
        Radix::Oct,
        Radix::Unsigned,
        Radix::Signed,
        Radix::Ascii,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Radix::Hex => "Hex",
            Radix::Bin => "Bin",
            Radix::Oct => "Oct",
            Radix::Unsigned => "Unsigned",
            Radix::Signed => "Signed",
            Radix::Ascii => "ASCII",
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

/// Toolbar and menu commands that do not need the pointer.
#[derive(Clone, Copy, Debug)]
pub enum WaveCmd {
    ZoomIn,
    ZoomOut,
    Fit,
    ZoomMeasure,
    Pan(i8),
    GoStart,
    GoEnd,
    Center,
    Edge { next: bool, skip_zero: bool },
    Marker,
    ClearMarkers,
    GotoMarker(u8),
    SetMarker(u8),
    CycleRadix,
    SetRadix(Radix),
    CycleHeight,
    Move(bool),
    Hide,
    ShowAll,
    Divider,
    ToggleScopes,
    Select(i8),
    Copy,
    Reload,
}

/// Something the shell should do after a waveform command.
#[derive(Clone, Debug)]
pub enum WaveNotice {
    Status(String),
    Copy(String),
    Reload,
}

/// One frame of pointer and keyboard input aimed at the waveform canvas.
pub struct WaveInput {
    pub w: f32,
    pub h: f32,
    pub local: Option<(f32, f32)>,
    pub hovered: bool,
    pub pressed: bool,
    pub released: bool,
    pub down: bool,
    pub double: bool,
    pub middle_pressed: bool,
    pub middle_down: bool,
    pub middle_released: bool,
    pub shift: bool,
    pub command: bool,
    pub scroll: f32,
    pub scroll_x: f32,
    pub notches: bool,
    pub focused: bool,
    pub keys: Vec<Key>,
    pub shortcuts: Vec<Shortcut>,
}

#[derive(Clone, Debug)]
struct Scale {
    label: String,
    factor: u64,
    unit: Option<usize>,
}

#[derive(Clone, Debug)]
enum Sample {
    Bits(String),
    Real(f64),
    Text(String),
    Event,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Bit,
    Word,
    Real,
    Text,
    Event,
}

#[derive(Clone, Debug)]
struct Change {
    time: u64,
    sample: Sample,
}

#[derive(Clone, Debug)]
struct Trace {
    full_name: String,
    local_name: String,
    width: u32,
    kind: Kind,
    changes: Vec<Change>,
    shown: bool,
    radix: Radix,
    height: u8,
    color: u8,
    real_min: f64,
    real_max: f64,
}

#[derive(Clone, Debug)]
struct Scope {
    name: String,
    depth: u8,
    expanded: bool,
    children: Vec<usize>,
    signals: Vec<usize>,
}

#[derive(Clone, Debug)]
enum Item {
    Signal(usize),
    Divider(String),
}

#[derive(Clone, Copy, Debug)]
enum Hit {
    None,
    ScopeSplit,
    NameSplit,
    ScopeHeader(usize),
    ScopeSignal(usize),
    ScopePad,
    Name(usize),
    Ruler,
    Wave { item: Option<usize> },
    /// The time-range thumb in the bottom scrollbar.
    HThumb,
    /// A resize edge of that thumb. `right` is the end of the visible range.
    HEdge { right: bool },
    /// The time scrollbar track, outside the thumb.
    HTrack,
    VThumb,
    VTrack,
    ScopeThumb,
    ScopeTrack,
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Idle,
    Pressed { at: (f32, f32), hit: Hit },
    Pan { last_x: f32 },
    Measure { origin: f64 },
    Zoom { origin: f64 },
    ScopeSize { last_x: f32 },
    NameSize { last_x: f32 },
    /// `offset` is the pointer's time minus `view_start` where the drag began.
    HThumb { offset: f64 },
    HEdge { right: bool },
    /// `grab` is the pointer's distance below the top of the thumb.
    VThumb { grab: f32 },
    ScopeThumb { grab: f32 },
    ScopeScroll { last_y: f32 },
    Reorder { item: usize },
    Gesture { origin: (f32, f32) },
}

#[derive(Clone, Copy, Debug)]
enum Preview {
    Zoom(f64, f64),
    Gesture { origin: (f32, f32), at: (f32, f32) },
    Reorder { y: f32 },
}

struct VisRow {
    y: f32,
    h: f32,
    item: usize,
}

#[derive(Clone, Copy)]
enum ScopeHit {
    Header(usize),
    Signal(usize),
}

struct ScopeRow {
    y: f32,
    h: f32,
    kind: ScopeHit,
}

#[derive(Clone, Copy)]
struct Geo {
    scope_w: f32,
    name_w: f32,
    wave_x: f32,
    wave_w: f32,
    overview_y: f32,
    overview_h: f32,
    body_h: f32,
    /// Width reserved on the right for the signal scrollbar. Zero when the list fits.
    vbar: f32,
    /// Width of the scope scrollbar, drawn inside the scope column. Zero when it fits.
    scope_bar: f32,
}

#[derive(Clone, Debug)]
pub struct WaveView {
    scale: Scale,
    t_min: u64,
    t_max: u64,
    traces: Vec<Trace>,
    items: Vec<Item>,
    scopes: Vec<Scope>,
    roots: Vec<usize>,
    view_start: f64,
    view_end: f64,
    cursor: Option<f64>,
    measure: Option<f64>,
    markers: [Option<f64>; 10],
    scroll_y: f32,
    scope_scroll: f32,
    name_width: f32,
    scope_width: f32,
    scopes_open: bool,
    selected: Option<usize>,
    filter: String,
    goto: String,
    drag: Drag,
    preview: Option<Preview>,
    hover: Option<(f32, f32)>,
    last_point: Option<(f32, f32)>,
    body_h: f32,
}

impl WaveView {
    pub fn trace_count(&self) -> usize {
        self.traces.len()
    }

    pub fn time_span_label(&self) -> String {
        let shown = self.traces.iter().filter(|trace| trace.shown).count();
        let total = self.traces.len();
        let noun = if total == 1 { "signal" } else { "signals" };
        let count = if shown == total {
            format!("{total} {noun}")
        } else {
            format!("{shown}/{total} {noun}")
        };
        format!(
            "{}  ·  {} … {}  ·  {count}",
            self.scale.label,
            self.format_time(self.t_min as f64),
            self.format_time(self.t_max as f64),
        )
    }

    pub fn cursor_label(&self) -> Option<String> {
        let cursor = self.cursor?;
        let mut text = format!("cursor {}", self.format_time(cursor));
        if let Some(mark) = self.measure {
            text.push_str(&format!("   Δ {}", self.format_time((mark - cursor).abs())));
        }
        let markers = self.markers.iter().flatten().count();
        if markers > 0 {
            text.push_str(&format!("   {markers} markers"));
        }
        Some(text)
    }

    pub fn filter_text(&mut self) -> &mut String {
        &mut self.filter
    }

    pub fn goto_text(&mut self) -> &mut String {
        &mut self.goto
    }

    pub fn scopes_open(&self) -> bool {
        self.scopes_open
    }

    pub fn has_selection(&self) -> bool {
        self.selected_trace().is_some()
    }

    pub fn has_measure(&self) -> bool {
        self.cursor.is_some() && self.measure.is_some()
    }

    pub fn selected_radix(&self) -> Option<Radix> {
        self.selected_trace().map(|index| self.traces[index].radix)
    }

    pub fn radix_label(&self) -> String {
        self.selected_radix()
            .unwrap_or(Radix::Hex)
            .label()
            .to_string()
    }

    pub fn height_label(&self) -> String {
        let height = self
            .selected_trace()
            .map(|index| self.traces[index].height)
            .unwrap_or(1);
        format!("{height}×")
    }

    pub fn apply_goto(&mut self) -> Result<String, String> {
        let text = self.goto.trim().to_string();
        if text.is_empty() {
            return Err("Enter a time, such as 40 or 12ns.".into());
        }
        let Some(time) = self.parse_time(&text) else {
            return Err(format!("Could not read a time from \"{text}\"."));
        };
        let (min, max) = self.bounds();
        let time = time.clamp(min, max);
        self.cursor = Some(time);
        self.center_on(time);
        Ok(format!("Cursor at {}", self.format_time(time)))
    }

    pub fn apply(&mut self, cmd: WaveCmd) -> Option<WaveNotice> {
        match cmd {
            WaveCmd::ZoomIn => self.zoom_around(0.5, self.anchor()),
            WaveCmd::ZoomOut => self.zoom_around(2.0, self.anchor()),
            WaveCmd::Fit => self.zoom_fit(),
            WaveCmd::ZoomMeasure => {
                let (Some(start), Some(end)) = (self.cursor, self.measure) else {
                    return Some(WaveNotice::Status(
                        "Shift-drag across the waves to measure a span.".into(),
                    ));
                };
                self.zoom_to_range(start, end);
            }
            WaveCmd::Pan(steps) => self.pan_fraction(f64::from(steps) * 0.2),
            WaveCmd::GoStart => self.go_edge(false),
            WaveCmd::GoEnd => self.go_edge(true),
            WaveCmd::Center => self.center_cursor(),
            WaveCmd::Edge { next, skip_zero } => self.step_edge(next, skip_zero),
            WaveCmd::Marker => return self.add_marker(),
            WaveCmd::ClearMarkers => {
                self.markers = [None; 10];
                return Some(WaveNotice::Status("Cleared markers.".into()));
            }
            WaveCmd::GotoMarker(index) => return self.goto_marker(index),
            WaveCmd::SetMarker(index) => return self.set_marker(index),
            WaveCmd::CycleRadix => self.cycle_radix(),
            WaveCmd::SetRadix(radix) => {
                if let Some(index) = self.selected_trace() {
                    self.traces[index].radix = radix;
                }
            }
            WaveCmd::CycleHeight => self.cycle_height(),
            WaveCmd::Move(down) => self.move_selected(down),
            WaveCmd::Hide => self.hide_selected(),
            WaveCmd::ShowAll => {
                for trace in &mut self.traces {
                    trace.shown = true;
                }
            }
            WaveCmd::Divider => self.insert_divider(),
            WaveCmd::ToggleScopes => self.scopes_open = !self.scopes_open,
            WaveCmd::Select(dir) => {
                self.select_step(dir);
                self.ensure_selected_visible();
            }
            WaveCmd::Copy => return Some(WaveNotice::Copy(self.copy_text())),
            WaveCmd::Reload => return Some(WaveNotice::Reload),
        }
        None
    }

    pub fn interact(&mut self, input: &WaveInput) -> (Option<CursorIcon>, Vec<WaveNotice>) {
        let mut notices = Vec::new();
        let geo = self.geo(input.w, input.h);
        self.body_h = geo.body_h;
        if let Some(point) = input.local {
            self.last_point = Some(point);
        }
        self.hover = if input.hovered { input.local } else { None };
        let point = input.local.or(self.last_point);

        if input.middle_pressed {
            if let Some(origin) = input.local {
                self.drag = Drag::Gesture { origin };
                self.preview = Some(Preview::Gesture { origin, at: origin });
            }
        } else if let Drag::Gesture { origin } = self.drag {
            if input.middle_down {
                if let Some(at) = input.local {
                    self.preview = Some(Preview::Gesture { origin, at });
                }
            }
        }
        if input.middle_released {
            if let Drag::Gesture { origin } = self.drag {
                let at = point.unwrap_or(origin);
                self.apply_gesture(origin, at, &geo);
                self.drag = Drag::Idle;
                self.preview = None;
            }
        }

        let gesturing = matches!(self.drag, Drag::Gesture { .. });
        if input.pressed && !gesturing {
            if let Some(at) = input.local {
                self.begin_press(at, input.shift, input.command, &geo, &mut notices);
            }
        }
        if !gesturing && !matches!(self.drag, Drag::Idle) {
            if let Some(at) = input.local {
                self.drag_move(at, &geo);
            }
        }
        if input.released && !matches!(self.drag, Drag::Gesture { .. }) {
            let drag = mem::replace(&mut self.drag, Drag::Idle);
            let at = point.unwrap_or((0.0, 0.0));
            self.preview = None;
            self.finish_drag(drag, at, input.double, &geo);
        }
        if !input.down && !input.released && !matches!(self.drag, Drag::Idle | Drag::Gesture { .. })
        {
            self.drag = Drag::Idle;
            self.preview = None;
        }

        if input.hovered && matches!(self.drag, Drag::Idle) {
            self.wheel(input, &geo);
        }
        if input.focused {
            self.on_keys(input, &mut notices);
        }
        self.clamp_scroll();

        let cursor = self.pointer_icon(input, &geo);
        (cursor, notices)
    }
}

impl WaveView {
    fn begin_press(
        &mut self,
        at: (f32, f32),
        shift: bool,
        command: bool,
        geo: &Geo,
        notices: &mut Vec<WaveNotice>,
    ) {
        let hit = self.hit(at, geo);
        match hit {
            Hit::ScopeSplit => self.drag = Drag::ScopeSize { last_x: at.0 },
            Hit::NameSplit => self.drag = Drag::NameSize { last_x: at.0 },
            Hit::HThumb => {
                let time = self.overview_time(at.0, geo);
                self.drag = Drag::HThumb {
                    offset: time - self.view_start,
                };
            }
            Hit::HEdge { right } => self.drag = Drag::HEdge { right },
            Hit::HTrack => self.page_time(at.0, geo),
            Hit::VThumb => {
                let grab = self
                    .signal_thumb(geo)
                    .map(|(start, _)| at.1 - start)
                    .unwrap_or(0.0);
                self.drag = Drag::VThumb { grab };
            }
            Hit::VTrack => self.page_signals(at.1, geo),
            Hit::ScopeThumb => {
                let grab = self
                    .scope_thumb(geo)
                    .map(|(start, _)| at.1 - start)
                    .unwrap_or(0.0);
                self.drag = Drag::ScopeThumb { grab };
            }
            Hit::ScopeTrack => self.page_scopes(at.1, geo),
            Hit::ScopeSignal(index) => {
                self.pick_signal(index, notices);
                self.drag = Drag::Pressed { at, hit };
            }
            Hit::Name(item) => {
                self.selected = Some(item);
                self.drag = Drag::Pressed { at, hit };
            }
            Hit::Wave { .. } | Hit::Ruler if command => {
                let time = self
                    .time_at(at.0, geo)
                    .unwrap_or_else(|| self.view_center());
                self.drag = Drag::Zoom { origin: time };
                self.preview = Some(Preview::Zoom(time, time));
            }
            Hit::Wave { .. } | Hit::Ruler if shift => {
                let time = self
                    .time_at(at.0, geo)
                    .unwrap_or_else(|| self.view_center());
                let time = self.snap_time(time, geo);
                self.cursor = Some(time);
                self.measure = Some(time);
                self.drag = Drag::Measure { origin: time };
            }
            Hit::ScopePad | Hit::ScopeHeader(_) | Hit::Wave { .. } | Hit::Ruler => {
                self.drag = Drag::Pressed { at, hit };
            }
            Hit::None => self.drag = Drag::Idle,
        }
    }

    fn drag_move(&mut self, at: (f32, f32), geo: &Geo) {
        match self.drag {
            Drag::Pressed { at: origin, hit } => {
                let dx = at.0 - origin.0;
                let dy = at.1 - origin.1;
                if dx.abs() < 4.0 && dy.abs() < 4.0 {
                    return;
                }
                match hit {
                    Hit::Name(item) if dy.abs() >= dx.abs() => {
                        self.drag = Drag::Reorder { item };
                        self.preview = Some(Preview::Reorder { y: at.1 });
                    }
                    Hit::ScopeHeader(_) | Hit::ScopeSignal(_) | Hit::ScopePad
                        if dy.abs() >= dx.abs() =>
                    {
                        self.drag = Drag::ScopeScroll { last_y: at.1 };
                    }
                    Hit::Wave { .. } | Hit::Ruler => {
                        self.drag = Drag::Pan { last_x: at.0 };
                    }
                    _ => {}
                }
            }
            Drag::Pan { last_x } => {
                let dt = self.dt_of_dx(at.0 - last_x, geo);
                self.pan(dt);
                self.drag = Drag::Pan { last_x: at.0 };
            }
            Drag::Measure { origin } => {
                if let Some(time) = self.time_at(at.0, geo) {
                    self.measure = Some(time);
                    self.cursor = Some(origin);
                }
            }
            Drag::Zoom { origin } => {
                if let Some(time) = self.time_at(at.0, geo) {
                    self.preview = Some(Preview::Zoom(origin, time));
                }
            }
            Drag::ScopeSize { last_x } => {
                self.scope_width = (self.scope_width + at.0 - last_x).clamp(SCOPE_MIN, SCOPE_MAX);
                self.drag = Drag::ScopeSize { last_x: at.0 };
            }
            Drag::NameSize { last_x } => {
                self.name_width = (self.name_width + at.0 - last_x).clamp(NAME_MIN, NAME_MAX);
                self.drag = Drag::NameSize { last_x: at.0 };
            }
            Drag::HThumb { offset } => self.move_time_thumb(self.overview_time(at.0, geo), offset),
            Drag::HEdge { right } => self.move_time_edge(self.overview_time(at.0, geo), right),
            Drag::VThumb { grab } => {
                let y = self.scroll_from_thumb(at.1 - grab, geo.body_h, self.content_h());
                self.scroll_y = y;
            }
            Drag::ScopeThumb { grab } => {
                let y = self.scroll_from_thumb(at.1 - grab, geo.body_h, self.scope_content_h());
                self.scope_scroll = y;
            }
            Drag::ScopeScroll { last_y } => {
                self.scope_scroll -= at.1 - last_y;
                self.drag = Drag::ScopeScroll { last_y: at.1 };
            }
            Drag::Reorder { item } => {
                self.drag = Drag::Reorder { item };
                self.preview = Some(Preview::Reorder { y: at.1 });
            }
            Drag::Idle | Drag::Gesture { .. } => {}
        }
    }

    fn finish_drag(&mut self, drag: Drag, at: (f32, f32), double: bool, geo: &Geo) {
        match drag {
            Drag::Pressed { hit, .. } => match hit {
                Hit::ScopeHeader(id) => {
                    if let Some(scope) = self.scopes.get_mut(id) {
                        scope.expanded = !scope.expanded;
                    }
                }
                Hit::Ruler => {
                    if let Some(time) = self.time_at(at.0, geo) {
                        self.place_cursor(time, geo);
                        self.measure = None;
                    }
                    if double {
                        self.zoom_fit();
                    }
                }
                Hit::Wave { item } => {
                    if let Some(item) = item {
                        self.selected = Some(item);
                    }
                    if let Some(time) = self.time_at(at.0, geo) {
                        self.place_cursor(time, geo);
                        self.measure = None;
                    }
                    if double {
                        if let Some(time) = self.cursor {
                            self.zoom_around(0.5, time);
                        }
                    }
                }
                Hit::Name(item) => {
                    self.selected = Some(item);
                    if double {
                        self.cycle_radix_at(item);
                    }
                }
                _ => {}
            },
            Drag::Zoom { origin } => {
                let end = self.time_at(at.0, geo).unwrap_or(origin);
                if (end - origin).abs() >= 1.0 {
                    self.zoom_to_range(origin, end);
                } else {
                    self.zoom_around(0.5, origin);
                }
            }
            Drag::Measure { origin } => {
                let end = self.time_at(at.0, geo).unwrap_or(origin);
                if (end - origin).abs() < 0.5 {
                    self.measure = None;
                } else {
                    self.measure = Some(end);
                    self.cursor = Some(origin);
                }
            }
            Drag::Reorder { item } => {
                let content_y = at.1 - RULER_H + self.scroll_y;
                self.drop_item(item, content_y);
            }
            _ => {}
        }
    }

    fn wheel(&mut self, input: &WaveInput, geo: &Geo) {
        let Some(at) = input.local else {
            return;
        };
        if input.scroll_x.abs() > f32::EPSILON {
            let dt = self.dt_of_dx(-input.scroll_x, geo);
            self.pan(dt);
        }
        if input.scroll.abs() <= f32::EPSILON {
            return;
        }
        let over_scope = geo.scope_w > 0.0 && at.0 < geo.scope_w;
        let over_name = at.0 >= geo.scope_w && at.0 < geo.wave_x;
        let over_vbar = geo.vbar > 0.0 && at.0 >= geo.wave_x + geo.wave_w && at.1 < geo.overview_y;
        let over_time = geo.overview_h > 0.0 && at.1 >= geo.overview_y && at.0 >= geo.wave_x;
        if over_time && !input.command && !input.shift {
            let steps = if input.notches {
                1.0
            } else {
                (input.scroll.abs() / 80.0).clamp(1.0, 4.0)
            };
            let fraction = if input.scroll > 0.0 { -0.1 } else { 0.1 } * f64::from(steps);
            self.pan_fraction(fraction);
            return;
        }
        let vertical = over_scope || over_name || over_vbar || input.command;
        if vertical && !input.shift {
            let dy = if input.notches {
                input.scroll * 48.0
            } else {
                input.scroll
            };
            if over_scope && !input.command {
                self.scope_scroll -= dy;
            } else {
                self.scroll_y -= dy;
            }
            return;
        }
        if input.shift {
            let steps = if input.scroll > 0.0 { -0.15 } else { 0.15 };
            self.pan_fraction(steps);
            return;
        }
        let anchor = self
            .time_at(at.0, geo)
            .unwrap_or_else(|| self.view_center());
        let steps = if input.notches {
            1.0
        } else {
            (input.scroll.abs() / 80.0).clamp(1.0, 4.0)
        };
        let factor = if input.scroll > 0.0 {
            0.8_f64.powf(f64::from(steps))
        } else {
            1.25_f64.powf(f64::from(steps))
        };
        self.zoom_around(factor, anchor);
    }

    fn on_keys(&mut self, input: &WaveInput, notices: &mut Vec<WaveNotice>) {
        for key in &input.keys {
            match key {
                Key::Left => self.step_edge(false, input.shift),
                Key::Right => self.step_edge(true, input.shift),
                Key::Up if input.command => self.move_selected(false),
                Key::Down if input.command => self.move_selected(true),
                Key::Up => {
                    let _ = self.apply(WaveCmd::Select(-1));
                }
                Key::Down => {
                    let _ = self.apply(WaveCmd::Select(1));
                }
                Key::PageUp => self.scroll_y -= self.body_h * 0.9,
                Key::PageDown => self.scroll_y += self.body_h * 0.9,
                Key::Home if input.command => self.scroll_y = 0.0,
                Key::End if input.command => self.scroll_y = self.content_h(),
                Key::Home => self.go_edge(false),
                Key::End => self.go_edge(true),
                Key::Delete => self.hide_selected(),
                Key::Space => self.center_cursor(),
                Key::Escape => {
                    self.selected = None;
                    self.measure = None;
                    self.preview = None;
                }
                Key::Copy => notices.push(WaveNotice::Copy(self.copy_text())),
                _ => {}
            }
        }
        for shortcut in &input.shortcuts {
            let mods = shortcut.mods;
            if mods.alt {
                continue;
            }
            let KeyCode::Char(ch) = shortcut.key else {
                continue;
            };
            if mods.ctrl || mods.cmd {
                if let Some(digit) = ch.to_digit(10) {
                    if let Some(notice) = self.apply(WaveCmd::SetMarker(digit as u8)) {
                        notices.push(notice);
                    }
                }
                continue;
            }
            if mods.shift {
                match ch {
                    'f' => self.zoom_fit(),
                    'h' => self.step_edge(false, true),
                    'l' => self.step_edge(true, true),
                    _ => {}
                }
                continue;
            }
            match ch {
                '+' | '=' => self.zoom_around(0.5, self.anchor()),
                '-' => self.zoom_around(2.0, self.anchor()),
                'f' => {
                    self.ensure_selected_visible();
                    self.center_cursor();
                }
                's' => self.go_edge(false),
                'e' => self.go_edge(true),
                'h' => self.step_edge(false, false),
                'l' => self.step_edge(true, false),
                'j' => self.scroll_y += ROW_H,
                'k' => self.scroll_y -= ROW_H,
                'm' => {
                    if let Some(notice) = self.add_marker() {
                        notices.push(notice);
                    }
                }
                'd' => self.insert_divider(),
                'x' => self.hide_selected(),
                'r' => notices.push(WaveNotice::Reload),
                '0'..='9' => {
                    if let Some(digit) = ch.to_digit(10) {
                        if let Some(notice) = self.apply(WaveCmd::GotoMarker(digit as u8)) {
                            notices.push(notice);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn pointer_icon(&self, input: &WaveInput, geo: &Geo) -> Option<CursorIcon> {
        if !input.hovered && !matches!(self.drag, Drag::Idle) {
            return None;
        }
        match self.drag {
            Drag::Pan { .. } | Drag::HThumb { .. } | Drag::VThumb { .. } | Drag::ScopeThumb { .. } => {
                return Some(CursorIcon::Grabbing);
            }
            Drag::HEdge { .. } => return Some(CursorIcon::ResizeColumn),
            Drag::ScopeSize { .. } | Drag::NameSize { .. } => {
                return Some(CursorIcon::ResizeColumn);
            }
            Drag::Zoom { .. } => return Some(CursorIcon::ZoomIn),
            Drag::Measure { .. } => return Some(CursorIcon::Crosshair),
            _ => {}
        }
        if !input.hovered {
            return None;
        }
        let Some(at) = input.local else {
            return None;
        };
        match self.hit(at, geo) {
            Hit::ScopeSplit | Hit::NameSplit | Hit::HEdge { .. } => Some(CursorIcon::ResizeColumn),
            Hit::HThumb | Hit::VThumb | Hit::ScopeThumb => Some(CursorIcon::Grab),
            Hit::Wave { .. } | Hit::Ruler => Some(CursorIcon::Crosshair),
            _ => None,
        }
    }

    fn apply_gesture(&mut self, origin: (f32, f32), at: (f32, f32), geo: &Geo) {
        let Some(sector) = gesture_sector(origin, at) else {
            return;
        };
        match sector {
            0 | 4 => {
                let start = self
                    .time_at(origin.0, geo)
                    .unwrap_or_else(|| self.view_center());
                let end = self.time_at(at.0, geo).unwrap_or(start);
                if (end - start).abs() >= 1.0 {
                    self.zoom_to_range(start, end);
                } else {
                    self.zoom_around(0.5, start);
                }
            }
            1 => self.go_edge(true),
            3 => self.go_edge(false),
            5 => self.zoom_fit(),
            7 => self.zoom_around(2.0, self.view_center()),
            _ => {}
        }
    }

    fn zoom_around(&mut self, factor: f64, anchor: f64) {
        let (min, max) = self.bounds();
        let full = (max - min).max(1.0);
        let span = self.span();
        let new_span = (span * factor.clamp(0.05, 20.0)).clamp(1.0, full);
        let frac = ((anchor - self.view_start) / span).clamp(0.0, 1.0);
        self.view_start = anchor - frac * new_span;
        self.view_end = self.view_start + new_span;
        self.clamp_view();
    }

    fn zoom_fit(&mut self) {
        let (min, max) = self.bounds();
        self.view_start = min;
        self.view_end = max;
    }

    fn zoom_to_range(&mut self, a: f64, b: f64) {
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        self.view_start = start;
        self.view_end = end.max(start + 1.0);
        self.clamp_view();
    }

    fn pan(&mut self, dt: f64) {
        self.view_start += dt;
        self.view_end += dt;
        self.clamp_view();
    }

    fn pan_fraction(&mut self, fraction: f64) {
        self.pan(self.span() * fraction);
    }

    fn go_edge(&mut self, end: bool) {
        let span = self.span();
        let (min, max) = self.bounds();
        if end {
            self.view_end = max;
            self.view_start = max - span;
        } else {
            self.view_start = min;
            self.view_end = min + span;
        }
        self.clamp_view();
    }

    fn center_on(&mut self, time: f64) {
        let span = self.span();
        self.view_start = time - span * 0.5;
        self.view_end = self.view_start + span;
        self.clamp_view();
    }

    fn center_cursor(&mut self) {
        if let Some(time) = self.cursor {
            self.center_on(time);
        }
    }

    fn overview_time(&self, x: f32, geo: &Geo) -> f64 {
        let (min, max) = self.bounds();
        let frac = ((x - geo.wave_x) / geo.wave_w.max(1.0)).clamp(0.0, 1.0);
        min + f64::from(frac) * (max - min)
    }

    /// Left and right edges of the time-scrollbar thumb, in canvas pixels.
    fn time_thumb(&self, geo: &Geo) -> (f32, f32) {
        let (min, max) = self.bounds();
        let full = (max - min).max(1.0);
        let mut x0 =
            geo.wave_x + ((self.view_start - min) / full).clamp(0.0, 1.0) as f32 * geo.wave_w;
        let mut x1 =
            geo.wave_x + ((self.view_end - min) / full).clamp(0.0, 1.0) as f32 * geo.wave_w;
        let min_w = THUMB_MIN.min(geo.wave_w);
        if x1 - x0 < min_w {
            let mid = (x0 + x1) * 0.5;
            x0 = (mid - min_w * 0.5).clamp(geo.wave_x, geo.wave_x + geo.wave_w - min_w);
            x1 = x0 + min_w;
        }
        (x0, x1)
    }

    fn move_time_thumb(&mut self, pointer_time: f64, offset: f64) {
        let span = self.span();
        self.view_start = pointer_time - offset;
        self.view_end = self.view_start + span;
        self.clamp_view();
    }

    fn move_time_edge(&mut self, pointer_time: f64, right: bool) {
        let (min, max) = self.bounds();
        if right {
            self.view_end = pointer_time.clamp(self.view_start + 1.0, max);
        } else {
            self.view_start = pointer_time.clamp(min, self.view_end - 1.0);
        }
        self.clamp_view();
    }

    fn page_time(&mut self, x: f32, geo: &Geo) {
        let (x0, x1) = self.time_thumb(geo);
        let page = self.span() * 0.9;
        if x < x0 {
            self.pan(-page);
        } else if x > x1 {
            self.pan(page);
        }
    }

    fn signal_thumb(&self, geo: &Geo) -> Option<(f32, f32)> {
        axis_thumb(self.scroll_y, self.content_h(), geo.body_h, RULER_H)
    }

    fn scope_thumb(&self, geo: &Geo) -> Option<(f32, f32)> {
        axis_thumb(
            self.scope_scroll,
            self.scope_content_h(),
            geo.body_h,
            RULER_H,
        )
    }

    fn scroll_from_thumb(&self, thumb_top: f32, view_h: f32, content: f32) -> f32 {
        scroll_from_axis(thumb_top, content, view_h, RULER_H)
    }

    fn page_signals(&mut self, y: f32, geo: &Geo) {
        let Some((start, end)) = self.signal_thumb(geo) else {
            return;
        };
        let page = geo.body_h * 0.9;
        if y < start {
            self.scroll_y -= page;
        } else if y > end {
            self.scroll_y += page;
        }
    }

    fn page_scopes(&mut self, y: f32, geo: &Geo) {
        let Some((start, end)) = self.scope_thumb(geo) else {
            return;
        };
        let page = geo.body_h * 0.9;
        if y < start {
            self.scope_scroll -= page;
        } else if y > end {
            self.scope_scroll += page;
        }
    }

    fn anchor(&self) -> f64 {
        self.cursor.unwrap_or_else(|| self.view_center())
    }

    fn view_center(&self) -> f64 {
        self.view_start + self.span() * 0.5
    }

    fn span(&self) -> f64 {
        (self.view_end - self.view_start).max(1.0)
    }

    fn bounds(&self) -> (f64, f64) {
        let min = self.t_min as f64;
        let max = if self.t_max > self.t_min {
            self.t_max as f64
        } else {
            min + 1.0
        };
        (min, max)
    }

    fn clamp_view(&mut self) {
        let (min, max) = self.bounds();
        let full = (max - min).max(1.0);
        let span = self.span().clamp(1.0, full);
        self.view_start = self.view_start.clamp(min, max - span);
        self.view_end = self.view_start + span;
    }

    fn place_cursor(&mut self, time: f64, geo: &Geo) {
        let (min, max) = self.bounds();
        let time = self.snap_time(time, geo).clamp(min, max);
        self.cursor = Some(time);
    }

    fn snap_time(&self, time: f64, geo: &Geo) -> f64 {
        let Some(index) = self.selected_trace() else {
            return time;
        };
        let window = self.span() / f64::from(geo.wave_w.max(1.0)) * 6.0;
        let changes = &self.traces[index].changes;
        let start = changes.partition_point(|change| (change.time as f64) < time - window);
        let mut best: Option<(f64, f64)> = None;
        for change in changes.iter().skip(start) {
            let stamp = change.time as f64;
            if stamp > time + window {
                break;
            }
            let distance = (stamp - time).abs();
            if best.is_none_or(|(best_d, _)| distance < best_d) {
                best = Some((distance, stamp));
            }
        }
        best.map(|(_, stamp)| stamp).unwrap_or(time)
    }

    fn step_edge(&mut self, next: bool, skip_zero: bool) {
        let Some(index) = self.edge_trace() else {
            return;
        };
        let cursor = self.cursor.unwrap_or(self.view_start);
        let Some(mut time) = neighbor_time(&self.traces[index], cursor, next) else {
            self.cursor = Some(if next {
                self.bounds().1
            } else {
                self.bounds().0
            });
            self.reveal_cursor();
            return;
        };
        if skip_zero {
            let mut guard = 0;
            while guard < 64 && sample_is_zero(self.sample_at(index, time)) {
                guard += 1;
                let Some(further) = neighbor_time(&self.traces[index], time, next) else {
                    break;
                };
                if (further - time).abs() < 0.25 {
                    break;
                }
                time = further;
            }
        }
        self.cursor = Some(time);
        self.reveal_cursor();
        self.ensure_selected_visible();
    }

    fn reveal_cursor(&mut self) {
        let Some(time) = self.cursor else {
            return;
        };
        if time < self.view_start || time > self.view_end {
            self.center_on(time);
        }
    }

    fn add_marker(&mut self) -> Option<WaveNotice> {
        let Some(time) = self.cursor else {
            return Some(WaveNotice::Status(
                "Click the waves to place a cursor first.".into(),
            ));
        };
        let Some(slot) = self.markers.iter().position(|marker| marker.is_none()) else {
            return Some(WaveNotice::Status(
                "All 10 markers are set. Clear them to add another.".into(),
            ));
        };
        self.markers[slot] = Some(time);
        Some(WaveNotice::Status(format!(
            "Marker {slot} at {}",
            self.format_time(time)
        )))
    }

    fn set_marker(&mut self, index: u8) -> Option<WaveNotice> {
        let Some(time) = self.cursor else {
            return Some(WaveNotice::Status(
                "Click the waves to place a cursor first.".into(),
            ));
        };
        let slot = usize::from(index).min(9);
        self.markers[slot] = Some(time);
        Some(WaveNotice::Status(format!(
            "Marker {slot} at {}",
            self.format_time(time)
        )))
    }

    fn goto_marker(&mut self, index: u8) -> Option<WaveNotice> {
        let slot = usize::from(index).min(9);
        let Some(time) = self.markers[slot] else {
            return Some(WaveNotice::Status(format!("Marker {slot} is not set.")));
        };
        self.cursor = Some(time);
        self.center_on(time);
        Some(WaveNotice::Status(format!(
            "Marker {slot} at {}",
            self.format_time(time)
        )))
    }

    fn cycle_radix(&mut self) {
        if let Some(index) = self.selected_trace() {
            let next = self.traces[index].radix.next();
            self.traces[index].radix = next;
        }
    }

    fn cycle_radix_at(&mut self, item: usize) {
        if let Some(Item::Signal(index)) = self.items.get(item).cloned() {
            let next = self.traces[index].radix.next();
            self.traces[index].radix = next;
            self.selected = Some(item);
        }
    }

    fn cycle_height(&mut self) {
        let Some(index) = self.selected_trace() else {
            return;
        };
        let height = match self.traces[index].height {
            1 => 2,
            2 => 4,
            _ => 1,
        };
        self.traces[index].height = height;
    }

    fn move_selected(&mut self, down: bool) {
        let Some(selected) = self.selected else {
            return;
        };
        let visible = self.vis_items();
        let Some(pos) = visible.iter().position(|row| row.item == selected) else {
            return;
        };
        let next = if down {
            pos.saturating_add(1)
        } else {
            pos.saturating_sub(1)
        };
        if next >= visible.len() || next == pos {
            return;
        }
        let target = visible[next].item;
        self.items.swap(selected, target);
        self.selected = Some(target);
    }

    fn drop_item(&mut self, from: usize, content_y: f32) {
        let visible = self.vis_items();
        let Some(target) = visible.iter().min_by(|left, right| {
            let left_d = (left.y + left.h * 0.5 - content_y).abs();
            let right_d = (right.y + right.h * 0.5 - content_y).abs();
            left_d
                .partial_cmp(&right_d)
                .unwrap_or(std::cmp::Ordering::Equal)
        }) else {
            return;
        };
        if target.item == from {
            return;
        }
        let item = self.items.remove(from);
        let mut to = target.item;
        if from < to {
            to -= 1;
        }
        let to = to.min(self.items.len());
        self.items.insert(to, item);
        self.selected = Some(to);
    }

    fn hide_selected(&mut self) {
        let Some(selected) = self.selected else {
            return;
        };
        match self.items.get(selected).cloned() {
            Some(Item::Signal(index)) => self.traces[index].shown = false,
            Some(Item::Divider(_)) => {
                self.items.remove(selected);
                self.selected = None;
            }
            None => {}
        }
    }

    fn insert_divider(&mut self) {
        let at = self
            .selected
            .map(|index| index.saturating_add(1))
            .unwrap_or(self.items.len())
            .min(self.items.len());
        self.items.insert(at, Item::Divider("Divider".into()));
        self.selected = Some(at);
    }

    fn select_step(&mut self, dir: i8) {
        let visible = self.vis_items();
        if visible.is_empty() {
            return;
        }
        let pos = self
            .selected
            .and_then(|item| visible.iter().position(|row| row.item == item));
        let next = match (pos, dir) {
            (None, _) if dir < 0 => visible.len() - 1,
            (None, _) => 0,
            (Some(pos), dir) if dir < 0 => pos.saturating_sub(1),
            (Some(pos), _) => (pos + 1).min(visible.len() - 1),
        };
        self.selected = Some(visible[next].item);
    }

    fn ensure_selected_visible(&mut self) {
        let Some(selected) = self.selected else {
            return;
        };
        let Some(row) = self
            .vis_items()
            .into_iter()
            .find(|row| row.item == selected)
        else {
            return;
        };
        let view = self.body_h.max(1.0);
        if row.y < self.scroll_y {
            self.scroll_y = row.y;
        } else if row.y + row.h > self.scroll_y + view {
            self.scroll_y = row.y + row.h - view;
        }
    }

    fn pick_signal(&mut self, index: usize, notices: &mut Vec<WaveNotice>) {
        if !self.signal_matches(index) {
            self.filter.clear();
            notices.push(WaveNotice::Status(format!(
                "Filter cleared to show {}",
                self.traces[index].local_name
            )));
        }
        self.traces[index].shown = true;
        self.selected = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Signal(signal) if *signal == index));
        self.ensure_selected_visible();
    }

    fn selected_trace(&self) -> Option<usize> {
        match self.items.get(self.selected?)? {
            Item::Signal(index) => Some(*index),
            Item::Divider(_) => None,
        }
    }

    fn edge_trace(&self) -> Option<usize> {
        if let Some(index) = self.selected_trace() {
            return Some(index);
        }
        self.vis_items()
            .iter()
            .find_map(|row| match &self.items[row.item] {
                Item::Signal(index) => Some(*index),
                Item::Divider(_) => None,
            })
    }

    fn copy_text(&self) -> String {
        let time = self
            .cursor
            .map(|time| self.format_time(time))
            .unwrap_or_else(|| "no cursor".into());
        let Some(index) = self.selected_trace() else {
            return time;
        };
        let value = self
            .cursor
            .map(|time| self.value_text(index, time))
            .unwrap_or_else(|| "—".into());
        format!("{} = {value} @ {time}", self.traces[index].full_name)
    }

    fn clamp_scroll(&mut self) {
        let max = (self.content_h() - self.body_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max);
        let scope_max = (self.scope_content_h() - self.body_h).max(0.0);
        self.scope_scroll = self.scope_scroll.clamp(0.0, scope_max);
    }

    fn content_h(&self) -> f32 {
        self.vis_items()
            .last()
            .map(|row| row.y + row.h)
            .unwrap_or(0.0)
    }

    fn scope_content_h(&self) -> f32 {
        self.scope_rows()
            .last()
            .map(|row| row.y + row.h)
            .unwrap_or(0.0)
    }

    fn vis_items(&self) -> Vec<VisRow> {
        let mut y = 0.0;
        let mut rows = Vec::new();
        for (item, row) in self.items.iter().enumerate() {
            if !self.item_visible(row) {
                continue;
            }
            let h = self.item_height(item);
            rows.push(VisRow { y, h, item });
            y += h;
        }
        rows
    }

    fn item_visible(&self, item: &Item) -> bool {
        match item {
            Item::Divider(_) => !self.filtering(),
            Item::Signal(index) => self.traces[*index].shown && self.signal_matches(*index),
        }
    }

    fn item_height(&self, item: usize) -> f32 {
        match &self.items[item] {
            Item::Divider(_) => ROW_H,
            Item::Signal(index) => ROW_H * f32::from(self.traces[*index].height.max(1)),
        }
    }

    fn scope_rows(&self) -> Vec<ScopeRow> {
        let mut rows = Vec::new();
        let mut y = 0.0;
        let filtering = self.filtering();
        for &root in &self.roots {
            self.walk_scope(&mut rows, &mut y, root, filtering, false);
        }
        rows
    }

    fn walk_scope(
        &self,
        rows: &mut Vec<ScopeRow>,
        y: &mut f32,
        id: usize,
        filtering: bool,
        force: bool,
    ) {
        if filtering && !(force || self.scope_has_match(id)) {
            return;
        }
        rows.push(ScopeRow {
            y: *y,
            h: SCOPE_H,
            kind: ScopeHit::Header(id),
        });
        *y += SCOPE_H;
        let open = if filtering {
            true
        } else {
            self.scopes.get(id).is_some_and(|scope| scope.expanded)
        };
        if !open {
            return;
        }
        let child_force = force || (filtering && self.scope_named(id));
        let children = self
            .scopes
            .get(id)
            .map(|scope| scope.children.clone())
            .unwrap_or_default();
        for child in children {
            self.walk_scope(rows, y, child, filtering, child_force);
        }
        let signals = self
            .scopes
            .get(id)
            .map(|scope| scope.signals.clone())
            .unwrap_or_default();
        for signal in signals {
            if !filtering || child_force || self.signal_matches(signal) {
                rows.push(ScopeRow {
                    y: *y,
                    h: SCOPE_H,
                    kind: ScopeHit::Signal(signal),
                });
                *y += SCOPE_H;
            }
        }
    }

    fn scope_has_match(&self, id: usize) -> bool {
        let Some(scope) = self.scopes.get(id) else {
            return false;
        };
        if self.scope_named(id)
            || scope
                .signals
                .iter()
                .any(|signal| self.signal_matches(*signal))
        {
            return true;
        }
        scope
            .children
            .iter()
            .any(|child| self.scope_has_match(*child))
    }

    fn scope_named(&self, id: usize) -> bool {
        let query = self.query();
        if query.is_empty() {
            return false;
        }
        scope_label(&self.scopes[id].name)
            .to_ascii_lowercase()
            .contains(&query)
    }

    fn signal_matches(&self, index: usize) -> bool {
        let query = self.query();
        if query.is_empty() {
            return true;
        }
        let trace = &self.traces[index];
        trace.full_name.to_ascii_lowercase().contains(&query)
            || trace.local_name.to_ascii_lowercase().contains(&query)
    }

    fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    fn query(&self) -> String {
        self.filter.trim().to_ascii_lowercase()
    }

    fn geo(&self, w: f32, h: f32) -> Geo {
        let overview_h = if h < 90.0 { 0.0 } else { OVERVIEW_H };
        let mut scope_w = if self.scopes_open {
            self.scope_width.clamp(SCOPE_MIN, SCOPE_MAX)
        } else {
            0.0
        };
        let mut name_w = self.name_width.clamp(NAME_MIN, NAME_MAX);
        let min_wave = 80.0;
        if scope_w + name_w + min_wave > w {
            let overflow = scope_w + name_w + min_wave - w;
            let scope_cut = overflow.min((scope_w - SCOPE_MIN).max(0.0));
            scope_w -= scope_cut;
            name_w = (name_w - (overflow - scope_cut)).max(72.0);
        }
        if scope_w + name_w > w {
            scope_w = 0.0;
            // The canvas can be 0 wide on the frame a run opens the waveform.
            // `clamp` panics when its lower bound is above its upper bound.
            name_w = clamp_range(w * 0.42, 72.0, w);
        }
        let wave_x = scope_w + name_w;
        let overview_y = (h - overview_h).max(RULER_H);
        let body_h = (overview_y - RULER_H).max(1.0);
        let room = (w - wave_x).max(1.0);
        let vbar = if self.content_h() > body_h + 1.0 && room > BAR_W + 40.0 {
            BAR_W
        } else {
            0.0
        };
        let scope_bar = if scope_w > BAR_W + 36.0 && self.scope_content_h() > body_h + 1.0 {
            BAR_W
        } else {
            0.0
        };
        let wave_w = (room - vbar).max(1.0);
        Geo {
            scope_w,
            name_w,
            wave_x,
            wave_w,
            overview_y,
            overview_h,
            body_h,
            vbar,
            scope_bar,
        }
    }

    fn hit(&self, at: (f32, f32), geo: &Geo) -> Hit {
        let (x, y) = at;
        let in_body = y >= RULER_H && y < geo.overview_y;
        if geo.scope_w > SPLIT && (x - geo.scope_w).abs() <= SPLIT && in_body {
            return Hit::ScopeSplit;
        }
        if (x - geo.wave_x).abs() <= SPLIT && in_body && x > geo.scope_w {
            return Hit::NameSplit;
        }
        if geo.vbar > 0.0
            && x >= geo.wave_x + geo.wave_w
            && y >= RULER_H
            && y < geo.overview_y
        {
            return match self.signal_thumb(geo) {
                Some((start, end)) if y >= start && y <= end => Hit::VThumb,
                Some(_) => Hit::VTrack,
                None => Hit::None,
            };
        }
        if geo.scope_bar > 0.0 && y >= RULER_H && y < geo.overview_y {
            let bar_x = geo.scope_w - SPLIT - geo.scope_bar;
            if x >= bar_x && x < geo.scope_w - SPLIT {
                return match self.scope_thumb(geo) {
                    Some((start, end)) if y >= start && y <= end => Hit::ScopeThumb,
                    Some(_) => Hit::ScopeTrack,
                    None => Hit::None,
                };
            }
        }
        if geo.overview_h > 0.0 && y >= geo.overview_y && x >= geo.wave_x {
            let (x0, x1) = self.time_thumb(geo);
            let wide = x1 - x0 > EDGE_W * 3.0;
            if wide && x >= x0 && x <= x0 + EDGE_W {
                return Hit::HEdge { right: false };
            }
            if wide && x >= x1 - EDGE_W && x <= x1 {
                return Hit::HEdge { right: true };
            }
            if x >= x0 && x <= x1 {
                return Hit::HThumb;
            }
            return Hit::HTrack;
        }
        if y < RULER_H {
            return if x >= geo.wave_x {
                Hit::Ruler
            } else {
                Hit::None
            };
        }
        if y >= geo.overview_y {
            return Hit::None;
        }
        if geo.scope_w > 0.0 && x < geo.scope_w {
            let content_y = y - RULER_H + self.scope_scroll;
            return self
                .scope_rows()
                .into_iter()
                .find(|row| content_y >= row.y && content_y < row.y + row.h)
                .map(|row| match row.kind {
                    ScopeHit::Header(id) => Hit::ScopeHeader(id),
                    ScopeHit::Signal(index) => Hit::ScopeSignal(index),
                })
                .unwrap_or(Hit::ScopePad);
        }
        let content_y = y - RULER_H + self.scroll_y;
        let row = self
            .vis_items()
            .into_iter()
            .find(|row| content_y >= row.y && content_y < row.y + row.h);
        if x < geo.wave_x {
            return row.map(|row| Hit::Name(row.item)).unwrap_or(Hit::None);
        }
        Hit::Wave {
            item: row.map(|row| row.item),
        }
    }

    fn time_at(&self, x: f32, geo: &Geo) -> Option<f64> {
        if x < geo.wave_x {
            return None;
        }
        let frac = ((x - geo.wave_x) / geo.wave_w.max(1.0)).clamp(0.0, 1.0);
        Some(self.view_start + f64::from(frac) * self.span())
    }

    fn dt_of_dx(&self, dx: f32, geo: &Geo) -> f64 {
        -f64::from(dx) / f64::from(geo.wave_w.max(1.0)) * self.span()
    }

    fn x_of(&self, time: f64, geo: &Geo) -> f32 {
        let frac = ((time - self.view_start) / self.span()).clamp(0.0, 1.0);
        geo.wave_x + (frac as f32) * geo.wave_w
    }

    fn format_time(&self, ticks: f64) -> String {
        format_ticks(ticks.round().max(0.0) as u64, &self.scale.label)
    }

    fn parse_time(&self, text: &str) -> Option<f64> {
        let text = text
            .trim()
            .to_ascii_lowercase()
            .replace('μ', "u")
            .replace('µ', "u");
        if text.is_empty() {
            return None;
        }
        let split = text
            .find(|ch: char| ch.is_ascii_alphabetic())
            .unwrap_or(text.len());
        let (number, unit) = text.split_at(split);
        let number = number.trim().parse::<f64>().ok()?;
        if !number.is_finite() {
            return None;
        }
        let unit = unit.trim();
        if unit.is_empty() {
            return Some(number);
        }
        let unit_index = UNITS.iter().position(|name| *name == unit)?;
        let Some(scale_unit) = self.scale.unit else {
            return Some(number);
        };
        let exp = unit_index as i32 - scale_unit as i32;
        let mut ticks = number / (self.scale.factor.max(1) as f64);
        if exp >= 0 {
            ticks *= 1000_f64.powi(exp);
        } else {
            ticks /= 1000_f64.powi(-exp);
        }
        Some(ticks)
    }

    fn value_text(&self, index: usize, time: f64) -> String {
        let trace = &self.traces[index];
        match self.sample_at(index, time) {
            Some(Sample::Bits(bits)) => format_bits(bits, trace.width, trace.radix),
            Some(Sample::Real(value)) => format_real(*value),
            Some(Sample::Text(text)) => text.clone(),
            Some(Sample::Event) => "event".into(),
            None => "—".into(),
        }
    }

    fn sample_at(&self, index: usize, time: f64) -> Option<&Sample> {
        let changes = &self.traces[index].changes;
        if changes.is_empty() {
            return None;
        }
        let pos = changes.partition_point(|change| (change.time as f64) <= time + 0.001);
        changes
            .get(pos.saturating_sub(1))
            .map(|change| &change.sample)
    }
}

/// Load a VCD/FST/GHW with wellen and flatten it into draw-ready traces.
pub fn load_wave(path: &Path) -> Result<WaveView, String> {
    let mut waveform = wellen::simple::read(path)
        .map_err(|err| format!("Surfer/wellen could not read {}: {err}", path.display()))?;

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
    let scale = parse_scale(waveform.hierarchy().timescale());

    let mut traces = Vec::with_capacity(meta.len());
    for (ordinal, (full_name, id, width, is_bit)) in meta.into_iter().enumerate() {
        let Some(signal) = waveform.get_signal(id) else {
            continue;
        };
        let local_name = split_hier(&full_name).1;
        let mut changes = Vec::new();
        let mut real_min = f64::MAX;
        let mut real_max = f64::MIN;
        let mut saw_real = false;
        let mut kind = if is_bit || width <= 1 {
            Kind::Bit
        } else {
            Kind::Word
        };
        for (idx, value) in signal.iter_changes() {
            let time = time_table.get(idx as usize).copied().unwrap_or(t_min);
            let sample = decode_sample(value);
            match &sample {
                Sample::Real(value) => {
                    saw_real = true;
                    real_min = real_min.min(*value);
                    real_max = real_max.max(*value);
                    kind = Kind::Real;
                }
                Sample::Text(_) => kind = Kind::Text,
                Sample::Event => {
                    if !saw_real {
                        kind = Kind::Event;
                    }
                }
                Sample::Bits(_) => {}
            }
            changes.push(Change { time, sample });
        }
        if changes.is_empty() {
            changes.push(Change {
                time: t_min,
                sample: Sample::Bits("x".into()),
            });
        }
        if !real_min.is_finite() || !real_max.is_finite() || real_min == real_max {
            real_min = 0.0;
            real_max = real_min + 1.0;
        }
        traces.push(Trace {
            full_name,
            local_name,
            width: width.max(1),
            kind,
            changes,
            shown: true,
            radix: if width > 1 { Radix::Hex } else { Radix::Bin },
            height: if kind == Kind::Real { 2 } else { 1 },
            color: (ordinal % TRACE_COLORS.len()) as u8,
            real_min,
            real_max,
        });
    }

    Ok(assemble(traces, scale, t_min, t_max))
}

pub fn paint(painter: &mut Painter, view: &WaveView) {
    let (w, h) = painter.size();
    if w < 2.0 || h < 2.0 {
        return;
    }
    let geo = view.geo(w, h);
    let (bg, name_bg, fg, muted, grid, accent, selection) = {
        let theme = painter.theme();
        (
            theme.background,
            theme.muted,
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.accent,
            theme.selection,
        )
    };
    let cursor_color = rgb(0.86, 0.22, 0.20);

    painter.rect(Rect::new(0.0, 0.0, w, h), bg);
    painter.opaque();
    if geo.scope_w > 0.0 {
        painter.rect(Rect::new(0.0, 0.0, geo.scope_w, h), name_bg);
    }
    painter.rect(Rect::new(geo.scope_w, 0.0, geo.name_w, h), name_bg);

    let rows = view.vis_items();
    for (ordinal, row) in rows.iter().enumerate() {
        let y = RULER_H + row.y - view.scroll_y;
        if y + row.h < RULER_H || y > geo.overview_y {
            continue;
        }
        let selected = view.selected == Some(row.item);
        if selected {
            painter.rect(Rect::new(geo.scope_w, y, w - geo.scope_w, row.h), selection);
            painter.rect(Rect::new(geo.scope_w, y, 2.0, row.h), accent);
        } else if ordinal % 2 == 1 {
            painter.rect(
                Rect::new(geo.wave_x, y, geo.wave_w, row.h),
                grid.alpha(0.35),
            );
        }
        match &view.items[row.item] {
            Item::Divider(label) => {
                painter.line(
                    (geo.scope_w + 8.0, y + row.h * 0.5),
                    (w - 8.0, y + row.h * 0.5),
                    1.0,
                    grid,
                );
                painter.text(Font::ui(12.0), (geo.scope_w + 8.0, y + 5.0), label, muted);
            }
            Item::Signal(index) => {
                draw_name(painter, view, *index, geo, y, row.h, fg, muted);
                draw_trace(painter, view, *index, geo, y, row.h);
            }
        }
    }
    if rows.is_empty() {
        let message = if view.filtering() {
            "No signals match this filter."
        } else if view.traces.is_empty() {
            "This dump has no signals."
        } else {
            "All signals are hidden. Choose Show all."
        };
        painter.text(
            Font::ui(13.0),
            (geo.wave_x + 12.0, RULER_H + 12.0),
            message,
            muted,
        );
    }

    if geo.scope_w > 8.0 {
        draw_scopes(painter, view, geo, fg, muted, accent);
    }

    painter.rect(Rect::new(0.0, 0.0, w, RULER_H), name_bg);
    painter.line((0.0, RULER_H - 1.0), (w, RULER_H - 1.0), 1.0, grid);
    if geo.scope_w > 8.0 {
        painter.text(Font::ui(12.0), (8.0, 6.0), "Scope", muted);
    }
    painter.text(Font::ui(12.0), (geo.scope_w + 8.0, 6.0), "Signal", muted);
    for tick in nice_ticks(view.view_start, view.view_end, 8) {
        let x = view.x_of(tick, &geo);
        if x < geo.wave_x || x > geo.wave_x + geo.wave_w {
            continue;
        }
        painter.line((x, RULER_H), (x, geo.overview_y), 1.0, grid.alpha(0.85));
        painter.text(
            Font::mono(11.0),
            (x + 3.0, 6.0),
            view.format_time(tick),
            muted,
        );
    }

    if let (Some(start), Some(end)) = (view.cursor, view.measure) {
        let x0 = view.x_of(start.min(end), &geo);
        let x1 = view.x_of(start.max(end), &geo);
        painter.rect(
            Rect::new(x0, RULER_H, (x1 - x0).max(1.0), geo.body_h),
            accent.alpha(0.14),
        );
    }
    if let Some(Preview::Zoom(a, b)) = view.preview {
        let x0 = view.x_of(a.min(b), &geo);
        let x1 = view.x_of(a.max(b), &geo);
        painter.rect(
            Rect::new(x0, RULER_H, (x1 - x0).max(1.0), geo.body_h),
            accent.alpha(0.18),
        );
    }
    for (index, marker) in view.markers.iter().enumerate() {
        let Some(time) = marker else {
            continue;
        };
        if *time < view.view_start || *time > view.view_end {
            continue;
        }
        let x = view.x_of(*time, &geo);
        let color = MARKER_COLORS[index % MARKER_COLORS.len()];
        painter.line((x, RULER_H), (x, geo.overview_y), 1.0, color);
        painter.rounded(Rect::new(x - 6.0, 4.0, 12.0, 14.0), 4.0, color);
        painter.text(Font::mono(10.0), (x - 3.0, 5.0), index.to_string(), bg);
    }
    if let Some(cursor) = view.cursor {
        if cursor >= view.view_start && cursor <= view.view_end {
            let x = view.x_of(cursor, &geo);
            painter.line((x, RULER_H), (x, geo.overview_y), 1.5, cursor_color);
            let label = view.format_time(cursor);
            let width = painter.measure(Font::mono(11.0), &label);
            let mut label_x = x + 4.0;
            if label_x + width > geo.wave_x + geo.wave_w {
                label_x = x - width - 4.0;
            }
            painter.text(Font::mono(11.0), (label_x, 6.0), label, cursor_color);
        }
    }

    if geo.scope_w > 0.0 {
        painter.line((geo.scope_w, 0.0), (geo.scope_w, h), 1.0, grid);
    }
    painter.line((geo.wave_x, 0.0), (geo.wave_x, h), 1.0, grid);

    if geo.overview_h > 0.0 {
        draw_overview(painter, view, &geo, bg, muted, grid, accent, cursor_color);
    }
    if geo.vbar > 0.0 {
        draw_vbar(painter, view, &geo, fg, muted);
    }
    if geo.scope_bar > 0.0 {
        draw_scope_bar(painter, view, &geo, fg, muted);
    }
    if let Some(Preview::Reorder { y }) = view.preview {
        let y = y.clamp(RULER_H, geo.overview_y);
        painter.line((geo.scope_w, y), (w, y), 2.0, accent);
    }
    if let Some(Preview::Gesture { origin, at }) = view.preview {
        draw_gesture(painter, origin, at, fg, muted, accent);
    }
    if let Some(at) = view.hover {
        draw_hover(painter, view, &geo, at, fg, bg, grid);
    }
}

fn draw_scopes(
    painter: &mut Painter,
    view: &WaveView,
    geo: Geo,
    fg: Color,
    muted: Color,
    accent: Color,
) {
    let font = Font::ui(12.0);
    for row in view.scope_rows() {
        let y = RULER_H + row.y - view.scope_scroll;
        if y + row.h < RULER_H || y > geo.overview_y {
            continue;
        }
        match row.kind {
            ScopeHit::Header(id) => {
                let Some(scope) = view.scopes.get(id) else {
                    continue;
                };
                let icon = if scope.expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                let x = 6.0 + f32::from(scope.depth) * 12.0;
                painter.icon(icon, Rect::new(x, y + 4.0, 14.0, 14.0), muted);
                painter.text(font, (x + 16.0, y + 3.0), scope_label(&scope.name), fg);
            }
            ScopeHit::Signal(index) => {
                let Some(trace) = view.traces.get(index) else {
                    continue;
                };
                let depth = view
                    .scopes
                    .iter()
                    .find(|scope| scope.signals.contains(&index))
                    .map(|scope| scope.depth.saturating_add(1))
                    .unwrap_or(0);
                let x = 22.0 + f32::from(depth) * 12.0;
                let color = if trace.shown { fg } else { muted };
                let name = ellipsize(
                    painter,
                    font,
                    &trace.local_name,
                    (geo.scope_w - x - 8.0).max(8.0),
                );
                painter.text(font, (x, y + 3.0), name, color);
                if view.selected_trace() == Some(index) {
                    painter.rect(Rect::new(2.0, y + 3.0, 3.0, row.h - 6.0), accent);
                }
            }
        }
    }
}

fn draw_name(
    painter: &mut Painter,
    view: &WaveView,
    index: usize,
    geo: Geo,
    y: f32,
    h: f32,
    fg: Color,
    muted: Color,
) {
    let trace = &view.traces[index];
    let font = Font::ui(12.0);
    let value_w = if geo.name_w < 150.0 { 0.0 } else { VALUE_W };
    let label = if trace.width > 1 && !trace.local_name.contains('[') {
        format!("{} [{}:0]", trace.local_name, trace.width - 1)
    } else {
        trace.local_name.clone()
    };
    let max_w = (geo.name_w - value_w - 16.0).max(8.0);
    let label = ellipsize(painter, font, &label, max_w);
    painter.text(font, (geo.scope_w + 10.0, y + (h - 16.0) * 0.5), label, fg);
    if value_w > 0.0 {
        let time = view.cursor.unwrap_or(view.view_start);
        let value = view.value_text(index, time);
        let mono = Font::mono(11.0);
        let shown = ellipsize(painter, mono, &value, value_w - 8.0);
        let width = painter.measure(mono, &shown);
        painter.text(
            mono,
            (geo.wave_x - width - 8.0, y + (h - 14.0) * 0.5),
            shown,
            muted,
        );
    }
}

fn draw_trace(painter: &mut Painter, view: &WaveView, index: usize, geo: Geo, y: f32, h: f32) {
    let trace = &view.traces[index];
    let color = TRACE_COLORS[usize::from(trace.color) % TRACE_COLORS.len()];
    let t0 = view.view_start;
    let t1 = view.view_end;
    let start = trace
        .changes
        .partition_point(|change| (change.time as f64) < t0)
        .saturating_sub(1);
    let end = trace
        .changes
        .partition_point(|change| (change.time as f64) <= t1)
        .max(start);
    let count = end.saturating_sub(start);
    let dense = count > (geo.wave_w as usize).saturating_mul(2).max(8);
    let top = y + 4.0;
    let bot = y + h - 6.0;
    if dense {
        draw_dense(painter, view, trace, geo, start, color, top, bot);
        return;
    }
    match trace.kind {
        Kind::Real => draw_real(painter, view, trace, geo, start, color, top, bot),
        Kind::Event => draw_events(painter, view, trace, geo, start, color, top, bot),
        Kind::Bit => draw_bits(painter, view, trace, geo, start, color, top, bot),
        Kind::Word | Kind::Text => draw_words(painter, view, trace, geo, y, start, color, top, bot),
    }
}

fn draw_bits(
    painter: &mut Painter,
    view: &WaveView,
    trace: &Trace,
    geo: Geo,
    start: usize,
    color: Color,
    top: f32,
    bot: f32,
) {
    let mid = (top + bot) * 0.5;
    let t1 = view.view_end;
    let right = geo.wave_x + geo.wave_w;
    for index in start..trace.changes.len() {
        let change = &trace.changes[index];
        let next = trace
            .changes
            .get(index + 1)
            .map(|item| item.time as f64)
            .unwrap_or(view.bounds().1);
        if next <= view.view_start {
            continue;
        }
        if change.time as f64 >= t1 {
            break;
        }
        let x0 = view
            .x_of((change.time as f64).max(view.view_start), &geo)
            .max(geo.wave_x);
        let x1 = view.x_of(next.min(t1), &geo).min(right);
        if x1 - x0 < 0.4 {
            continue;
        }
        let (yy, paint, dashed) = match bit_level(sample_bits(&change.sample)) {
            Level::High => (top, color, false),
            Level::Low => (bot, color, false),
            Level::Z => (mid, rgb(0.45, 0.50, 0.58), true),
            Level::Unknown => (mid, rgb(0.84, 0.42, 0.12), true),
        };
        if dashed {
            dashed_line(painter, x0, x1, yy, paint);
        } else {
            painter.line((x0, yy), (x1, yy), 1.6, paint);
        }
        if index > start {
            let prev = bit_level(sample_bits(&trace.changes[index - 1].sample));
            let prev_y = match prev {
                Level::High => top,
                Level::Low => bot,
                _ => mid,
            };
            if (prev_y - yy).abs() > 0.5 {
                painter.line((x0, prev_y), (x0, yy), 1.6, paint);
            }
        }
    }
}

fn draw_words(
    painter: &mut Painter,
    view: &WaveView,
    trace: &Trace,
    geo: Geo,
    y: f32,
    start: usize,
    color: Color,
    top: f32,
    bot: f32,
) {
    let mid = (top + bot) * 0.5;
    let right = geo.wave_x + geo.wave_w;
    let t1 = view.view_end;
    for index in start..trace.changes.len() {
        let change = &trace.changes[index];
        let next = trace
            .changes
            .get(index + 1)
            .map(|item| item.time as f64)
            .unwrap_or(view.bounds().1);
        if next <= view.view_start {
            continue;
        }
        if change.time as f64 >= t1 {
            break;
        }
        let x0 = view
            .x_of((change.time as f64).max(view.view_start), &geo)
            .max(geo.wave_x);
        let x1 = view.x_of(next.min(t1), &geo).min(right);
        let width = x1 - x0;
        if width < 0.6 {
            continue;
        }
        let label = match &change.sample {
            Sample::Bits(bits) => format_bits(bits, trace.width, trace.radix),
            Sample::Text(text) => text.clone(),
            Sample::Real(value) => format_real(*value),
            Sample::Event => "event".into(),
        };
        let notch = 6.0_f32.min(width * 0.5);
        if width < 8.0 {
            painter.line((x0, top), (x1, bot), 1.2, color);
            painter.line((x0, bot), (x1, top), 1.2, color);
        } else {
            painter.rect(
                Rect::new(
                    x0 + notch,
                    top,
                    (width - notch * 2.0).max(1.0),
                    (bot - top).max(1.0),
                ),
                color.alpha(0.16),
            );
            painter.line((x0, mid), (x0 + notch, top), 1.4, color);
            painter.line((x0, mid), (x0 + notch, bot), 1.4, color);
            painter.line((x0 + notch, top), (x1 - notch, top), 1.4, color);
            painter.line((x0 + notch, bot), (x1 - notch, bot), 1.4, color);
            painter.line((x1 - notch, top), (x1, mid), 1.4, color);
            painter.line((x1 - notch, bot), (x1, mid), 1.4, color);
        }
        if width > 36.0 {
            let font = Font::mono(11.0);
            let shown = ellipsize(painter, font, &label, width - 16.0);
            painter.text(font, (x0 + 8.0, y + 6.0), shown, color);
        }
    }
}

fn draw_real(
    painter: &mut Painter,
    view: &WaveView,
    trace: &Trace,
    geo: Geo,
    start: usize,
    color: Color,
    top: f32,
    bot: f32,
) {
    let mut previous: Option<(f32, f32)> = None;
    for change in trace.changes.iter().skip(start) {
        if change.time as f64 > view.view_end && previous.is_some() {
            break;
        }
        let Sample::Real(value) = change.sample else {
            continue;
        };
        let x = view
            .x_of(change.time as f64, &geo)
            .clamp(geo.wave_x, geo.wave_x + geo.wave_w);
        let y = real_y(value, trace.real_min, trace.real_max, top, bot);
        if let Some((px, py)) = previous {
            painter.line((px, py), (x, y), 1.5, color);
        }
        previous = Some((x, y));
    }
}

fn draw_events(
    painter: &mut Painter,
    view: &WaveView,
    trace: &Trace,
    geo: Geo,
    start: usize,
    color: Color,
    top: f32,
    bot: f32,
) {
    for change in trace.changes.iter().skip(start) {
        let time = change.time as f64;
        if time > view.view_end {
            break;
        }
        if time < view.view_start {
            continue;
        }
        let x = view.x_of(time, &geo);
        painter.line((x, bot), (x, top), 1.6, color);
        painter.line((x, top), (x + 5.0, top + 5.0), 1.4, color);
    }
}

fn draw_dense(
    painter: &mut Painter,
    view: &WaveView,
    trace: &Trace,
    geo: Geo,
    start: usize,
    color: Color,
    top: f32,
    bot: f32,
) {
    let columns = geo.wave_w.ceil().max(1.0) as usize;
    let wave_x = geo.wave_x;
    let wave_w = geo.wave_w;
    let origin = view.view_start;
    let span = view.span();
    let end_bound = view.bounds().1;
    let column = |time: f64| -> usize {
        let x = wave_x + (((time - origin) / span).clamp(0.0, 1.0) as f32) * wave_w;
        ((x - wave_x).round() as isize).clamp(0, columns as isize - 1) as usize
    };
    if trace.kind == Kind::Real {
        let mut cols = vec![(f32::MAX, f32::MIN); columns];
        for change in trace.changes.iter().skip(start) {
            let time = change.time as f64;
            if time > view.view_end {
                break;
            }
            let Sample::Real(value) = change.sample else {
                continue;
            };
            let y = real_y(value, trace.real_min, trace.real_max, top, bot);
            let slot = &mut cols[column(time)];
            slot.0 = slot.0.min(y);
            slot.1 = slot.1.max(y);
        }
        for (index, (low, high)) in cols.into_iter().enumerate() {
            if low > high {
                continue;
            }
            painter.line(
                (wave_x + index as f32, low),
                (wave_x + index as f32, high.max(low + 1.0)),
                1.4,
                color,
            );
        }
        return;
    }
    let mut band = vec![0_u8; columns];
    for index in start..trace.changes.len() {
        let change = &trace.changes[index];
        let next = trace
            .changes
            .get(index + 1)
            .map(|item| item.time as f64)
            .unwrap_or(end_bound);
        if next < view.view_start {
            continue;
        }
        if change.time as f64 > view.view_end {
            break;
        }
        let flag = match (&trace.kind, &change.sample) {
            (Kind::Bit, Sample::Bits(bits)) => match bit_level(bits) {
                Level::High => 1,
                Level::Low => 2,
                Level::Z => 4,
                Level::Unknown => 8,
            },
            (_, Sample::Bits(bits)) => match bit_level(bits) {
                Level::Z => 4,
                Level::Unknown
                    if bits
                        .bytes()
                        .all(|byte| matches!(byte, b'x' | b'X' | b'z' | b'Z')) =>
                {
                    if bits.to_ascii_lowercase().contains('z') {
                        4
                    } else {
                        8
                    }
                }
                _ => 1 | 2,
            },
            _ => 1 | 2,
        };
        let from = column((change.time as f64).max(view.view_start));
        let to = column(next.min(view.view_end));
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        for slot in from..=to {
            band[slot] |= flag;
        }
    }
    for (index, flags) in band.into_iter().enumerate() {
        if flags == 0 {
            continue;
        }
        let x = wave_x + index as f32;
        if flags & 1 != 0 && flags & 2 != 0 {
            painter.line((x, top), (x, bot), 1.3, color);
        } else if flags & 1 != 0 {
            painter.line((x, top), (x + 1.0, top), 1.6, color);
        } else if flags & 2 != 0 {
            painter.line((x, bot), (x + 1.0, bot), 1.6, color);
        } else if flags & 8 != 0 {
            painter.line(
                (x, (top + bot) * 0.5),
                (x + 1.0, (top + bot) * 0.5),
                1.4,
                rgb(0.84, 0.42, 0.12),
            );
        } else {
            painter.line(
                (x, (top + bot) * 0.5),
                (x + 1.0, (top + bot) * 0.5),
                1.2,
                rgb(0.45, 0.50, 0.58),
            );
        }
    }
}

fn draw_overview(
    painter: &mut Painter,
    view: &WaveView,
    geo: &Geo,
    bg: Color,
    muted: Color,
    grid: Color,
    accent: Color,
    cursor: Color,
) {
    let y = geo.overview_y;
    let full_w = geo.wave_x + geo.wave_w + geo.vbar;
    painter.rect(Rect::new(0.0, y, full_w, geo.overview_h), bg);
    painter.line((0.0, y), (full_w, y), 1.0, grid);
    painter.text(
        Font::ui(11.0),
        (geo.scope_w + 8.0, y + 6.0),
        "Overview",
        muted,
    );
    let track_y = y + 4.0;
    let track_h = (geo.overview_h - 8.0).max(4.0);
    painter.rounded(
        Rect::new(geo.wave_x, track_y, geo.wave_w, track_h),
        4.0,
        muted.alpha(0.18),
    );
    let (x0, x1) = view.time_thumb(geo);
    let dragging = matches!(view.drag, Drag::HThumb { .. } | Drag::HEdge { .. });
    let thumb = if dragging { accent.alpha(0.9) } else { accent.alpha(0.62) };
    painter.rounded(Rect::new(x0, track_y, (x1 - x0).max(4.0), track_h), 4.0, thumb);
    if x1 - x0 > EDGE_W * 3.0 {
        let mid = y + geo.overview_h * 0.5;
        painter.line((x0 + 4.0, mid - 4.0), (x0 + 4.0, mid + 4.0), 2.0, bg);
        painter.line((x1 - 4.0, mid - 4.0), (x1 - 4.0, mid + 4.0), 2.0, bg);
    }
    let (min, max) = view.bounds();
    let full = (max - min).max(1.0);
    if let Some(time) = view.cursor {
        let x = geo.wave_x + ((time - min) / full).clamp(0.0, 1.0) as f32 * geo.wave_w;
        painter.line((x, y + 3.0), (x, y + geo.overview_h - 3.0), 1.5, cursor);
    }
}

fn draw_vbar(painter: &mut Painter, view: &WaveView, geo: &Geo, fg: Color, muted: Color) {
    let Some((start, end)) = view.signal_thumb(geo) else {
        return;
    };
    draw_vertical_bar(
        painter,
        geo.wave_x + geo.wave_w,
        RULER_H,
        geo.vbar,
        geo.body_h,
        start,
        end,
        matches!(view.drag, Drag::VThumb { .. }),
        fg,
        muted,
    );
}

fn draw_scope_bar(painter: &mut Painter, view: &WaveView, geo: &Geo, fg: Color, muted: Color) {
    let Some((start, end)) = view.scope_thumb(geo) else {
        return;
    };
    draw_vertical_bar(
        painter,
        geo.scope_w - SPLIT - geo.scope_bar,
        RULER_H,
        geo.scope_bar,
        geo.body_h,
        start,
        end,
        matches!(view.drag, Drag::ScopeThumb { .. }),
        fg,
        muted,
    );
}

fn draw_vertical_bar(
    painter: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    thumb_start: f32,
    thumb_end: f32,
    dragging: bool,
    fg: Color,
    muted: Color,
) {
    painter.rounded(Rect::new(x + 1.0, y + 2.0, (w - 2.0).max(2.0), (h - 4.0).max(2.0)), 4.0, muted.alpha(0.22));
    let thumb = if dragging { fg.alpha(0.72) } else { fg.alpha(0.42) };
    painter.rounded(
        Rect::new(
            x + 1.0,
            thumb_start,
            (w - 2.0).max(2.0),
            (thumb_end - thumb_start).max(4.0),
        ),
        4.0,
        thumb,
    );
}

fn draw_gesture(
    painter: &mut Painter,
    origin: (f32, f32),
    at: (f32, f32),
    fg: Color,
    muted: Color,
    accent: Color,
) {
    let active = gesture_sector(origin, at);
    let labels = [
        (1.0, 0.0, "Zoom"),
        (0.7, 0.7, "End"),
        (0.0, 1.0, "Cancel"),
        (-0.7, 0.7, "Start"),
        (-1.0, 0.0, "Zoom"),
        (-0.7, -0.7, "Fit"),
        (0.0, -1.0, "Cancel"),
        (0.7, -0.7, "Out"),
    ];
    painter.circle(origin, 18.0, 1.0, muted.alpha(0.7));
    let font = Font::ui(11.0);
    for (index, (dx, dy, label)) in labels.iter().enumerate() {
        let color = if active == Some(index as u8) {
            accent
        } else {
            fg
        };
        let x = origin.0 + dx * 58.0 - painter.measure(font, label) * 0.5;
        let y = origin.1 + dy * 46.0 - 6.0;
        painter.text(font, (x, y), *label, color);
    }
    painter.line(origin, at, 1.4, accent);
}

fn draw_hover(
    painter: &mut Painter,
    view: &WaveView,
    geo: &Geo,
    at: (f32, f32),
    fg: Color,
    bg: Color,
    grid: Color,
) {
    if matches!(view.drag, Drag::Gesture { .. }) || at.1 < RULER_H || at.1 > geo.overview_y {
        return;
    }
    let content_y = at.1 - RULER_H + view.scroll_y;
    let Some(row) = view
        .vis_items()
        .into_iter()
        .find(|row| content_y >= row.y && content_y < row.y + row.h)
    else {
        return;
    };
    let Item::Signal(index) = &view.items[row.item] else {
        return;
    };
    let time = if at.0 >= geo.wave_x {
        view.time_at(at.0, geo).unwrap_or(view.view_start)
    } else {
        view.cursor.unwrap_or(view.view_start)
    };
    let trace = &view.traces[*index];
    let text = format!(
        "{} = {} @ {}",
        trace.full_name,
        view.value_text(*index, time),
        view.format_time(time)
    );
    let font = Font::ui(12.0);
    let width = painter
        .measure(font, &text)
        .min(geo.wave_w + geo.name_w - 16.0);
    let mut x = at.0 + 12.0;
    let mut y = at.1 + 16.0;
    if x + width + 12.0 > geo.wave_x + geo.wave_w {
        x = (geo.wave_x + geo.wave_w - width - 16.0).max(4.0);
    }
    if y + 24.0 > geo.overview_y {
        y = at.1 - 28.0;
    }
    painter.rounded(Rect::new(x, y, width + 12.0, 22.0), 4.0, bg);
    painter.line((x, y), (x + width + 12.0, y), 1.0, grid);
    let shown = ellipsize(painter, font, &text, width);
    painter.text(font, (x + 6.0, y + 4.0), shown, fg);
}

fn ellipsize(painter: &Painter, font: Font, text: &str, max_w: f32) -> String {
    if max_w <= 8.0 {
        return String::new();
    }
    if painter.measure(font, text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut count = chars.len();
    while count > 1 {
        count -= 1;
        let mut shown: String = chars.iter().take(count).collect();
        shown.push('…');
        if painter.measure(font, &shown) <= max_w {
            return shown;
        }
    }
    "…".into()
}

fn dashed_line(painter: &mut Painter, x0: f32, x1: f32, y: f32, color: Color) {
    let mut x = x0;
    while x < x1 {
        let end = (x + 4.0).min(x1);
        painter.line((x, y), (end, y), 1.5, color);
        x += 7.0;
    }
}

fn real_y(value: f64, min: f64, max: f64, top: f32, bot: f32) -> f32 {
    let span = (max - min).abs().max(1e-12);
    let frac = ((value - min) / span).clamp(0.0, 1.0) as f32;
    bot - frac * (bot - top)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    High,
    Low,
    Unknown,
    Z,
}

fn bit_level(bits: &str) -> Level {
    match bits.chars().next() {
        Some('1' | 'h' | 'H') => Level::High,
        Some('0' | 'l' | 'L') => Level::Low,
        Some('z' | 'Z') => Level::Z,
        _ => Level::Unknown,
    }
}

fn sample_bits(sample: &Sample) -> &str {
    match sample {
        Sample::Bits(bits) => bits,
        _ => "x",
    }
}

fn sample_is_zero(sample: Option<&Sample>) -> bool {
    match sample {
        Some(Sample::Bits(bits)) => !bits.is_empty() && bits.bytes().all(|byte| byte == b'0'),
        Some(Sample::Real(value)) => *value == 0.0,
        _ => false,
    }
}

fn neighbor_time(trace: &Trace, cursor: f64, next: bool) -> Option<f64> {
    if next {
        return trace
            .changes
            .iter()
            .find(|change| change.time as f64 > cursor + 0.25)
            .map(|change| change.time as f64);
    }
    let on_edge = trace
        .changes
        .iter()
        .any(|change| (change.time as f64 - cursor).abs() <= 0.25);
    if on_edge {
        trace
            .changes
            .iter()
            .rev()
            .find(|change| (change.time as f64) < cursor - 0.25)
            .map(|change| change.time as f64)
    } else {
        trace
            .changes
            .iter()
            .rev()
            .find(|change| change.time as f64 <= cursor + 0.25)
            .map(|change| change.time as f64)
    }
}

fn gesture_sector(origin: (f32, f32), at: (f32, f32)) -> Option<u8> {
    let dx = at.0 - origin.0;
    let dy = at.1 - origin.1;
    if dx.hypot(dy) < 18.0 {
        return None;
    }
    let degrees = dy.atan2(dx).to_degrees();
    let sector = ((degrees + 360.0 + 22.5) / 45.0).floor() as i32 % 8;
    Some(sector as u8)
}

fn format_bits(bits: &str, width: u32, radix: Radix) -> String {
    if bits.is_empty() {
        return "x".into();
    }
    let lower = bits.to_ascii_lowercase();
    if lower.bytes().any(|byte| !matches!(byte, b'0' | b'1')) {
        if lower.bytes().all(|byte| byte == b'x') {
            return "x".into();
        }
        if lower.bytes().all(|byte| byte == b'z') {
            return "z".into();
        }
        return lower;
    }
    if width <= 1 || bits.len() <= 1 {
        return lower;
    }
    match radix {
        Radix::Bin => lower,
        Radix::Hex => format!("0x{}", grouped(&lower, 4, 16)),
        Radix::Oct => format!("0o{}", grouped(&lower, 3, 8)),
        Radix::Unsigned => bits_to_uint(&lower)
            .map(|value| value.to_string())
            .unwrap_or_else(|| format!("0x{}", grouped(&lower, 4, 16))),
        Radix::Signed => format_signed(&lower),
        Radix::Ascii => format_ascii(&lower),
    }
}

fn grouped(bits: &str, group: usize, base: u32) -> String {
    let pad = (group - bits.len() % group) % group;
    let mut padded = "0".repeat(pad);
    padded.push_str(bits);
    let mut out = String::new();
    for chunk in padded.as_bytes().chunks(group) {
        let value = chunk
            .iter()
            .fold(0_u32, |acc, byte| (acc << 1) | u32::from(*byte == b'1'));
        out.push(char::from_digit(value, base).unwrap_or('?'));
    }
    out
}

fn bits_to_uint(bits: &str) -> Option<u128> {
    if bits.len() > 128 {
        return None;
    }
    let mut value = 0_u128;
    for byte in bits.bytes() {
        value = (value << 1) | u128::from(byte == b'1');
    }
    Some(value)
}

fn format_signed(bits: &str) -> String {
    if bits.len() > 128 {
        return format!("0x{}", grouped(bits, 4, 16));
    }
    let Some(value) = bits_to_uint(bits) else {
        return bits.to_string();
    };
    if bits.starts_with('1') && bits.len() > 1 {
        let magnitude = if bits.len() == 128 {
            value.wrapping_neg()
        } else {
            (1_u128 << bits.len()) - value
        };
        format!("-{magnitude}")
    } else {
        value.to_string()
    }
}

fn format_ascii(bits: &str) -> String {
    if !bits.len().is_multiple_of(8) {
        return format!("0x{}", grouped(bits, 4, 16));
    }
    let mut text = String::from("\"");
    for chunk in bits.as_bytes().chunks(8) {
        let value = chunk
            .iter()
            .fold(0_u8, |acc, byte| (acc << 1) | u8::from(*byte == b'1'));
        if (0x20..0x7f).contains(&value) {
            text.push(char::from(value));
        } else {
            return format!("0x{}", grouped(bits, 4, 16));
        }
    }
    text.push('"');
    text
}

fn format_real(value: f64) -> String {
    if value.is_finite() {
        let plain = format!("{value:.6}");
        plain
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        value.to_string()
    }
}

fn format_ticks(ticks: u64, timescale: &str) -> String {
    let Some((factor, unit)) = split_timescale(timescale) else {
        return ticks.to_string();
    };
    let Some(mut idx) = UNITS.iter().position(|name| *name == unit) else {
        return format!("{ticks}{timescale}");
    };
    let mut value = u128::from(ticks).saturating_mul(u128::from(factor.max(1)));
    while value >= 1000 && value.is_multiple_of(1000) && idx + 1 < UNITS.len() {
        value /= 1000;
        idx += 1;
    }
    format!("{value}{}", UNITS[idx])
}

fn split_timescale(timescale: &str) -> Option<(u64, &'static str)> {
    let text = timescale.trim();
    let unit = UNITS.into_iter().find(|unit| text.ends_with(unit))?;
    let factor = text[..text.len() - unit.len()].trim().parse().ok()?;
    Some((factor, unit))
}

fn parse_scale(ts: Option<wellen::Timescale>) -> Scale {
    let Some(ts) = ts else {
        return Scale {
            label: "ticks".into(),
            factor: 1,
            unit: None,
        };
    };
    let unit = match ts.unit {
        wellen::TimescaleUnit::ZeptoSeconds => Some(0),
        wellen::TimescaleUnit::AttoSeconds => Some(1),
        wellen::TimescaleUnit::FemtoSeconds => Some(2),
        wellen::TimescaleUnit::PicoSeconds => Some(3),
        wellen::TimescaleUnit::NanoSeconds => Some(4),
        wellen::TimescaleUnit::MicroSeconds => Some(5),
        wellen::TimescaleUnit::MilliSeconds => Some(6),
        wellen::TimescaleUnit::Seconds => Some(7),
        wellen::TimescaleUnit::Unknown => None,
    };
    let factor = u64::from(ts.factor.max(1));
    let label = match unit {
        Some(index) => format!("{factor}{}", UNITS[index]),
        None => "ticks".into(),
    };
    Scale {
        label,
        factor,
        unit,
    }
}

fn decode_sample(value: wellen::SignalValueRef<'_>) -> Sample {
    match value {
        wellen::SignalValueRef::BitVec(bits) => Sample::Bits(bits.bit_string()),
        wellen::SignalValueRef::Real(value) => Sample::Real(value),
        wellen::SignalValueRef::String(value) => Sample::Text(value.to_string()),
        wellen::SignalValueRef::Event => Sample::Event,
    }
}

fn split_hier(full: &str) -> (Vec<String>, String) {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    for (index, ch) in full.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '.' if depth == 0 => {
                if index > start {
                    parts.push(full[start..index].to_string());
                }
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    let local = if start < full.len() {
        full[start..].to_string()
    } else {
        full.to_string()
    };
    if local.is_empty() {
        (Vec::new(), full.to_string())
    } else {
        (parts, local)
    }
}

fn scope_label(name: &str) -> &str {
    if name.is_empty() {
        "top"
    } else {
        name
    }
}

struct ScopeTree {
    nodes: Vec<Scope>,
    roots: Vec<usize>,
}

impl ScopeTree {
    fn insert(&mut self, parts: &[String], signal: usize) {
        if parts.is_empty() {
            let id = self.ensure(None, "");
            self.nodes[id].signals.push(signal);
            return;
        }
        let mut parent = None;
        for part in parts {
            parent = Some(self.ensure(parent, part));
        }
        if let Some(id) = parent {
            self.nodes[id].signals.push(signal);
        }
    }

    fn ensure(&mut self, parent: Option<usize>, name: &str) -> usize {
        let siblings = match parent {
            Some(id) => self.nodes[id].children.clone(),
            None => self.roots.clone(),
        };
        if let Some(id) = siblings.into_iter().find(|id| self.nodes[*id].name == name) {
            return id;
        }
        let depth = parent
            .map(|id| self.nodes[id].depth.saturating_add(1))
            .unwrap_or(0);
        let id = self.nodes.len();
        self.nodes.push(Scope {
            name: name.to_string(),
            depth,
            expanded: depth < 2,
            children: Vec::new(),
            signals: Vec::new(),
        });
        match parent {
            Some(parent) => self.nodes[parent].children.push(id),
            None => self.roots.push(id),
        }
        id
    }
}

fn assemble(traces: Vec<Trace>, scale: Scale, t_min: u64, t_max: u64) -> WaveView {
    let mut tree = ScopeTree {
        nodes: Vec::new(),
        roots: Vec::new(),
    };
    for (index, trace) in traces.iter().enumerate() {
        let (parts, _) = split_hier(&trace.full_name);
        tree.insert(&parts, index);
    }
    let items = (0..traces.len()).map(Item::Signal).collect();
    let view_end = if t_max > t_min {
        t_max as f64
    } else {
        t_min as f64 + 1.0
    };
    WaveView {
        scale,
        t_min,
        t_max,
        traces,
        items,
        scopes: tree.nodes,
        roots: tree.roots,
        view_start: t_min as f64,
        view_end,
        cursor: None,
        measure: None,
        markers: [None; 10],
        scroll_y: 0.0,
        scope_scroll: 0.0,
        name_width: 230.0,
        scope_width: 180.0,
        scopes_open: true,
        selected: None,
        filter: String::new(),
        goto: String::new(),
        drag: Drag::Idle,
        preview: None,
        hover: None,
        last_point: None,
        body_h: 320.0,
    }
}

/// Thumb `(start, end)` along a vertical track that begins at `origin`.
fn axis_thumb(scroll: f32, content: f32, view: f32, origin: f32) -> Option<(f32, f32)> {
    if content <= view + 0.5 || view < 1.0 {
        return None;
    }
    let thumb = (view * view / content).clamp(THUMB_MIN.min(view), view);
    let max_scroll = (content - view).max(1.0);
    let travel = (view - thumb).max(1.0);
    let start = origin + (scroll.clamp(0.0, max_scroll) / max_scroll) * travel;
    Some((start, start + thumb))
}

fn scroll_from_axis(thumb_top: f32, content: f32, view: f32, origin: f32) -> f32 {
    if content <= view + 0.5 || view < 1.0 {
        return 0.0;
    }
    let thumb = (view * view / content).clamp(THUMB_MIN.min(view), view);
    let max_scroll = (content - view).max(0.0);
    let travel = (view - thumb).max(1.0);
    let frac = ((thumb_top - origin) / travel).clamp(0.0, 1.0);
    frac * max_scroll
}

fn nice_ticks(start: f64, end: f64, target: usize) -> Vec<f64> {
    let span = (end - start).max(1.0);
    let raw = span / target.max(2) as f64;
    let mag = 10_f64.powf(raw.log10().floor());
    let mut step = mag;
    for multiplier in [1.0, 2.0, 5.0, 10.0] {
        if mag * multiplier >= raw * 0.6 {
            step = mag * multiplier;
            break;
        }
    }
    let mut time = (start / step).floor() * step;
    let mut out = Vec::new();
    while time <= end + step * 0.01 {
        if time >= start - step * 0.01 {
            out.push(time);
        }
        time += step;
        if out.len() > 32 {
            break;
        }
    }
    out
}

/// `clamp` panics when `min > max`. A just-opened waveform canvas can be 0 wide.
fn clamp_range(value: f32, min: f32, max: f32) -> f32 {
    let max = if max.is_finite() { max.max(0.0) } else { 0.0 };
    let min = if min.is_finite() { min.min(max) } else { 0.0 };
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bit(name: &str, changes: &[(u64, &str)]) -> Trace {
        Trace {
            full_name: name.into(),
            local_name: split_hier(name).1,
            width: changes
                .first()
                .map(|(_, bits)| bits.len() as u32)
                .unwrap_or(1),
            kind: if changes.first().is_some_and(|(_, bits)| bits.len() > 1) {
                Kind::Word
            } else {
                Kind::Bit
            },
            changes: changes
                .iter()
                .map(|(time, bits)| Change {
                    time: *time,
                    sample: Sample::Bits((*bits).into()),
                })
                .collect(),
            shown: true,
            radix: Radix::Hex,
            height: 1,
            color: 0,
            real_min: 0.0,
            real_max: 1.0,
        }
    }

    fn sample() -> WaveView {
        let mut view = assemble(
            vec![
                bit("tb.clk", &[(0, "0"), (10, "1"), (20, "0"), (30, "1")]),
                bit("tb.dut.sum", &[(0, "0000"), (10, "1010"), (30, "0011")]),
                bit("reset", &[(0, "1"), (5, "0")]),
            ],
            Scale {
                label: "1ns".into(),
                factor: 1,
                unit: Some(4),
            },
            0,
            40,
        );
        view.view_start = 0.0;
        view.view_end = 40.0;
        view
    }

    #[test]
    fn zoom_keeps_the_anchor_and_fit_restores_the_span() {
        let mut view = sample();
        view.zoom_around(0.5, 20.0);
        assert!((view.span() - 20.0).abs() < 0.01);
        assert!((view.view_start - 10.0).abs() < 0.01);
        view.zoom_fit();
        assert!((view.view_start - 0.0).abs() < 0.01);
        assert!((view.view_end - 40.0).abs() < 0.01);
    }

    #[test]
    fn pan_stops_at_the_ends() {
        let mut view = sample();
        view.zoom_around(0.5, 20.0);
        view.pan(1000.0);
        assert!((view.view_end - 40.0).abs() < 0.01);
        view.pan(-1000.0);
        assert!((view.view_start - 0.0).abs() < 0.01);
    }

    #[test]
    fn formats_follow_the_radix() {
        assert_eq!(format_bits("1010", 4, Radix::Hex), "0xa");
        assert_eq!(format_bits("1010", 4, Radix::Unsigned), "10");
        assert_eq!(format_bits("1010", 4, Radix::Signed), "-6");
        assert_eq!(format_bits("xxxx", 4, Radix::Hex), "x");
        assert_eq!(format_bits("01000001", 8, Radix::Ascii), "\"A\"");
    }

    #[test]
    fn goto_understands_the_timescale() {
        let mut view = sample();
        assert!((view.parse_time("1us").unwrap() - 1000.0).abs() < 0.01);
        view.goto = "20ns".into();
        let message = view.apply_goto().unwrap();
        assert!(message.contains("20ns"));
        assert_eq!(view.cursor, Some(20.0));
    }

    #[test]
    fn edges_skip_zero_when_asked() {
        let mut view = sample();
        view.selected = Some(0);
        view.cursor = Some(0.0);
        view.step_edge(true, false);
        assert_eq!(view.cursor, Some(10.0));
        view.cursor = Some(0.0);
        view.step_edge(true, true);
        assert_eq!(view.cursor, Some(10.0));
        view.step_edge(false, false);
        assert_eq!(view.cursor, Some(0.0));
    }

    #[test]
    fn layout_survives_a_zero_size_canvas() {
        let view = sample();
        for (w, h) in [(0.0, 0.0), (40.0, 20.0), (800.0, 500.0)] {
            let geo = view.geo(w, h);
            assert!(geo.scope_w >= 0.0 && geo.name_w >= 0.0 && geo.wave_w >= 1.0);
            assert!(geo.scope_w + geo.name_w <= w.max(0.0) + 0.5);
        }
    }

    #[test]
    fn markers_are_numbered() {
        let mut view = sample();
        view.cursor = Some(12.0);
        view.add_marker();
        view.cursor = Some(4.0);
        view.goto_marker(0);
        assert_eq!(view.cursor, Some(12.0));
        view.set_marker(3);
        assert_eq!(view.markers[3], Some(12.0));
    }

    #[test]
    fn filter_hides_nonmatching_signals_and_scopes_reveal_ancestors() {
        let mut view = sample();
        view.filter = "sum".into();
        let drawn = view.vis_items();
        assert_eq!(drawn.len(), 1);
        let rows = view.scope_rows();
        assert!(rows
            .iter()
            .any(|row| matches!(row.kind, ScopeHit::Signal(1))));
        assert!(!rows
            .iter()
            .any(|row| matches!(row.kind, ScopeHit::Signal(0))));
    }

    #[test]
    fn time_scrollbar_pans_from_the_grab_point_and_pages_the_track() {
        let mut view = sample();
        view.zoom_around(0.5, 20.0);
        let geo = view.geo(800.0, 500.0);
        let span = view.span();
        let start = view.view_start;
        let at = geo.wave_x + 120.0;
        let offset = view.overview_time(at, &geo) - view.view_start;
        view.move_time_thumb(view.overview_time(at + 80.0, &geo), offset);
        assert!((view.span() - span).abs() < 0.01);
        assert!(view.view_start > start + 1.0);

        let mut view = sample();
        view.zoom_around(0.5, 20.0);
        let geo = view.geo(800.0, 500.0);
        let (x0, x1) = view.time_thumb(&geo);
        view.page_time(x0 - 4.0, &geo);
        assert!(view.view_start < 1.0);
        assert!((view.span() - 20.0).abs() < 0.01);
        view.page_time(x1 + 400.0, &geo);
        assert!(view.view_start > 1.0);
    }

    fn time_scrollbar_edge_changes_the_visible_span() {
        let mut view = sample();
        view.zoom_around(0.5, 20.0);
        let before = view.span();
        view.move_time_edge(view.view_end - 8.0, true);
        assert!(view.span() < before - 1.0);
        assert!((view.view_start - 10.0).abs() < 0.01);
    }

    fn signal_scrollbar_maps_the_thumb_onto_the_list() {
        let mut view = sample();
        let geo = view.geo(800.0, 100.0);
        assert!(geo.vbar > 0.0);
        let max = view.content_h() - geo.body_h;
        let (start, end) = view.signal_thumb(&geo).expect("signal thumb");
        let top = RULER_H + geo.body_h - (end - start);
        view.scroll_y = view.scroll_from_thumb(top, geo.body_h, view.content_h());
        assert!((view.scroll_y - max).abs() < 0.5);
        assert!(start >= RULER_H);
    }

    fn hierarchy_splits_on_dots_outside_brackets() {
        let (parts, local) = split_hier("tb.bus[7:0].value");
        assert_eq!(parts, vec!["tb".to_string(), "bus[7:0]".to_string()]);
        assert_eq!(local, "value");
    }
}
