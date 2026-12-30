#!/usr/bin/env bash
# Tests check-bench-inputs.sh (BB-R40, BB-R69), bench-key.sh and bench-key-scan.sh (BB-R68) and bench-meta.sh (BB-R41, BB-R71). Offline. Run by rust.yml's checks job.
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
want 0 memory all; want 0 memory ""; want 1 memory 3
want 1 bfcl 0; want 1 bfcl 201; want 1 bfcl x; want 1 bfcl 03; want 1 bfcl -1; want 1 "" 3; want 1 tau2 all
[ "$("$ci/check-bench-inputs.sh" "" 3)" = "::error::cases needs slices" ] && ok "cases needs slices text" || bad "cases needs slices text"

key() { # key <rc> <key> <models> <mock>
  out="$("$ci/check-bench-inputs.sh" bfcl all "$2" "$3" "$4" 2>&1)"; rc=$?
  if [ "$rc" = "$1" ]; then ok "key='$2' models='$3' mock=$4 -> $1"; else bad "key='$2' models='$3' mock=$4 -> $rc ($out)"; fi
}
lite=anthropic/claude-haiku-5.5 ds=deepseek/deepseek-v4.1-flash-1214
key 0 credits "$lite" false; key 0 credits "$lite, zai/glm-5" false
for m in "$ds" zai/glm-5.3-flash zai/glm-5.3 moonshotai/kimi-k3.1-pro; do key 0 token-pass "$m" false; key 1 credits "$m" false; done
key 0 token-pass "$ds, zai/glm-5.3" false
key 1 token-pass "$lite" false; key 1 token-pass zai/glm-5 false
key 1 token-pass "$ds,$lite" false; key 1 credits "$lite, $ds" false   # mixed lists
key 1 credits "$lite,
$ds" false; key 1 token-pass "$ds,
$lite" false   # no line may go unchecked
key 1 other "$lite" false
key 0 token-pass "$lite" true; key 0 credits "$ds" true                # a mock run needs no key
[ "$("$ci/check-bench-inputs.sh" bfcl all credits "$lite,$ds" false)" = "::error::model $ds runs only with key=token-pass, not key=credits" ] \
  && ok "key and model text" || bad "key and model text"

mem() { # mem <rc> <key> <models> <mock>
  out="$("$ci/check-bench-inputs.sh" memory all "$2" "$3" "$4" 2>&1)"; rc=$?
  if [ "$rc" = "$1" ]; then ok "memory key='$2' models='$3' mock=$4 -> $1"; else bad "memory key='$2' models='$3' mock=$4 -> $rc ($out)"; fi
}
mem 0 credits "$lite=3, anthropic/claude-opus-5.5=1" false
mem 1 credits "$ds=1" false; mem 1 token-pass "$ds" false; mem 0 token-pass "$lite" true

[ "$("$ci/bench-key.sh" credits)" = VERCEL_AI_GATEWAY_API_KEY ] && ok "credits secret" || bad "credits secret"
[ "$("$ci/bench-key.sh" token-pass)" = VERCEL_TOKEN_PASS_KEY ] && ok "token-pass secret" || bad "token-pass secret"
for k in "" other CREDITS; do
  out="$("$ci/bench-key.sh" "$k" 2>/dev/null)"; rc=$?
  [ "$rc" = 1 ] && [ -z "$out" ] && ok "key '$k' refused" || bad "key '$k' -> $rc '$out'"
done
# bench.yml reads the one chosen secret by name: it names neither, and reads no other way.
wf="$ci/../../.github/workflows/bench.yml"
grep -qE 'VERCEL_AI_GATEWAY_API_KEY|VERCEL_TOKEN_PASS_KEY' "$wf" && bad "bench.yml names a secret" || ok "bench.yml names no secret"
n="$(grep -oE 'secrets(\.|\[)[^ }]*' "$wf" | sort -u)"
[ "$n" = 'secrets[steps.key.outputs.secret]' ] && ok "bench.yml reads only the chosen secret" || bad "bench.yml reads: $n"

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT

