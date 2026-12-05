#!/usr/bin/env bash
# Count clippy warnings per lint in non-test code, under the project rules' lint set.
# Usage: scripts/lint-count.sh [output.tsv]
# Prints "lint<TAB>count" lines sorted by count, and a total.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-/dev/stdout}"

LINTS=(
  -W unsafe_code -W missing_debug_implementations -W unused_must_use
  -W clippy::all
  -W clippy::unwrap_used -W clippy::expect_used -W clippy::panic -W clippy::unreachable
  -W clippy::todo -W clippy::unimplemented -W clippy::indexing_slicing -W clippy::string_slice
  -W clippy::await_holding_lock -W clippy::await_holding_refcell_ref -W clippy::large_futures
  -W clippy::dbg_macro -W clippy::print_stdout -W clippy::print_stderr
  -W clippy::undocumented_unsafe_blocks -W clippy::allow_attributes
  -W clippy::allow_attributes_without_reason
  -W clippy::needless_pass_by_value -W clippy::large_enum_variant -W clippy::clone_on_ref_ptr
  -W clippy::rc_buffer -W clippy::mutex_atomic -W clippy::redundant_clone
  -W clippy::inefficient_to_string -W clippy::manual_let_else
  -W clippy::semicolon_if_nothing_returned
)

cargo clippy --lib --bins --all-features --message-format=json -- "${LINTS[@]}" 2>/dev/null \
  | python3 -c '
import json, sys, collections
counts = collections.Counter()
seen = set()
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") != "compiler-message":
        continue
    msg = m["message"]
    if msg.get("level") != "warning" or not msg.get("code"):
        continue
    spans = msg.get("spans") or [{}]
    key = (msg["code"]["code"], spans[0].get("file_name"), spans[0].get("line_start"), spans[0].get("column_start"))
    if key in seen:
        continue
    seen.add(key)
    counts[msg["code"]["code"]] += 1
for lint, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
    print(f"{lint}\t{n}")
print(f"TOTAL\t{sum(counts.values())}")
' > "$OUT"
