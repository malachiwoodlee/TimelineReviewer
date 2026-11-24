#!/usr/bin/env bash
# Benchmark driver (SPEC section 4.6, M20). Heavy: it holds the heavy lock for each step, checks disk
# first, and cleans up afterwards without --force.
#
# Runs every headless target on the reference Mac in release builds against generated fixtures:
#   P3 P4 P6 P7 P8 P9 P10 P11 P13 P14 P15 P16 P17 (Rust side), the Duplicate/Unique rule build, and
#   the P8 search-correctness oracles. Each line prints with the load average; the summary at the end
#   lists every number that has a `<= N ms` target and whether it met it.
# Measure on a quiet machine (load under 4). The script waits for it.
#
# Not here, because they need the real window and the screen (user idle, screen unlocked):
#   P1 and P2 (cold start, wait sheet), P12 (real scroll-wheel fling), P17 end to end, P13 and P10 to
#   repaint, P18. They run in the app: `scripts/e2e.sh` for the mock-backed ones (P12 scripted, P18) and
#   the gate-mode build with the gate helper for the real-wheel P12 and the in-app timings.
# P5 (14 GB CSV) needs about 30 GB free; below that it is skipped and says so.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo xtask disk-check --need 8
FX="${TLR_BENCH_FIXTURES:-$HOME/Library/Caches/TimelineReviewer-dev/bench-fixtures}"
LOG="${TLR_BENCH_LOG:-$FX/bench.log}"
mkdir -p "$FX"
BENCH=(cargo xtask heavy -- cargo run -q -p timeline-reviewer-bench --release --)

echo "== fixtures in $FX"
[ -f "$FX/MFT_2M.csv" ] || "${BENCH[@]}" gen mft --rows 2000000 --out "$FX/MFT_2M.csv"
[ -f "$FX/L2T_1_5M.csv" ] || "${BENCH[@]}" gen l2t --rows 1500000 --out "$FX/L2T_1_5M.csv"
[ -f "$FX/MFT_10k.csv" ] || "${BENCH[@]}" gen mft --rows 10000 --out "$FX/MFT_10k.csv"

echo "== waiting for a quiet machine (load under 4)"
for _ in $(seq 1 90); do
  load="$(sysctl -n vm.loadavg | awk '{print $2}')"
  awk "BEGIN{exit !($load < 4)}" && break
  sleep 10
done
echo "load: $(sysctl -n vm.loadavg)"

echo "== headless targets (release)"
TLR_FIXTURE="$FX/MFT_2M.csv" TLR_FIXTURE_L2T="$FX/L2T_1_5M.csv" TLR_FIXTURE_10K="$FX/MFT_10k.csv" \
  TLR_GENERATOR_VERSION=3 TLR_FORMAT_PERF_ROWS=2000000 \
  cargo xtask heavy -- cargo test -p timeline-reviewer-engine --release --test perf --test perf_m20 \
  -- --ignored --nocapture --test-threads=1 2>&1 | tee "$LOG"

echo
echo "== summary: every PERF line with a '<= N ms' target"
awk '/^(test .* \.\.\. )?PERF / {
  line = $0; sub(/^test [^ ]+ \.\.\. /, "", line)
  if (match(line, /: [0-9.]+ ms \(target <= [0-9.]+ ms\)/)) {
    s = substr(line, RSTART + 2, RLENGTH - 2); split(s, a, " ")
    got = a[1] + 0; want = a[5] + 0
    printf "%s  %s\n", (got <= want ? "met " : "MISS"), line
  }
}' "$LOG" | sort | head -80

free_gb="$(df -g "$HOME" | awk 'NR==2 {print $4}')"
if [ "$free_gb" -lt 30 ]; then
  echo "P5 (14 GB CSV): skipped, $free_gb GiB free and it needs about 30 GiB"
else
  echo "P5 (14 GB CSV): $free_gb GiB free; no generator for a 14 GB file is wired into this script yet, run it by hand"
fi

rm -rf "$FX"
cargo xtask clean-heavy
