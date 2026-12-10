//! Verilog / VHDL IDE shell, drawn with CPUI.

use crate::editor::{self, cursor_line_col};
use crate::icons::entry_icon;
use crate::language::ProjectLanguage;
use crate::project::{
    self, initial_editor_files, is_wave_path, load_file, save_file, FileView, IdeProject,
    LoadError, OpenFile, TreeNode,
};
use crate::sim::{self, SimResult};
use crate::templates;
use crate::vhdl_sim;
use crate::wave_tools::{self, WaveToolKind, WaveToolOutput};
use crate::waveform::{self, Radix, ViewMode, WaveCmd, WaveInput, WaveNotice, WaveView};
use crate::welcome::{self, StartChoice};
use cpui::{
    Action, App, Appearance, Color, FileDialog, Frame, IconName, Keymap, Options, Rect, Response,
    Sizing, Theme, TreeUi, Ui,
};
use std::collections::{BTreeSet, HashMap};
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
        Welcome = "welcome",
        QuickOpen = "quick-open",
        CommandPalette = "command-palette",
        GoToLine = "go-to-line",
        FindInFiles = "find-in-files",
        ToggleSidebar = "toggle-sidebar",
        ViewExplorer = "view-explorer",
        ViewSearch = "view-search",
        ViewRun = "view-run",
        Collapse = "collapse-explorer",
        CloseTab = "close-tab",
        ThemeDark = "theme-dark",
        ThemeLight = "theme-light",
        CopyPath = "copy-path",
        Reveal = "reveal",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SideView {
    Explorer,
    Search,
    Run,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaletteKind {
    Commands,
    Files,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BottomTab {
    Problems,
    Console,
}

#[derive(Clone)]
enum Dialog {
    NewFile {
        name: String,
    },
    NewFolder {
        name: String,
    },
    RenameFile {
        from: PathBuf,
        name: String,
    },
    DeleteFile {
        paths: Vec<PathBuf>,
    },
    Find {
        query: String,
    },
    About,
    NewProject {
        language: ProjectLanguage,
        name: String,
    },
    ChooseLanguage {
        root: PathBuf,
    },
    Welcome,
    Palette {
        kind: PaletteKind,
        query: String,
    },
    GoToLine {
        line: String,
    },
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

#[derive(Default)]
struct ExplorerAct {
    open: Option<PathBuf>,
    rename: Option<PathBuf>,
    delete: Option<PathBuf>,
    copy: Option<String>,
    copy_path: Option<PathBuf>,
    copy_relative: bool,
    new_file_at: Option<PathBuf>,
    new_folder_at: Option<PathBuf>,
}

enum PalettePick {
    Command(Cmd),
    File(PathBuf),
}

#[derive(Clone, Copy)]
struct CommandEntry {
    label: &'static str,
    icon: IconName,
    cmd: Cmd,
}

enum WaveStatus {
    Loading,
    Ready(WaveView),
    Error(String),
}

struct VerilogIde {
    project: Option<IdeProject>,
    explorer_sel: Option<PathBuf>,
    explorer_multi: BTreeSet<PathBuf>,
    tree: Option<TreeNode>,
    expanded: BTreeSet<PathBuf>,
    side: SideView,
    sidebar_visible: bool,
    appearance: Appearance,
    recent: Vec<project::ProjectRecord>,
    files_index: Vec<PathBuf>,
    files_query: String,
    files_query_done: String,
    hits: Vec<project::SearchHit>,
    search_focus: bool,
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
        .bind("mod-shift-f", Cmd::FindInFiles)
        .bind("mod-p", Cmd::QuickOpen)
        .bind("mod-shift-p", Cmd::CommandPalette)
        .bind("mod-g", Cmd::GoToLine)
        .bind("mod-b", Cmd::ToggleSidebar)
        .bind("mod-shift-e", Cmd::ViewExplorer)
        .bind("mod-shift-d", Cmd::ViewRun)
        .bind("mod-n", Cmd::NewFile)
        .bind("mod-w", Cmd::CloseTab)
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
            explorer_multi: BTreeSet::new(),
            tree: None,
            expanded: BTreeSet::new(),
            side: SideView::Explorer,
            sidebar_visible: true,
            appearance: Appearance::Dark,
            recent: project::load_recent(),
            files_index: Vec::new(),
            files_query: String::new(),
            files_query_done: String::new(),
            hits: Vec::new(),
            search_focus: false,
            open: Vec::new(),
            active: None,
            console: "Open a folder as a project, create one, or load a sample.\n".into(),
            problems: Vec::new(),
            bottom: BottomTab::Console,
            bottom_visible: true,
            status: "No folder open".into(),
            dialog: Some(Dialog::Welcome),
            search_query: String::new(),
            pending_select: None,
            sim_running: false,
            tool_running: false,
            waveforms: HashMap::new(),
            sim_rx: None,
            tool_rx: None,
            wave_rx: Vec::new(),
            sidebar_w: 260.0,
            bottom_h: 180.0,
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
            Some(project) => format!(
                "{} · {}",
                project.language.label(),
                project.language.simulator()
            ),
            None => "Verilog · VHDL".into(),
        }
    }
}

impl App for VerilogIde {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.apply_look(ui);
        self.poll(ui);
        self.take_file_dialogs(ui);
        self.sync_actions(ui);
        self.handle_actions(ui);
        self.refresh_search();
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
        ui.set_action_enabled(Cmd::Rename, self.single_file_target().is_some());
        ui.set_action_enabled(Cmd::Delete, !self.selected_files().is_empty());
        ui.set_action_enabled(Cmd::CloseProject, has_project);
        ui.set_action_enabled(Cmd::Refresh, has_project);
        ui.set_action_enabled(Cmd::Find, editing);
        ui.set_action_enabled(Cmd::FindInFiles, has_project);
        ui.set_action_enabled(Cmd::QuickOpen, has_project);
        ui.set_action_enabled(Cmd::GoToLine, editing);
        ui.set_action_enabled(Cmd::ViewText, wave);
        ui.set_action_enabled(Cmd::ViewWave, wave);
        ui.set_action_enabled(Cmd::CloseTab, self.active.is_some());
        ui.set_action_enabled(Cmd::Collapse, has_project);
        ui.set_action_enabled(Cmd::Reveal, self.active_path().is_some());
        ui.set_action_enabled(
            Cmd::CopyPath,
            self.active_path().is_some() || self.explorer_sel.is_some(),
        );
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        for cmd in Cmd::all() {
            if ui.action(*cmd) {
                self.run_command(ui, *cmd);
            }
        }
    }

    fn run_command(&mut self, ui: &mut Ui<'_>, cmd: Cmd) {
        match cmd {
            Cmd::NewVerilog => self.show_new_project(ProjectLanguage::Verilog),
            Cmd::NewVhdl => self.show_new_project(ProjectLanguage::Vhdl),
            Cmd::OpenProject => {
                self.dialog = None;
                self.pick_folder(ui);
            }
            Cmd::OpenFile => {
                let mut dialog = FileDialog::open_file().title("Open File").filter(
                    "HDL and waveforms",
                    &["v", "sv", "vh", "svh", "vhd", "vhdl", "vcd", "fst", "ghw"],
                );
                if let Some(root) = self.project_root() {
                    dialog = dialog.directory(root);
                }
                ui.show_file_dialog("open-file", dialog);
            }
            Cmd::NewFile => {
                if self.project.is_some() {
                    self.show_new_file();
                } else {
                    self.status = "Open a folder first.".into();
                }
            }
            Cmd::NewFolder => {
                if self.project.is_some() {
                    self.dialog = Some(Dialog::NewFolder {
                        name: "new_folder".into(),
                    });
                } else {
                    self.status = "Open a folder first.".into();
                }
            }
            Cmd::Rename => self.show_rename(),
            Cmd::Delete => self.show_delete(),
            Cmd::Save => self.save_active(),
            Cmd::SaveAll => self.save_all(),
            Cmd::CloseProject => self.close_project(),
            Cmd::SampleVerilog => {
                self.dialog = None;
                self.open_sample(ui, ProjectLanguage::Verilog);
            }
            Cmd::SampleVhdl => {
                self.dialog = None;
                self.open_sample(ui, ProjectLanguage::Vhdl);
            }
            Cmd::Find => {
                self.dialog = Some(Dialog::Find {
                    query: self.search_query.clone(),
                });
            }
            Cmd::Refresh => self.refresh_tree(),
            Cmd::ViewText => self.open_active_wave_as(ui, OpenMode::Text),
            Cmd::ViewWave => self.open_active_wave_as(ui, OpenMode::Wave),
            Cmd::Run => self.start_simulation(ui),
            Cmd::Anon => self.start_wave_tool(ui, WaveToolKind::Anonymize),
            Cmd::Saif => self.start_wave_tool(ui, WaveToolKind::ToSaif),
            Cmd::About => self.dialog = Some(Dialog::About),
            Cmd::ToggleOutput => self.bottom_visible = !self.bottom_visible,
            Cmd::Welcome => {
                self.recent = project::load_recent();
                self.dialog = Some(Dialog::Welcome);
            }
            Cmd::QuickOpen => {
                if self.project.is_some() {
                    self.dialog = Some(Dialog::Palette {
                        kind: PaletteKind::Files,
                        query: String::new(),
                    });
                } else {
                    self.status = "Open a folder first.".into();
                }
            }
            Cmd::CommandPalette => {
                self.dialog = Some(Dialog::Palette {
                    kind: PaletteKind::Commands,
                    query: String::new(),
                });
            }
            Cmd::GoToLine => {
                if self.active.is_some() && !self.active_is_waveform() {
                    self.dialog = Some(Dialog::GoToLine {
                        line: String::new(),
                    });
                } else {
                    self.status = "Open a source file to go to a line.".into();
                }
            }
            Cmd::FindInFiles | Cmd::ViewSearch => {
                if self.project.is_some() {
                    self.side = SideView::Search;
                    self.sidebar_visible = true;
                    self.search_focus = true;
                } else {
                    self.status = "Open a folder first.".into();
                }
            }
            Cmd::ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            Cmd::ViewExplorer => {
                self.side = SideView::Explorer;
                self.sidebar_visible = true;
            }
            Cmd::ViewRun => {
                self.side = SideView::Run;
                self.sidebar_visible = true;
            }
            Cmd::Collapse => self.expanded.clear(),
            Cmd::CloseTab => {
                if let Some(index) = self.active {
                    self.close_tab(index);
                }
            }
            Cmd::ThemeDark => self.appearance = Appearance::Dark,
            Cmd::ThemeLight => self.appearance = Appearance::Light,
            Cmd::CopyPath => self.copy_selected_path(ui),
            Cmd::Reveal => self.reveal_active(),
        }
    }

    fn apply_look(&self, ui: &mut Ui<'_>) {
        let accent = Color::hex(0x007acc);
        ui.set_themes(
            Theme::light().with_accent(accent),
            Theme::dark().with_accent(accent),
        );
        ui.set_appearance(self.appearance);
    }

    fn refresh_search(&mut self) {
        if self.files_query == self.files_query_done {
            return;
        }
        let query = self.files_query.clone();
        self.files_query_done = query.clone();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.hits.clear();
            return;
        }
        self.hits = project::search_paths(&self.files_index, trimmed, 200);
    }

    fn pick_folder(&mut self, ui: &mut Ui<'_>) {
        let mut dialog = FileDialog::open_folder().title("Open Folder");
        if let Some(root) = self.project_root() {
            dialog = dialog.directory(root);
        }
        ui.show_file_dialog("open-folder", dialog);
    }

    fn copy_selected_path(&mut self, ui: &mut Ui<'_>) {
        let paths = if self.explorer_multi.len() > 1 {
            let mut paths: Vec<_> = self.explorer_multi.iter().cloned().collect();
            paths.sort();
            paths
        } else {
            self.file_target()
                .or_else(|| self.explorer_sel.clone())
                .or_else(|| self.active_path().cloned())
                .into_iter()
                .collect()
        };
        if paths.is_empty() {
            self.status = "Select a file to copy its path.".into();
            return;
        }
        ui.copy_text(
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        self.status = if paths.len() == 1 {
            "Copied path".into()
        } else {
            format!("Copied {} paths", paths.len())
        };
    }

    fn reveal_active(&mut self) {
        let Some(path) = self.active_path().cloned() else {
            self.status = "Open a file to reveal it.".into();
            return;
        };
        self.side = SideView::Explorer;
        self.sidebar_visible = true;
        self.note_explorer(path.clone());
        self.expand_to(&path);
    }

    fn activity_hit(&mut self, view: SideView) {
        if self.side == view {
            self.sidebar_visible = !self.sidebar_visible;
        } else {
            self.side = view;
            self.sidebar_visible = true;
            if view == SideView::Search {
                self.search_focus = true;
            }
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
        ui.row().fill().children(|ui| {
            self.activity_bar(ui);
            if self.sidebar_visible {
                ui.resizable(sidebar_w)
                    .min(180.0)
                    .max(560.0)
                    .min_rest(420.0)
                    .first(|ui| self.sidebar(ui))
                    .second(|ui| self.workspace(ui, bottom_h));
            } else {
                self.workspace(ui, bottom_h);
            }
        });
        self.status_bar(ui);
    }

    fn menus(&mut self, ui: &mut Ui<'_>) {
        let recent = self.recent.clone();
        let appearance = self.appearance;
        let mut open_recent = None;
        ui.menu_bar().children(|ui| {
            let _ = ui.menu("File").children(|ui| {
                ui.menu_item("Welcome")
                    .icon(IconName::Home)
                    .action(Cmd::Welcome);
                ui.menu_separator();
                ui.menu_item("New Verilog Project…")
                    .icon(IconName::FilePlus)
                    .action(Cmd::NewVerilog);
                ui.menu_item("New VHDL Project…")
                    .icon(IconName::Braces)
                    .action(Cmd::NewVhdl);
                ui.menu_item("New File…")
                    .icon(IconName::FilePlus)
                    .action(Cmd::NewFile);
                ui.menu_item("New Folder…")
                    .icon(IconName::FolderPlus)
                    .action(Cmd::NewFolder);
                ui.menu_separator();
                ui.menu_item("Open Folder…")
                    .icon(IconName::FolderOpen)
                    .action(Cmd::OpenProject);
                ui.menu_item("Open File…")
                    .icon(IconName::FileOpen)
                    .action(Cmd::OpenFile);
                let _ = ui
                    .submenu("Open Recent")
                    .icon(IconName::History)
                    .children(|ui| {
                        if recent.is_empty() {
                            ui.menu_item("No recent folders").disabled(true);
                        }
                        for (index, item) in recent.iter().enumerate() {
                            let label = format!("{} ({})", item.name, item.language.label());
                            if ui.menu_item(label).icon(IconName::Folder).clicked() {
                                open_recent = Some(index);
                            }
                        }
                    });
                ui.menu_separator();
                ui.menu_item("Save").icon(IconName::Save).action(Cmd::Save);
                ui.menu_item("Save All")
                    .icon(IconName::Save)
                    .action(Cmd::SaveAll);
                ui.menu_separator();
                ui.menu_item("Close Editor")
                    .icon(IconName::Close)
                    .action(Cmd::CloseTab);
                ui.menu_item("Close Folder")
                    .icon(IconName::CollapseLeft)
                    .action(Cmd::CloseProject);
            });
            let _ = ui.menu("Edit").children(|ui| {
                ui.menu_item("Find…")
                    .icon(IconName::Search)
                    .action(Cmd::Find);
                ui.menu_item("Find in Files…")
                    .icon(IconName::Search)
                    .action(Cmd::FindInFiles);
                ui.menu_item("Go to Line…")
                    .icon(IconName::Hash)
                    .action(Cmd::GoToLine);
                ui.menu_separator();
                ui.menu_item("Command Palette…")
                    .icon(IconName::Keyboard)
                    .action(Cmd::CommandPalette);
                ui.menu_item("Go to File…")
                    .icon(IconName::File)
                    .action(Cmd::QuickOpen);
            });
            let _ = ui.menu("View").children(|ui| {
                ui.menu_item("Explorer")
                    .icon(IconName::Files)
                    .action(Cmd::ViewExplorer);
                ui.menu_item("Search")
                    .icon(IconName::Search)
                    .action(Cmd::ViewSearch);
                ui.menu_item("Run")
                    .icon(IconName::Play)
                    .action(Cmd::ViewRun);
                ui.menu_separator();
                let _ = ui
                    .submenu("Appearance")
                    .icon(IconName::Contrast)
                    .children(|ui| {
                        ui.menu_item("Dark")
                            .icon(IconName::Moon)
                            .checked(appearance == Appearance::Dark)
                            .action(Cmd::ThemeDark);
                        ui.menu_item("Light")
                            .icon(IconName::Sun)
                            .checked(appearance == Appearance::Light)
                            .action(Cmd::ThemeLight);
                    });
                ui.menu_separator();
                ui.menu_item("Primary Side Bar")
                    .icon(IconName::Sidebar)
                    .action(Cmd::ToggleSidebar);
                ui.menu_item("Panel")
                    .icon(IconName::CollapseDown)
                    .action(Cmd::ToggleOutput);
                ui.menu_separator();
                ui.menu_item("Text")
                    .icon(IconName::FileText)
                    .action(Cmd::ViewText);
                ui.menu_item("Wave")
                    .icon(IconName::Diagram)
                    .action(Cmd::ViewWave);
            });
            let _ = ui.menu("Run").children(|ui| {
                ui.menu_item("Run Simulation")
                    .icon(IconName::Play)
                    .action(Cmd::Run);
                ui.menu_separator();
                ui.menu_item("Anonymize VCD")
                    .icon(IconName::EyeOff)
                    .action(Cmd::Anon);
                ui.menu_item("Convert to SAIF")
                    .icon(IconName::FileData)
                    .action(Cmd::Saif);
            });
            let _ = ui.menu("Help").children(|ui| {
                ui.menu_item("Welcome")
                    .icon(IconName::Home)
                    .action(Cmd::Welcome);
                ui.menu_item("Show All Commands")
                    .icon(IconName::Keyboard)
                    .action(Cmd::CommandPalette);
                ui.menu_item("About Verilog IDE")
                    .icon(IconName::Info)
                    .action(Cmd::About);
            });
        });
        if let Some(index) = open_recent {
            if let Some(item) = self.recent.get(index).cloned() {
                self.dialog = None;
                ui.close_dialog(DIALOG);
                self.open_project(ui, item.root, Some(item.language));
            }
        }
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

    fn activity_bar(&mut self, ui: &mut Ui<'_>) {
        let bg = if ui.theme().is_dark() {
            Color::hex(0x111113)
        } else {
            Color::hex(0xe4e4e7)
        };
        let explorer_on = self.sidebar_visible && self.side == SideView::Explorer;
        let search_on = self.sidebar_visible && self.side == SideView::Search;
        let run_on = self.sidebar_visible && self.side == SideView::Run;
        let panel_on = self.bottom_visible;
        ui.column()
            .w(48.0)
            .h_fill()
            .bg(bg)
            .py(6)
            .gap(4)
            .items_center()
            .children(|ui| {
                if activity_button(ui, "Explorer", IconName::Files, explorer_on, "mod-shift-e") {
                    self.activity_hit(SideView::Explorer);
                }
                if activity_button(ui, "Search", IconName::Search, search_on, "mod-shift-f") {
                    self.activity_hit(SideView::Search);
                }
                if activity_button(ui, "Run", IconName::Play, run_on, "mod-shift-d") {
                    self.activity_hit(SideView::Run);
                }
                ui.spacer();
                let mut panel = ui
                    .button("Output")
                    .icon(IconName::Terminal)
                    .icon_only()
                    .small();
                if !panel_on {
                    panel = panel.ghost();
                }
                panel
                    .tooltip(format!("Output ({})", welcome::shortcut_text("mod-j")))
                    .action(Cmd::ToggleOutput);
            });
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        match self.side {
            SideView::Explorer => self.explorer(ui),
            SideView::Search => self.search_panel(ui),
            SideView::Run => self.run_panel(ui),
        }
    }

    fn explorer(&mut self, ui: &mut Ui<'_>) {
        let has_project = self.project.is_some();
        let name = self
            .project
            .as_ref()
            .map(|project| project.name.clone())
            .unwrap_or_default();
        let root_path = self
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_default();
        let open_dirs = self.expanded.clone();
        let empty_tree = self
            .tree
            .as_ref()
            .is_some_and(|tree| tree.children.is_empty());
        let mut act = ExplorerAct::default();
        ui.column().fill().bg_muted().children(|ui| {
            ui.row()
                .w_fill()
                .px(8)
                .pt(6)
                .pb(4)
                .gap(2)
                .items_center()
                .children(|ui| {
                    ui.text("Explorer").font_bold();
                    ui.spacer();
                    if has_project {
                        ui.button("New File")
                            .icon(IconName::FilePlus)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip("New File")
                            .action(Cmd::NewFile);
                        ui.button("New Folder")
                            .icon(IconName::FolderPlus)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip("New Folder")
                            .action(Cmd::NewFolder);
                        ui.button("Refresh")
                            .icon(IconName::Refresh)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip("Refresh Explorer")
                            .action(Cmd::Refresh);
                        ui.button("Collapse")
                            .icon(IconName::CollapseAll)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip("Collapse Folders")
                            .action(Cmd::Collapse);
                    }
                });
            ui.separator();
            if !has_project {
                ui.empty("No folder open")
                    .icon(IconName::FolderOpen)
                    .description("Open a folder to use it as the project.")
                    .children(|ui| {
                        ui.button("Open Folder")
                            .icon(IconName::FolderOpen)
                            .primary()
                            .action(Cmd::OpenProject);
                        ui.button("Welcome")
                            .icon(IconName::Home)
                            .ghost()
                            .action(Cmd::Welcome);
                    });
                return;
            }
            ui.scroll().fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .px(8)
                    .py(4)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        ui.icon(IconName::FolderOpen).size(15);
                        ui.text(&name).font_bold().truncate();
                    });
                if empty_tree {
                    ui.text("This folder has no files yet.").muted();
                }
                let VerilogIde {
                    tree,
                    explorer_sel,
                    explorer_multi,
                    expanded,
                    ..
                } = &mut *self;
                ui.tree(explorer_sel)
                    .selection(explorer_multi)
                    .expanded(expanded)
                    .children(|tree_ui| {
                        if let Some(root) = tree.as_ref() {
                            for child in &root.children {
                                show_entry(tree_ui, child, &open_dirs, &root_path, &mut act);
                            }
                        }
                    });
            });
        });
        self.apply_explorer(ui, act);
    }

    fn apply_explorer(&mut self, ui: &mut Ui<'_>, act: ExplorerAct) {
        if let Some(path) = act.copy_path {
            let root = self.project_root();
            let paths = self.selection_touching(&path);
            let text = paths
                .iter()
                .map(|item| {
                    if act.copy_relative {
                        root.as_ref()
                            .map(|root| project::relative_display(root, item))
                            .unwrap_or_else(|| item.display().to_string())
                    } else {
                        item.display().to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            ui.copy_text(text);
            self.status = if paths.len() == 1 {
                "Copied path".into()
            } else {
                format!("Copied {} paths", paths.len())
            };
        } else if let Some(text) = act.copy {
            ui.copy_text(text);
            self.status = "Copied path".into();
        }
        if let Some(path) = act.new_file_at {
            self.note_explorer(containing_dir(&path));
            self.show_new_file();
        }
        if let Some(path) = act.new_folder_at {
            self.note_explorer(containing_dir(&path));
            self.dialog = Some(Dialog::NewFolder {
                name: "new_folder".into(),
            });
        }
        if let Some(path) = act.rename {
            self.explorer_multi.clear();
            self.note_explorer(path);
            self.show_rename();
        }
        if let Some(path) = act.delete {
            let paths = self.files_touching(&path);
            if paths.is_empty() {
                self.log_err("Select a file to delete.");
            } else {
                self.dialog = Some(Dialog::DeleteFile { paths });
            }
        }
        if let Some(path) = act.open {
            self.open_path(ui, &path);
        }
    }

    fn search_panel(&mut self, ui: &mut Ui<'_>) {
        let hits = self.hits.clone();
        let focus = std::mem::take(&mut self.search_focus);
        let root = self.project_root();
        let has_project = root.is_some();
        let query_empty = self.files_query.trim().is_empty();
        let mut open_hit = None;
        ui.column().fill().bg_muted().p(8).gap(6).children(|ui| {
            ui.text("Search").font_bold();
            let mut field = ui
                .text_input(&mut self.files_query)
                .placeholder("Search")
                .icon(IconName::Search)
                .w_fill();
            if focus {
                field = field.autofocus();
            }
            drop(field);
            if !has_project {
                ui.empty("No folder open")
                    .icon(IconName::Search)
                    .description("Open a folder to search its files.");
                return;
            }
            if query_empty {
                ui.text("Search Verilog, VHDL, and other text files in this folder.")
                    .muted();
                return;
            }
            if hits.is_empty() {
                ui.empty("No results")
                    .icon(IconName::Search)
                    .description("Try a different word.");
                return;
            }
            let capped = if hits.len() >= 200 {
                "200 results (search stopped)"
            } else if hits.len() == 1 {
                "1 result"
            } else {
                ""
            };
            if capped.is_empty() {
                ui.text(format!("{} results", hits.len())).text_sm().muted();
            } else {
                ui.text(capped).text_sm().muted();
            }
            let root = root.clone().unwrap_or_default();
            ui.scroll().fill().children(|ui| {
                let mut last = None;
                for hit in &hits {
                    if last.as_ref() != Some(&hit.path) {
                        let rel = project::relative_display(&root, &hit.path);
                        ui.row().gap(6).pt(8).items_center().children(|ui| {
                            ui.icon(entry_icon(&hit.path, false, false)).size(14);
                            ui.text(rel).truncate();
                        });
                        last = Some(hit.path.clone());
                    }
                    let label = format!("{}:{}  {}", hit.line, hit.column, hit.preview);
                    if ui.button(label).small().ghost().w_fill().clicked() {
                        open_hit = Some((hit.path.clone(), hit.start..hit.end));
                    }
                }
            });
        });
        if let Some((path, range)) = open_hit {
            self.pending_select = Some(range);
            self.open_path(ui, &path);
            self.editor_focus = true;
        }
    }

    fn run_panel(&mut self, ui: &mut Ui<'_>) {
        let has_project = self.project.is_some();
        let summary = self.brand();
        let running = self.sim_running;
        ui.column().fill().bg_muted().p(8).gap(8).children(|ui| {
            ui.text("Run").font_bold();
            if !has_project {
                ui.empty("No folder open")
                    .icon(IconName::Play)
                    .description("Open a project, then run its testbench.");
                return;
            }
            ui.text(summary).muted();
            ui.button("Run Simulation")
                .icon(IconName::Play)
                .primary()
                .w_fill()
                .loading(running)
                .action(Cmd::Run);
            ui.text("F5 saves open files and runs xezim. The VCD opens as a waveform.")
                .muted();
            ui.separator();
            ui.text("Waveform tools").font_bold();
            ui.button("Anonymize VCD")
                .icon(IconName::EyeOff)
                .outline()
                .w_fill()
                .action(Cmd::Anon);
            ui.button("Convert to SAIF")
                .icon(IconName::FileData)
                .outline()
                .w_fill()
                .action(Cmd::Saif);
        });
    }

    fn editor_column(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            self.tab_bar(ui);
            self.breadcrumb(ui);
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
        ui.row().gap(4).items_center().children(|ui| {
            ui.tabs(&mut selected, &labels).closable(&mut closed).line();
        });
        if let Some(index) = closed {
            self.close_tab(index);
        } else if self.open.get(selected).is_some() && self.active != Some(selected) {
            self.active = Some(selected);
            let path = self.open[selected].path.clone();
            self.note_explorer(path.clone());
            self.expand_to(&path);
            if self.open[selected].view != FileView::Waveform {
                self.editor_focus = true;
            }
        }
    }

    fn view_switch(&mut self, ui: &mut Ui<'_>) {
        let Some(path) = self
            .active_path()
            .cloned()
            .filter(|path| is_wave_path(path))
        else {
            return;
        };
        let mut mode = match self.file_view(&path) {
            Some(FileView::Waveform) => ViewMode::Waveform,
            _ => ViewMode::TextEditor,
        };
        let changed = ui.segmented(&mut mode).children(|group| {
            group
                .item(ViewMode::TextEditor, "Text")
                .icon(IconName::FileText);
            group
                .item(ViewMode::Waveform, "Wave")
                .icon(IconName::Diagram);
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
            ui.empty("No file open")
                .icon(IconName::File)
                .description("Choose a file in the explorer, or create one.")
                .children(|ui| {
                    ui.button("New File")
                        .icon(IconName::FilePlus)
                        .primary()
                        .action(Cmd::NewFile);
                });
            return;
        }
        if self.active_is_waveform() {
            self.waveform_body(ui);
        } else if let Some(index) = self.active {
            let path = self.open[index].path.clone();
            if is_wave_path(&path) {
                ui.row()
                    .w_fill()
                    .px(8)
                    .py(4)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        self.view_switch(ui);
                    });
            }
            ui.key(&path, |ui| self.editor_field(ui, index));
        }
    }

    fn home(&mut self, ui: &mut Ui<'_>) {
        let recent = self.recent.clone();
        let mut choice = StartChoice::None;
        ui.scroll().fill().children(|ui| {
            ui.column()
                .fill()
                .items_center()
                .pt(28)
                .pb(24)
                .children(|ui| {
                    ui.column().w(680).gap(12).children(|ui| {
                        ui.row().gap(10).items_center().children(|ui| {
                            ui.icon(IconName::Cpu).size(28);
                            ui.heading("Verilog IDE");
                        });
                        ui.text("Load a sample, create a project, or open a folder.")
                            .muted();
                        choice = welcome::start_panel(ui, &recent, true, false);
                    });
                });
        });
        self.apply_start(ui, choice);
    }

    fn breadcrumb(&mut self, ui: &mut Ui<'_>) {
        let Some(path) = self.active_path().cloned() else {
            return;
        };
        let Some(root) = self.project_root() else {
            return;
        };
        let mut chain = Vec::new();
        if path.starts_with(&root) {
            let mut cursor = path.clone();
            loop {
                chain.push(cursor.clone());
                if cursor == root {
                    break;
                }
                let Some(parent) = cursor.parent() else {
                    break;
                };
                if parent == cursor {
                    break;
                }
                cursor = parent.to_path_buf();
            }
            chain.reverse();
        } else {
            chain.push(path.clone());
        }
        let mut clicked = None;
        ui.row().w_fill().px(8).py(2).children(|ui| {
            ui.breadcrumb().children(|crumbs| {
                let last = chain.len().saturating_sub(1);
                for (index, part) in chain.iter().enumerate() {
                    let name = part
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| part.display().to_string());
                    if index == last {
                        crumbs.current(name).icon(entry_icon(part, false, false));
                    } else if crumbs.item(name).icon(IconName::Folder).clicked() {
                        clicked = Some(part.clone());
                    }
                }
            });
        });
        if let Some(path) = clicked {
            self.side = SideView::Explorer;
            self.sidebar_visible = true;
            self.note_explorer(path);
            self.expand_to(&path);
        }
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
        let file_label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("waveform")
            .to_string();
        ui.row()
            .w_fill()
            .px(8)
            .py(4)
            .gap(8)
            .items_center()
            .children(|ui| {
                self.view_switch(ui);
                ui.text(file_label).muted().truncate();
            });

        let error = match self.waveforms.get(&path) {
            Some(WaveStatus::Error(message)) => Some(message.clone()),
            Some(WaveStatus::Ready(_)) | Some(WaveStatus::Loading) | None => None,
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
        if !matches!(self.waveforms.get(&path), Some(WaveStatus::Ready(_))) {
            ui.column().fill().gap(6).children(|ui| {
                ui.text("Loading waveform…");
                ui.text("Parsed with wellen (Surfer).").muted();
            });
            return;
        }

        let dialog = self.dialog.is_some();
        let mut notices = Vec::new();
        if let Some(WaveStatus::Ready(wave)) = self.waveforms.get_mut(&path) {
            notices.extend(wave_toolbar(ui, wave));
            let mut jumped = false;
            ui.row().gap(8).items_center().children(|ui| {
                let _field = ui
                    .text_input(wave.filter_text())
                    .placeholder("Filter signals")
                    .icon(IconName::Search)
                    .w(200.0);
                drop(_field);
                jumped = ui
                    .text_input(wave.goto_text())
                    .placeholder("Go to time")
                    .w(120.0)
                    .submitted();
                ui.spacer();
            });
            if jumped {
                let notice = match wave.apply_goto() {
                    Ok(text) | Err(text) => WaveNotice::Status(text),
                };
                notices.push(notice);
            }
            let summary = match wave.cursor_label() {
                Some(cursor) => format!("{}    {cursor}", wave.time_span_label()),
                None => wave.time_span_label(),
            };
            ui.text(summary).muted();
        }

        let response = {
            let Some(WaveStatus::Ready(wave)) = self.waveforms.get(&path) else {
                return;
            };
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .keys(waveform::WAVE_KEYS)
                .aria_label("Waveform")
                .paint(|painter| waveform::paint(painter, wave))
        };
        if let Some(cmd) = wave_menu(ui, self.waveforms.get(&path), &response) {
            if let Some(WaveStatus::Ready(wave)) = self.waveforms.get_mut(&path) {
                if let Some(notice) = wave.apply(cmd) {
                    notices.push(notice);
                }
            }
        }
        let input = wave_input(ui, &response, dialog);
        if let Some(WaveStatus::Ready(wave)) = self.waveforms.get_mut(&path) {
            let (cursor, more) = wave.interact(&input);
            notices.extend(more);
            if response.hovered() {
                if let Some(icon) = cursor {
                    ui.set_cursor(icon);
                }
            }
        }
        for notice in notices {
            self.take_wave_notice(ui, &path, notice);
        }
    }

    fn take_wave_notice(&mut self, ui: &mut Ui<'_>, path: &Path, notice: WaveNotice) {
        match notice {
            WaveNotice::Status(text) => self.status = text,
            WaveNotice::Copy(text) => {
                ui.copy_text(text);
                self.status = "Copied the cursor value.".into();
            }
            WaveNotice::Reload => self.reload_wave(ui, path),
        }
    }

    fn bottom_panel(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            self.panel_header(ui);
            ui.column().fill().px(12).py(6).children(|ui| {
                self.bottom_body(ui);
            });
        });
    }

    fn panel_header(&mut self, ui: &mut Ui<'_>) {
        let problems = if self.problems.is_empty() {
            "Problems".to_string()
        } else {
            format!("Problems {}", self.problems.len())
        };
        let tabs = [
            (BottomTab::Problems, problems),
            (BottomTab::Console, "Output".to_string()),
        ];
        ui.column().w_fill().children(|ui| {
            ui.row()
                .w_fill()
                .px(4)
                .gap(2)
                .items_center()
                .bg_muted()
                .children(|ui| {
                    ui.tabs(&mut self.bottom, &tabs).line();
                    ui.spacer();
                    if ui
                        .button("Clear")
                        .icon(IconName::ClearResults)
                        .icon_only()
                        .small()
                        .ghost()
                        .tooltip("Clear")
                        .clicked()
                    {
                        match self.bottom {
                            BottomTab::Console => self.console.clear(),
                            BottomTab::Problems => self.problems.clear(),
                        }
                    }
                    if ui
                        .button("Hide Panel")
                        .icon(IconName::ChevronDown)
                        .icon_only()
                        .small()
                        .ghost()
                        .tooltip("Hide Panel")
                        .clicked()
                    {
                        self.bottom_visible = false;
                    }
                });
            ui.separator();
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
                    ui.text("No problems have been detected.").muted();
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

    fn status_bar(&mut self, ui: &mut Ui<'_>) {
        let folder = self
            .project
            .as_ref()
            .map(|project| project.name.clone())
            .unwrap_or_else(|| "No Folder".into());
        let problems = self.problems.len();
        let problem_label = if problems == 0 {
            "No Problems".to_string()
        } else if problems == 1 {
            "1 Problem".to_string()
        } else {
            format!("{problems} Problems")
        };
        let problem_icon = if problems == 0 {
            IconName::Check
        } else {
            IconName::Warning
        };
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
        let language = self.language_label();
        let mut show_problems = false;
        ui.separator();
        ui.row()
            .w_fill()
            .px(8)
            .py(2)
            .gap(12)
            .items_center()
            .bg_muted()
            .children(|ui| {
                if ui
                    .button(problem_label)
                    .small()
                    .ghost()
                    .icon(problem_icon)
                    .clicked()
                {
                    show_problems = true;
                }
                ui.text(folder);
                ui.spacer();
                ui.text(detail).muted();
                ui.text("Spaces: 4").muted();
                ui.text("UTF-8").muted();
                ui.text(language).muted();
                ui.text(sim).muted();
            });
        if show_problems {
            self.bottom = BottomTab::Problems;
            self.bottom_visible = true;
        }
    }

    fn language_label(&self) -> String {
        let Some(path) = self.active_path() else {
            return self
                .project
                .as_ref()
                .map(|project| project.language.label().to_string())
                .unwrap_or_else(|| "Plain Text".into());
        };
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "v" | "vh" | "vl" => "Verilog".into(),
            "sv" | "svh" => "SystemVerilog".into(),
            "vhd" | "vhdl" => "VHDL".into(),
            "vcd" | "fst" | "ghw" => "Waveform".into(),
            "json" => "JSON".into(),
            "md" => "Markdown".into(),
            _ => self
                .project
                .as_ref()
                .map(|project| project.language.label().to_string())
                .unwrap_or_else(|| "Plain Text".into()),
        }
    }

    fn status_detail(&self) -> String {
        let Some(index) = self.active else {
            return self.status.clone();
        };
        let Some(file) = self.open.get(index) else {
            return self.status.clone();
        };
        if file.view == FileView::Waveform {
            return self
                .waveforms
                .get(&file.path)
                .map(|status| match status {
                    WaveStatus::Ready(wave) => wave
                        .cursor_label()
                        .unwrap_or_else(|| wave.time_span_label()),
                    WaveStatus::Loading => "Loading waveform…".into(),
                    WaveStatus::Error(_) => "Waveform error".into(),
                })
                .unwrap_or_else(|| "Waveform".into());
        }
        let (line, column) = cursor_line_col(&file.content, file.cursor);
        let dirty = if file.dirty { " ●" } else { "" };
        format!("Ln {line}, Col {column}{dirty}")
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>) {
        if ui.dialog_dismissed(DIALOG) {
            self.dialog = None;
            return;
        }
        let Some(dialog) = self.dialog.clone() else {
            if ui.is_dialog_open(DIALOG) {
                ui.close_dialog(DIALOG);
            }
            return;
        };
        match dialog {
            Dialog::Welcome => self.welcome_dialog(ui),
            Dialog::Palette { kind, query } => self.palette_dialog(ui, kind, query),
            other => self.standard_dialog(ui, other),
        }
    }

    fn standard_dialog(&mut self, ui: &mut Ui<'_>, dialog: Dialog) {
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
                let restore = self.project.is_none()
                    && matches!(
                        next,
                        Dialog::NewProject { .. } | Dialog::ChooseLanguage { .. }
                    );
                if restore {
                    self.recent = project::load_recent();
                    self.dialog = Some(Dialog::Welcome);
                } else {
                    self.dialog = None;
                    ui.close_dialog(DIALOG);
                }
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

    fn welcome_dialog(&mut self, ui: &mut Ui<'_>) {
        if !ui.is_dialog_open(DIALOG) {
            ui.open_dialog(DIALOG);
        }
        let recent = self.recent.clone();
        let mut choice = StartChoice::None;
        let _ = ui.dialog(DIALOG).title("Welcome").children(|ui| {
            ui.row().gap(8).items_center().children(|ui| {
                ui.icon(IconName::Cpu).size(22);
                ui.text("Verilog · VHDL");
            });
            ui.text("Load a sample, create a project, or open a folder.")
                .muted();
            ui.scroll().h(440).children(|ui| {
                choice = welcome::start_panel(ui, &recent, false, true);
            });
        });
        self.apply_start(ui, choice);
    }

    fn apply_start(&mut self, ui: &mut Ui<'_>, choice: StartChoice) {
        match choice {
            StartChoice::None => {}
            StartChoice::New(language) => self.show_new_project(language),
            StartChoice::OpenFolder => {
                self.dialog = None;
                ui.close_dialog(DIALOG);
                self.pick_folder(ui);
            }
            StartChoice::Sample(language) => {
                self.dialog = None;
                self.open_sample(ui, language);
                if self.dialog.is_none() {
                    ui.close_dialog(DIALOG);
                }
            }
            StartChoice::Recent(index) => {
                if let Some(item) = self.recent.get(index).cloned() {
                    self.dialog = None;
                    self.open_project(ui, item.root, Some(item.language));
                    if self.dialog.is_none() {
                        ui.close_dialog(DIALOG);
                    }
                }
            }
            StartChoice::Dismiss => {
                self.dialog = None;
                ui.close_dialog(DIALOG);
            }
        }
    }

    fn palette_dialog(&mut self, ui: &mut Ui<'_>, kind: PaletteKind, mut query: String) {
        if !ui.is_dialog_open(DIALOG) {
            ui.open_dialog(DIALOG);
        }
        let (title, placeholder) = match kind {
            PaletteKind::Commands => ("Command Palette", "Type a command name"),
            PaletteKind::Files => ("Go to File", "Type a file name"),
        };
        let files = self.files_index.clone();
        let root = self.project_root();
        let mut pick = None;
        let _ = ui.dialog(DIALOG).title(title).children(|ui| {
            let submitted = ui
                .text_input(&mut query)
                .placeholder(placeholder)
                .icon(IconName::Search)
                .autofocus()
                .w_fill()
                .response()
                .submitted();
            ui.scroll().h(320).children(|ui| match kind {
                PaletteKind::Commands => {
                    let mut matched: Vec<&CommandEntry> = command_catalog()
                        .iter()
                        .filter(|entry| text_matches(entry.label, &query))
                        .collect();
                    if !query.trim().is_empty() {
                        matched.sort_by_key(|entry| rank_text(entry.label, &query));
                    }
                    if matched.is_empty() {
                        ui.text("No matching commands.").muted();
                        return;
                    }
                    let mut first = true;
                    for entry in matched {
                        let clicked = ui
                            .button(entry.label)
                            .icon(entry.icon)
                            .ghost()
                            .w_fill()
                            .clicked();
                        if clicked {
                            pick = Some(PalettePick::Command(entry.cmd));
                        } else if submitted && first {
                            pick = Some(PalettePick::Command(entry.cmd));
                        }
                        first = false;
                    }
                }
                PaletteKind::Files => {
                    let Some(root) = root.as_ref() else {
                        ui.text("Open a folder to go to a file.").muted();
                        return;
                    };
                    let mut matched: Vec<&PathBuf> = files
                        .iter()
                        .filter(|path| text_matches(&project::relative_display(root, path), &query))
                        .collect();
                    if !query.trim().is_empty() {
                        matched.sort_by_key(|path| {
                            rank_file(&project::relative_display(root, path), &query)
                        });
                    }
                    if matched.is_empty() {
                        ui.text("No matching files.").muted();
                        return;
                    }
                    if matched.len() > 40 {
                        ui.text("Showing 40 files. Keep typing.").text_sm().muted();
                    }
                    let mut first = true;
                    for path in matched.into_iter().take(40) {
                        let rel = project::relative_display(root, path);
                        let clicked = ui
                            .button(rel)
                            .icon(entry_icon(path, false, false))
                            .ghost()
                            .small()
                            .w_fill()
                            .clicked();
                        if clicked {
                            pick = Some(PalettePick::File(path.clone()));
                        } else if submitted && first {
                            pick = Some(PalettePick::File(path.clone()));
                        }
                        first = false;
                    }
                }
            });
        });
        if let Some(pick) = pick {
            self.apply_palette(ui, pick);
        } else {
            self.dialog = Some(Dialog::Palette { kind, query });
        }
    }

    fn apply_palette(&mut self, ui: &mut Ui<'_>, pick: PalettePick) {
        match pick {
            PalettePick::Command(cmd) => {
                self.dialog = None;
                self.run_command(ui, cmd);
                if self.dialog.is_none() {
                    ui.close_dialog(DIALOG);
                }
            }
            PalettePick::File(path) => {
                self.dialog = None;
                ui.close_dialog(DIALOG);
                self.open_path(ui, &path);
                self.editor_focus = true;
            }
        }
    }

    fn jump_line(&mut self, line: &str) {
        let Some(index) = self.active else {
            self.status = "Open a source file to go to a line.".into();
            return;
        };
        if self.active_is_waveform() {
            self.status = "Switch to Text to go to a line.".into();
            return;
        }
        let Ok(number) = line.trim().parse::<usize>() else {
            self.status = "Enter a line number.".into();
            return;
        };
        if number == 0 {
            self.status = "Line numbers start at 1.".into();
            return;
        }
        let at = editor::line_byte(&self.open[index].content, number);
        self.open[index].cursor = at;
        self.pending_select = Some(at..at);
        self.editor_focus = true;
        self.status = format!("Line {number}");
    }

    fn apply_dialog(&mut self, ui: &Ui<'_>, dialog: Dialog) {
        match dialog {
            Dialog::NewFile { name } => self.create_file(ui, &name),
            Dialog::NewFolder { name } => self.create_folder(&name),
            Dialog::RenameFile { from, name } => self.rename_selected(&from, &name),
            Dialog::DeleteFile { paths } => {
                for path in paths {
                    self.delete_selected(&path);
                }
            }
            Dialog::Find { query } => {
                self.search_query = query;
                self.find_next();
            }
            Dialog::About
            | Dialog::ChooseLanguage { .. }
            | Dialog::Welcome
            | Dialog::Palette { .. } => {}
            Dialog::GoToLine { line } => self.jump_line(&line),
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
        match self
            .active_path()
            .cloned()
            .filter(|path| is_wave_path(path))
        {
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
        match std::thread::Builder::new()
            .name("xezim".into())
            .spawn(move || {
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
        match std::thread::Builder::new()
            .name("xezim".into())
            .spawn(move || {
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
                self.waveforms.insert(path.clone(), WaveStatus::Error(err));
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
            let root = project.root.clone();
            self.tree = Some(project.refresh_tree());
            self.files_index = project::list_workspace_files(&root);
        }
        self.files_query_done.clear();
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
        self.tree = Some(tree);
        self.explorer_multi.clear();
        self.note_explorer(project.root.clone());
        let language = project.language;
        let root = project.root.clone();
        self.project = Some(project);
        project::remember_project(self.project.as_ref().unwrap());
        self.recent = project::load_recent();
        self.files_index = project::list_workspace_files(&root);
        self.files_query.clear();
        self.files_query_done.clear();
        self.hits.clear();
        self.side = SideView::Explorer;
        self.sidebar_visible = true;
        if matches!(
            self.dialog,
            Some(Dialog::Welcome) | Some(Dialog::Palette { .. })
        ) {
            self.dialog = None;
        }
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
        self.explorer_multi.clear();
        self.expanded.clear();
        self.open.clear();
        self.sessions.clear();
        self.gesture = editor::Gesture::None;
        self.editor_view = None;
        self.active = None;
        self.waveforms.clear();
        self.pending_select = None;
        self.files_index.clear();
        self.files_query.clear();
        self.files_query_done.clear();
        self.hits.clear();
        self.side = SideView::Explorer;
        self.sidebar_visible = true;
        self.recent = project::load_recent();
        self.dialog = Some(Dialog::Welcome);
        self.status = "No folder open".into();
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
        self.expand_to(path);
        self.note_explorer(path.to_path_buf());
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
        self.waveforms.insert(path_buf.clone(), WaveStatus::Loading);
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

    fn reload_wave(&mut self, ui: &Ui<'_>, path: &Path) {
        self.waveforms.remove(path);
        self.status = format!("Reloading waveform {}…", path.display());
        self.ensure_wave_loaded(ui, path);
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

    /// Files in the explorer selection. A lone selected file is included when the set is empty.
    fn selected_files(&self) -> Vec<PathBuf> {
        if !self.explorer_multi.is_empty() {
            let mut paths: Vec<_> = self
                .explorer_multi
                .iter()
                .filter(|path| path.is_file())
                .cloned()
                .collect();
            paths.sort();
            return paths;
        }
        self.file_target().into_iter().collect()
    }

    fn single_file_target(&self) -> Option<PathBuf> {
        let files = self.selected_files();
        if files.len() == 1 {
            Some(files[0].clone())
        } else {
            None
        }
    }

    /// Every selected path when `path` is one of them, otherwise just `path`.
    fn selection_touching(&self, path: &Path) -> Vec<PathBuf> {
        if self.explorer_multi.contains(path) && self.explorer_multi.len() > 1 {
            let mut paths: Vec<_> = self.explorer_multi.iter().cloned().collect();
            paths.sort();
            paths
        } else {
            vec![path.to_path_buf()]
        }
    }

    /// Selected files when `path` is part of that selection, otherwise `path` if it is a file.
    fn files_touching(&self, path: &Path) -> Vec<PathBuf> {
        if self.explorer_multi.contains(path) && self.explorer_multi.len() > 1 {
            self.selected_files()
        } else if path.is_file() {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        }
    }

    fn note_explorer(&mut self, path: PathBuf) {
        if !self.explorer_multi.contains(&path) {
            self.explorer_multi.clear();
            self.explorer_multi.insert(path.clone());
        }
        self.explorer_sel = Some(path);
    }

    fn show_rename(&mut self) {
        match self.single_file_target() {
            Some(path) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.dialog = Some(Dialog::RenameFile { from: path, name });
            }
            None => {
                if self.selected_files().len() > 1 {
                    self.log_err("Select a single file to rename.");
                } else {
                    self.log_err("Select a file to rename.");
                }
            }
        }
    }

    fn show_delete(&mut self) {
        let paths = self.selected_files();
        if paths.is_empty() {
            self.log_err("Select a file to delete.");
        } else {
            self.dialog = Some(Dialog::DeleteFile { paths });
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
                self.explorer_multi.remove(from);
                self.note_explorer(dest.clone());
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
                self.explorer_multi.remove(path);
                if self.explorer_sel.as_deref() == Some(path) {
                    self.explorer_sel = self.explorer_multi.iter().next().cloned();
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
        self.note_explorer(path.clone());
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

    fn expand_to(&mut self, path: &Path) {
        let Some(root) = self.project_root() else {
            return;
        };
        let mut current = if path.is_dir() {
            path.to_path_buf()
        } else {
            match path.parent() {
                Some(parent) => parent.to_path_buf(),
                None => return,
            }
        };
        loop {
            if current.as_os_str().is_empty() || !current.starts_with(&root) {
                break;
            }
            if current != root {
                self.expanded.insert(current.clone());
            }
            if current == root {
                break;
            }
            let Some(parent) = current.parent() else {
                break;
            };
            if parent == current {
                break;
            }
            current = parent.to_path_buf();
        }
    }
}

fn show_entry(
    tree: &mut TreeUi<'_, '_, PathBuf>,
    node: &TreeNode,
    open_dirs: &BTreeSet<PathBuf>,
    root: &Path,
    act: &mut ExplorerAct,
) {
    let icon = entry_icon(&node.path, node.is_dir, open_dirs.contains(&node.path));
    let item = tree.item(node.path.clone(), &node.name).icon(icon);
    let response = if node.is_dir {
        item.children(|tree| {
            for child in &node.children {
                show_entry(tree, child, open_dirs, root, act);
            }
        })
    } else {
        item.show()
    };
    if !node.is_dir && (response.double_clicked() || response.submitted()) {
        act.open = Some(node.path.clone());
    }
    let path = node.path.clone();
    let is_dir = node.is_dir;
    tree.ui().context_menu(&response).children(|ui| {
        if !is_dir && ui.menu_item("Open").icon(IconName::FileOpen).clicked() {
            act.open = Some(path.clone());
        }
        if ui.menu_item("Copy Path").icon(IconName::Copy).clicked() {
            act.copy = Some(path.display().to_string());
            act.copy_path = Some(path.clone());
            act.copy_relative = false;
        }
        if ui
            .menu_item("Copy Relative Path")
            .icon(IconName::Link)
            .clicked()
        {
            act.copy = Some(project::relative_display(root, &path));
            act.copy_path = Some(path.clone());
            act.copy_relative = true;
        }
        ui.menu_separator();
        if ui.menu_item("New File…").icon(IconName::FilePlus).clicked() {
            act.new_file_at = Some(path.clone());
        }
        if ui
            .menu_item("New Folder…")
            .icon(IconName::FolderPlus)
            .clicked()
        {
            act.new_folder_at = Some(path.clone());
        }
        if !is_dir {
            ui.menu_separator();
            if ui.menu_item("Rename…").icon(IconName::Edit).clicked() {
                act.rename = Some(path.clone());
            }
            if ui
                .menu_item("Delete…")
                .icon(IconName::Trash)
                .danger()
                .clicked()
            {
                act.delete = Some(path.clone());
            }
        }
    });
}

fn containing_dir(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf())
    }
}

fn wave_toolbar(ui: &mut Ui<'_>, wave: &mut WaveView) -> Vec<WaveNotice> {
    let mut notices = Vec::new();
    let selected = wave.has_selection();
    let measure = wave.has_measure();
    let scopes = wave.scopes_open();
    let radix = wave.radix_label();
    let height = wave.height_label();
    let move_up = format!("Move up ({})", welcome::shortcut_text("mod-up"));
    let move_down = format!("Move down ({})", welcome::shortcut_text("mod-down"));
    let mut cmd = None;
    ui.scroll()
        .flex_row()
        .h(40)
        .w_fill()
        .items_center()
        .gap(2)
        .px(6)
        .children(|ui| {
            if wave_icon(ui, "Zoom in (+)", IconName::ZoomIn, true, false) {
                cmd = Some(WaveCmd::ZoomIn);
            }
            if wave_icon(ui, "Zoom out (-)", IconName::ZoomOut, true, false) {
                cmd = Some(WaveCmd::ZoomOut);
            }
            if wave_icon(ui, "Zoom to fit (Shift+F)", IconName::Expand, true, false) {
                cmd = Some(WaveCmd::Fit);
            }
            if wave_icon(
                ui,
                "Zoom to measure (Ctrl-drag a range)",
                IconName::Crop,
                measure,
                false,
            ) {
                cmd = Some(WaveCmd::ZoomMeasure);
            }
            if wave_icon(ui, "Go to start (S)", IconName::SkipBack, true, false) {
                cmd = Some(WaveCmd::GoStart);
            }
            if wave_icon(ui, "Page left", IconName::ChevronsLeft, true, false) {
                cmd = Some(WaveCmd::Pan(-4));
            }
            if wave_icon(ui, "Step left", IconName::ChevronLeft, true, false) {
                cmd = Some(WaveCmd::Pan(-1));
            }
            if wave_icon(ui, "Step right", IconName::ChevronRight, true, false) {
                cmd = Some(WaveCmd::Pan(1));
            }
            if wave_icon(ui, "Page right", IconName::ChevronsRight, true, false) {
                cmd = Some(WaveCmd::Pan(4));
            }
            if wave_icon(ui, "Go to end (E)", IconName::SkipForward, true, false) {
                cmd = Some(WaveCmd::GoEnd);
            }
            if wave_icon(ui, "Center cursor (Space)", IconName::Locate, true, false) {
                cmd = Some(WaveCmd::Center);
            }
            if wave_icon(ui, "Previous edge (H)", IconName::Rewind, true, false) {
                cmd = Some(WaveCmd::Edge {
                    next: false,
                    skip_zero: false,
                });
            }
            if wave_icon(ui, "Next edge (L)", IconName::FastForward, true, false) {
                cmd = Some(WaveCmd::Edge {
                    next: true,
                    skip_zero: false,
                });
            }
            if wave_icon(ui, "Add marker (M)", IconName::Flag, true, false) {
                cmd = Some(WaveCmd::Marker);
            }
            if wave_icon(ui, "Clear markers", IconName::Trash, true, false) {
                cmd = Some(WaveCmd::ClearMarkers);
            }
            if wave_text(
                ui,
                &radix,
                "Cycle value format. Double-click a name, too.",
                selected,
            ) {
                cmd = Some(WaveCmd::CycleRadix);
            }
            if wave_text(ui, &height, "Trace height", selected) {
                cmd = Some(WaveCmd::CycleHeight);
            }
            if wave_icon(ui, &move_up, IconName::ChevronUp, selected, false) {
                cmd = Some(WaveCmd::Move(false));
            }
            if wave_icon(ui, &move_down, IconName::ChevronDown, selected, false) {
                cmd = Some(WaveCmd::Move(true));
            }
            if wave_icon(
                ui,
                "Hide signal (Delete)",
                IconName::EyeOff,
                selected,
                false,
            ) {
                cmd = Some(WaveCmd::Hide);
            }
            if wave_icon(ui, "Show all signals", IconName::Eye, true, false) {
                cmd = Some(WaveCmd::ShowAll);
            }
            if wave_icon(ui, "Add divider (D)", IconName::Divider, true, false) {
                cmd = Some(WaveCmd::Divider);
            }
            if wave_icon(ui, "Scopes", IconName::ListTree, true, scopes) {
                cmd = Some(WaveCmd::ToggleScopes);
            }
            if wave_icon(ui, "Reload waveform (R)", IconName::Refresh, true, false) {
                cmd = Some(WaveCmd::Reload);
            }
        });
    if let Some(cmd) = cmd {
        if let Some(notice) = wave.apply(cmd) {
            notices.push(notice);
        }
    }
    notices
}

fn wave_menu(ui: &mut Ui<'_>, status: Option<&WaveStatus>, response: &Response) -> Option<WaveCmd> {
    let Some(WaveStatus::Ready(wave)) = status else {
        return None;
    };
    let radix = wave.selected_radix();
    let mut cmd = None;
    ui.context_menu(response).children(|ui| {
        if ui.menu_item("Zoom In").icon(IconName::ZoomIn).clicked() {
            cmd = Some(WaveCmd::ZoomIn);
        }
        if ui.menu_item("Zoom Out").icon(IconName::ZoomOut).clicked() {
            cmd = Some(WaveCmd::ZoomOut);
        }
        if ui.menu_item("Zoom to Fit").icon(IconName::Expand).clicked() {
            cmd = Some(WaveCmd::Fit);
        }
        if ui
            .menu_item("Zoom to Measure")
            .icon(IconName::Crop)
            .clicked()
        {
            cmd = Some(WaveCmd::ZoomMeasure);
        }
        ui.menu_separator();
        if ui
            .menu_item("Go to Start")
            .icon(IconName::SkipBack)
            .clicked()
        {
            cmd = Some(WaveCmd::GoStart);
        }
        if ui
            .menu_item("Go to End")
            .icon(IconName::SkipForward)
            .clicked()
        {
            cmd = Some(WaveCmd::GoEnd);
        }
        if ui
            .menu_item("Center Cursor")
            .icon(IconName::Locate)
            .clicked()
        {
            cmd = Some(WaveCmd::Center);
        }
        if ui
            .menu_item("Previous Edge")
            .icon(IconName::Rewind)
            .clicked()
        {
            cmd = Some(WaveCmd::Edge {
                next: false,
                skip_zero: false,
            });
        }
        if ui
            .menu_item("Next Edge")
            .icon(IconName::FastForward)
            .clicked()
        {
            cmd = Some(WaveCmd::Edge {
                next: true,
                skip_zero: false,
            });
        }
        ui.menu_separator();
        if ui.menu_item("Add Marker").icon(IconName::Flag).clicked() {
            cmd = Some(WaveCmd::Marker);
        }
        if ui
            .menu_item("Clear Markers")
            .icon(IconName::Trash)
            .clicked()
        {
            cmd = Some(WaveCmd::ClearMarkers);
        }
        let _ = ui.submenu("Format").icon(IconName::Format).children(|ui| {
            for item in Radix::ALL {
                if ui
                    .menu_item(item.label())
                    .checked(radix == Some(item))
                    .clicked()
                {
                    cmd = Some(WaveCmd::SetRadix(item));
                }
            }
        });
        ui.menu_separator();
        if ui.menu_item("Hide Signal").icon(IconName::EyeOff).clicked() {
            cmd = Some(WaveCmd::Hide);
        }
        if ui.menu_item("Show All").icon(IconName::Eye).clicked() {
            cmd = Some(WaveCmd::ShowAll);
        }
        if ui
            .menu_item("Add Divider")
            .icon(IconName::Divider)
            .clicked()
        {
            cmd = Some(WaveCmd::Divider);
        }
        if ui.menu_item("Copy Value").icon(IconName::Copy).clicked() {
            cmd = Some(WaveCmd::Copy);
        }
        if ui.menu_item("Reload").icon(IconName::Refresh).clicked() {
            cmd = Some(WaveCmd::Reload);
        }
    });
    cmd
}

fn wave_input(ui: &Ui<'_>, response: &Response, dialog: bool) -> WaveInput {
    let rect = response.rect();
    let input = ui.input();
    WaveInput {
        w: rect.w,
        h: rect.h,
        local: input.pointer.map(|(x, y)| (x - rect.x, y - rect.y)),
        hovered: response.hovered(),
        pressed: input.pressed && response.hovered(),
        released: response.released(),
        down: input.down,
        double: response.clicks() >= 2,
        middle_pressed: input.middle_pressed && response.hovered(),
        middle_down: input.middle_down,
        middle_released: input.middle_released,
        shift: input.shift,
        command: input.command,
        scroll: input.scroll,
        scroll_x: input.scroll_x,
        notches: input.scroll_notches,
        focused: response.focused() && !dialog,
        keys: input.keys.clone(),
        shortcuts: input.shortcuts.clone(),
    }
}

fn wave_icon(ui: &mut Ui<'_>, label: &str, icon: IconName, enabled: bool, on: bool) -> bool {
    let mut button = ui.button(label).icon(icon).icon_only().small();
    if enabled && !on {
        button = button.ghost();
    }
    if !enabled {
        button = button.disabled(true);
    }
    button.tooltip(label).clicked()
}

fn wave_text(ui: &mut Ui<'_>, label: &str, tip: &str, enabled: bool) -> bool {
    let mut button = ui.button(label).small().ghost();
    if !enabled {
        button = button.disabled(true);
    }
    button.tooltip(tip).clicked()
}

fn activity_button(ui: &mut Ui<'_>, label: &str, icon: IconName, on: bool, shortcut: &str) -> bool {
    let mut button = ui.button(label).icon(icon).icon_only().small();
    if !on {
        button = button.ghost();
    }
    let keys = welcome::shortcut_text(shortcut);
    let tip = if keys.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({keys})")
    };
    button.tooltip(tip).clicked()
}

fn command_catalog() -> &'static [CommandEntry] {
    const CATALOG: &[CommandEntry] = &[
        CommandEntry {
            label: "Open Folder…",
            icon: IconName::FolderOpen,
            cmd: Cmd::OpenProject,
        },
        CommandEntry {
            label: "New Verilog Project…",
            icon: IconName::FilePlus,
            cmd: Cmd::NewVerilog,
        },
        CommandEntry {
            label: "New VHDL Project…",
            icon: IconName::Braces,
            cmd: Cmd::NewVhdl,
        },
        CommandEntry {
            label: "Welcome",
            icon: IconName::Home,
            cmd: Cmd::Welcome,
        },
        CommandEntry {
            label: "Verilog Half Adder",
            icon: IconName::FileCode,
            cmd: Cmd::SampleVerilog,
        },
        CommandEntry {
            label: "VHDL Half Adder",
            icon: IconName::Braces,
            cmd: Cmd::SampleVhdl,
        },
        CommandEntry {
            label: "Go to File…",
            icon: IconName::File,
            cmd: Cmd::QuickOpen,
        },
        CommandEntry {
            label: "Go to Line…",
            icon: IconName::Hash,
            cmd: Cmd::GoToLine,
        },
        CommandEntry {
            label: "Find…",
            icon: IconName::Search,
            cmd: Cmd::Find,
        },
        CommandEntry {
            label: "Find in Files…",
            icon: IconName::Search,
            cmd: Cmd::FindInFiles,
        },
        CommandEntry {
            label: "Show All Commands",
            icon: IconName::Keyboard,
            cmd: Cmd::CommandPalette,
        },
        CommandEntry {
            label: "Run Simulation",
            icon: IconName::Play,
            cmd: Cmd::Run,
        },
        CommandEntry {
            label: "New File…",
            icon: IconName::FilePlus,
            cmd: Cmd::NewFile,
        },
        CommandEntry {
            label: "New Folder…",
            icon: IconName::FolderPlus,
            cmd: Cmd::NewFolder,
        },
        CommandEntry {
            label: "Save",
            icon: IconName::Save,
            cmd: Cmd::Save,
        },
        CommandEntry {
            label: "Save All",
            icon: IconName::Save,
            cmd: Cmd::SaveAll,
        },
        CommandEntry {
            label: "Close Editor",
            icon: IconName::Close,
            cmd: Cmd::CloseTab,
        },
        CommandEntry {
            label: "Close Folder",
            icon: IconName::CollapseLeft,
            cmd: Cmd::CloseProject,
        },
        CommandEntry {
            label: "Explorer",
            icon: IconName::Files,
            cmd: Cmd::ViewExplorer,
        },
        CommandEntry {
            label: "Search",
            icon: IconName::Search,
            cmd: Cmd::ViewSearch,
        },
        CommandEntry {
            label: "Run",
            icon: IconName::Play,
            cmd: Cmd::ViewRun,
        },
        CommandEntry {
            label: "Toggle Primary Side Bar",
            icon: IconName::Sidebar,
            cmd: Cmd::ToggleSidebar,
        },
        CommandEntry {
            label: "Toggle Panel",
            icon: IconName::CollapseDown,
            cmd: Cmd::ToggleOutput,
        },
        CommandEntry {
            label: "Collapse Folders in Explorer",
            icon: IconName::CollapseAll,
            cmd: Cmd::Collapse,
        },
        CommandEntry {
            label: "Refresh Explorer",
            icon: IconName::Refresh,
            cmd: Cmd::Refresh,
        },
        CommandEntry {
            label: "Anonymize VCD",
            icon: IconName::EyeOff,
            cmd: Cmd::Anon,
        },
        CommandEntry {
            label: "Convert to SAIF",
            icon: IconName::FileData,
            cmd: Cmd::Saif,
        },
        CommandEntry {
            label: "Open Text Editor",
            icon: IconName::FileText,
            cmd: Cmd::ViewText,
        },
        CommandEntry {
            label: "Open Waveform",
            icon: IconName::Diagram,
            cmd: Cmd::ViewWave,
        },
        CommandEntry {
            label: "Color Theme: Dark",
            icon: IconName::Moon,
            cmd: Cmd::ThemeDark,
        },
        CommandEntry {
            label: "Color Theme: Light",
            icon: IconName::Sun,
            cmd: Cmd::ThemeLight,
        },
        CommandEntry {
            label: "Copy Path",
            icon: IconName::Copy,
            cmd: Cmd::CopyPath,
        },
        CommandEntry {
            label: "Reveal in Explorer",
            icon: IconName::Files,
            cmd: Cmd::Reveal,
        },
        CommandEntry {
            label: "Rename…",
            icon: IconName::Edit,
            cmd: Cmd::Rename,
        },
        CommandEntry {
            label: "Delete…",
            icon: IconName::Trash,
            cmd: Cmd::Delete,
        },
        CommandEntry {
            label: "Open File…",
            icon: IconName::FileOpen,
            cmd: Cmd::OpenFile,
        },
        CommandEntry {
            label: "About",
            icon: IconName::Info,
            cmd: Cmd::About,
        },
    ];
    CATALOG
}

fn text_matches(label: &str, query: &str) -> bool {
    let query = query.trim();
    query.is_empty()
        || label
            .to_ascii_lowercase()
            .contains(&query.to_ascii_lowercase())
}

fn rank_text(label: &str, query: &str) -> u8 {
    let label = label.to_ascii_lowercase();
    let query = query.trim().to_ascii_lowercase();
    if label.starts_with(&query) {
        0
    } else {
        1
    }
}

fn rank_file(rel: &str, query: &str) -> u8 {
    let rel = rel.to_ascii_lowercase();
    let query = query.trim().to_ascii_lowercase();
    let name = rel.rsplit(['/', '\\']).next().unwrap_or(&rel);
    if name.starts_with(&query) {
        0
    } else if name.contains(&query) {
        1
    } else {
        2
    }
}

fn dialog_title(dialog: &Dialog) -> String {
    match dialog {
        Dialog::NewFile { .. } => "New file".into(),
        Dialog::NewFolder { .. } => "New folder".into(),
        Dialog::RenameFile { .. } => "Rename".into(),
        Dialog::DeleteFile { paths } if paths.len() > 1 => "Delete files".into(),
        Dialog::DeleteFile { .. } => "Delete file".into(),
        Dialog::Find { .. } => "Find".into(),
        Dialog::About => "About Verilog IDE".into(),
        Dialog::NewProject { language, .. } => format!("New {} project", language.label()),
        Dialog::ChooseLanguage { .. } => "Choose a project type".into(),
        Dialog::Welcome => "Welcome".into(),
        Dialog::Palette { kind, .. } => match kind {
            PaletteKind::Commands => "Command Palette".into(),
            PaletteKind::Files => "Go to File".into(),
        },
        Dialog::GoToLine { .. } => "Go to Line".into(),
    }
}

fn fill_dialog(ui: &mut Ui<'_>, dialog: &mut Dialog, action: &mut DialogAction) {
    match dialog {
        Dialog::NewFile { name } | Dialog::NewFolder { name } => prompt(ui, name, "Create", action),
        Dialog::RenameFile { name, .. } => prompt(ui, name, "Rename", action),
        Dialog::Find { query } => prompt(ui, query, "Find", action),
        Dialog::GoToLine { line } => prompt(ui, line, "Go", action),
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
        Dialog::DeleteFile { paths } => {
            if paths.len() == 1 {
                let name = paths[0]
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("this file");
                ui.text(format!("{name} will be removed from disk."));
            } else {
                ui.text(format!("{} files will be removed from disk.", paths.len()));
                for path in paths.iter().take(8) {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("file");
                    ui.text(name).muted();
                }
                if paths.len() > 8 {
                    ui.text(format!("and {} more", paths.len() - 8)).muted();
                }
            }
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
            ui.text(format!(
                "{} opens the command palette. The activity bar switches Explorer, Search, and Run.",
                welcome::shortcut_text("mod-shift-p")
            ));
            if ui.button("Close").primary().clicked() {
                *action = DialogAction::Cancel;
            }
        }
        Dialog::Welcome | Dialog::Palette { .. } => {}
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