# bench-key-scan.sh: finds the exact key whatever its shape, and prints file names only.
fake='made.up+KEY/with[no]known*prefix'
mkdir -p "$tmp/clean/sub" "$tmp/leak/sub"
echo "a clean line" > "$tmp/clean/sub/a.log"
echo "{\"auth\":\"Bearer $fake\"}" > "$tmp/leak/sub/node.log"
scan() { out="$(printf '%s\n' "$1" | "$ci/bench-key-scan.sh" "${@:2}" 2>&1)"; rc=$?; }
grep -qEf "$ci/key-pattern.txt" "$tmp/leak/sub/node.log" && bad "made-up key has a known shape" || ok "made-up key has no known shape"
scan "$fake" "$tmp/clean"; [ "$rc" = 0 ] && ok "key scan clean" || bad "key scan clean -> $rc ($out)"
scan "$fake" "$tmp/clean" "$tmp/leak"; [ "$rc" = 1 ] && ok "key scan match fails" || bad "key scan match -> $rc"
case "$out" in *"$fake"*) bad "key scan printed the key" ;; *node.log*) ok "key scan names the file only" ;; *) bad "key scan names no file" ;; esac
scan "" "$tmp/clean"; [ "$rc" = 1 ] && ok "key scan refuses an empty key" || bad "key scan empty key -> $rc"
scan "$fake" "$tmp/absent"; [ "$rc" = 1 ] && ok "key scan fails on a missing folder" || bad "key scan missing folder -> $rc"
grep -qF '"$VERCEL_AI_GATEWAY_KEY" | sudo scripts/ci/bench-key-scan.sh "$OUT" "$RUNNER_TEMP/vmlogs" || exit 1; echo "KEY_SCAN=clean"' "$wf" \
  && grep -qF '[ "${KEY_SCAN:-}" = clean ] || exact=no' "$wf" && ok "bench.yml needs a clean key scan" || bad "bench.yml does not need the key scan"
# The memory job (ME-R701): its output is shown only after the exact-key scan and the pattern scan.
mem_job="$(sed -n '/^  memory:$/,$p' "$wf")"
order="$(grep -noE 'bench-key-scan\.sh "\$OUT"|key-pattern\.txt "\$OUT"|cat "\$OUT/answers\.log"' <<<"$mem_job" | cut -d: -f2- | tr '\n' ' ')"
[ "$order" = 'bench-key-scan.sh "$OUT" key-pattern.txt "$OUT" cat "$OUT/answers.log" ' ] \
  && ok "memory job scans before it shows" || bad "memory job order: $order"
grep -qF "if: inputs.slices != 'memory'" "$wf" && ok "memory runs no microVM bench" || bad "bench job runs for memory"

printf 'bfclVersion: "2026.3.23"\nseed: 1\nsliceVersion: bfcl-2026.3.23-s1\n' > "$tmp/slice.yaml"
line="$(SLICE_FILE="$tmp/slice.yaml" SHA=abc REF=refs/heads/main RUN_ID=7 RUN_ATTEMPT=2 JOB_URL=https://x/job/9 \
  MODEL=anthropic/claude-haiku-5.5 PROFILE=base BENCH_KEY=credits MAX_USD=0.10 CASES=3 IS_MOCK=false \
  STARTED_AT=2026-12-19T00:00:00Z ENDED_AT=2026-12-19T00:10:00Z "$ci/bench-meta.sh")"
case "$line" in "BENCH-META {"*) ok "meta line prefix" ;; *) bad "meta line prefix: $line" ;; esac
j="${line#BENCH-META }"
exp='{"sha":"abc","ref":"refs/heads/main","runId":"7","runAttempt":"2","jobUrl":"https://x/job/9","model":"anthropic/claude-haiku-5.5","profile":"base","key":"credits","maxUsd":0.1,"cases":3,"mock":false,"sliceVersion":"bfcl-2026.3.23-s1","bfclVersion":"2026.3.23","startedAt":"2026-12-19T00:00:00Z","endedAt":"2026-12-19T00:10:00Z"}'
[ "$(jq -cS ".maxUsd |= (. * 1)" <<<"$j")" = "$(jq -cS ".maxUsd |= (. * 1)" <<<"$exp")" ] && ok "meta fields" || bad "meta fields: $j"
m="$(SLICE_FILE="$tmp/slice.yaml" MODEL=x BENCH_KEY=credits IS_MOCK=true CASES=all "$ci/bench-meta.sh")"
[ "$(jq -c '[.mock,.model,.cases,.key]' <<<"${m#BENCH-META }")" = '[true,"mock","all",null]' ] && ok "mock meta" || bad "mock meta: $m"

echo "bench inputs: $pass passed, $fail failed"
[ "$fail" = 0 ]
