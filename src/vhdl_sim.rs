//! Simulate VHDL with the vendored [xezim](https://github.com/aionhw/xezim) library.
//!
//! The `vhd` branch lowers VHDL to SystemVerilog and runs that design in-process.
//! xezim writes a VCD only when the design calls `$dumpfile` / `$dumpvars`
//! (`--wave` turns those tasks on; `--fst` writes an FST instead). A small
//! SystemVerilog wrapper instantiates the testbench and dumps it, so the run
//! produces a `.vcd` directly.

use crate::project::{collect_vhdl_sources, OpenFile};
use crate::sim::{self, SimResult};
use std::path::{Path, PathBuf};

/// SystemVerilog top that only exists to call `$dumpfile` / `$dumpvars`.
const DUMP_TOP: &str = "__xezim_vcd";

#[derive(Debug, Clone)]
pub struct VhdlJob {
    pub root: PathBuf,
    pub top: String,
    pub sources: Vec<PathBuf>,
    pub expected_vcd: PathBuf,
}

impl VhdlJob {
    pub fn command_preview(&self) -> String {
        format!(
            "xezim --wave -s {} --max-time 1ms ({} file{})",
            self.top,
            self.sources.len(),
            if self.sources.len() == 1 { "" } else { "s" }
        )
    }
}

pub fn prepare_job(
    root: &Path,
    active: Option<&Path>,
    open: &[OpenFile],
) -> Result<VhdlJob, String> {
    let files = collect_vhdl_sources(root);
    if files.is_empty() {
        return Err("No VHDL sources (.vhd / .vhdl) in this project.".into());
    }
    let ordered = analyze_order(&files);
    let tb_path = pick_testbench(&ordered, active, open).ok_or_else(|| {
        "No VHDL testbench found. Add a *_tb.vhd file, or an entity whose name ends in _tb."
            .to_string()
    })?;
    let tb_src = read_open_or_disk(&tb_path, open)?;
    let top = pick_top_entity(&tb_path, &tb_src).ok_or_else(|| {
        format!("Could not find an entity in {}", tb_path.display())
    })?;
    let wave_stem = top.strip_suffix("_tb").unwrap_or(&top);
    let expected_vcd = root.join(format!("{wave_stem}.vcd"));
    Ok(VhdlJob {
        root: root.to_path_buf(),
        top,
        sources: ordered,
        expected_vcd,
    })
}

pub fn run_job(job: &VhdlJob) -> SimResult {
    sim::sim_session(|| run_vhdl_job(job))
}

fn run_vhdl_job(job: &VhdlJob) -> SimResult {
    struct ClearVhdl;
    impl Drop for ClearVhdl {
        fn drop(&mut self) {
            xezim_core::vhdl::configure(Vec::new());
        }
    }
    let _clear = ClearVhdl;

    let mut log = String::new();
    log.push_str(&format!("cwd: {}\n", job.root.display()));
    log.push_str(&format!("{}\n", job.command_preview()));

    let files: Vec<xezim_core::vhdl::VhdlFile> = job
        .sources
        .iter()
        .map(|path| xezim_core::vhdl::VhdlFile {
            path: path.to_string_lossy().replace('\\', "/"),
            library: "work".into(),
        })
        .collect();
    xezim_core::vhdl::configure(files);

    let vcd_lit = job.expected_vcd.to_string_lossy().replace('\\', "/");
    let entity = sv_ident(&job.top);
    let dump = format!(
        "module {DUMP_TOP};\n  {entity} dut();\n  initial begin\n    $dumpfile(\"{vcd_lit}\");\n    $dumpvars(0, dut);\n  end\nendmodule\n"
    );
    let include = job.root.to_string_lossy().into_owned();
    let dump_path = format!("{DUMP_TOP}.sv");

    xezim::compiler::simulator::set_wave_enabled(true);
    let sim = xezim::simulate_multi(
        &[dump],
        sim::MAX_TIME_NS,
        Some(DUMP_TOP),
        &[include],
        &[dump_path],
        None,
        false,
        None,
        None,
        &[],
        &[],
        None,
        &[],
        0,
        u64::MAX,
        None,
        &[],
        None,
        None,
        None,
        None,
        false,
    );

    match sim {
        Ok(sim) => {
            for line in &sim.output {
                if !line.message.is_empty() {
                    log.push_str(&line.message);
                    if !line.message.ends_with('\n') {
                        log.push('\n');
                    }
                }
            }
            let vcd = sim::vcd_looks_valid(&job.expected_vcd).then(|| job.expected_vcd.clone());
            match &vcd {
                Some(path) => log.push_str(&format!("VCD written: {}\n", path.display())),
                None => log.push_str("Simulation finished but no .vcd was found.\n"),
            }
            SimResult {
                ok: true,
                log,
                wave: vcd,
            }
        }
        Err(err) => {
            log.push_str(&err);
            if !err.ends_with('\n') {
                log.push('\n');
            }
            SimResult {
                ok: false,
                log,
                wave: None,
            }
        }
    }
}

