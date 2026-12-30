#!/usr/bin/env bash
# bench.yml's slice inputs (BB-R40): `slices` empty, bfcl or memory (ME-R701); `cases` all or 1..200,
# and only with `slices=bfcl` (the runner's own --cases check agrees: BB-R29). With <key>, also that the key fits every
# model (BB-R69): the Token Pass key and the four pass models go only with each other. A mock run
# uses no key. One ::error:: line and exit 1 on a bad value.
#   scripts/ci/check-bench-inputs.sh <slices> <cases> [<key> <comma list of models> <mock>]
set -uo pipefail
slices="${1:-}" cases="${2:-all}"
[ -n "$cases" ] || cases=all
case "$slices" in ''|bfcl|memory) ;; *) echo "::error::slices must be empty, bfcl or memory"; exit 1 ;; esac
[ "$slices" != memory ] || [ "$cases" = all ] || { echo "::error::cases must be all with slices=memory"; exit 1; }
if [ "$cases" != all ]; then
  [ -n "$slices" ] || { echo "::error::cases needs slices"; exit 1; }
  case "$cases" in *[!0-9]*|0*) echo "::error::cases must be all or a whole number from 1 to 200"; exit 1 ;; esac
  [ "$cases" -le 200 ] || { echo "::error::cases must be all or a whole number from 1 to 200"; exit 1; }
fi
key="${3:-}" models="${4:-}" mock="${5:-false}"
if [ -n "$key" ] && [ "$mock" != true ]; then
  "$(dirname "${BASH_SOURCE[0]}")/bench-key.sh" "$key" >/dev/null 2>&1 || { echo "::error::key must be credits or token-pass"; exit 1; }
  # `read` takes one line, so a second line would go unchecked.
  case "$models" in *$'\n'*) echo "::error::models must be one line"; exit 1 ;; esac
  # The memory embeddings are not a Token Pass model.
  [ "$slices" != memory ] || [ "$key" = credits ] || { echo "::error::slices=memory runs only with key=credits"; exit 1; }
  IFS=, read -ra list <<<"$models"
  for m in "${list[@]}"; do
    m="$(tr -d '[:space:]' <<<"$m")"
    # slices=memory: `<model>=<samples>`.
    [ "$slices" != memory ] || m="${m%%=*}"
    case "$m" in
      '') continue ;;
      deepseek/deepseek-v4.1-flash-1214|zai/glm-5.3-flash|zai/glm-5.3|moonshotai/kimi-k3.1-pro) needs=token-pass ;;
      *) needs=credits ;;
    esac
    [ "$needs" = "$key" ] || { echo "::error::model $m runs only with key=$needs, not key=$key"; exit 1; }
  done
fi
exit 0
