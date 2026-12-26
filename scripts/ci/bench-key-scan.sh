#!/usr/bin/env bash
# Searches a bench run's output for the exact value of the key it used, whatever the key looks like
# (key-pattern.txt knows only sk- and vck_ keys). The key comes on stdin, never as an argument, and
# is never printed: a match names the files only. Exits 0 only when the search ran and found nothing;
# a match, an empty key or a failed search exits 1. It changes no file: bench.yml's "Key grep" step
# drops the output unless this script passed.
#   printf '%s' "$KEY" | scripts/ci/bench-key-scan.sh <dir>...
set -uo pipefail
key="$(tr -d '[:space:]')"
[ -n "$key" ] || { echo "::error::the exact key scan got an empty key"; exit 1; }
rc=0
printf '%s\n' "$key" | grep -rlF -f - -- "$@" || rc=$?
case "$rc" in
  1) echo "exact key scan: clean" ;;
  0) echo "::error::the run's key is in the bench output"; exit 1 ;;
  *) echo "::error::the exact key scan failed (grep exit $rc)"; exit 1 ;;
esac
