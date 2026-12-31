#!/usr/bin/env bash
# Measures the speed of apps on this machine (full-apps FA-R423): a throwaway node from an
# installed kit, the example CRM with 5,000 people and 20,000 notes, no model and no key, not a
# cent. Takes about 20 minutes. Runbook: docs, orchestrator, "Pages and widgets", "Speed of apps".
#
#   sudo env "PATH=$PATH" scripts/apps-speed.sh --kit DIR [--out DIR]
#
#   --kit DIR  the unpacked node kit (vam-node-<version>-<target>/) the node was installed from
#              with `vam node init`; its vamd is measured and its vam checks the node first.
#   --out DIR  where the results go (default target/e2e/apps-speed-<version>-<time>).
#
# Needs: a checkout of this repository, `node` and `jq`, root (the node runs the jailer), and the
# runner, built once: cargo build -p vam-e2e
# Env: VAM_E2E_BIN (default $CARGO_TARGET_DIR/debug/vam-e2e, else target/debug/vam-e2e),
#      VAM_ASSETS_DIR (default /var/lib/vam/assets), VAMD_FIRECRACKER_BIN, VAMD_JAILER_BIN,
#      VAM_KERNEL_PATH and VAM_ROOTFS_PATH win over the assets dir when set; VAM_SPEED_ROUNDS
#      (40; less is a trial run, not a measurement).
set -uo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
die() { echo "apps-speed: $*" >&2; exit 2; }

kit="" out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --kit) kit="${2:-}"; shift 2 ;;
    --out) out="${2:-}"; shift 2 ;;
    -h|--help) sed -n '2,19p' "$0"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done
[ -n "$kit" ] || die "--kit DIR is required"
command -v jq >/dev/null || die "jq is required"
command -v node >/dev/null || die "node is required (the measuring script is Node)"
for b in vamd vam; do
  [ -x "$kit/$b" ] || die "the kit $kit has no $b"
done
kit="$(cd "$kit" && pwd)"

# The node check: nothing is measured on a node that does not work.
check_json="$("$kit/vam" node check --json 2>/dev/null)" || {
  jq -r '.features[]? | select(.state != "working") | "  \(.state) \(.name): \(.reason)"' <<< "$check_json" >&2 2>/dev/null
  die "vam node check did not pass; nothing was started"
}
version="$("$kit/vam" --version 2>/dev/null | awk '{print $2; exit}')"
[ -n "$version" ] || die "could not read the kit's version from $kit/vam --version"

assets="${VAM_ASSETS_DIR:-/var/lib/vam/assets}"
export VAM_E2E_VAMD="$kit/vamd" VAM_E2E_SKIP_BUILD=1 VAM_E2E_CLI="$kit/vam"
export VAMD_FIRECRACKER_BIN="${VAMD_FIRECRACKER_BIN:-$assets/firecracker}"
export VAMD_JAILER_BIN="${VAMD_JAILER_BIN:-$assets/jailer}"
export VAM_KERNEL_PATH="${VAM_KERNEL_PATH:-$assets/vmlinux}"
export VAM_ROOTFS_PATH="${VAM_ROOTFS_PATH:-$assets/rootfs.ext4}"
export VAM_SNAPSHOT_RESTORE=1 VAM_TIMING=1
e2e="${VAM_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/vam-e2e}"
[ -x "$e2e" ] || command -v "$e2e" >/dev/null || die "no vam-e2e at $e2e (cargo build -p vam-e2e, or set VAM_E2E_BIN)"
[ -n "$out" ] || out="$repo/target/e2e/apps-speed-$version-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$out" || die "cannot make $out"

cd "$repo" || die "no repository at $repo"
"$e2e" run --root "$repo/e2e" --firecracker --bin-dir "$kit" \
  --scenarios a-crm-with-many-people-is-measured --budget 60m --scenario-budget 55m --out "$out"
rc=$?
if [ -s "$out/apps-speed.md" ]; then
  echo "apps-speed: measured on this machine with $version; results in $out/apps-speed.md and .json"
else
  echo "apps-speed: no result was written (runner exit $rc); see $out/briefs/" >&2
fi
exit "$rc"
