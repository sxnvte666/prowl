#!/bin/sh
# Latency benchmark (Hyprland only): starts prowl on a scratch buffer, injects keys through the
# compositor, prints prowl's own timings. The window must stay visible. Usage: scripts/bench.sh [files...]
# Env: KEYS (default 200), GAP (s, default 0.05), KEY (default j, typed into the buffer;
# KEY=page alternates PageDown/PageUp), plus prowl's PROWL_PRESENT and PROWL_FRAME_LATENCY.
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
sleep 2
if kill -0 $pid 2>/dev/null; then
    # A hidden window gets no frame callbacks from the compositor, so it never presents.
    echo "bench: prowl did not present every key (window hidden or covered?); no numbers" >&2
    kill $pid
    exit 1
fi
wait $pid
