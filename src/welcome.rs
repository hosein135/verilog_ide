//! Startup choices: new project, open folder, sample, and recent folders.

use crate::icons::language_icon;
use crate::language::ProjectLanguage;
use crate::project::ProjectRecord;
use cpui::{IconName, Shortcut, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartChoice {
    None,
    New(ProjectLanguage),
    OpenFolder,
    Sample(ProjectLanguage),
    Recent(usize),
    Dismiss,
}

pub fn shortcut_text(spec: &str) -> String {
    Shortcut::parse(spec)
        .map(|shortcut| shortcut.to_string())
        .unwrap_or_default()
}

/// Draws the startup actions. `wide` splits actions and recent folders into two columns.
pub fn start_panel(
    ui: &mut Ui<'_>,
    recent: &[ProjectRecord],
    wide: bool,
    allow_close: bool,
) -> StartChoice {
    let mut choice = StartChoice::None;
    if wide {
        ui.row().gap(36).items_start().children(|ui| {
            ui.column().w(300).gap(6).children(|ui| {
                take(&mut choice, primary_actions(ui, false));
            });
            ui.column().w(340).gap(6).children(|ui| {
                take(&mut choice, recent_list(ui, recent));
                shortcuts(ui);
            });
        });
    } else {
        ui.column().gap(8).children(|ui| {
            take(&mut choice, primary_actions(ui, allow_close));
            take(&mut choice, recent_list(ui, recent));
            shortcuts(ui);
        });
    }
    choice
}

fn take(choice: &mut StartChoice, next: StartChoice) {
    if next != StartChoice::None {
        *choice = next;
    }
}

fn primary_actions(ui: &mut Ui<'_>, allow_close: bool) -> StartChoice {
    let mut choice = StartChoice::None;
    section(ui, "Start");
    if action(ui, "New Verilog Project", IconName::FilePlus, false) {
        choice = StartChoice::New(ProjectLanguage::Verilog);
    }
    if action(ui, "New VHDL Project", IconName::Braces, false) {
        choice = StartChoice::New(ProjectLanguage::Vhdl);
    }
    if action(ui, "Open Folder", IconName::FolderOpen, true) {
        choice = StartChoice::OpenFolder;
    }
    ui.text("The folder you open becomes the project.")
        .text_sm()
        .muted();

    section(ui, "Samples");
    if action(ui, "Verilog half adder", IconName::FileCode, false) {
        choice = StartChoice::Sample(ProjectLanguage::Verilog);
    }
    if action(ui, "VHDL half adder", IconName::Braces, false) {
        choice = StartChoice::Sample(ProjectLanguage::Vhdl);
    }
    if allow_close && action(ui, "Close", IconName::Close, false) {
        choice = StartChoice::Dismiss;
    }
    choice
}

fn recent_list(ui: &mut Ui<'_>, recent: &[ProjectRecord]) -> StartChoice {
    let mut choice = StartChoice::None;
    section(ui, "Recent");
    if recent.is_empty() {
        ui.text("Folders you open are listed here.")
            .text_sm()
            .muted();
        return choice;
    }
    for (index, item) in recent.iter().take(6).enumerate() {
        let label = format!("{}  ·  {}", item.name, item.language.label());
        let button = ui
            .button(label)
            .icon(language_icon(item.language))
            .ghost()
            .w_fill()
            .tooltip(item.root.display().to_string());
        if button.clicked() {
            choice = StartChoice::Recent(index);
        }
    }
    choice
}

fn shortcuts(ui: &mut Ui<'_>) {
    section(ui, "Shortcuts");
    hint(ui, "mod-shift-p", "Show All Commands");
    hint(ui, "mod-p", "Go to File");
    hint(ui, "mod-o", "Open Folder");
    hint(ui, "f5", "Run Simulation");
}

fn section(ui: &mut Ui<'_>, title: &str) {
    ui.text(title).font_bold();
}

fn action(ui: &mut Ui<'_>, label: &str, icon: IconName, primary: bool) -> bool {
    let button = ui.button(label).icon(icon).w_fill();
    let button = if primary {
        button.primary()
    } else {
        button.ghost()
    };
    button.clicked()
}

fn hint(ui: &mut Ui<'_>, spec: &str, label: &str) {
    ui.row().w_fill().gap(12).children(|ui| {
        ui.text(shortcut_text(spec)).text_sm();
        ui.text(label).text_sm().muted();
    });
}

#[cfg(test)]
mod tests {
    use super::StartChoice;

    #[test]
    fn none_is_distinct_from_a_choice() {
        assert_ne!(StartChoice::None, StartChoice::OpenFolder);
        assert_ne!(StartChoice::None, StartChoice::Dismiss);
    }
}
