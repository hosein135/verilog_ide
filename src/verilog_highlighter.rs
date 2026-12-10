//! Verilog, SystemVerilog, and VHDL syntax spans for the CPUI text editor.

use cpui::Color;
use std::ops::Range;
use std::path::Path;

const KEYWORDS: &[&str] = &[
    "alias",
    "always",
    "always_comb",
    "always_ff",
    "always_latch",
    "and",
    "assign",
    "automatic",
    "begin",
    "bind",
    "buf",
    "bufif0",
    "bufif1",
    "case",
    "casex",
    "casez",
    "cell",
    "cmos",
    "deassign",
    "default",
    "defparam",
    "disable",
    "edge",
    "else",
    "end",
    "endcase",
    "endfunction",
    "endgenerate",
    "endmodule",
    "endprimitive",
    "endspecify",
    "endtable",
    "endtask",
    "event",
    "for",
    "force",
    "forever",
    "fork",
    "function",
    "generate",
    "genvar",
    "highz0",
    "highz1",
    "if",
    "ifnone",
    "initial",
    "inout",
    "input",
    "integer",
    "join",
    "join_any",
    "join_none",
    "large",
    "localparam",
    "macromodule",
    "medium",
    "module",
    "nand",
    "negedge",
    "nmos",
    "nor",
    "not",
    "notif0",
    "notif1",
    "or",
    "output",
    "parameter",
    "pmos",
    "posedge",
    "primitive",
    "pull0",
    "pull1",
    "pulldown",
    "pullup",
    "rcmos",
    "real",
    "realtime",
    "reg",
    "release",
    "repeat",
    "return",
    "rnmos",
    "rpmos",
    "rtran",
    "rtranif0",
    "rtranif1",
    "scalared",
    "signed",
    "small",
    "specify",
    "specparam",
    "strong0",
    "strong1",
    "supply0",
    "supply1",
    "table",
    "task",
    "time",
    "tran",
    "tranif0",
    "tranif1",
    "tri",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
    "unsigned",
    "until",
    "until_with",
    "use",
    "vectored",
    "wait",
    "wand",
    "weak0",
    "weak1",
    "while",
    "wire",
    "with",
    "wor",
    "xnor",
    "xor",
    // Common SystemVerilog
    "logic",
    "bit",
    "byte",
    "int",
    "longint",
    "shortint",
    "typedef",
    "struct",
    "enum",
    "interface",
    "endinterface",
    "class",
    "endclass",
    "package",
    "endpackage",
    "import",
    "export",
    "virtual",
    "static",
    "const",
    "unique",
    "priority",
    "assert",
    "property",
];

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Comment,
    Directive,
    String,
    Number,
    Keyword,
    SystemTask,
    Operator,
}

#[derive(Debug, Clone, Copy)]
pub struct Highlight(TokenKind);

impl Highlight {
    fn color(self) -> Color {
        match self.0 {
            TokenKind::Comment => Color {
                r: 0.34,
                g: 0.46,
                b: 0.40,
                a: 1.0,
            },
            TokenKind::Directive => Color {
                r: 0.05,
                g: 0.40,
                b: 0.52,
                a: 1.0,
            },
            TokenKind::String => Color {
                r: 0.62,
                g: 0.32,
                b: 0.05,
                a: 1.0,
            },
            TokenKind::Number => Color {
                r: 0.08,
                g: 0.45,
                b: 0.28,
                a: 1.0,
            },
            TokenKind::Keyword => Color {
                r: 0.68,
                g: 0.26,
                b: 0.08,
                a: 1.0,
            },
            TokenKind::SystemTask => Color {
                r: 0.12,
                g: 0.32,
                b: 0.66,
                a: 1.0,
            },
            TokenKind::Operator => Color {
                r: 0.25,
                g: 0.32,
                b: 0.38,
                a: 1.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ParseState {
    block_comment: bool,
    string: bool,
}

/// Byte ranges in `text` that should be colored. VHDL files use VHDL keywords.
pub fn highlight_spans(text: &str, vhdl: bool) -> Vec<(Range<usize>, Color)> {
    let mut state = ParseState::default();
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        for (range, highlight) in highlight_line(body, &mut state, false, vhdl) {
            out.push((offset + range.start..offset + range.end, highlight.color()));
        }
        offset += line.len();
    }
    out
}

fn highlight_line(
    line: &str,
    state: &mut ParseState,
    rust: bool,
    vhdl: bool,
) -> Vec<(Range<usize>, Highlight)> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if state.block_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                push_span(&mut spans, i, end, TokenKind::Comment);
                i = end;
                state.block_comment = false;
            } else {
                push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
                break;
            }
            continue;
        }