/// The SystemVerilog name xezim gives a VHDL identifier.
fn sv_ident(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn analyze_order(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = files.to_vec();
    files.sort_by(|a, b| {
        let key = |path: &Path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let stripped = strip_comments(&text).to_ascii_lowercase();
            let package = stripped.contains("package ") && !stripped.contains("entity ");
            let tb = sim::is_testbench_filename(path);
            (tb, !package, path.to_path_buf())
        };
        key(a).cmp(&key(b))
    });
    files
}

fn pick_testbench(
    sources: &[PathBuf],
    active: Option<&Path>,
    open: &[OpenFile],
) -> Option<PathBuf> {
    let score_of = |path: &Path| -> i32 {
        let content = read_open_or_disk(path, open).unwrap_or_default();
        let mut score = 0;
        if sim::is_testbench_filename(path) {
            score += 8;
        }
        if entity_names(&content)
            .iter()
            .any(|name| sim::is_testbench_ident(name))
        {
            score += 4;
        }
        if content.to_ascii_lowercase().contains("finish") {
            score += 2;
        }
        score
    };
    if let Some(active) = active {
        if sources.iter().any(|path| path == active) && score_of(active) > 0 {
            return Some(active.to_path_buf());
        }
    }
    let mut best: Option<(i32, PathBuf)> = None;
    for path in sources {
        let score = score_of(path);
        if score <= 0 {
            continue;
        }
        if best.as_ref().is_none_or(|(have, _)| score > *have) {
            best = Some((score, path.clone()));
        }
    }
    best.map(|(_, path)| path)
}

fn pick_top_entity(path: &Path, content: &str) -> Option<String> {
    let names = entity_names(content);
    if names.is_empty() {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    if names.iter().any(|name| name == &stem) {
        return Some(stem);
    }
    names
        .iter()
        .rev()
        .find(|name| sim::is_testbench_ident(name))
        .cloned()
        .or_else(|| names.last().cloned())
}

fn entity_names(src: &str) -> Vec<String> {
    let stripped = strip_comments(src);
    let lower = stripped.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let key = b"entity";
    let mut names = Vec::new();
    let mut i = 0;
    while i + key.len() <= bytes.len() {
        if bytes[i..].starts_with(key) {
            let prev_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
            let next = i + key.len();
            let next_ok = next >= bytes.len() || !is_ident_byte(bytes[next]);
            if prev_ok && next_ok {
                let rest = lower[next..].trim_start();
                let name: String = rest
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    .collect();
                let after = rest[name.len()..].trim_start();
                let declares = after.starts_with("is")
                    && after
                        .as_bytes()
                        .get(2)
                        .is_none_or(|b| !is_ident_byte(*b));
                if !name.is_empty() && declares {
                    names.push(name);
                }
            }
        }
        i += 1;
    }
    names
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let (body, nl) = line
            .strip_suffix('\n')
            .map(|body| (body, "\n"))
            .unwrap_or((line, ""));
        if let Some(idx) = body.find("--") {
            let before = &body[..idx];
            if before.matches('"').count() % 2 == 0 {
                out.push_str(before);
                out.push_str(nl);
                continue;
            }
        }
        out.push_str(body);
        out.push_str(nl);
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn read_open_or_disk(path: &Path, open: &[OpenFile]) -> Result<String, String> {
    if let Some(file) = open.iter().find(|file| file.path == path) {
        return Ok(file.content.clone());
    }
    std::fs::read_to_string(path).map_err(|err| format!("Read {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{entity_names, prepare_job, run_job};
    use std::path::PathBuf;

    #[test]
    fn half_adder_entity_is_the_testbench() {
        let src = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("samples/half_adder_vhdl/half_adder_tb.vhd"),
        )
        .unwrap();
        assert_eq!(entity_names(&src), vec!["half_adder_tb".to_string()]);
    }

    #[test]
    fn half_adder_prepare_selects_tb_and_vcd() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/half_adder_vhdl");
        let job = prepare_job(&root, None, &[]).expect("prepare");
        assert_eq!(job.top, "half_adder_tb");
        assert_eq!(job.expected_vcd.file_name().unwrap(), "half_adder.vcd");
        assert_eq!(job.sources.len(), 2);
        assert!(job.sources[0].ends_with("half_adder.vhd"));
        assert!(job.sources[1].ends_with("half_adder_tb.vhd"));
    }

    #[test]
    fn half_adder_sample_writes_vcd() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/half_adder_vhdl");
        let job = prepare_job(&root, None, &[]).expect("prepare half adder vhdl");
        let result = run_job(&job);
        assert!(result.ok, "{}", result.log);
        let vcd = result.wave.expect("vcd path");
        assert_eq!(vcd.extension().and_then(|ext| ext.to_str()), Some("vcd"));
        let vcd_text = std::fs::read_to_string(&vcd).unwrap_or_default();
        assert!(
            vcd_text.contains("$enddefinitions"),
            "vcd text:\n{vcd_text}\nlog:\n{}",
            result.log
        );
        assert!(
            result.log.contains("half_adder: PASS"),
            "simulation log:\n{}",
            result.log
        );
        let _ = std::fs::remove_file(&vcd);
    }
}
