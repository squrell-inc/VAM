#!/usr/bin/env bash
# The repository secret a bench.yml run reads for its `key` input (BB-R68): prints the secret's name,
# never a value. This script is the only place that names either secret. An unknown value prints
# nothing on stdout, one ::error:: line on stderr, and exits 1: there is no default and no fallback.
#   scripts/ci/bench-key.sh <credits|token-pass>
set -uo pipefail
case "${1:-}" in
  credits) echo VERCEL_AI_GATEWAY_API_KEY ;;
  token-pass) echo VERCEL_TOKEN_PASS_KEY ;;
  *) echo "::error::key must be credits or token-pass" >&2; exit 1 ;;
esac
