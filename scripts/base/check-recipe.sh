#!/usr/bin/env bash
# Checks that a base recipe stays inside the planned Vamfile grammar: only FROM, RUN, COPY,
# ENV, ARG, WORKDIR and LABEL, plus the `# syntax=` directive (design/agent-experience.md III.2).
#
#   scripts/base/check-recipe.sh [Dockerfile...]  default: the base recipe beside this script and
#                                                 every scripts/images/<name>/Dockerfile
set -euo pipefail
if [ "$#" -gt 1 ]; then
  for f in "$@"; do "${BASH_SOURCE[0]}" "$f"; done
  exit 0
fi
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ "$#" -eq 0 ]; then
  set -- "$here/Dockerfile"
  for f in "$here"/../images/*/Dockerfile; do [ -f "$f" ] && set -- "$@" "$f"; done
  if [ "$#" -gt 1 ]; then exec "${BASH_SOURCE[0]}" "$@"; fi
fi
file="$1"
[ -f "$file" ] || { echo "check-recipe: $file not found" >&2; exit 2; }

awk -v file="$file" '
  BEGIN { cont = 0; bad = 0; seen = 0 }
  {
    line = $0
    if (cont) { cont = (line ~ /\\[ \t]*$/); next }      # continuation of the previous instruction
    sub(/^[ \t]+/, "", line)
    if (line == "") next
    if (line ~ /^#/) next                                   # comment or the syntax directive
    split(line, w, /[ \t]+/)
    ins = toupper(w[1])
    if (ins !~ /^(FROM|RUN|COPY|ENV|ARG|WORKDIR|LABEL)$/) {
      printf "%s:%d: instruction %s is outside the Vamfile grammar\n", file, NR, w[1] > "/dev/stderr"
      bad = 1
    }
    seen++
    cont = (line ~ /\\[ \t]*$/)
  }
  END {
    if (seen == 0) { print file ": no instructions" > "/dev/stderr"; exit 1 }
    exit bad
  }
' "$file"
echo "check-recipe: $file ok"
