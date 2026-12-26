#!/usr/bin/env bash
# Prints a slice job's BENCH-META line (BB-R41): which commit, ref, run, job, model, profile, cap,
# cases, mock, slice versions and times made the case lines and rows printed after it.
# `key` is the bench.yml input (credits or token-pass, BB-R71), null for a mock run, which uses none.
# Reads: SHA REF RUN_ID RUN_ATTEMPT JOB_URL MODEL PROFILE BENCH_KEY MAX_USD CASES IS_MOCK STARTED_AT ENDED_AT,
# and SLICE_FILE (default e2e/public/bfcl-slice.yaml).
#   scripts/ci/bench-meta.sh
set -euo pipefail
slice_file="${SLICE_FILE:-e2e/public/bfcl-slice.yaml}"
field() { sed -n "s/^$1: *//p" "$slice_file" | head -n 1 | tr -d "\"'"; }
mock=false; [ "${IS_MOCK:-false}" = true ] && mock=true
model="${MODEL:-}"; key="${BENCH_KEY:-}"
if [ "$mock" = true ]; then model=mock; key=""; fi
cases="${CASES:-all}"; [ -n "$cases" ] || cases=all
printf 'BENCH-META %s\n' "$(jq -cn \
  --arg sha "${SHA:-}" --arg ref "${REF:-}" --arg runId "${RUN_ID:-}" --arg runAttempt "${RUN_ATTEMPT:-1}" \
  --arg jobUrl "${JOB_URL:-}" --arg model "$model" --arg profile "${PROFILE:-base}" --arg key "$key" \
  --arg maxUsd "${MAX_USD:-}" --arg cases "$cases" --argjson mock "$mock" \
  --arg sliceVersion "$(field sliceVersion)" --arg bfclVersion "$(field bfclVersion)" \
  --arg startedAt "${STARTED_AT:-}" --arg endedAt "${ENDED_AT:-}" \
  '{sha:$sha, ref:$ref, runId:$runId, runAttempt:$runAttempt, jobUrl:$jobUrl, model:$model,
    profile:$profile, key:(if $key == "" then null else $key end), maxUsd:($maxUsd|tonumber? // null), cases:($cases|tonumber? // $cases),
    mock:$mock, sliceVersion:$sliceVersion, bfclVersion:$bfclVersion, startedAt:$startedAt, endedAt:$endedAt}')"
