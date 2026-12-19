#!/usr/bin/env bash
# bench.yml's slice inputs (BB-R40): `slices` empty or bfcl; `cases` all or 1..200, and only with
# `slices` (the runner's own --cases check agrees: BB-R29). One ::error:: line and exit 1 on a bad value.
#   scripts/ci/check-bench-inputs.sh <slices> <cases>
set -uo pipefail
slices="${1:-}" cases="${2:-all}"
[ -n "$cases" ] || cases=all
case "$slices" in ''|bfcl) ;; *) echo "::error::slices must be empty or bfcl"; exit 1 ;; esac
if [ "$cases" != all ]; then
  [ -n "$slices" ] || { echo "::error::cases needs slices"; exit 1; }
  case "$cases" in *[!0-9]*|0*) echo "::error::cases must be all or a whole number from 1 to 200"; exit 1 ;; esac
  [ "$cases" -le 200 ] || { echo "::error::cases must be all or a whole number from 1 to 200"; exit 1; }
fi
exit 0
