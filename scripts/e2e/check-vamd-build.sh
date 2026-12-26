#!/usr/bin/env bash
# Proves process-guest mode is absent from the default vamd and present (and
# bounded) in the `process-guest` build. Container-runnable, no root needed.
# Also proves the bench bridge (BB1) is absent from the default vamd and present in the
# `bench-bridge` build. Builds the default, bench-bridge and process-guest vamd one after the
# other and inspects each right after its build (cargo reuses target/debug/vamd). Leaves the
# process-guest build in place.
set -euo pipefail

cd "$(dirname "$0")/../.."
target_dir="${CARGO_TARGET_DIR:-target}"
bin="$target_dir/debug/vamd"
fail=0
say() { printf '%s\n' "$*"; }
bad() { say "FAIL: $*"; fail=1; }
ok() { say "ok:   $*"; }

# Strings only the process-guest build may contain.
# UpstreamRedirect: the test-only gate redirect for the Graph mock (vam-network, feature process-guest).
# VAMD_PROCESS_MARKETPLACE_URLS, protocol.file.allow and protocol.http.allow: the marketplace seam and the
# `file://` and loopback `http://` transports it needs (vamd's marketplace fetch is https only; the others are
# compiled out of a default vamd).
# /v1/process/marketplace-reset: the test-only route that returns a node's marketplace installs to the boot state (CN-4.5).
markers=(VAMD_PROCESS_GUEST_BIN ProcessVmm "PROCESS GUEST MODE" process-guest oversize.e2e.test VAMD_PROCESS_CONNECTOR_ENDPOINTS UpstreamRedirect VAMD_PROCESS_MARKETPLACE_URLS "protocol.file.allow" "protocol.http.allow" "/v1/process/marketplace-reset")
# The default build's rejection must still name the prefix, or the check below is vacuous.
reject_marker="not compiled into this vamd"
# Strings only the bench-bridge build may contain: the mapped URL and the startup banner. Not the
# setting's name, which the default build must hold in its refusal (BB-R3).
bench_markers=("bench-bridge.invalid" "BENCH BRIDGE MODE")
bench_refusal="VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled into this vamd"

# No grep -q here: it would SIGPIPE strings, and pipefail would report a match as a miss.
has_string() { strings -a "$bin" | grep -F -- "$1" >/dev/null; }

say "== default build (a normal vamd) =="
cargo build -q -p vam-orchestrator --bin vamd
for m in "${markers[@]}"; do
  if has_string "$m"; then bad "default vamd contains process-mode marker: $m"; else ok "default vamd has no '$m'"; fi
done
if has_string "$reject_marker" && has_string "VAMD_PROCESS_"; then
  ok "default vamd carries the VAMD_PROCESS_ rejection (the marker check can fail)"
else
  bad "default vamd lacks the VAMD_PROCESS_ rejection"
fi
if cargo tree -q -p vam-orchestrator -e normal,features | grep -E 'process-guest' >/dev/null; then
  bad "default dependency tree enables process-guest"
else
  ok "default dependency tree does not enable process-guest"
fi
for m in "${bench_markers[@]}"; do
  if has_string "$m"; then bad "default vamd contains bench-bridge marker: $m"; else ok "default vamd has no '$m'"; fi
done
if has_string "$bench_refusal"; then
  ok "default vamd carries the VAMD_BENCH_MCP_URL refusal"
else
  bad "default vamd lacks the VAMD_BENCH_MCP_URL refusal"
fi
if cargo tree -q -p vam-orchestrator -e normal,features | grep -E 'bench-bridge' >/dev/null; then
  bad "default dependency tree enables bench-bridge"
else
  ok "default dependency tree does not enable bench-bridge"
fi

say "== bench-bridge build =="
cargo build -q -p vam-orchestrator --bin vamd --features bench-bridge
for m in "${bench_markers[@]}"; do
  if has_string "$m"; then ok "bench vamd has '$m' (the check can fail)"; else bad "bench vamd lacks marker: $m"; fi
done

say "== process-guest build =="
cargo build -q -p vam-orchestrator --bin vamd --features process-guest
for m in "${markers[@]}"; do
  if has_string "$m"; then ok "feature vamd has '$m' (the check can fail)"; else bad "feature vamd lacks marker: $m"; fi
done

say "== sources =="
# Nothing in the workspace turns the feature on for a dependency, or by default.
if scripts/e2e/check-manifests.sh; then ok "manifests are clean"; else bad "manifest check failed"; fi
# The bench mapping is used only by McpClient::connect (BB-R9): exactly one caller, in mcp_client.rs.
map_callers="$(grep -rn --include='*.rs' 'bench_bridge::map(' crates brokers | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' || true)"
if [ "$(printf '%s' "$map_callers" | grep -c .)" = 1 ] && grep -q '^crates/vam-orchestrator/src/mcp_client.rs:' <<< "$map_callers"; then
  ok "bench_bridge::map has one caller, in mcp_client.rs"
else
  bad "bench_bridge::map must have exactly one caller, in mcp_client.rs; found: ${map_callers:-none}"
fi
if grep -vE '^[[:space:]]*//' crates/vam-orchestrator/src/manager.rs | grep -n 'new_adopted' >/dev/null; then
  bad "manager.rs still builds FirecrackerVmm::new_adopted (teardown must go through the VmmFactory)"
else
  ok "manager.rs has no FirecrackerVmm::new_adopted"
fi

if [ "$fail" -ne 0 ]; then say "check-vamd-build: FAILED"; exit 1; fi
say "check-vamd-build: PASS"
