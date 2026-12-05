#!/usr/bin/env bash
# Take the full set of measurements for a gate.
# Usage: scripts/measure.sh <label> [--no-bench] [--no-coverage] [--miri]
# Output goes to __measure/<label>/ (uncommitted). The same script produces the baseline
# and every later comparison.
set -uo pipefail
cd "$(dirname "$0")/.."
LABEL="${1:?usage: scripts/measure.sh <label> [--no-bench] [--no-coverage] [--miri]}"
shift
BENCH=1; COVERAGE=1; MIRI=0
for arg in "$@"; do
  case "$arg" in
    --no-bench) BENCH=0 ;;
    --no-coverage) COVERAGE=0 ;;
    --miri) MIRI=1 ;;
    *) echo "unknown option $arg" >&2; exit 2 ;;
  esac
done
OUT="$PWD/__measure/$LABEL"
mkdir -p "$OUT"
export MEASURE_DIR="$OUT"
SUMMARY="$OUT/summary.txt"
: > "$SUMMARY"
say() { echo "$*" | tee -a "$SUMMARY"; }
step() { echo; echo "== $*"; }

step "environment"
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse HEAD) ($(git rev-parse --abbrev-ref HEAD))"
  echo "dirty files: $(git status --porcelain | wc -l | tr -d ' ')"
  echo "rustc: $(rustc --version)"
  echo "cargo: $(cargo --version)"
  echo "os: $(sw_vers -productName 2>/dev/null) $(sw_vers -productVersion 2>/dev/null) $(uname -m)"
  echo "cpu: $(sysctl -n machdep.cpu.brand_string 2>/dev/null)"
} | tee "$OUT/env.txt"

run_tests() { # name, cargo args...
  local name="$1"; shift
  if cargo test --release "$@" > "$OUT/test_$name.log" 2>&1; then status=pass; else status=FAIL; fi
  local passed failed
  passed=$(grep -E "^test result" "$OUT/test_$name.log" | awk '{s+=$4} END{print s+0}')
  failed=$(grep -E "^test result" "$OUT/test_$name.log" | awk '{s+=$6} END{print s+0}')
  say "tests[$name]: $status, $passed passed, $failed failed"
}

step "tests"
run_tests default
run_tests all-features --all-features
if cargo build --release --lib --no-default-features > "$OUT/build_no_std.log" 2>&1; then
  say "build[no-default-features]: pass"
else
  say "build[no-default-features]: FAIL"
fi
if cargo build --release --examples --all-features > "$OUT/build_examples.log" 2>&1; then
  say "build[examples]: pass"
else
  say "build[examples]: FAIL"
fi

step "golden (identical level), three runs"
for run in 1 2 3; do
  if cargo test --release --test golden > "$OUT/golden_$run.log" 2>&1; then
    say "golden run $run: pass"
  else
    say "golden run $run: FAIL"
  fi
done

step "survey, quality probes, denormal probe"
cargo test --release --test survey -- --nocapture > "$OUT/survey.log" 2>&1 && say "survey: recorded" || say "survey: FAIL"
cargo test --release --test quality -- --nocapture --test-threads=1 > "$OUT/quality.log" 2>&1 && say "quality: recorded" || say "quality: FAIL"
cargo test --release --test denormal -- --nocapture > "$OUT/denormal.log" 2>&1 && say "denormal: recorded" || say "denormal: FAIL"

step "lint counts"
scripts/lint-count.sh "$OUT/lint_counts.tsv"
say "clippy warnings (rules lint set, non-test code): $(tail -1 "$OUT/lint_counts.tsv" | cut -f2)"
say "unsafe blocks/impls/fns in src: $(grep -rnE '\bunsafe\b' src | grep -vE '^\S+:\s*[0-9]+:\s*//' | wc -l | tr -d ' ')"
say "lines in src: $(cat src/*.rs | wc -l | tr -d ' ')"

step "dependencies"
say "dependencies (normal, unique): $(cargo tree --prefix none -e normal --all-features 2>/dev/null | sort -u | wc -l | tr -d ' ')"
cargo deny check > "$OUT/deny.log" 2>&1 && say "cargo deny: pass" || say "cargo deny: findings (see deny.log)"

step "clean build time"
rm -rf __measure/.target-clean
START=$(date +%s)
CARGO_TARGET_DIR=__measure/.target-clean cargo build --release --lib --all-features > "$OUT/build_clean.log" 2>&1
say "clean release build of the library: $(( $(date +%s) - START )) s"
rm -rf __measure/.target-clean

if [ "$COVERAGE" = 1 ]; then
  step "coverage"
  if MEASURE_DIR="$OUT/coverage_scratch" GOLDEN_LEVEL=none PATH="$(dirname "$(rustup which --toolchain stable cargo)"):$PATH" cargo llvm-cov --all-features --summary-only > "$OUT/coverage.txt" 2> "$OUT/coverage.log"; then
    say "coverage: $(grep -E '^TOTAL' "$OUT/coverage.txt" | awk '{print "regions "$4", functions "$7", lines "$10}')"
  else
    say "coverage: FAIL (see coverage.log)"
  fi
fi

if [ "$BENCH" = 1 ]; then
  step "benchmarks (criterion baseline '$LABEL')"
  cargo bench --bench benchmark --bench nodes -- --save-baseline "$LABEL" > "$OUT/bench.log" 2>&1 \
    && say "benchmarks: saved baseline $LABEL" || say "benchmarks: FAIL"
  python3 - "$LABEL" > "$OUT/bench.tsv" <<'PY'
import json, pathlib, sys
label = sys.argv[1]
rows = []
for est in pathlib.Path("target/criterion").glob(f"**/{label}/estimates.json"):
    name = str(est.parent.parent.relative_to("target/criterion"))
    rows.append((name, json.loads(est.read_text())["median"]["point_estimate"]))
print("benchmark\tmedian_ns")
for name, ns in sorted(rows):
    print(f"{name}\t{ns:.0f}")
PY
  say "benchmarks recorded: $(($(wc -l < "$OUT/bench.tsv") - 1))"

  step "profile"
  BIN=$(cargo bench --bench benchmark --no-run 2>&1 | sed -n 's/.*Executable.*(\(.*\))/\1/p' | tail -1)
  if [ -n "$BIN" ] && command -v samply > /dev/null; then
    samply record --save-only -o "$OUT/profile_benchmark.json.gz" "$BIN" --bench --profile-time 2 > "$OUT/profile.log" 2>&1 \
      && say "profile: $OUT/profile_benchmark.json.gz (open with: samply load <file>)" \
      || say "profile: FAIL (see profile.log)"
  else
    say "profile: skipped (samply or bench binary missing)"
  fi
fi

if [ "$MIRI" = 1 ]; then
  step "miri"
  for target in test_basic test_dynamics test_flow test_follow; do
    if MEASURE_DIR="$OUT/miri_scratch" RUSTUP_TOOLCHAIN=nightly PATH="$(dirname "$(rustup which --toolchain nightly cargo)"):$PATH" timeout 1800 cargo miri test --test "$target" > "$OUT/miri_$target.log" 2>&1; then
      say "miri[$target]: pass"
    else
      say "miri[$target]: FAIL or timeout (exit $?)"
    fi
  done
fi

echo
echo "summary: $SUMMARY"
