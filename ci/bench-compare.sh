#!/usr/bin/env bash
# Runs all criterion benchmarks against the `base` baseline and fails if any
# benchmark's median slowed down by more than $1 percent (default 10).
set -euo pipefail
threshold="${1:-10}"
out="$(mktemp)"
# `--bench '*'`: criterion targets only (libtest harnesses reject criterion
# flags). `--baseline-lenient`: benchmarks without a baseline are reported
# but not compared.
cargo bench --workspace --bench '*' -- --noplot --baseline-lenient base | tee "$out"
# Criterion prints e.g. "change: [+12.1% +13.0% +14.2%] (p = 0.00 < 0.05)"
# followed by "Performance has regressed." for significant slowdowns.
fail=0
while IFS= read -r line; do
  median="$(sed -E 's/.*change: \[[^ ]+ ([+-]?[0-9.]+)%.*/\1/' <<<"$line")"
  if awk -v m="$median" -v t="$threshold" 'BEGIN { exit !(m > t) }'; then
    echo "::error::benchmark regression of ${median}% (> ${threshold}%): $line"
    fail=1
  fi
done < <(grep -E "change: \[" "$out" | grep -v "No change" || true)
exit "$fail"
