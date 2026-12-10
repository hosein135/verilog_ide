# Verilog IDE

Desktop IDE for **Verilog** and **VHDL**, written in Rust with [CPUI](https://github.com/DEEIX-AI/cpui) (CPU renderer — no GPU required).

## Features

- Welcome window on startup: load a sample, create a Verilog or VHDL project, or open a folder as the project. Recent folders are listed there and under **File**
- Activity bar for Explorer, Search, and Run, plus a command palette, Go to File, Go to Line, and search across the folder
- Explorer tree with indent guides, file-type icons, and a context menu to create, rename, delete, and copy a path. Ctrl-click and Shift-click select more than one file
- Dark theme by default, with Light under **View → Appearance**
- Multi-tab editor with syntax highlighting for Verilog and VHDL. The status bar shows the caret line and column
- New design / testbench templates for the project's language
- **Samples** menu: Verilog half adder (`samples/half_adder`) and VHDL half adder (`samples/half_adder_vhdl`)
- **Run** (F5): Verilog and VHDL both use [xezim](https://github.com/aionhw/xezim) (`vhd` branch) and write a `.vcd`
- **Text / Wave** for the active `.vcd`, `.fst`, or `.ghw` sits at the top of the text editor and the waveform viewer. Traces are drawn with [wellen](https://github.com/ekiwi/wellen) from [Surfer](https://gitlab.com/surfer-project/surfer), with Surfer-style zoom, pan, markers, measure, and value formats
- **Anon VCD**: flatten and rename the open `.vcd` with [vcd-anon](https://gitlab.com/surfer-project/vcd-anon). Writes `name.anon.vcd` and `name.anon.mapping.txt`
- **To SAIF**: convert a `.vcd` / `.fst` / `.ghw` dump to a switching-activity `.saif` with [wave2saif](https://gitlab.com/surfer-project/wave2saif)
- Console + problems panel, find, save shortcuts

## Setup and run (Linux / macOS / WSL)

```bash
chmod +x run.sh
./run.sh
```

What `run.sh` does:

1. Install missing **git** and **curl** with the distro package manager (a static curl binary if that cannot run)
2. Check free disk space, repair the git work tree, and install pinned **Nix 2.28.5** when the current Nix is missing or a different version
3. Enter a **nixpkgs 25.05** dev shell from `devops/flake.nix`. Package pins live in `devops/.tack` (Rust **1.100.0**, CPUI, xezim, and wellen/Surfer build deps)
4. Cache the Nix environment under `~/.cache/verilog-ide/` for fast later runs
5. `cargo run` the IDE inside that shell

## Reproducibility

- **Nix**: `devops/flake.nix` has no inputs of its own. nixpkgs **25.05** and rust-overlay are pinned in `devops/.tack` (tack). `nix flake update` cannot move them; `tack update <name>` does. The rust-overlay pin is the 2026-12-09 manifest update, which provides Rust **1.100.0**
- **Cargo**: committed `Cargo.lock` pins crates.io; xezim, Surfer, vcd-anon, and wave2saif are vendored under `vendor/` so `cargo build` does not fetch their git repos
- **Toolchain file**: `rust-toolchain.toml` selects 1.100.0 for rustup-based builds outside Nix. Vendored xezim requires Rust 1.100 or newer

Useful flags:

| Flag | Meaning |
|------|---------|
| `--prep-only` | Install/cache Nix env only; do not launch |
| `--build` | `cargo build` only (no run) |
| `--release` | Release build / run |
| `--force-setup` | Re-fetch Nix packages into the system cache |

```bash
./run.sh --prep-only
./run.sh --release
./run.sh --build --release
./run.sh --force-setup
```

## Simulate

Create or open a project, then click **Run** (or press **F5**).

Verilog and VHDL projects simulate with the bundled [xezim](https://github.com/aionhw/xezim) simulator **in-process** and write a `.vcd`. VHDL support is the `vhd` branch (not `main`): xezim lowers the VHDL to SystemVerilog, and a small wrapper calls `$dumpfile` / `$dumpvars` so the run writes a VCD directly. `--fst` can write an FST, but this IDE does not use that path. The Verilog sample is `samples/half_adder/half_adder.v` and `half_adder_tb.v`. The VHDL sample is `samples/half_adder_vhdl/half_adder.vhd` and `half_adder_tb.vhd`.

## Waveforms (Surfer / wellen)

[Surfer](https://gitlab.com/surfer-project/surfer) is vendored at `vendor/surfer` (`v0.7.0`). Its parser, [wellen](https://github.com/ekiwi/wellen), is a Cargo dependency and is compiled with the rest of the crate.

Open a `.vcd`, `.fst`, or `.ghw` file, then use **Text** or **Wave** at the top of the editor or the waveform (or **View**). Wave draws traces in the editor pane. **Run** opens the new `.vcd` as a waveform.

The viewer follows Surfer's controls:

- Scroll zooms at the pointer. Drag pans. **Ctrl-drag** zooms into that range. **Shift-drag** measures, and **Zoom to measure** fits that span
- **+** / **−** zoom, **Shift+F** fits the whole dump, **S** / **E** jump to the start or end, **Space** centers the cursor
- **H** / **L** or **Left** / **Right** step to the previous or next edge (**Shift** skips zeros). **Up** / **Down** select a signal. **Ctrl+Up** / **Ctrl+Down** reorder it
- **M** drops a marker at the cursor. **0**–**9** jump to that marker. **Ctrl** plus a digit moves the marker. The overview strip shows the full time range
- A scope tree, filter, and value column sit beside the traces. Formats are hex, bin, oct, unsigned, signed, and ASCII. Double-click a name to cycle the format
- Middle-button drag matches Surfer's compass: left or right zooms into the gesture, up-left fits, up-right zooms out, down-left jumps to the start, and down-right jumps to the end

Right-click the waves for the same commands. **Go to time** accepts a number of ticks or a time such as `12ns`.

## VCD tools

**Anonymize VCD** and **Convert to SAIF** sit in the menu bar and in the Run side panel. Each one uses the active waveform when it matches, otherwise an open waveform tab, otherwise the newest dump in the folder.

| Button | Tool | Result |
|--------|------|--------|
| Anon VCD | [vcd-anon](https://gitlab.com/surfer-project/vcd-anon) | `name.anon.vcd` plus `name.anon.mapping.txt` |
| To SAIF | [wave2saif](https://gitlab.com/surfer-project/wave2saif) | `name.saif` |

Anon VCD only accepts `.vcd`. To SAIF also accepts `.fst` and `.ghw`. Both crates are path dependencies, so `cargo build` compiles them with the IDE.

## Manual run (inside Nix shell)

```bash
nix develop devops
cargo run
# or
cargo run --release
```

## Layout

```
src/              Rust IDE sources (CPUI)
src/sim.rs        in-process xezim runner for Verilog (VCD)
src/vhdl_sim.rs   in-process xezim runner for VHDL (VCD)
src/waveform.rs   Surfer/wellen waveform pane
vendor/xezim      Vendored [xezim](https://github.com/aionhw/xezim) `vhd` @ 2c126ca6
vendor/xezim-core Vendored xezim-core @ 5c78c90a (xezim path/patch dep)
vendor/surfer     Vendored [Surfer](https://gitlab.com/surfer-project/surfer) v0.7.0
vendor/vcd-anon   Vendored [vcd-anon](https://gitlab.com/surfer-project/vcd-anon)
vendor/wave2saif  Vendored [wave2saif](https://gitlab.com/surfer-project/wave2saif)
samples/half_adder       Verilog half adder and testbench
samples/half_adder_vhdl  VHDL half adder and testbench
assets/           Application icon
scripts/host-prep.sh  Git, disk, and Nix preflight used by run.sh
Cargo.lock        Pinned Rust crate graph
rust-toolchain.toml  Rust 1.100.0 (rustup)
devops/flake.nix       Nix dev shell (no flake inputs; pins come from .tack)
devops/flake.lock      Empty lock; `nix flake update` cannot move pins
devops/.tack/          tack pins: nixpkgs 25.05 and rust-overlay
run.sh                 Bootstrap Nix + run inside flake env
```

## GUI stack

- [CPUI](https://github.com/DEEIX-AI/cpui) 0.2, an immediate-mode UI rendered on the CPU (no Vulkan/OpenGL/nixGL)

Works on non-NixOS Linux without [nixGL](https://github.com/nix-community/nixGL) or GPU drivers.
