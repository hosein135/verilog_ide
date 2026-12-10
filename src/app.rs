//! Verilog / VHDL IDE shell, drawn with CPUI.

use crate::editor::{self, cursor_line_col};
use crate::language::ProjectLanguage;
use crate::project::{
    self, collect_dir_paths, initial_editor_files, is_vcd_path, is_wave_path, load_file,
    save_file, FileView, IdeProject, LoadError, OpenFile, TreeNode,
};
use crate::sim::{self, SimResult};
use crate::templates;
use crate::vhdl_sim;
use crate::wave_tools::{self, WaveToolKind, WaveToolOutput};
use crate::waveform::{self, ViewMode, WaveNav, WaveView};
use cpui::{App, Appearance, FileDialog, Frame, Keymap, Options, Rect, Sizing, Ui};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const DIALOG: &str = "verilog-ide-dialog";

cpui::actions! {
    enum Cmd {
        NewVerilog = "new-verilog",
        NewVhdl = "new-vhdl",
        OpenProject = "open-project",
        OpenFile = "open-file",
        NewFile = "new-file",
        NewFolder = "new-folder",
        Rename = "rename",
        Delete = "delete",
        Save = "save",
        SaveAll = "save-all",
        CloseProject = "close-project",
        SampleVerilog = "sample-verilog",
        SampleVhdl = "sample-vhdl",
        Find = "find",
        Refresh = "refresh",
        ViewText = "view-text",
        ViewWave = "view-wave",
        Run = "run",
        Anon = "anon-vcd",
        Saif = "to-saif",
        About = "about",
        ToggleOutput = "toggle-output",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BottomTab {
    Console,
    Problems,
}

#[derive(Clone)]
enum Dialog {
    NewFile { name: String },
    NewFolder { name: String },
    RenameFile { from: PathBuf, name: String },
    DeleteFile { path: PathBuf },
    Find { query: String },
    About,
    NewProject { language: ProjectLanguage, name: String },
    ChooseLanguage { root: PathBuf },
}

enum DialogAction {
    None,
    Cancel,
    Confirm,
    Language(ProjectLanguage),
}

enum OpenMode {
    Auto,
    Text,
    Wave,
}

struct FlatRow {
    path: PathBuf,
    name: String,
    is_dir: bool,
    depth: usize,
    open: bool,
    active: bool,
}

enum WaveStatus {
    Loading,
    Ready(WaveView),
    Error(String),
}

struct VerilogIde {
    project: Option<IdeProject>,
    explorer_sel: Option<PathBuf>,
    tree: Option<TreeNode>,
    expanded: HashSet<PathBuf>,
    open: Vec<OpenFile>,
    active: Option<usize>,
    console: String,
    problems: Vec<String>,
    bottom: BottomTab,
    bottom_visible: bool,
    status: String,
    dialog: Option<Dialog>,
    search_query: String,
    pending_select: Option<Range<usize>>,
    sim_running: bool,
    tool_running: bool,
    waveforms: HashMap<PathBuf, WaveStatus>,
    sim_rx: Option<Receiver<SimResult>>,
    tool_rx: Option<Receiver<Result<WaveToolOutput, String>>>,
    wave_rx: Vec<(PathBuf, Receiver<Result<WaveView, String>>)>,
    sidebar_w: f32,
    bottom_h: f32,
    wave_drag_x: Option<f32>,
    sessions: HashMap<PathBuf, editor::Session>,
    gesture: editor::Gesture,
    editor_view: Option<editor::FrameView>,
    editor_focus: bool,
}

pub fn run() -> Result<(), cpui::Error> {
    let keymap = Keymap::new()
        .bind("mod-s", Cmd::Save)
        .bind("mod-shift-s", Cmd::SaveAll)
        .bind("mod-o", Cmd::OpenProject)
        .bind("mod-f", Cmd::Find)
        .bind("mod-j", Cmd::ToggleOutput)
        .bind("f5", Cmd::Run);
    cpui::run(
        Options::new("Verilog IDE")
            .size(1360, 840)
            .min_size(960, 600)
            .keymap(keymap),
        VerilogIde::new(),
    )
}

impl VerilogIde {
    fn new() -> Self {
        Self {
            project: None,
            explorer_sel: None,
            tree: None,
            expanded: HashSet::new(),
            open: Vec::new(),
            active: None,
            console: "Create a new project or open an existing folder.\n".into(),
            problems: Vec::new(),
            bottom: BottomTab::Console,
            bottom_visible: true,
            status: "No project".into(),
            dialog: None,
            search_query: String::new(),
            pending_select: None,
            sim_running: false,
            tool_running: false,
            waveforms: HashMap::new(),
            sim_rx: None,
            tool_rx: None,
            wave_rx: Vec::new(),
            sidebar_w: 280.0,
            bottom_h: 180.0,
            wave_drag_x: None,
            sessions: HashMap::new(),
            gesture: editor::Gesture::None,
            editor_view: None,
            editor_focus: false,
        }
    }

    fn window_title(&self) -> String {
        match &self.project {
            Some(project) => format!("{} — {}", project.name, project.language.label()),
            None => "Verilog IDE".into(),
        }
    }

    fn brand(&self) -> String {
        match self.project.as_ref() {
            Some(project) => format!("{} · {}", project.language.label(), project.language.simulator()),
            None => "Verilog · VHDL".into(),
        }
    }
}

impl App for VerilogIde {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_appearance(Appearance::Light);
        self.poll(ui);
        self.take_file_dialogs(ui);
        self.sync_actions(ui);
        self.handle_actions(ui);
        self.dialogs(ui);
        ui.set_title(self.window_title());
        self.shell(ui);
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag != editor::TAG {
            return;
        }
        let VerilogIde {
            open,
            sessions,
            editor_view,
            active,
            ..
        } = self;
        let Some(view) = editor_view.as_ref() else {
            return;
        };
        let Some(index) = *active else {
            return;
        };
        let Some(file) = open.get(index) else {
            return;
        };
        if file.view == FileView::Waveform {
            return;
        }
        let Some(session) = sessions.get(&file.path) else {
            return;
        };
        editor::paint(frame, rect, &file.content, file.cursor, session, view);
    }
}

impl VerilogIde {
    fn poll(&mut self, ui: &Ui<'_>) {
        if let Some(rx) = self.sim_rx.take() {
            match rx.try_recv() {
                Ok(result) => self.finish_sim(ui, result),
                Err(TryRecvError::Empty) => self.sim_rx = Some(rx),
                Err(TryRecvError::Disconnected) => self.finish_sim(
                    ui,
                    SimResult {
                        ok: false,
                        log: "Simulation task ended.\n".into(),
                        wave: None,
                    },
                ),
            }
        }
        if let Some(rx) = self.tool_rx.take() {
            match rx.try_recv() {
                Ok(result) => self.finish_wave_tool(ui, result),
                Err(TryRecvError::Empty) => self.tool_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.finish_wave_tool(ui, Err("Waveform tool task ended.".into()))
                }
            }
        }
        let pending = std::mem::take(&mut self.wave_rx);
        let mut still = Vec::new();
        for (path, rx) in pending {
            match rx.try_recv() {
                Ok(result) => self.finish_wave(path, result),
                Err(TryRecvError::Empty) => still.push((path, rx)),
                Err(TryRecvError::Disconnected) => {
                    self.finish_wave(path, Err("Waveform task ended.".into()))
                }
            }
        }
        self.wave_rx = still;
    }

    fn take_file_dialogs(&mut self, ui: &mut Ui<'_>) {
        if let Some(paths) = ui.file_dialog_result("open-folder") {
            if let Some(path) = paths.first().cloned() {
                self.open_folder_path(ui, path);
            }
        }
        if let Some(paths) = ui.file_dialog_result("open-file") {
            if let Some(path) = paths.first().cloned() {
                self.open_picked(ui, path);
            }
        }
        let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
        for path in dropped {
            if path.is_dir() {
                self.open_folder_path(ui, path);
            } else {
                self.open_picked(ui, path);
            }
        }
    }

    fn sync_actions(&self, ui: &mut Ui<'_>) {
        let busy = self.sim_running || self.tool_running;
        let has_project = self.project.is_some();
        let editing = self.active.is_some() && !self.active_is_waveform();
        let wave = self.active_path().is_some_and(|path| is_wave_path(path));
        ui.set_action_enabled(Cmd::Run, has_project && !busy && self.dialog.is_none());
        ui.set_action_enabled(Cmd::Anon, !busy);
        ui.set_action_enabled(Cmd::Saif, !busy);
        ui.set_action_enabled(Cmd::Save, editing);
        ui.set_action_enabled(Cmd::SaveAll, has_project);
        ui.set_action_enabled(Cmd::NewFile, has_project);
        ui.set_action_enabled(Cmd::NewFolder, has_project);
        ui.set_action_enabled(Cmd::Rename, self.file_target().is_some());
        ui.set_action_enabled(Cmd::Delete, self.file_target().is_some());
        ui.set_action_enabled(Cmd::CloseProject, has_project);
        ui.set_action_enabled(Cmd::Refresh, has_project);
        ui.set_action_enabled(Cmd::Find, editing);
        ui.set_action_enabled(Cmd::ViewText, wave);
        ui.set_action_enabled(Cmd::ViewWave, wave);
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Cmd::NewVerilog) {
            self.show_new_project(ProjectLanguage::Verilog);
        }
        if ui.action(Cmd::NewVhdl) {
            self.show_new_project(ProjectLanguage::Vhdl);
        }
        if ui.action(Cmd::OpenProject) {
            let mut dialog = FileDialog::open_folder().title("Open Folder");
            if let Some(root) = self.project_root() {
                dialog = dialog.directory(root);
            }
            ui.show_file_dialog("open-folder", dialog);
        }
        if ui.action(Cmd::OpenFile) {
            let mut dialog = FileDialog::open_file().title("Open File").filter(
                "HDL and waveforms",
                &["v", "sv", "vh", "svh", "vhd", "vhdl", "vcd", "fst", "ghw"],
            );
            if let Some(root) = self.project_root() {
                dialog = dialog.directory(root);
            }
            ui.show_file_dialog("open-file", dialog);
        }
        if ui.action(Cmd::NewFile) {
            self.show_new_file();
        }
        if ui.action(Cmd::NewFolder) {
            self.dialog = Some(Dialog::NewFolder {
                name: "new_folder".into(),
            });
        }
        if ui.action(Cmd::Rename) {
            self.show_rename();
        }
        if ui.action(Cmd::Delete) {
            self.show_delete();
        }
        if ui.action(Cmd::Save) {
            self.save_active();
        }
        if ui.action(Cmd::SaveAll) {
            self.save_all();
        }
        if ui.action(Cmd::CloseProject) {
            self.close_project();
        }
        if ui.action(Cmd::SampleVerilog) {
            self.open_sample(ui, ProjectLanguage::Verilog);
        }
        if ui.action(Cmd::SampleVhdl) {
            self.open_sample(ui, ProjectLanguage::Vhdl);
        }
        if ui.action(Cmd::Find) {
            self.dialog = Some(Dialog::Find {
                query: self.search_query.clone(),
            });
        }
        if ui.action(Cmd::Refresh) {
            self.refresh_tree();
        }
        if ui.action(Cmd::ViewText) {
            self.open_active_wave_as(ui, OpenMode::Text);
        }
        if ui.action(Cmd::ViewWave) {
            self.open_active_wave_as(ui, OpenMode::Wave);
        }
        if ui.action(Cmd::Run) {
            self.start_simulation(ui);
        }
        if ui.action(Cmd::Anon) {
            self.start_wave_tool(ui, WaveToolKind::Anonymize);
        }
        if ui.action(Cmd::Saif) {
            self.start_wave_tool(ui, WaveToolKind::ToSaif);
        }
        if ui.action(Cmd::About) {
            self.dialog = Some(Dialog::About);
        }
        if ui.action(Cmd::ToggleOutput) {
            self.bottom_visible = !self.bottom_visible;
        }
    }

    fn shell(&mut self, ui: &mut Ui<'_>) {
        let mut sidebar_w = self.sidebar_w;
        let mut bottom_h = self.bottom_h;
        ui.column().fill().children(|ui| {
            self.shell_body(ui, &mut sidebar_w, &mut bottom_h);
        });
        self.sidebar_w = sidebar_w;
        self.bottom_h = bottom_h;
    }

    fn shell_body(&mut self, ui: &mut Ui<'_>, sidebar_w: &mut f32, bottom_h: &mut f32) {
        self.menus(ui);
        self.toolbar(ui);
        ui.resizable(sidebar_w)
            .min(180.0)
            .max(520.0)
            .min_rest(420.0)
            .first(|ui| self.sidebar(ui))
            .second(|ui| self.workspace(ui, bottom_h));
        self.status_bar(ui);
    }

    fn menus(&mut self, ui: &mut Ui<'_>) {
        ui.menu_bar().children(|ui| {
            let _ = ui.menu("File").children(|ui| {
                ui.menu_item("New Verilog Project…").action(Cmd::NewVerilog);
                ui.menu_item("New VHDL Project…").action(Cmd::NewVhdl);
                ui.menu_separator();
                ui.menu_item("Open Existing…").action(Cmd::OpenProject);
                ui.menu_item("Open File…").action(Cmd::OpenFile);
                ui.menu_separator();
                ui.menu_item("New File…").action(Cmd::NewFile);
                ui.menu_item("New Folder…").action(Cmd::NewFolder);
                ui.menu_item("Rename File…").action(Cmd::Rename);
                ui.menu_item("Delete File…").action(Cmd::Delete);
                ui.menu_separator();
                ui.menu_item("Save").action(Cmd::Save);
                ui.menu_item("Save All").action(Cmd::SaveAll);
                ui.menu_item("Close Project").action(Cmd::CloseProject);
            });
            let _ = ui.menu("Samples").children(|ui| {
                ui.menu_item("Verilog half adder").action(Cmd::SampleVerilog);
                ui.menu_item("VHDL half adder").action(Cmd::SampleVhdl);
            });
            let _ = ui.menu("Edit").children(|ui| {
                ui.menu_item("Find…").action(Cmd::Find);
                ui.menu_item("Refresh Explorer").action(Cmd::Refresh);
            });
            let _ = ui.menu("View").children(|ui| {
                ui.menu_item("Text").action(Cmd::ViewText);
                ui.menu_item("Wave").action(Cmd::ViewWave);
                ui.menu_separator();
                ui.menu_item("Output Panel").action(Cmd::ToggleOutput);
            });
            let _ = ui.menu("Run").children(|ui| {
                ui.menu_item("Run Simulation").action(Cmd::Run);
                ui.menu_item("Anonymize VCD").action(Cmd::Anon);
                ui.menu_item("Convert to SAIF").action(Cmd::Saif);
            });
            let _ = ui.menu("Help").children(|ui| {
                ui.menu_item("About Verilog IDE").action(Cmd::About);
            });
        });
    }

    fn toolbar(&self, ui: &mut Ui<'_>) {
        ui.row().gap(8).children(|ui| {
            ui.button("Run")
                .primary()
                .loading(self.sim_running)
                .action(Cmd::Run);
            ui.button("Anon VCD").outline().small().action(Cmd::Anon);
            ui.button("To SAIF").outline().small().action(Cmd::Saif);
            ui.text(self.brand()).muted();
        });
    }

    fn workspace(&mut self, ui: &mut Ui<'_>, bottom_h: &mut f32) {
        if self.bottom_visible {
            ui.resizable(bottom_h)
                .vertical()
                .size_second()
                .min(100.0)
                .max(420.0)
                .min_rest(160.0)
                .first(|ui| self.editor_column(ui))
                .second(|ui| self.bottom_panel(ui));
        } else {
            self.editor_column(ui);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let rows = self.flat_tree();
        let header = self
            .project
            .as_ref()
            .map(|project| format!("{} · {}", project.name, project.language.label()));
        let has_project = header.is_some();
        let mut toggle = None;
        let mut picked = None;
        ui.column().fill().p(8).gap(6).children(|ui| {
            ui.row().gap(4).children(|ui| {
                ui.button("File").small().ghost().action(Cmd::NewFile);
                ui.button("Folder").small().ghost().action(Cmd::NewFolder);
                ui.button("Rename").small().ghost().action(Cmd::Rename);
                ui.button("Delete").small().ghost().action(Cmd::Delete);
                ui.button("Refresh").small().ghost().action(Cmd::Refresh);
            });
            if let Some(header) = &header {
                ui.text(header);
            } else {
                ui.text("No project open").muted();
                ui.button("New Verilog").ghost().action(Cmd::NewVerilog);
                ui.button("New VHDL").ghost().action(Cmd::NewVhdl);
                ui.button("Open existing…").ghost().action(Cmd::OpenProject);
            }
            ui.separator();
            ui.scroll().fill().children(|ui| {
                if rows.is_empty() && has_project {
                    ui.text("This folder has no files yet.").muted();
                }
                for row in &rows {
                    let marker = if row.is_dir {
                        if row.open { "▾ " } else { "▸ " }
                    } else {
                        ""
                    };
                    let label = format!(
                        "{}{marker}{}",
                        "  ".repeat(row.depth.saturating_sub(1)),
                        row.name
                    );
                    let button = ui.button(&label).small();
                    let button = if row.active { button } else { button.ghost() };
                    if button.clicked() {
                        if row.is_dir {
                            toggle = Some(row.path.clone());
                        } else {
                            picked = Some(row.path.clone());
                        }
                    }
                }
            });
        });
        if let Some(path) = toggle {
            self.toggle_dir(path);
        }
        if let Some(path) = picked {
            self.open_path(ui, &path);
        }
    }

    fn editor_column(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            self.tab_bar(ui);
            self.editor_body(ui);
        });
    }

    fn tab_bar(&mut self, ui: &mut Ui<'_>) {
        if self.open.is_empty() {
            return;
        }
        let labels: Vec<(usize, String)> = self
            .open
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let name = file
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("untitled");
                let title = if file.dirty {
                    format!("● {name}")
                } else {
                    name.to_string()
                };
                (index, title)
            })
            .collect();
        let mut selected = self.active.unwrap_or(0);
        if self.open.get(selected).is_none() {
            selected = 0;
        }
        let mut closed = None;
        ui.row().gap(8).children(|ui| {
            ui.tabs(&mut selected, &labels).closable(&mut closed).line();
            self.view_switch(ui);
        });
        if let Some(index) = closed {
            self.close_tab(index);
        } else if self.open.get(selected).is_some() && self.active != Some(selected) {
            self.active = Some(selected);
            if self.open[selected].view != FileView::Waveform {
                self.editor_focus = true;
            }
        }
    }

    fn view_switch(&mut self, ui: &mut Ui<'_>) {
        let Some(path) = self.active_path().cloned().filter(|path| is_wave_path(path)) else {
            return;
        };
        let mut mode = match self.file_view(&path) {
            Some(FileView::Waveform) => ViewMode::Waveform,
            _ => ViewMode::TextEditor,
        };
        let changed = ui.segmented(&mut mode).children(|group| {
            group.item(ViewMode::TextEditor, "Text");
            group.item(ViewMode::Waveform, "Wave");
        });
        if changed {
            let open_mode = if mode == ViewMode::Waveform {
                OpenMode::Wave
            } else {
                OpenMode::Text
            };
            self.open_in(ui, &path, open_mode);
        }
    }

    fn editor_body(&mut self, ui: &mut Ui<'_>) {
        if self.project.is_none() {
            self.home(ui);
            return;
        }
        if self.open.is_empty() {
            ui.column().fill().gap(8).children(|ui| {
                ui.text("No file is open.").muted();
                ui.button("New file").primary().action(Cmd::NewFile);
            });
            return;
        }
        if self.active_is_waveform() {
            self.waveform_body(ui);
        } else if let Some(index) = self.active {
            let path = self.open[index].path.clone();
            ui.key(&path, |ui| self.editor_field(ui, index));
        }
    }

    fn home(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().gap(8).children(|ui| {
            ui.heading("Verilog IDE");
            ui.text("Create a new project or open an existing folder.")
                .muted();
            ui.row().gap(8).children(|ui| {
                ui.button("New Verilog").primary().action(Cmd::NewVerilog);
                ui.button("New VHDL").primary().action(Cmd::NewVhdl);
                ui.button("Open existing").outline().action(Cmd::OpenProject);
            });
        });
    }

    fn editor_field(&mut self, ui: &mut Ui<'_>, index: usize) {
        let path = self.open[index].path.clone();
        let pending = self.pending_select.take();
        let dialog = self.dialog.is_some();
        let grab = self.editor_focus && !dialog;
        if grab {
            self.editor_focus = false;
        }
        let VerilogIde {
            open,
            sessions,
            gesture,
            editor_view,
            ..
        } = self;
        editor::edit(
            ui,
            &mut open[index],
            sessions.entry(path).or_default(),
            gesture,
            editor_view,
            pending,
            grab,
            dialog,
        );
    }

    fn waveform_body(&mut self, ui: &mut Ui<'_>) {
        let Some(path) = self.active_path().cloned() else {
            return;
        };
        let tools_ok = !self.sim_running && !self.tool_running;
        let vcd = is_vcd_path(&path);
        let file_label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("waveform")
            .to_string();
        let mut launch = None;
        ui.row().gap(8).children(|ui| {
            let anon = ui.button("Anon VCD").small().outline();
            let anon = if tools_ok && vcd {
                anon
            } else {
                anon.disabled(true)
            };
            if anon.clicked() {
                launch = Some(WaveToolKind::Anonymize);
            }
            let saif = ui.button("To SAIF").small().outline();
            let saif = if tools_ok { saif } else { saif.disabled(true) };
            if saif.clicked() {
                launch = Some(WaveToolKind::ToSaif);
            }
            ui.text(file_label).muted();
        });
        if let Some(kind) = launch {
            self.start_wave_tool(ui, kind);
        }

        let error = match self.waveforms.get(&path) {
            Some(WaveStatus::Error(message)) => Some(message.clone()),
            Some(WaveStatus::Ready(wave)) => {
                ui.text(wave.time_span_label()).muted();
                None
            }
            Some(WaveStatus::Loading) | None => {
                ui.column().fill().gap(6).children(|ui| {
                    ui.text("Loading waveform…");
                    ui.text("Parsed with wellen (Surfer).").muted();
                });
                return;
            }
        };
        if let Some(message) = error {
            let mut open_text = false;
            ui.column().fill().gap(8).children(|ui| {
                ui.text("Could not open this waveform.");
                ui.text(&message).muted();
                if ui.button("Open as text").primary().clicked() {
                    open_text = true;
                }
            });
            if open_text {
                self.open_in(ui, &path, OpenMode::Text);
            }
            return;
        }

        let response = {
            let Some(WaveStatus::Ready(wave)) = self.waveforms.get(&path) else {
                return;
            };
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .paint(|painter| waveform::paint(painter, wave))
        };
        self.wave_pointer(ui, &path, response);
    }

    fn wave_pointer(&mut self, ui: &Ui<'_>, path: &Path, response: cpui::Response) {
        let rect = response.rect();
        if rect.w < 2.0 || rect.h < 2.0 {
            return;
        }
        let scroll = ui.input().scroll;
        let notches = ui.input().scroll_notches;
        let pointer = ui.pointer();
        let local = pointer.map(|(x, y)| (x - rect.x, y - rect.y));
        let mut drag = self.wave_drag_x;
        if let Some(WaveStatus::Ready(wave)) = self.waveforms.get_mut(path) {
            if response.hovered() && scroll.abs() > f32::EPSILON {
                if let Some((x, _)) = local {
                    if let Some(time) = wave.time_at(x, rect.w) {
                        let factor = if scroll > 0.0 { 0.8 } else { 1.25 };
                        wave.apply_nav(WaveNav::Zoom {
                            factor,
                            anchor_time: time,
                        });
                    } else {
                        let dy = if notches { scroll * 48.0 } else { scroll };
                        wave.scroll_by(-dy, rect.h);
                    }
                }
            }
            if response.pressed() {
                if let Some((x, _)) = local {
                    if wave.time_at(x, rect.w).is_some() {
                        if let Some(last) = drag {
                            let dx = x - last;
                            if dx.abs() > 0.5 {
                                let dt = wave.dt_of_dx(dx, rect.w);
                                wave.apply_nav(WaveNav::Pan { dt });
                            }
                        } else if let Some(time) = wave.time_at(x, rect.w) {
                            wave.apply_nav(WaveNav::SetCursor { time });
                        }
                        drag = Some(x);
                    }
                }
            } else {
                drag = None;
            }
        }
        self.wave_drag_x = drag;
    }

    fn bottom_panel(&mut self, ui: &mut Ui<'_>) {
        let problems = format!("Problems ({})", self.problems.len());
        ui.column().fill().p(8).gap(6).children(|ui| {
            self.bottom_toolbar(ui, &problems);
            self.bottom_body(ui);
        });
    }

    fn bottom_toolbar(&mut self, ui: &mut Ui<'_>, problems: &str) {
        ui.row().gap(8).children(|ui| {
            ui.segmented(&mut self.bottom).children(|group| {
                group.item(BottomTab::Console, "Output");
                group.item(BottomTab::Problems, problems);
            });
            if ui.button("Hide").ghost().small().clicked() {
                self.bottom_visible = false;
            }
            if ui.button("Clear").ghost().small().clicked() {
                match self.bottom {
                    BottomTab::Console => self.console.clear(),
                    BottomTab::Problems => self.problems.clear(),
                }
            }
        });
    }

    fn bottom_body(&mut self, ui: &mut Ui<'_>) {
        match self.bottom {
            BottomTab::Console => {
                let console = self.console.clone();
                ui.scroll().fill().children(|ui| {
                    ui.text(console).mono();
                });
            }
            BottomTab::Problems => {
                if self.problems.is_empty() {
                    ui.text("No problems detected.").muted();
                } else {
                    let problems = self.problems.clone();
                    ui.scroll().fill().children(|ui| {
                        for (index, problem) in problems.iter().enumerate() {
                            ui.text(format!("{}. {problem}", index + 1));
                        }
                    });
                }
            }
        }
    }

    fn status_bar(&self, ui: &mut Ui<'_>) {
        let branch = self
            .project
            .as_ref()
            .map(|project| format!("{} · {}", project.name, project.language.label()))
            .unwrap_or_else(|| "No project".into());
        let sim = if self.sim_running {
            "Simulating"
        } else if self.tool_running {
            "Working"
        } else {
            self.project
                .as_ref()
                .map(|project| project.language.simulator())
                .unwrap_or("Ready")
        };
        let detail = self.status_detail();
        ui.separator();
        ui.row().gap(16).children(|ui| {
            ui.text(branch);
            ui.text(sim).muted();
            ui.text(detail).muted();
        });
    }

    fn status_detail(&self) -> String {
        let Some(index) = self.active else {
            return self.status.clone();
        };
        let Some(file) = self.open.get(index) else {
            return self.status.clone();
        };
        if file.view == FileView::Waveform {
            let extra = self
                .waveforms
                .get(&file.path)
                .map(|status| match status {
                    WaveStatus::Ready(wave) => wave
                        .cursor_label()
                        .unwrap_or_else(|| wave.time_span_label()),
                    WaveStatus::Loading => "loading…".into(),
                    WaveStatus::Error(_) => "error".into(),
                })
                .unwrap_or_else(|| "waveform".into());
            return format!("{extra}   {}", file.path.display());
        }
        let (line, column) = cursor_line_col(&file.content, file.cursor);
        let dirty = if file.dirty { " *" } else { "" };
        format!("Ln {line}, Col {column}{dirty}   {}", file.path.display())
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>) {
        if ui.dialog_dismissed(DIALOG) {
            self.dialog = None;
            return;
        }
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        if !ui.is_dialog_open(DIALOG) {
            ui.open_dialog(DIALOG);
        }
        let title = dialog_title(&dialog);
        let mut next = dialog;
        let mut action = DialogAction::None;
        let _ = ui.dialog(DIALOG).title(title).children(|ui| {
            fill_dialog(ui, &mut next, &mut action);
        });
        match action {
            DialogAction::None => self.dialog = Some(next),
            DialogAction::Cancel => {
                self.dialog = None;
                ui.close_dialog(DIALOG);
            }
            DialogAction::Confirm => {
                self.dialog = None;
                ui.close_dialog(DIALOG);
                self.apply_dialog(ui, next);
            }
            DialogAction::Language(language) => {
                let Dialog::ChooseLanguage { root } = next else {
                    self.dialog = Some(next);
                    return;
                };
                self.dialog = None;
                ui.close_dialog(DIALOG);
                self.open_project(ui, root, Some(language));
            }
        }
    }

    fn apply_dialog(&mut self, ui: &Ui<'_>, dialog: Dialog) {
        match dialog {
            Dialog::NewFile { name } => self.create_file(ui, &name),
            Dialog::NewFolder { name } => self.create_folder(&name),
            Dialog::RenameFile { from, name } => self.rename_selected(&from, &name),
            Dialog::DeleteFile { path } => self.delete_selected(&path),
            Dialog::Find { query } => {
                self.search_query = query;
                self.find_next();
            }
            Dialog::About | Dialog::ChooseLanguage { .. } => {}
            Dialog::NewProject { language, name } => match project::create_project(&name, language)
            {
                Ok(created) => {
                    let root = created.root.clone();
                    self.open_project(ui, root, Some(language));
                }
                Err(err) => self.log_err(&err),
            },
        }
    }

    fn show_new_project(&mut self, language: ProjectLanguage) {
        self.dialog = Some(Dialog::NewProject {
            language,
            name: "half_adder".into(),
        });
    }

    fn show_new_file(&mut self) {
        let ext = self
            .project
            .as_ref()
            .map(|project| project.language.source_extension())
            .unwrap_or("v");
        self.dialog = Some(Dialog::NewFile {
            name: format!("untitled.{ext}"),
        });
    }

    fn open_sample(&mut self, ui: &Ui<'_>, language: ProjectLanguage) {
        if let Some(sample) = project::locate_language_sample(language) {
            self.open_project(ui, sample, Some(language));
            let which = match language {
                ProjectLanguage::Verilog => {
                    "Opened the Verilog half adder. Press F5 to simulate with xezim.\n"
                }
                ProjectLanguage::Vhdl => {
                    "Opened the VHDL half adder. Press F5 to simulate with xezim.\n"
                }
            };
            self.log(which);
        } else {
            self.log_err("That bundled sample was not found under samples/.");
        }
    }

    fn open_active_wave_as(&mut self, ui: &Ui<'_>, mode: OpenMode) {
        match self.active_path().cloned().filter(|path| is_wave_path(path)) {
            Some(path) => self.open_in(ui, &path, mode),
            None => {
                self.status = "Open a .vcd, .fst, or .ghw file to choose Text or Wave.".into();
            }
        }
    }

    fn start_simulation(&mut self, ui: &Ui<'_>) {
        if self.sim_running || self.tool_running || self.dialog.is_some() {
            return;
        }
        let mut errors = Vec::new();
        for file in &mut self.open {
            if file.dirty {
                if let Err(err) = save_file(file) {
                    errors.push(err);
                }
            }
        }
        if !errors.is_empty() {
            for err in errors {
                self.log_err(&err);
            }
            self.log_err("Save failed; simulation not started.");
            return;
        }
        let Some(project) = self.project.clone() else {
            self.log_err("Create or open a Verilog or VHDL project, then click Run.");
            return;
        };
        let active = self.active_path().cloned();
        let root = project.root.clone();
        let open = self.open.clone();
        match project.language {
            ProjectLanguage::Verilog => match sim::prepare_job(&root, active.as_deref(), &open) {
                Ok(job) => {
                    self.sim_running = true;
                    self.bottom = BottomTab::Console;
                    self.bottom_visible = true;
                    self.status = "Running xezim…".into();
                    self.log("Simulating with xezim (--wave) to generate a VCD…\n");
                    self.log(&format!("{}\n", job.command_preview()));
                    self.spawn_sim(ui, job);
                }
                Err(err) => self.log_err(&err),
            },
            ProjectLanguage::Vhdl => match vhdl_sim::prepare_job(&root, active.as_deref(), &open) {
                Ok(job) => {
                    self.sim_running = true;
                    self.bottom = BottomTab::Console;
                    self.bottom_visible = true;
                    self.status = "Running xezim…".into();
                    self.log("Simulating with xezim (--wave) to generate a VCD…\n");
                    self.log(&format!("{}\n", job.command_preview()));
                    self.spawn_vhdl(ui, job);
                }
                Err(err) => self.log_err(&err),
            },
        }
    }

    fn spawn_sim(&mut self, ui: &Ui<'_>, job: sim::SimJob) {
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        match std::thread::Builder::new().name("xezim".into()).spawn(move || {
            let result = sim::run_job(&job);
            let _ = tx.send(result);
            waker.wake();
        }) {
            Ok(_) => self.sim_rx = Some(rx),
            Err(err) => {
                self.sim_running = false;
                self.log_err(&err.to_string());
            }
        }
    }

    fn spawn_vhdl(&mut self, ui: &Ui<'_>, job: vhdl_sim::VhdlJob) {
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        match std::thread::Builder::new().name("xezim".into()).spawn(move || {
            let result = vhdl_sim::run_job(&job);
            let _ = tx.send(result);
            waker.wake();
        }) {
            Ok(_) => self.sim_rx = Some(rx),
            Err(err) => {
                self.sim_running = false;
                self.log_err(&err.to_string());
            }
        }
    }

    fn finish_sim(&mut self, ui: &Ui<'_>, result: SimResult) {
        self.sim_running = false;
        self.bottom = BottomTab::Console;
        self.bottom_visible = true;
        if !result.log.is_empty() {
            if !self.console.ends_with('\n') && !self.console.is_empty() {
                self.console.push('\n');
            }
            self.console.push_str(&result.log);
            if !result.log.ends_with('\n') {
                self.console.push('\n');
            }
        }
        let tool = self
            .project
            .as_ref()
            .map(|project| project.language.simulator())
            .unwrap_or("simulator");
        self.refresh_tree();
        if !result.ok {
            self.problems
                .push(format!("{tool} simulation failed. See Output."));
            self.status = "Simulation failed".into();
        }
        if let Some(wave) = result.wave {
            if result.ok {
                self.status = format!("Wrote {}", wave.display());
            }
            self.waveforms.remove(&wave);
            self.open_in(ui, &wave, OpenMode::Wave);
            return;
        }
        if result.ok {
            self.status = "Simulation finished (no waveform)".into();
            let hint = match self.project.as_ref().map(|project| project.language) {
                Some(ProjectLanguage::Vhdl) => "Simulation finished but no .vcd was produced.",
                _ => "Simulation finished but no .vcd was produced. Add $dumpfile / $dumpvars to the testbench.",
            };
            self.problems.push(hint.into());
        }
    }

    fn start_wave_tool(&mut self, ui: &Ui<'_>, kind: WaveToolKind) {
        if self.sim_running || self.tool_running {
            return;
        }
        let open: Vec<PathBuf> = self.open.iter().map(|file| file.path.clone()).collect();
        let input = match wave_tools::pick_input(
            self.active_path().map(PathBuf::as_path),
            &open,
            self.project_root().as_deref(),
            kind,
        ) {
            Ok(path) => path,
            Err(err) => {
                self.log_err(&err);
                return;
            }
        };
        self.tool_running = true;
        self.bottom = BottomTab::Console;
        self.bottom_visible = true;
        let (status, label) = match kind {
            WaveToolKind::Anonymize => ("Anonymizing VCD…", "Anon VCD"),
            WaveToolKind::ToSaif => ("Converting waveform to SAIF…", "To SAIF"),
        };
        self.status = status.into();
        self.log(&format!("{label}: {}\n", input.display()));
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        match std::thread::Builder::new()
            .name("wave-tool".into())
            .spawn(move || {
                let result = wave_tools::run(kind, &input);
                let _ = tx.send(result);
                waker.wake();
            }) {
            Ok(_) => self.tool_rx = Some(rx),
            Err(err) => {
                self.tool_running = false;
                self.log_err(&err.to_string());
            }
        }
    }

    fn finish_wave_tool(&mut self, ui: &Ui<'_>, result: Result<WaveToolOutput, String>) {
        self.tool_running = false;
        self.bottom = BottomTab::Console;
        self.bottom_visible = true;
        let output = match result {
            Ok(output) => output,
            Err(err) => {
                self.log_err(&err);
                return;
            }
        };
        self.log(&output.log);
        self.status = format!("Wrote {}", output.output.display());
        self.refresh_tree();
        self.drop_open_path(&output.output);
        let mode = if output.open_as_wave {
            OpenMode::Wave
        } else {
            OpenMode::Auto
        };
        self.open_in(ui, &output.output, mode);
    }

    fn finish_wave(&mut self, path: PathBuf, result: Result<WaveView, String>) {
        match result {
            Ok(wave) => {
                let count = wave.trace_count();
                self.log(&format!(
                    "Loaded waveform {} ({count} signals) with wellen (Surfer).\n",
                    path.display()
                ));
                self.status = format!("Waveform {} ({count} signals)", path.display());
                self.waveforms.insert(path, WaveStatus::Ready(wave));
            }
            Err(err) => {
                self.log_err(&err);
                self.waveforms
                    .insert(path.clone(), WaveStatus::Error(err));
                if let Some(file) = self.open.iter_mut().find(|file| file.path == path) {
                    file.view = FileView::Text;
                }
            }
        }
    }

    fn cancel_jobs(&mut self) {
        self.sim_rx = None;
        self.tool_rx = None;
        self.wave_rx.clear();
        self.sim_running = false;
        self.tool_running = false;
    }

    fn refresh_tree(&mut self) {
        if let Some(project) = self.project.as_ref() {
            self.tree = Some(project.refresh_tree());
        }
    }

    fn open_folder_path(&mut self, ui: &Ui<'_>, path: PathBuf) {
        let folder = if path.is_dir() {
            path
        } else if let Some(parent) = path.parent() {
            self.log(&format!(
                "Selected file {}; opening parent folder {}.\n",
                path.display(),
                parent.display()
            ));
            parent.to_path_buf()
        } else {
            self.log_err(&format!("Not a folder: {}", path.display()));
            return;
        };
        if !folder.is_dir() {
            self.log_err(&format!("Not a folder: {}", folder.display()));
            return;
        }
        self.open_project(ui, folder, None);
    }

    fn open_picked(&mut self, ui: &Ui<'_>, path: PathBuf) {
        if path.is_dir() {
            self.open_folder_path(ui, path);
        } else if self.project.is_none() {
            if let Some(parent) = path.parent() {
                self.open_project(ui, parent.to_path_buf(), None);
                self.open_path(ui, &path);
            } else {
                self.log_err(&format!("Not a folder: {}", path.display()));
            }
        } else {
            self.open_path(ui, &path);
        }
    }

    fn open_project(&mut self, ui: &Ui<'_>, root: PathBuf, language: Option<ProjectLanguage>) {
        if !self.save_dirty() {
            return;
        }
        let project = match project::load_project(root.clone(), language) {
            Ok(project) => project,
            Err(LoadError::NeedLanguage) => {
                self.dialog = Some(Dialog::ChooseLanguage { root });
                self.status = "Choose Verilog or VHDL for this folder.".into();
                return;
            }
            Err(LoadError::Io(err)) => {
                self.log_err(&err);
                return;
            }
        };
        self.cancel_jobs();
        self.log(&format!(
            "Opened {} project {} ({})\nRun simulates with {}.\n",
            project.language.label(),
            project.name,
            project.root.display(),
            project.language.simulator()
        ));
        let tree = project.build_tree();
        self.expanded.clear();
        self.expanded.insert(project.root.clone());
        let mut dirs = Vec::new();
        collect_dir_paths(&tree, &mut dirs);
        self.expanded.extend(dirs);
        self.tree = Some(tree);
        self.explorer_sel = Some(project.root.clone());
        let language = project.language;
        let root = project.root.clone();
        self.project = Some(project);
        project::remember_project(self.project.as_ref().unwrap());
        self.open.clear();
        self.sessions.clear();
        self.gesture = editor::Gesture::None;
        self.editor_view = None;
        self.active = None;
        self.waveforms.clear();
        self.pending_select = None;
        self.status = format!(
            "{} · {}",
            self.project.as_ref().unwrap().name,
            language.label()
        );
        for path in initial_editor_files(&root, language) {
            self.open_path(ui, &path);
        }
        if !self.open.is_empty() {
            self.active = Some(0);
        }
    }

    fn close_project(&mut self) {
        if !self.save_dirty() {
            return;
        }
        self.cancel_jobs();
        self.project = None;
        self.tree = None;
        self.explorer_sel = None;
        self.expanded.clear();
        self.open.clear();
        self.sessions.clear();
        self.gesture = editor::Gesture::None;
        self.editor_view = None;
        self.active = None;
        self.waveforms.clear();
        self.pending_select = None;
        self.status = "No project".into();
    }

    fn save_dirty(&mut self) -> bool {
        let mut errors = Vec::new();
        for file in &mut self.open {
            if file.dirty {
                if let Err(err) = save_file(file) {
                    errors.push(err);
                }
            }
        }
        let ok = errors.is_empty();
        for err in &errors {
            self.log_err(err);
        }
        ok
    }

    fn save_active(&mut self) {
        let Some(index) = self.active else {
            return;
        };
        if self.active_is_waveform() {
            return;
        }
        match save_file(&mut self.open[index]) {
            Ok(()) => {
                let path = self.open[index].path.display().to_string();
                self.status = format!("Saved {path}");
                self.log(&format!("Saved {path}\n"));
            }
            Err(err) => self.log_err(&err),
        }
    }

    fn save_all(&mut self) {
        let mut errors = Vec::new();
        for file in &mut self.open {
            if file.dirty {
                if let Err(err) = save_file(file) {
                    errors.push(err);
                }
            }
        }
        for err in errors {
            self.log_err(&err);
        }
        self.status = "Saved all".into();
    }

    fn open_path(&mut self, ui: &Ui<'_>, path: &Path) {
        self.open_in(ui, path, OpenMode::Auto)
    }

    fn open_in(&mut self, ui: &Ui<'_>, path: &Path, mode: OpenMode) {
        self.explorer_sel = Some(path.to_path_buf());
        let existing = self.open.iter().position(|file| file.path == path);
        let want_wave = match mode {
            OpenMode::Wave => true,
            OpenMode::Text => false,
            OpenMode::Auto => existing
                .and_then(|index| self.open.get(index))
                .map(|file| file.view == FileView::Waveform)
                .unwrap_or_else(|| is_wave_path(path)),
        } && is_wave_path(path);

        if let Some(index) = existing {
            self.active = Some(index);
            if let Some(file) = self.open.get_mut(index) {
                file.view = if want_wave {
                    FileView::Waveform
                } else {
                    FileView::Text
                };
                if !want_wave && file.content.is_empty() {
                    if let Ok(loaded) = load_file(path) {
                        file.content = loaded.content;
                    }
                }
            }
            if want_wave {
                self.ensure_wave_loaded(ui, path);
            } else {
                self.editor_focus = true;
            }
            return;
        }

        let mut file = match load_file(path) {
            Ok(file) => file,
            Err(_) if want_wave => OpenFile {
                path: path.to_path_buf(),
                content: String::new(),
                dirty: false,
                cursor: 0,
                view: FileView::Waveform,
            },
            Err(err) => {
                self.log_err(&err);
                return;
            }
        };
        file.view = if want_wave {
            FileView::Waveform
        } else {
            FileView::Text
        };
        self.open.push(file);
        self.active = Some(self.open.len() - 1);
        self.status = format!("Opened {}", path.display());
        if want_wave {
            self.ensure_wave_loaded(ui, path);
        } else {
            self.editor_focus = true;
        }
    }

    fn ensure_wave_loaded(&mut self, ui: &Ui<'_>, path: &Path) {
        let skip = matches!(
            self.waveforms.get(path),
            Some(WaveStatus::Ready(_)) | Some(WaveStatus::Loading)
        );
        if skip {
            return;
        }
        let path_buf = path.to_path_buf();
        self.waveforms
            .insert(path_buf.clone(), WaveStatus::Loading);
        self.status = format!("Loading waveform {}…", path_buf.display());
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        let thread_path = path_buf.clone();
        match std::thread::Builder::new()
            .name("wellen".into())
            .spawn(move || {
                let result = waveform::load_wave(&thread_path);
                let _ = tx.send(result);
                waker.wake();
            }) {
            Ok(_) => self.wave_rx.push((path_buf, rx)),
            Err(err) => {
                self.waveforms
                    .insert(path_buf, WaveStatus::Error(err.to_string()));
            }
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.open.get(index).map(|file| file.dirty).unwrap_or(false) {
            let _ = save_file(&mut self.open[index]);
        }
        if let Some(file) = self.open.get(index) {
            self.waveforms.remove(&file.path);
            self.sessions.remove(&file.path);
        }
        self.open.remove(index);
        self.gesture = editor::Gesture::None;
        self.active = if self.open.is_empty() {
            None
        } else {
            Some(index.min(self.open.len() - 1))
        };
        if self.active.is_some_and(|active| active >= self.open.len()) {
            self.active = None;
        }
        if self.active.is_some_and(|index| {
            self.open
                .get(index)
                .is_some_and(|file| file.view != FileView::Waveform)
        }) {
            self.editor_focus = true;
        }
    }

    fn drop_open_path(&mut self, path: &Path) {
        let Some(index) = self.open.iter().position(|file| file.path == path) else {
            return;
        };
        self.waveforms.remove(path);
        self.sessions.remove(path);
        self.gesture = editor::Gesture::None;
        self.open.remove(index);
        self.active = match self.active {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
    }

    fn log(&mut self, message: &str) {
        self.console.push_str(message);
    }

    fn log_err(&mut self, message: &str) {
        self.console.push_str(&format!("ERROR: {message}\n"));
        self.status = message.to_string();
        self.problems.push(message.to_string());
    }

    fn project_root(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|project| project.root.clone())
    }

    fn destination_dir(&self) -> Option<PathBuf> {
        let root = self.project_root()?;
        if let Some(selected) = &self.explorer_sel {
            if selected.starts_with(&root) {
                if selected.is_dir() {
                    return Some(selected.clone());
                }
                if let Some(parent) = selected.parent() {
                    if parent.starts_with(&root) {
                        return Some(parent.to_path_buf());
                    }
                }
            }
        }
        Some(root)
    }

    fn file_target(&self) -> Option<PathBuf> {
        if let Some(path) = &self.explorer_sel {
            if path.is_file() {
                return Some(path.clone());
            }
        }
        self.active_path().filter(|path| path.is_file()).cloned()
    }

    fn show_rename(&mut self) {
        match self.file_target() {
            Some(path) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.dialog = Some(Dialog::RenameFile { from: path, name });
            }
            None => self.log_err("Select a file to rename."),
        }
    }

    fn show_delete(&mut self) {
        match self.file_target() {
            Some(path) => self.dialog = Some(Dialog::DeleteFile { path }),
            None => self.log_err("Select a file to delete."),
        }
    }

    fn rename_selected(&mut self, from: &Path, name: &str) {
        match project::rename_file(from, name) {
            Ok(dest) => {
                if let Some(file) = self.open.iter_mut().find(|file| file.path == from) {
                    file.path = dest.clone();
                }
                if let Some(wave) = self.waveforms.remove(from) {
                    self.waveforms.insert(dest.clone(), wave);
                }
                self.explorer_sel = Some(dest.clone());
                self.refresh_tree();
                self.log(&format!("Renamed to {}\n", dest.display()));
                self.status = format!("Renamed {}", dest.display());
            }
            Err(err) => self.log_err(&err),
        }
    }

    fn delete_selected(&mut self, path: &Path) {
        match project::delete_file(path) {
            Ok(()) => {
                self.drop_open_path(path);
                if self.explorer_sel.as_deref() == Some(path) {
                    self.explorer_sel = None;
                }
                self.refresh_tree();
                self.log(&format!("Deleted {}\n", path.display()));
                self.status = format!("Deleted {}", path.display());
            }
            Err(err) => self.log_err(&err),
        }
    }

    fn create_file(&mut self, ui: &Ui<'_>, name: &str) {
        let name = match project::validate_entry_name(name) {
            Ok(name) => name,
            Err(err) => {
                self.log_err(&err);
                return;
            }
        };
        let Some(dir) = self.destination_dir() else {
            self.log_err("Create or open a project first.");
            return;
        };
        let Some(language) = self.project.as_ref().map(|project| project.language) else {
            self.log_err("Create or open a project first.");
            return;
        };
        let path = dir.join(&name);
        if path.exists() {
            self.log_err(&format!("Already exists: {}", path.display()));
            return;
        }
        let body = templates::body_for(&name, language);
        if let Err(err) = std::fs::write(&path, body) {
            self.log_err(&err.to_string());
            return;
        }
        self.refresh_tree();
        self.open_path(ui, &path);
        self.log(&format!("Created file {}\n", path.display()));
    }

    fn create_folder(&mut self, name: &str) {
        let name = match project::validate_entry_name(name) {
            Ok(name) => name,
            Err(err) => {
                self.log_err(&err);
                return;
            }
        };
        let Some(dir) = self.destination_dir() else {
            self.log_err("Create or open a project first.");
            return;
        };
        let path = dir.join(name);
        if let Err(err) = std::fs::create_dir_all(&path) {
            self.log_err(&err.to_string());
            return;
        }
        self.expanded.insert(path.clone());
        self.explorer_sel = Some(path.clone());
        self.refresh_tree();
        self.log(&format!("Created folder {}\n", path.display()));
    }

    fn find_next(&mut self) {
        if self.search_query.is_empty() {
            return;
        }
        if self.active_is_waveform() {
            self.status = "Switch to Text to search in a dump file.".into();
            return;
        }
        let Some(index) = self.active else {
            return;
        };
        let content = self.open[index].content.clone();
        let mut start = self.open[index].cursor.saturating_add(1).min(content.len());
        while start < content.len() && !content.is_char_boundary(start) {
            start += 1;
        }
        let found = content[start..]
            .find(&self.search_query)
            .map(|offset| start + offset)
            .or_else(|| content.find(&self.search_query));
        if let Some(pos) = found {
            let end = (pos + self.search_query.len()).min(content.len());
            self.open[index].cursor = pos;
            self.pending_select = Some(pos..end);
            self.status = format!("Found at {pos}");
        } else {
            self.status = "Not found".into();
        }
    }

    fn active_path(&self) -> Option<&PathBuf> {
        self.active
            .and_then(|index| self.open.get(index))
            .map(|file| &file.path)
    }

    fn active_is_waveform(&self) -> bool {
        self.active
            .and_then(|index| self.open.get(index))
            .is_some_and(|file| file.view == FileView::Waveform)
    }

    fn file_view(&self, path: &Path) -> Option<FileView> {
        self.open
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.view)
    }

    fn toggle_dir(&mut self, path: PathBuf) {
        self.explorer_sel = Some(path.clone());
        if self.expanded.contains(&path) {
            self.expanded.remove(&path);
        } else {
            self.expanded.insert(path);
        }
    }

    fn flat_tree(&self) -> Vec<FlatRow> {
        let mut rows = Vec::new();
        if let Some(tree) = &self.tree {
            self.flatten(tree, 0, &mut rows);
        }
        rows
    }

    fn flatten(&self, node: &TreeNode, depth: usize, out: &mut Vec<FlatRow>) {
        if depth > 0 {
            let active = self.explorer_sel.as_ref() == Some(&node.path)
                || self.active_path().is_some_and(|path| path == &node.path);
            out.push(FlatRow {
                path: node.path.clone(),
                name: node.name.clone(),
                is_dir: node.is_dir,
                depth,
                open: node.is_dir && self.expanded.contains(&node.path),
                active,
            });
        }
        if node.is_dir && (depth == 0 || self.expanded.contains(&node.path)) {
            for child in &node.children {
                self.flatten(child, depth + 1, out);
            }
        }
    }
}