        if state.string {
            if let Some(rel) = line[i..].find('"') {
                let end = i + rel + 1;
                push_span(&mut spans, i, end, TokenKind::String);
                i = end;
                state.string = false;
            } else {
                push_span(&mut spans, i, bytes.len(), TokenKind::String);
                break;
            }
            continue;
        }

        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        if vhdl && b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
            break;
        }

        if !vhdl && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
            break;
        }

        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                push_span(&mut spans, i, end, TokenKind::Comment);
                i = end;
            } else {
                push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
                state.block_comment = true;
                break;
            }
            continue;
        }

        if b == b'"' {
            state.string = true;
            i += 1;
            continue;
        }

        if b == b'`' && !rust {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Directive);
            continue;
        }

        if b == b'$' && !rust {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::SystemTask);
            continue;
        }

        if !rust && !vhdl && b == b'\'' && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            let start = i;
            i += 2;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'?')
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            continue;
        }

        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()))
        {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            continue;
        }

        if !rust && b == b'\'' && bytes.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
            let start = i;
            i += 2;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'?')
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            continue;
        }

        if rust && b == b'#' {
            let start = i;
            i += 1;
            if bytes.get(i) == Some(&b'[') {
                i += 1;
            }
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b':')
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Directive);
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let kind = if is_keyword(word, rust, vhdl) {
                TokenKind::Keyword
            } else {
                i = start + word.len();
                continue;
            };
            push_span(&mut spans, start, i, kind);
            continue;
        }

        if is_operator_byte(b) {
            push_span(&mut spans, i, i + 1, TokenKind::Operator);
            i += 1;
            continue;
        }

        i += 1;
    }

    merge_spans(spans)
}

fn push_span(
    spans: &mut Vec<(Range<usize>, Highlight)>,
    start: usize,
    end: usize,
    kind: TokenKind,
) {
    if start < end {
        spans.push((start..end, Highlight(kind)));
    }
}

fn merge_spans(spans: Vec<(Range<usize>, Highlight)>) -> Vec<(Range<usize>, Highlight)> {
    let mut merged: Vec<(Range<usize>, Highlight)> = Vec::new();
    for (range, highlight) in spans {
        if let Some((last_range, last_highlight)) = merged.last_mut() {
            if last_highlight.0 == highlight.0 && last_range.end == range.start {
                last_range.end = range.end;
                continue;
            }
        }
        merged.push((range, highlight));
    }
    merged
}

fn is_keyword(word: &str, rust: bool, vhdl: bool) -> bool {
    if rust {
        RUST_KEYWORDS.contains(&word)
    } else if vhdl {
        VHDL_KEYWORDS
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(word))
    } else {
        KEYWORDS.contains(&word)
    }
}

fn is_operator_byte(b: u8) -> bool {
    matches!(
        b,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'='
            | b'<'
            | b'>'
            | b'!'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'('
            | b')'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b';'
            | b':'
            | b','
            | b'.'
            | b'?'
    )
}

pub fn syntax_enabled_for_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("v" | "sv" | "vh" | "svh" | "vl" | "vhd" | "vhdl")
    )
}

pub fn vhdl_syntax_for_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("vhd" | "vhdl")
    )
}

const VHDL_KEYWORDS: &[&str] = &[
    "abs",
    "access",
    "after",
    "alias",
    "all",
    "and",
    "architecture",
    "array",
    "assert",
    "attribute",
    "begin",
    "block",
    "body",
    "buffer",
    "bus",
    "case",
    "component",
    "configuration",
    "constant",
    "disconnect",
    "downto",
    "else",
    "elsif",
    "end",
    "entity",
    "exit",
    "file",
    "for",
    "function",
    "generate",
    "generic",
    "group",
    "guarded",
    "if",
    "impure",
    "in",
    "inertial",
    "inout",
    "is",
    "label",
    "library",
    "linkage",
    "literal",
    "loop",
    "map",
    "mod",
    "nand",
    "new",
    "next",
    "nor",
    "not",
    "null",
    "of",
    "on",
    "open",
    "or",
    "others",
    "out",
    "package",
    "port",
    "postponed",
    "procedure",
    "process",
    "pure",
    "range",
    "record",
    "register",
    "reject",
    "rem",
    "report",
    "return",
    "rol",
    "ror",
    "select",
    "severity",
    "signal",
    "shared",
    "sla",
    "sll",
    "sra",
    "srl",
    "subtype",
    "then",
    "to",
    "transport",
    "type",
    "unaffected",
    "units",
    "until",
    "use",
    "variable",
    "wait",
    "when",
    "while",
    "with",
    "xnor",
    "xor",
];
