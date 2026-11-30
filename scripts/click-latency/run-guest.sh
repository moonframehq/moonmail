#!/usr/bin/env bash
# Helper commands for reproducing the 10,000-message click-latency benchmark
# inside a Sheprd macOS VM. Run stages explicitly rather than unattended, since
# MailMate's first-run EULA and self-signed cert dialog require UI clicks.
set -euo pipefail

BENCH_DIR="${BENCH_DIR:-$HOME/mm-bench}"
RESULTS_DIR="$BENCH_DIR/results"
STATE_DIR="$BENCH_DIR/maild-state"

usage() {
    cat <<EOF
Usage: $0 <stage>
Stages:
  build-tools       Compile click-measure and set_window in $BENCH_DIR
  start-server      Start moonmail-test-maild with --seed-corpus 10000 --no-idle
  stop-server       Stop moonmail-test-maild (ensuring zero sync during measurement)
  measure-mailmate  Run one 60-selection warm pass on MailMate 2.0 (expects row #00 focused)
  measure-moonmail  Run one 60-selection warm pass on Moonmail (expects row #00 focused)
EOF
}

case "${1:-}" in
  build-tools)
    mkdir -p "$BENCH_DIR" "$RESULTS_DIR"
    swiftc -O -framework ScreenCaptureKit -framework CoreMedia -framework CoreVideo \
      -framework CoreGraphics -framework AppKit -framework ImageIO \
      "$BENCH_DIR/measure.swift" -o "$BENCH_DIR/click-measure"
    swiftc -O "$BENCH_DIR/set_window.swift" -o "$BENCH_DIR/set_window"
    ;;
  start-server)
    mkdir -p "$STATE_DIR"
    nohup "$BENCH_DIR/moonmail-test-maild" \
      --seed-corpus 10000 --no-idle --io-timeout 300 --state "$STATE_DIR" \
      > "$BENCH_DIR/maild.log" 2>&1 < /dev/null &
    echo $! > "$BENCH_DIR/maild.pid"
    for _ in $(seq 1 50); do
      [[ -f "$STATE_DIR/ready.json" ]] && break
      sleep 0.2
    done
    cat "$STATE_DIR/ready.json"
    ;;
  stop-server)
    pkill -f moonmail-test-maild 2>/dev/null || true
    ;;
  measure-mailmate)
    out="${2:-$RESULTS_DIR/mailmate-warm.jsonl}"
    "$BENCH_DIR/set_window" MailMate 0 30 1280 690
    "$BENCH_DIR/click-measure" \
      --list-rect 210,116,680,224 \
      --reader-rect 215,360,1040,340 \
      --key down --count 60 --start-index 1 --settle-ms 100 --pause-ms 450 \
      --output "$out"
    ;;
  measure-moonmail)
    out="${2:-$RESULTS_DIR/moonmail-warm.jsonl}"
    "$BENCH_DIR/set_window" Moonmail 0 30 1280 690
    "$BENCH_DIR/click-measure" \
      --list-rect 265,102,645,326 \
      --reader-rect 660,462,600,253 \
      --key cmd+down --count 60 --start-index 1 --settle-ms 100 --pause-ms 450 \
      --output "$out"
    ;;
  *)
    usage
    exit 2
    ;;
esac
