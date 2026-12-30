#!/usr/bin/env bash
# Fails when a workspace crate linked into a guest binary is missing from GUEST_CRATES
# (scripts/e2e/firecracker-assets.sh) or from a fc-assets cache key: either gap leaves a stale
# guest image in use. Run by rust.yml's `checks` job.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
assets=scripts/e2e/firecracker-assets.sh
list=" $(sed -n 's/^GUEST_CRATES="\(.*\)"$/\1/p' "$assets") "
# vam-runtime is build-guest.sh's build; vam-doc, vam-ask and vam-app are build-reader.sh's.
deps=""
for p in vam-runtime vam-doc vam-ask vam-app; do
  tree="$(cargo tree --locked -p "$p" --target x86_64-unknown-linux-musl -e normal,build --prefix none --format '{p}')"
  # Workspace crates are the path packages under crates/.
  deps+="$(sed -n 's|^\([^ ]*\) .*(.*/crates/[^/)]*).*$|\1|p' <<< "$tree")"$'\n'
done
deps="$(sort -u <<< "$deps" | grep .)"
grep -qx vam-spec <<< "$deps" || { echo "check-guest-crates: cargo tree output not understood" >&2; exit 1; }
fail=0
for c in $deps; do
  [[ "$list" == *" $c "* ]] || { echo "::error::$c is linked into the guest but not in GUEST_CRATES ($assets)"; fail=1; }
done
for wf in .github/workflows/bench.yml .github/workflows/rust.yml; do
  key="$(grep -E '^ *key: fc-assets-' "$wf")" || { echo "::error::no fc-assets cache key in $wf"; exit 1; }
  for path in $(for c in $list; do echo "crates/$c"; done) spec/jig spec/page; do
    [[ "$key" == *"'$path/**'"* ]] || { echo "::error::$path/** is missing from the fc-assets cache key in $wf"; fail=1; }
  done
done
[ "$fail" -eq 0 ] && echo "guest image inputs: ok"
exit "$fail"
