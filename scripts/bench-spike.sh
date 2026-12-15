#!/bin/sh
# M0 spike benchmark (Hyprland only): starts prowl, injects keys through the compositor, prints the
# app's own stats. Usage: scripts/bench-spike.sh [--egui]   Env: KEYS (default 200), GAP (s, default 0.05),
# KEY (default j; PageDown/PageUp alternate when KEY=page), plus prowl's PROWL_PRESENT, PROWL_FRAME_LATENCY.
set -eu
KEYS=${KEYS:-200}
GAP=${GAP:-0.05}
KEY=${KEY:-j}
PROWL_BENCH_KEYS=$KEYS ./target/release/prowl "$@" &
pid=$!
sleep 1.5
i=0
while kill -0 $pid 2>/dev/null && [ $i -lt $((KEYS + 20)) ]; do
    k=$KEY
    [ "$KEY" = page ] && { [ $((i / 10 % 2)) -eq 0 ] && k=Next || k=Prior; }
    hyprctl dispatch "hl.dsp.send_shortcut({ mods = \"\", key = \"$k\", window = \"class:prowl\" })" >/dev/null
    sleep "$GAP"
    i=$((i + 1))
done
wait $pid
