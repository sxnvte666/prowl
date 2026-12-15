# Prowl

A personal, native code editor: Rust core, GPU rendering (wgpu), Lua for configuration.
Spec: [PROWL-SPEC.md](PROWL-SPEC.md). Decisions: [docs/decisions/](docs/decisions/).

Status: M0 (skeleton and UI toolkit spike).

## Build and run

```
cargo build
cargo test
cargo run -p prowl              # text view, own wgpu renderer
cargo run -p prowl -- --egui    # same view drawn by egui (spike)
```

Keys (spike only): `hjkl` or arrows, PageUp/PageDown, Esc quits and prints timings to stderr.

## Measuring latency (Hyprland)

```
cargo build --release
scripts/bench-spike.sh [--egui]
```

Env: `KEYS`, `GAP`, `KEY=page`, `PROWL_PRESENT=fifo|mailbox|immediate`, `PROWL_FRAME_LATENCY`.

## Layout

- `crates/prowl-core`: theme, animation, spike view state
- `crates/prowl-render`: own wgpu text renderer
- `crates/prowl-ui`: egui chrome (spike view in M0)
- `crates/prowl-lua`: placeholder, Lua arrives in M1
- `crates/prowl`: binary, winit event loop
