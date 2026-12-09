#!/usr/bin/env bash
# Record a headless asciinema cast of magi replaying a JSONL session over a real Unix socket.
#
#   ./scripts/demo/record.sh [session.jsonl] [out.cast]
#
# asciinema owns the pty, tmux renders magi into it, and fake-host streams events at --pace-ms.
set -euo pipefail

cd "$(dirname "$0")/../.."
RECORDING="${1:-scripts/demo/session.jsonl}"
OUT="${2:-/tmp/magi-demos/$(basename "${RECORDING%.jsonl}").cast}"
PACE_MS="${DEMO_PACE_MS:-280}"
COLS="${DEMO_COLS:-104}"
ROWS="${DEMO_ROWS:-32}"
MAGI="${MAGI_BIN:-$PWD/target/release/magi}"
if [ ! -x "$MAGI" ]; then
    MAGI="$PWD/target/debug/magi"
fi

[ -x "$MAGI" ] || { echo "no magi binary found — run: cargo build -p magi-cli --bin magi" >&2; exit 1; }
command -v asciinema >/dev/null || { echo "asciinema is not installed" >&2; exit 1; }
command -v tmux >/dev/null || { echo "tmux is not installed" >&2; exit 1; }

RUNDIR="/tmp/magi-demo-run-$$"
CFGDIR="/tmp/magi-demo-cfg-$$"
SESSION="magidemo_$$"
SOCK="$RUNDIR/demo.sock"
GO_FILE="$RUNDIR/go"
HOST_PID=""
REC_PID=""

cleanup() {
    [ -n "$REC_PID" ] && kill "$REC_PID" 2>/dev/null || true
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    [ -n "$HOST_PID" ] && kill "$HOST_PID" 2>/dev/null || true
    rm -rf "$RUNDIR" "$CFGDIR"
}
trap cleanup EXIT

mkdir -m 700 -p "$RUNDIR" "$CFGDIR"
ln -s "$PWD/config" "$CFGDIR/magi"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"

"$MAGI" --socket "$SOCK" fake-host --replay "$RECORDING" --pace-ms "$PACE_MS" >/dev/null 2>&1 &
HOST_PID=$!
for _ in $(seq 60); do
    [ -S "$SOCK" ] && break
    sleep 0.05
done
[ -S "$SOCK" ] || { echo "fake-host did not bind $SOCK" >&2; exit 1; }

EVENTS=$(grep -cvE '^[[:space:]]*(#|$)' "$RECORDING")
STREAM_SECS=$(awk -v n="$EVENTS" -v p="$PACE_MS" 'BEGIN { printf "%.1f", (n * p / 1000.0) + 1.5 }')

tmux kill-session -t "$SESSION" 2>/dev/null || true
tmux -f /dev/null new-session -d -s "$SESSION" -x "$COLS" -y "$ROWS" \
    "while [ ! -f $GO_FILE ]; do sleep 0.05; done; exec env TERM=xterm-256color COLORTERM=truecolor XDG_CONFIG_HOME=$CFGDIR $MAGI --socket $SOCK"
tmux set -t "$SESSION" status off
tmux set -t "$SESSION" escape-time 0

TERM=xterm-256color COLORTERM=truecolor asciinema rec --headless --window-size "${COLS}x${ROWS}" \
    --command "tmux attach-session -t $SESSION" "$OUT" >/dev/null 2>&1 &
REC_PID=$!
sleep 0.5
: > "$GO_FILE"

# Wait for the scripted session to finish streaming plus a short pause for reading.
sleep "$STREAM_SECS"
sleep 2.0

# Exit magi cleanly so asciinema closes the cast on its own.
tmux send-keys -t "$SESSION" Escape
sleep 0.2
tmux send-keys -t "$SESSION" -l -- ":q"
tmux send-keys -t "$SESSION" Enter

for _ in $(seq 30); do
    kill -0 "$REC_PID" 2>/dev/null || break
    sleep 0.2
done
wait "$REC_PID" 2>/dev/null || true
REC_PID=""

[ -s "$OUT" ] || { echo "recording is empty: $OUT" >&2; exit 1; }
frames=$(grep -c '^\[' "$OUT" || true)
secs=$(awk -F'[\\[ ,]+' '/^\[/ { s += $2 } END { printf "%.1f", s }' "$OUT")
printf '%s  %ss  %s frames  %s bytes\n' "$OUT" "$secs" "$frames" "$(stat -c%s "$OUT")"
