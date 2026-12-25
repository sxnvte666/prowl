#!/bin/sh
# Latency benchmark (Hyprland only): starts prowl on a scratch buffer, injects keys through the
# compositor, prints prowl's own timings. The window must stay visible. Usage: legacy/bench.sh [files...]
# Env: KEYS (default 200), GAP (s, default 0.05), KEY (default j, typed into the buffer after an
# `i` enters Insert mode; KEY=page alternates PageDown/PageUp in Normal mode), plus prowl's
# PROWL_PRESENT and PROWL_FRAME_LATENCY.
set -eu
# Without a file Prowl opens its start page: a file that does not exist gives an empty text buffer.
[ $# -gt 0 ] || set -- "${TMPDIR:-/tmp}/prowl-bench-$$.txt"
KEYS=${KEYS:-200}
GAP=${GAP:-0.05}
KEY=${KEY:-j}
extra=0
[ "$KEY" = page ] || extra=1
PROWL_BENCH_KEYS=$((KEYS + extra)) ./target/release/prowl --new "$@" &
pid=$!
# Keys go to this instance only, never to another open Prowl window.
send() { hyprctl dispatch "hl.dsp.send_shortcut({ mods = \"\", key = \"$1\", window = \"pid:$pid\" })" >/dev/null; }
sleep 1.5
[ $extra -eq 1 ] && send i && sleep "$GAP"
i=0
while kill -0 $pid 2>/dev/null && [ $i -lt $((KEYS + 20)) ]; do
    k=$KEY
    [ "$KEY" = page ] && { [ $((i / 10 % 2)) -eq 0 ] && k=Next || k=Prior; }
    send "$k"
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