fn dialog_title(dialog: &Dialog) -> String {
    match dialog {
        Dialog::NewFile { .. } => "New file".into(),
        Dialog::NewFolder { .. } => "New folder".into(),
        Dialog::RenameFile { .. } => "Rename".into(),
        Dialog::DeleteFile { .. } => "Delete file".into(),
        Dialog::Find { .. } => "Find".into(),
        Dialog::About => "About Verilog IDE".into(),
        Dialog::NewProject { language, .. } => format!("New {} project", language.label()),
        Dialog::ChooseLanguage { .. } => "Choose a project type".into(),
    }
}

fn fill_dialog(ui: &mut Ui<'_>, dialog: &mut Dialog, action: &mut DialogAction) {
    match dialog {
        Dialog::NewFile { name } | Dialog::NewFolder { name } => prompt(ui, name, "Create", action),
        Dialog::RenameFile { name, .. } => prompt(ui, name, "Rename", action),
        Dialog::Find { query } => prompt(ui, query, "Find", action),
        Dialog::NewProject { name, .. } => {
            prompt(ui, name, "Create", action);
            match project::sanitize_project_name(name) {
                Ok(folder) => {
                    let dest = project::default_projects_dir().join(folder);
                    ui.text(format!("Folder: {}", dest.display())).muted();
                }
                Err(err) => {
                    ui.text(err).muted();
                }
            }
        }
        Dialog::DeleteFile { path } => {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("this file");
            ui.text(format!("{name} will be removed from disk."));
            ui.row().gap(8).children(|ui| {
                if ui.button("Delete").danger().clicked() {
                    *action = DialogAction::Confirm;
                }
                if ui.button("Cancel").clicked() {
                    *action = DialogAction::Cancel;
                }
            });
        }
        Dialog::ChooseLanguage { root } => {
            ui.text(root.display().to_string()).muted();
            ui.row().gap(8).children(|ui| {
                if ui.button("Verilog").primary().clicked() {
                    *action = DialogAction::Language(ProjectLanguage::Verilog);
                }
                if ui.button("VHDL").primary().clicked() {
                    *action = DialogAction::Language(ProjectLanguage::Vhdl);
                }
                if ui.button("Cancel").clicked() {
                    *action = DialogAction::Cancel;
                }
            });
        }
        Dialog::About => {
            ui.text("A desktop editor for Verilog and VHDL.");
            ui.text("Verilog and VHDL projects simulate with xezim and write a .vcd.");
            ui.text("Text and Wave for a dump sit beside the tab bar. Anon VCD and To SAIF are on the Run menu and the waveform toolbar.");
            if ui.button("Close").primary().clicked() {
                *action = DialogAction::Cancel;
            }
        }
    }
}

fn prompt(ui: &mut Ui<'_>, value: &mut String, confirm: &str, action: &mut DialogAction) {
    let input = ui.text_input(value).autofocus().response();
    ui.row().gap(8).children(|ui| {
        if ui.button(confirm).primary().clicked() {
            *action = DialogAction::Confirm;
        }
        if ui.button("Cancel").clicked() {
            *action = DialogAction::Cancel;
        }
    });
    if input.submitted() {
        *action = DialogAction::Confirm;
    }
}
