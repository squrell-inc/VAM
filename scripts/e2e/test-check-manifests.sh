#!/usr/bin/env bash
# Tests check-manifests.sh's bench-bridge rule (BB-R1) on fixture trees, then the real tree.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
check="$here/check-manifests.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

orch='[package]
name = "vam-orchestrator"

[features]
default = []
bench-bridge = []
'

# fixture <name> <orchestrator Cargo.toml> [<other crate Cargo.toml>]
fixture() {
  local dir="$work/$1"
  mkdir -p "$dir/crates/vam-orchestrator" "$dir/crates/other"
  printf '%s' "$2" > "$dir/crates/vam-orchestrator/Cargo.toml"
  printf '%s' "${3:-[package]
name = \"other\"
}" > "$dir/crates/other/Cargo.toml"
  echo "$dir"
}

expect() { # expect pass|fail <name> <dir> [<needle>]
  local want="$1" name="$2" dir="$3" needle="${4:-}" out code=0
  out="$("$check" "$dir" 2>&1)" || code=$?
  if [ "$want" = pass ] && [ "$code" -ne 0 ]; then
    echo "FAIL: $name should pass"; echo "$out"; fail=1; return
  fi
  if [ "$want" = fail ]; then
    if [ "$code" -eq 0 ]; then echo "FAIL: $name should fail"; echo "$out"; fail=1; return; fi
    if [ -n "$needle" ] && ! grep -qF -- "$needle" <<< "$out"; then
      echo "FAIL: $name: no '$needle' in:"; echo "$out"; fail=1; return
    fi
  fi
  echo "ok:   $name"
}

expect pass "the definition alone passes" "$(fixture good "$orch")"

expect fail "default = [\"bench-bridge\"] fails with file:line" \
  "$(fixture default '[package]
name = "vam-orchestrator"

[features]
default = ["bench-bridge"]
bench-bridge = []
')" "./crates/vam-orchestrator/Cargo.toml:5"

expect fail "a dependency enabling bench-bridge fails" \
  "$(fixture dep "$orch" '[package]
name = "other"

[dependencies]
vam-orchestrator = { path = "../vam-orchestrator", features = ["bench-bridge"] }
')" "./crates/other/Cargo.toml:5"

expect fail "a dev-dependency enabling bench-bridge fails" \
  "$(fixture devdep "$orch" '[package]
name = "other"

[dev-dependencies]
vam-orchestrator = { path = "../vam-orchestrator", features = ["bench-bridge"] }
')" "./crates/other/Cargo.toml:5"

expect fail "another crate's feature enabling it fails" \
  "$(fixture feat "$orch" '[package]
name = "other"

[features]
bench = ["vam-orchestrator/bench-bridge"]
')" "./crates/other/Cargo.toml:5"

expect fail "a feature of vam-orchestrator turning it on fails" \
  "$(fixture self '[package]
name = "vam-orchestrator"

[features]
default = []
bench-bridge = []
bench-all = ["bench-bridge"]
')" "./crates/vam-orchestrator/Cargo.toml:7"

expect fail "a multi-line default list naming it fails" \
  "$(fixture multiline '[package]
name = "vam-orchestrator"

[features]
default = [
  "bench-bridge",
]
bench-bridge = []
')" "./crates/vam-orchestrator/Cargo.toml:6"

expect pass "the real tree passes" "$root"

if [ "$fail" -ne 0 ]; then echo "test-check-manifests: FAILED"; exit 1; fi
echo "test-check-manifests: PASS"
