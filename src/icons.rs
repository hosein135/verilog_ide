//! File-type icons for the explorer, tabs, and quick open.

use crate::language::ProjectLanguage;
use cpui::IconName;
use std::path::Path;

/// Icon for a file or folder. Open folders use the open-folder glyph.
pub fn entry_icon(path: &Path, is_dir: bool, open: bool) -> IconName {
    if is_dir {
        return if open {
            IconName::FolderOpen
        } else {
            IconName::Folder
        };
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match name.as_str() {
        "makefile" | "dockerfile" => return IconName::FileConfig,
        "license" | "licence" | "copying" => return IconName::FileLicense,
        "readme" => return IconName::FileInfo,
        "cargo.toml" | "package.json" => return IconName::FilePackage,
        _ => {}
    }
    match extension(path) {
        "v" | "sv" | "vh" | "svh" | "vl" | "vams" => IconName::FileCode,
        "vhd" | "vhdl" => IconName::Braces,
        "vcd" | "fst" | "ghw" | "saif" => IconName::FileData,
        "json" => IconName::FileJson,
        "md" | "markdown" => IconName::FileMarkdown,
        "toml" | "yaml" | "yml" | "ini" | "cfg" => IconName::FileConfig,
        "txt" | "log" | "csv" => IconName::FileText,
        "sh" | "bash" | "ps1" | "bat" | "cmd" => IconName::FileShell,
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" => IconName::FileImage,
        "zip" | "gz" | "tgz" | "tar" => IconName::FileArchive,
        "lock" => IconName::FileLock,
        "rs" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "hpp" => IconName::FileCode,
        _ => IconName::File,
    }
}

pub fn language_icon(language: ProjectLanguage) -> IconName {
    match language {
        ProjectLanguage::Verilog => IconName::FileCode,
        ProjectLanguage::Vhdl => IconName::Braces,
    }
}

fn extension(path: &Path) -> &str {
    path.extension().and_then(|ext| ext.to_str()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::entry_icon;
    use cpui::IconName;
    use std::path::Path;

    #[test]
    fn icons_follow_the_file_type() {
        assert_eq!(entry_icon(Path::new("src"), true, false), IconName::Folder);
        assert_eq!(
            entry_icon(Path::new("src"), true, true),
            IconName::FolderOpen
        );
        assert_eq!(
            entry_icon(Path::new("half_adder.v"), false, false),
            IconName::FileCode
        );
        assert_eq!(
            entry_icon(Path::new("half_adder.VHD"), false, false),
            IconName::Braces
        );
        assert_eq!(
            entry_icon(Path::new("dump.vcd"), false, false),
            IconName::FileData
        );
        assert_eq!(
            entry_icon(Path::new("notes.md"), false, false),
            IconName::FileMarkdown
        );
        assert_eq!(
            entry_icon(Path::new("Cargo.toml"), false, false),
            IconName::FilePackage
        );
    }
}
