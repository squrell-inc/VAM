#!/usr/bin/env bash
# Tests check-bench-inputs.sh (BB-R40) and bench-meta.sh (BB-R41). Offline. Run by rust.yml's checks job.
set -uo pipefail
ci="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  ok   $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL $1"; }
want() { # want <rc> <slices> <cases>
  out="$("$ci/check-bench-inputs.sh" "$2" "$3" 2>&1)"; rc=$?
  if [ "$rc" = "$1" ]; then ok "slices='$2' cases='$3' -> $1"; else bad "slices='$2' cases='$3' -> $rc ($out)"; fi
}
want 0 bfcl all; want 0 bfcl 3; want 0 bfcl 1; want 0 bfcl 200; want 0 "" all; want 0 "" ""
want 1 bfcl 0; want 1 bfcl 201; want 1 bfcl x; want 1 bfcl 03; want 1 bfcl -1; want 1 "" 3; want 1 tau2 all
[ "$("$ci/check-bench-inputs.sh" "" 3)" = "::error::cases needs slices" ] && ok "cases needs slices text" || bad "cases needs slices text"

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
printf 'bfclVersion: "2026.3.23"\nseed: 1\nsliceVersion: bfcl-2026.3.23-s1\n' > "$tmp/slice.yaml"
line="$(SLICE_FILE="$tmp/slice.yaml" SHA=abc REF=refs/heads/main RUN_ID=7 RUN_ATTEMPT=2 JOB_URL=https://x/job/9 \
  MODEL=anthropic/claude-haiku-5.5 PROFILE=base MAX_USD=0.10 CASES=3 IS_MOCK=false \
  STARTED_AT=2026-12-19T00:00:00Z ENDED_AT=2026-12-19T00:10:00Z "$ci/bench-meta.sh")"
case "$line" in "BENCH-META {"*) ok "meta line prefix" ;; *) bad "meta line prefix: $line" ;; esac
j="${line#BENCH-META }"
exp='{"sha":"abc","ref":"refs/heads/main","runId":"7","runAttempt":"2","jobUrl":"https://x/job/9","model":"anthropic/claude-haiku-5.5","profile":"base","maxUsd":0.1,"cases":3,"mock":false,"sliceVersion":"bfcl-2026.3.23-s1","bfclVersion":"2026.3.23","startedAt":"2026-12-19T00:00:00Z","endedAt":"2026-12-19T00:10:00Z"}'
[ "$(jq -cS ".maxUsd |= (. * 1)" <<<"$j")" = "$(jq -cS ".maxUsd |= (. * 1)" <<<"$exp")" ] && ok "meta fields" || bad "meta fields: $j"
m="$(SLICE_FILE="$tmp/slice.yaml" MODEL=x IS_MOCK=true CASES=all "$ci/bench-meta.sh")"
[ "$(jq -c '[.mock,.model,.cases]' <<<"${m#BENCH-META }")" = '[true,"mock","all"]' ] && ok "mock meta" || bad "mock meta: $m"

echo "bench inputs: $pass passed, $fail failed"
[ "$fail" = 0 ]
