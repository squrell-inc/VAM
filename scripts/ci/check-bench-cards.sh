#!/usr/bin/env bash
# Bench cards and findings notes are add-only (BB-R48, BB-R49). Fails when, compared with <base>, a
# committed card or note other than README.md or TEMPLATE.md was changed, renamed or deleted; when a
# card's .json holds a mock job; when a card lacks one of its three files; or when a key-shaped string
# (scripts/ci/key-pattern.txt) is in any of them. Without <base> only the file checks run.
#   scripts/ci/check-bench-cards.sh [<base commit>]
set -uo pipefail
repo="$(git rev-parse --show-toplevel)"
cd "$repo" || exit 2
base="${1:-}"
pattern="$(cat "$(dirname "${BASH_SOURCE[0]}")/key-pattern.txt")"
err=0
no() { echo "::error::bench cards: $1"; err=1; }

[ -f bench/baselines/README.md ] || no "bench/baselines/README.md is missing"
t=bench/findings/TEMPLATE.md
if [ -f "$t" ]; then
  for h in "## Headline" "## Top patterns" "## Ranked tweaks" "## Bench fixes" "## Spend"; do
    grep -qxF -- "$h" "$t" || no "$t lacks the heading '$h'"
  done
else
  no "$t is missing"
fi

if [ -n "$base" ]; then
  while IFS=$'\t' read -r st a b; do
    [ -n "$st" ] || continue
    case "$st" in
      A) continue ;;
      R*|C*) p="$a -> $b" ;;
      *) p="$a" ;;
    esac
    case "$(basename "$a")" in README.md|TEMPLATE.md) [ "${st:0:1}" = M ] && continue ;; esac
    no "$p was changed ($st): committed cards and findings notes are never edited"
  done < <(git diff --name-status -M "$base" HEAD -- bench/baselines bench/findings)
fi

for j in bench/baselines/*.json; do
  [ -f "$j" ] || continue
  n="${j%.json}"
  [ -f "$n.md" ] && [ -f "$n-cases.jsonl" ] || no "card $(basename "$n") needs .md, .json and -cases.jsonl"
  if ! jq -e '[.jobs[]?.mock] | any | not' "$j" >/dev/null 2>&1; then
    no "$j holds a mock job (or does not parse): mock runs make no committed card"
  fi
done
for m in bench/baselines/*.md; do
  [ -f "$m" ] || continue
  case "$m" in */README.md) continue ;; esac
  n="${m%.md}"
  [ -f "$n.json" ] && [ -f "$n-cases.jsonl" ] || no "card $(basename "$n") needs .md, .json and -cases.jsonl"
done
if [ -d bench/baselines ] || [ -d bench/findings ]; then
  if grep -rlEI -- "$pattern" bench/baselines bench/findings 2>/dev/null; then
    no "a key-shaped string is in the files above"
  fi
fi
[ "$err" = 0 ] && echo "bench cards: ok"
exit "$err"
