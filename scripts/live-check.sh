#!/usr/bin/env bash
# The live check (harness-hardening HH8, spec/features/harness-hardening/8-live-check.md): runs each
# harness switch in e2e/live-checks.yaml once with a real model, on a node built from a release kit,
# under a dollar cap, then scans what it wrote for secrets and copies a clean report into bench/live/.
# Spends money: run it only on the owner's word. Runbook: e2e/README.md, "Live check".
#
#   scripts/live-check.sh --kit DIR --model ID --state-dir DIR [--cap-usd 1] [--only a,b]
#                         [--provider direct|vercel] [--advisor-model ID] [--out DIR]
#
#   --kit DIR        the unpacked node kit (vam-node-<version>-<target>/) the node was installed from
#                    with `vam node init`; its vamd runs the check and its vam checks the node first.
#   --model ID       the catalog model to check with (no default; the runbook names one).
#   --state-dir DIR  the bench node's state dir, whose vault holds the provider key.
#
# Env: VAM_E2E_BIN (default $CARGO_TARGET_DIR/debug/vam-e2e, else target/debug/vam-e2e),
#      GITLEAKS (default gitleaks), VAM_ASSETS_DIR (default /var/lib/vam/assets, where `vam node
#      init` put the Firecracker, jailer, kernel and rootfs); VAMD_FIRECRACKER_BIN, VAMD_JAILER_BIN,
#      VAM_KERNEL_PATH and VAM_ROOTFS_PATH win over the assets dir when set; VAM_LIVE_DEST (default
#      <repo>/bench/live, a test seam) is where a clean real report is copied.
# Exit: 0 every entry ran (pass, fail or error), 3 stopped at the cap, 2 refused before anything
#       was spent (bad arguments, kit, or node check), 1 the secret scan found something (nothing
#       copied), or the runner's own exit code.
set -uo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
die() { echo "live-check: $*" >&2; exit 2; }

kit="" model="" state_dir="" cap="1" only="" provider="" advisor="" out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --kit) kit="${2:-}"; shift 2 ;;
    --model) model="${2:-}"; shift 2 ;;
    --state-dir) state_dir="${2:-}"; shift 2 ;;
    --cap-usd) cap="${2:-}"; shift 2 ;;
    --only) only="${2:-}"; shift 2 ;;
    --provider) provider="${2:-}"; shift 2 ;;
    --advisor-model) advisor="${2:-}"; shift 2 ;;
    --out) out="${2:-}"; shift 2 ;;
    -h|--help) sed -n '2,23p' "$0"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done
[ -n "$kit" ] || die "--kit DIR is required"
[ -n "$model" ] || die "--model ID is required (there is no default model)"
[ -n "$state_dir" ] || die "--state-dir DIR is required (the bench node's vault holds the provider key)"
command -v jq >/dev/null || die "jq is required"
for b in vamd vam; do
  [ -x "$kit/$b" ] || die "the kit $kit has no $b"
done

# 1. The node check (HH-R149). Nothing that costs money starts unless it passes.
check_json="$("$kit/vam" node check --json 2>/dev/null)"
check_rc=$?
if [ "$check_rc" != 0 ]; then
  echo "live-check: vam node check did not pass (exit $check_rc); nothing was started:" >&2
  jq -r '.features[]? | select(.state != "working") | "  \(.state) \(.name)\(if .needed then " (needed)" else "" end): \(.reason)\(if .fix != "" then "\n    fix: \(.fix)" else "" end)"' \
    <<< "$check_json" >&2 2>/dev/null || printf '%s\n' "$check_json" >&2
  exit 2
fi
version="$("$kit/vam" --version 2>/dev/null | awk '{print $2; exit}')"
[ -n "$version" ] || die "could not read the kit's version from $kit/vam --version"

