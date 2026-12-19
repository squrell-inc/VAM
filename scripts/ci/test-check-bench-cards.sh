#!/usr/bin/env bash
# Tests check-bench-cards.sh (BB-R48, BB-R49) in a throwaway git repo. Offline. Run by rust.yml's checks job.
set -uo pipefail
ci="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$ci/../.." && pwd)"
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  ok   $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL $1"; [ -z "${2:-}" ] || printf '       %s\n' "$2"; }
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
fresh() {
  rm -rf "$tmp/r"; mkdir -p "$tmp/r/scripts/ci" "$tmp/r/bench/baselines" "$tmp/r/bench/findings"
  cp "$ci/check-bench-cards.sh" "$ci/key-pattern.txt" "$tmp/r/scripts/ci/"
  cp "$repo/bench/baselines/README.md" "$tmp/r/bench/baselines/"
  cp "$repo/bench/findings/TEMPLATE.md" "$tmp/r/bench/findings/"
  card 2026-12-01-rc8-check1 false
  echo "# note" > "$tmp/r/bench/findings/2026-12-01-check1.md"
  git -C "$tmp/r" init -q && git -C "$tmp/r" add -A && git -C "$tmp/r" -c user.name=t -c user.email=t@t commit -qm base
  base="$(git -C "$tmp/r" rev-parse HEAD)"
}
card() { # card <name> <mock>
  local d="$tmp/r/bench/baselines"
  echo "# Bench card $1" > "$d/$1.md"
  printf '{"card":"%s","jobs":[{"model":"m","mock":%s}]}\n' "$1" "$2" > "$d/$1.json"
  echo '{"case":"a"}' > "$d/$1-cases.jsonl"
}
commit() { git -C "$tmp/r" add -A && git -C "$tmp/r" -c user.name=t -c user.email=t@t commit -qm c; }
check() { (cd "$tmp/r" && scripts/ci/check-bench-cards.sh "$base" 2>&1); }
want() { # want <name> <rc> <text or ''>
  out="$(check)"; rc=$?
  if [ "$rc" = "$2" ] && { [ -z "$3" ] || grep -qF -- "$3" <<<"$out"; }; then ok "$1"; else bad "$1" "rc=$rc $out"; fi
}

fresh; card 2026-12-19-rc9-check1 false; echo "# n" > "$tmp/r/bench/findings/2026-12-19-check1.md"; commit
want "a clean add passes" 0 "bench cards: ok"
fresh; echo x >> "$tmp/r/bench/baselines/2026-12-01-rc8-check1.md"; commit
want "an edited card fails" 1 "never edited"
fresh; echo x >> "$tmp/r/bench/findings/2026-12-01-check1.md"; commit
want "an edited note fails" 1 "never edited"
fresh; git -C "$tmp/r" rm -q bench/baselines/2026-12-01-rc8-check1-cases.jsonl; commit
want "a deleted card file fails" 1 "never edited"
fresh; git -C "$tmp/r" mv bench/findings/2026-12-01-check1.md bench/findings/2026-12-02-check1.md; commit
want "a renamed note fails" 1 "never edited"
fresh; echo "more" >> "$tmp/r/bench/baselines/README.md"; echo "more" >> "$tmp/r/bench/findings/TEMPLATE.md"; commit
want "README and TEMPLATE may change" 0 "bench cards: ok"
fresh; card 2026-12-19-mock true; commit
want "a mock card fails" 1 "mock job"
fresh; card 2026-12-19-rc9-check1 false; rm "$tmp/r/bench/baselines/2026-12-19-rc9-check1-cases.jsonl"; commit
want "a card missing a file fails" 1 "needs .md, .json and -cases.jsonl"
fresh; card 2026-12-19-rc9-check1 false; echo 'key vck_ABCDEFGHIJKLMNOP' >> "$tmp/r/bench/baselines/2026-12-19-rc9-check1.md"; commit
want "a key-shaped string fails" 1 "key-shaped"
fresh; sed -i '/^## Spend$/d' "$tmp/r/bench/findings/TEMPLATE.md"; commit
want "a template missing a heading fails" 1 "## Spend"

echo "bench cards: $pass passed, $fail failed"
[ "$fail" = 0 ]
