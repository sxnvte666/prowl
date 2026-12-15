# 0001: UI toolkit

Date: 2026-12-15. Status: accepted.

## Decision

Hybrid: **egui for the chrome** (palette, panels, lists, settings), **own text view on wgpu**
(cosmic-text shaping, own glyph atlas and quad renderer in `prowl-render`). egui is used as a
library (`egui-winit` + `egui-wgpu`), not through eframe: Prowl owns the winit event loop.

## Spike

The spike code was removed in M1; it is in commit 76579ff.

Same read-only text view built twice (PROWL-SPEC.md as content, block cursor with eased motion,
smooth scroll, cursorline), sharing state from `prowl_core::spike`:

- raw: `prowl_render::TextRenderer` (cosmic-text + atlas + instanced quads), `cargo run -p prowl`
- egui: `prowl_ui::EguiView` (egui painter, egui input events), `cargo run -p prowl -- --egui`

Spike input (`hjkl`, arrows, PageUp/PageDown, Esc quits) is throwaway and not bound to commands.

Machine: NVIDIA GeForce GTX 1660 (Vulkan), Hyprland 0.57.2, one 1920x1080 monitor at 74.97 Hz
(13.34 ms frame), window 931x1010, release build, surface Rgba8UnormSrgb.

How measured: the app timestamps the winit key event and stops at `queue.present()` return
("key->present"); frame CPU = swapchain acquire to present return; frame interval = time between
redraws while an animation runs. Keys are injected through the compositor by
`scripts/bench-spike.sh` (`hl.dsp.send_shortcut`). Commands:

```
KEYS=200 scripts/bench-spike.sh [--egui]                         # j every 50 ms
KEY=page KEYS=60 GAP=0.25 scripts/bench-spike.sh [--egui]       # PageDown/PageUp every 250 ms
PROWL_PRESENT=mailbox KEYS=200 scripts/bench-spike.sh [--egui]
PROWL_FRAME_LATENCY=1 KEYS=200 scripts/bench-spike.sh [--egui]
```

Results (ms, p50 / p95 / max), release build, both variants after the fixes noted below:

| run | variant | key->present | frame CPU | frame interval |
|---|---|---|---|---|
| j every 0.5 s (idle start), Fifo | raw | 1.94 / 3.14 / 3.50 | 1.87 / 2.59 / 5.70 | 13.33 / 14.63 / 23.73 |
| j every 0.5 s (idle start), Fifo | egui | 1.85 / 3.17 / 3.73 | 1.88 / 2.83 / 10.40 | 13.35 / 14.52 / 19.20 |
| j every 50 ms (mid-animation), Fifo | raw | 8.02 / 13.33 / 13.92 | 2.19 / 2.79 / 13.00 | 13.34 / 13.60 / 21.78 |
| j every 50 ms (mid-animation), Fifo | egui | 8.96 / 13.56 / 15.71 | 1.45 / 2.58 / 9.61 | 13.34 / 14.27 / 17.51 |
| PageDown/Up every 0.25 s, Fifo | raw | 1.14 / 13.09 / 13.44 | 1.90 / 2.74 / 5.47 | 13.34 / 13.91 / 16.75 |
| PageDown/Up every 0.25 s, Fifo | egui | 3.32 / 13.25 / 13.51 | 2.00 / 3.57 / 9.69 | 13.30 / 14.56 / 22.38 |
| j every 50 ms, Mailbox | raw | 7.65 / 13.24 / 13.64 | 1.55 / 2.35 / 5.11 | 13.34 / 13.58 / 17.65 |
| j every 50 ms, Mailbox | egui | 7.92 / 13.65 / 17.43 | 1.93 / 3.48 / 11.00 | 13.33 / 14.21 / 18.08 |
| j every 50 ms, Fifo, frame latency 1 | raw | 7.37 / 13.43 / 17.14 | 1.09 / 2.84 / 5.76 | 13.33 / 14.43 / 25.37 |
| j every 50 ms, Fifo, frame latency 1 | egui | 8.31 / 13.81 / 16.64 | 1.88 / 3.21 / 9.54 | 13.34 / 14.31 / 17.14 |

(The idle-start row uses `KEYS=60 GAP=0.5 scripts/bench-spike.sh [--egui]`.)

Reading:

- Key-to-present is set by the display, not the toolkit. From idle both answer in ~1.9 ms p50.
  When a key lands during an animation it waits for the next Wayland frame callback, 0-13.3 ms
  at 75 Hz, for both variants. Mailbox and frame latency 1 change nothing measurable here.
- Frame CPU is 1.1-2.2 ms p50 for both, about 1/7 of the 13.3 ms budget. egui shows higher
  max spikes (9.5-11 ms vs 5-6 ms; one raw outlier of 13 ms). The raw variant is not faster
  yet: it walks every layout run per frame (a marked shortcut).
- Not measured: time from the physical key to the winit event, and compositor + scanout after
  present (at least one more refresh). True key-to-photon needs a camera or photodiode.

Bugs found while measuring (fixed, all numbers above are after the fixes): egui 0.38 has no
fonts unless the `default_fonts` feature is on (text drew as boxes, cursor had zero width), and
the first frame after idle used the whole idle time as animation `dt`, so animations ended in
one frame (now capped at 1/30 s).

## The three questions (spec 2.1)

1. **Per-buffer-type keymap layers without fighting egui?** Yes. egui delivers keys as a plain
   event list (`ui.input(|i| i.events)`) and the spike consumes them with no focus fight. In
   the hybrid the app sees every winit event first (`prowl/src/main.rs`) and can route it to
   the focused buffer's keymap before egui; egui only gets the events for chrome. Not yet tested:
   focusable egui widgets (TextEdit, Tab focus moves) inside the chrome.
2. **Can the event loop be bypassed or fully controlled?** Yes, shown: Prowl runs its own winit
   `ApplicationHandler`, and egui is called once per redraw (`EguiView::frame`). No eframe.
3. **Animations at display refresh rate?** Yes for both: frame interval p50 13.33 ms on a
   74.97 Hz display while cursor and scroll animate.

## Why hybrid, not all-egui

egui passes all three checks and costs the same, so the measurements do not force the
fallback. The text view stays ours because it is where control matters later: visible-lines-only
rendering from the rope, per-glyph syntax colors from theme tokens, cursor trails and other
Neovide-style effects, and cosmic-text with system fonts through fontconfig (egui needs font
bytes loaded by hand). The chrome goes to egui because it saves the widget work.

To verify in M1: draw egui chrome and the own text view in the same frame (egui paint callback
or a second pass), and set every egui `Visuals` color from theme tokens.