# 2. The run (HH-R150): the kit's vamd, the node's installed assets.
assets="${VAM_ASSETS_DIR:-/var/lib/vam/assets}"
export VAM_E2E_VAMD="$kit/vamd" VAM_E2E_SKIP_BUILD=1
export VAMD_FIRECRACKER_BIN="${VAMD_FIRECRACKER_BIN:-$assets/firecracker}"
export VAMD_JAILER_BIN="${VAMD_JAILER_BIN:-$assets/jailer}"
export VAM_KERNEL_PATH="${VAM_KERNEL_PATH:-$assets/vmlinux}"
export VAM_ROOTFS_PATH="${VAM_ROOTFS_PATH:-$assets/rootfs.ext4}"
e2e="${VAM_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/vam-e2e}"
[ -x "$e2e" ] || command -v "$e2e" >/dev/null || die "no vam-e2e at $e2e (cargo build -p vam-e2e, or set VAM_E2E_BIN)"
[ -n "$out" ] || out="$repo/target/e2e/live-$version-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$out" || die "cannot make $out"

args=(run --root "$repo/e2e" --firecracker --bin-dir "$kit" --live --real --model "$model"
      --max-usd "$cap" --live-version "$version" --state-dir "$state_dir" --out "$out")
[ -n "$only" ] && args+=(--only "$only")
[ -n "$provider" ] && args+=(--provider "$provider")
[ -n "$advisor" ] && args+=(--advisor-model "$advisor")
echo "live-check: $version, model $model, cap $cap USD, out $out"
"$e2e" "${args[@]}"
rc=$?

# 3. The secret scan over everything written (HH-R151). A finding names its file, never its value.
findings=0
gitleaks="${GITLEAKS:-gitleaks}"
if ! command -v "$gitleaks" >/dev/null 2>&1; then
  echo "live-check: gitleaks is not installed (scripts/release/install-tool.sh gitleaks, or GITLEAKS=/path); nothing copied" >&2
  findings=1
elif ! "$gitleaks" dir "$out" --no-banner --redact -c "$repo/.gitleaks.toml" >/dev/null 2>&1; then
  echo "live-check: gitleaks reported findings under $out (run it there to see them)" >&2
  findings=1
fi
while IFS= read -r f; do
  [ -n "$f" ] || continue
  echo "live-check: a key in ${f#"$out"/}" >&2
  findings=1
done < <(grep -arlE 'vam_sk_(dev_)?[0-9a-f]{64}|vam_sk_e2e_[0-9a-f]{16,}|\bsk-[A-Za-z0-9_-]{10,}|vck_[A-Za-z0-9_-]{10,}' "$out" 2>/dev/null | LC_ALL=C sort)
if [ "$findings" != 0 ]; then
  echo "live-check: the secret scan failed; nothing was copied into the repository" >&2
  exit 1
fi

# 4. Copy a clean real report into bench/live/ (HH-R152). A mock or stopped report never is.
res="$out/live-results.json"
if [ ! -f "$res" ]; then
  echo "live-check: no report was written (runner exit $rc)" >&2
  exit "$rc"
fi
if [ "$(jq -r '(.mock == false) and (.stoppedAt == null)' "$res")" != true ]; then
  echo "live-check: the report is a mock or stopped run; not copied. It is in $out"
  exit "$rc"
fi
dest="${VAM_LIVE_DEST:-$repo/bench/live}"
if mkdir -p "$dest/$version" 2>/dev/null && [ -w "$dest" ]; then
  rm -rf "$dest/$version/recorded"
  if ! { cp "$res" "$dest/$version.json" && cp "$out/live-report.md" "$dest/$version.md" \
         && cp -r "$out/recorded" "$dest/$version/recorded"; }; then
    echo "live-check: copying the report into $dest failed" >&2
    exit 1
  fi
  echo "live-check: copied to bench/live/$version.json, $version.md and $version/recorded/"
else
  echo "live-check: the checkout is not writable; copy these on a writable one:"
  echo "  $res -> bench/live/$version.json"
  echo "  $out/live-report.md -> bench/live/$version.md"
  echo "  $out/recorded/ -> bench/live/$version/recorded/"
fi
exit "$rc"
