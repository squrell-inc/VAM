#!/usr/bin/env bash
# Installs the assets the firecracker CI lane needs (x86_64 Linux):
# pinned Firecracker + jailer, a pinned guest kernel, and a rootfs built from this
# tree's vam-runtime (scripts/release/build-guest.sh, injected by scripts/build-rootfs.sh --runtime) on the base VAM_BASE names.
#
#   scripts/e2e/firecracker-assets.sh [--check] [--env-file FILE]
#
#   --check          print /dev/kvm, tool versions, pinned hashes and disk; build nothing
#   --env-file FILE  append the four KEY=path lines to FILE (for $GITHUB_ENV)
#
# VAM_BASE=python or node boots a curated image (vam/python:1, vam/node:1, scripts/images/) as the
# default image instead of the standard base. VAM_EXTRA_IMAGES=node (or python,node) also builds those
# images into $VAM_ASSETS_DIR/images/<name>/ and exports that directory as VAMD_IMAGES_DIR, so the node
# holds them beside its default.
#
# VAM_ASSETS_DOC=1 (standard base only) puts the document reader vam-doc (static musl, built by
# scripts/release/build-reader.sh) into the default image, as a release node has it, so read_file
# reads PDF, XLSX and PPTX (the bench workflow sets it). The page renderer stays out (view_page
# answers render_failed for PDF pages). Without it the image has no reader (--no-doc), as before.
#
# VAM_BASE=standard (default) builds the standard base (Debian slim, Python, git, Bun: what
# users get). VAM_BASE=minimal builds the deprecated busybox image without Bun, the "before"
# of the cost comparison. The base manifest is written beside the rootfs and exported as
# VAM_BASE_MANIFEST.
#
# VAM_ASSETS_DIR (default $RUNNER_TEMP/vam-assets, else target/vam-assets) holds the
# result and is the directory the lane caches. Every download is sha256-verified; a
# file that is already present and matches is not downloaded again.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# The pins (versions, URLs, sha256) live in scripts/assets.pins, which "vam node init" embeds.
# shellcheck source=../assets.pins
. scripts/assets.pins
FC_TGZ="firecracker-${FC_VERSION}-x86_64.tgz"
FC_URL="https://github.com/firecracker-microvm/firecracker/releases/download/${FC_VERSION}/${FC_TGZ}"

VAM_BASE="${VAM_BASE:-standard}"
case "$VAM_BASE" in
  standard|minimal) VAM_DEFAULT_IMAGE=base ;;
  python|node) VAM_DEFAULT_IMAGE="$VAM_BASE" ;;
  *) echo "VAM_BASE must be standard, minimal, python or node, got '$VAM_BASE'" >&2; exit 2 ;;
esac
VAM_EXTRA_IMAGES="${VAM_EXTRA_IMAGES:-}"
for img in ${VAM_EXTRA_IMAGES//,/ }; do
  case "$img" in
    python|node) ;;
    *) echo "VAM_EXTRA_IMAGES names python or node, got '$img'" >&2; exit 2 ;;
  esac
done

check=0 env_file=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --check) check=1; shift ;;
    --env-file) env_file="$2"; shift 2 ;;
    *) echo "usage: $0 [--check] [--env-file FILE]" >&2; exit 2 ;;
  esac
done

assets="${VAM_ASSETS_DIR:-${RUNNER_TEMP:-$PWD/target}/vam-assets}"
mkdir -p "$assets/bin" "$assets/dl"
FC_BIN="$assets/bin/firecracker"
JAILER_BIN="$assets/bin/jailer"
KERNEL="$assets/$KERNEL_NAME"
ROOTFS="$assets/rootfs.ext4"
BASE_MANIFEST="${ROOTFS%.ext4}.base.json"
STAMP="$assets/rootfs.stamp"

sha_ok() { [ -f "$1" ] && [ "$(sha256sum "$1" | cut -d' ' -f1)" = "$2" ]; }

if [ "$check" -eq 1 ]; then
  echo "== /dev/kvm =="; ls -l /dev/kvm || echo "MISSING /dev/kvm"
  echo "== uname =="; uname -a
  echo "== pinned =="
  echo "firecracker ${FC_VERSION} sha256 ${FC_SHA256}"
  echo "kernel ${KERNEL_NAME} sha256 ${KERNEL_SHA256}"
  echo "base ${VAM_BASE}"
  grep -E '^(DEBIAN_TAG|DEBIAN_DIGEST|SNAPSHOT_TIMESTAMP|BUN_VERSION|BUN_SHA256)=' scripts/base/pins || true
  echo "== tools =="
  for t in docker mke2fs debugfs e2fsck unzip musl-gcc; do
    printf '%s: ' "$t"; command -v "$t" || echo "not found"
  done
  df -h / || true
fi

if ! sha_ok "$FC_BIN" "$(cat "$assets/fc.installed" 2>/dev/null || echo none)"; then
  if ! sha_ok "$assets/dl/$FC_TGZ" "$FC_SHA256"; then
    echo "downloading $FC_TGZ"
    curl -fsSL -o "$assets/dl/$FC_TGZ" "$FC_URL"
    sha_ok "$assets/dl/$FC_TGZ" "$FC_SHA256" || { echo "sha256 mismatch for $FC_TGZ" >&2; exit 1; }
  fi
  tar -xzf "$assets/dl/$FC_TGZ" -C "$assets/dl"
  rel="$assets/dl/release-${FC_VERSION}-x86_64"
  install -m 755 "$rel/firecracker-${FC_VERSION}-x86_64" "$FC_BIN"
  install -m 755 "$rel/jailer-${FC_VERSION}-x86_64" "$JAILER_BIN"
  sha256sum "$FC_BIN" | cut -d' ' -f1 > "$assets/fc.installed"
  rm -rf "$rel"
fi
# The jailer preflight refuses binaries not owned by root or the user running vamd (the lane
# runs vamd as root), so hand them to root; best effort where sudo is not available.
if [ "$(stat -c %u "$FC_BIN")" != 0 ] && command -v sudo >/dev/null 2>&1; then
  sudo -n chown root:root "$FC_BIN" "$JAILER_BIN" || echo "WARN: could not chown $FC_BIN, $JAILER_BIN to root" >&2
fi
"$FC_BIN" --version | head -1

if ! sha_ok "$KERNEL" "$KERNEL_SHA256"; then
  echo "downloading $KERNEL_NAME"
  curl -fsSL -o "$KERNEL.part" "$KERNEL_URL"
  sha_ok "$KERNEL.part" "$KERNEL_SHA256" || { echo "sha256 mismatch for $KERNEL_NAME" >&2; rm -f "$KERNEL.part"; exit 1; }
  mv "$KERNEL.part" "$KERNEL"
fi

if [ "$check" -eq 1 ]; then
  echo "== assets (check only; rootfs not built) =="
  ls -l "$assets" "$assets/bin"
  exit 0
fi

# Everything compiled into the guest binaries: the workspace crates that vam-runtime (and the
# vam-doc, vam-ask and vam-app programs) link, plus the spec files they embed. A new one goes here and into
# the fc-assets cache keys; scripts/ci/check-guest-crates.sh fails until it does.
GUEST_CRATES="vam-app vam-ask vam-doc vam-page vam-runtime vam-security vam-spec vam-vsock"
guest_src=(spec/jig spec/page Cargo.lock)
for c in $GUEST_CRATES; do guest_src+=("crates/$c"); done
want="$(cat scripts/build-rootfs.sh scripts/release/build-guest.sh | sha256sum | cut -d' ' -f1)-$(git ls-files "${guest_src[@]}" | xargs cat | sha256sum | cut -d' ' -f1)-$(git ls-files scripts/base scripts/images | xargs cat | sha256sum | cut -d' ' -f1)-${VAM_BASE}-${VAM_EXTRA_IMAGES}-doc${VAM_ASSETS_DOC:-0}-apps1"
if [ -f "$ROOTFS" ] && [ -f "$BASE_MANIFEST" ] && [ "$(cat "$STAMP" 2>/dev/null)" = "$want" ]; then
  echo "rootfs up to date"
  # A cached assets folder also holds images that earlier lane runs built (`vam image build`
  # writes them into VAMD_IMAGES_DIR). Keep only the curated extra images, so a scenario that
  # watches a build start sees it build again instead of finding it ready.
  if [ -n "$VAM_EXTRA_IMAGES" ] && [ -d "$assets/images" ]; then
    for dir in "${assets:?}/images"/* "${assets:?}/images"/.[!.]*; do
      [ -e "$dir" ] || continue
      name="$(basename "$dir")"
      keep=0
      for img in ${VAM_EXTRA_IMAGES//,/ }; do [ "$name" = "vam-$img" ] && keep=1; done
      if [ "$keep" -eq 0 ] && [ -n "$name" ]; then
        echo "dropping built image $name"
        rm -rf "${assets:?}/images/${name:?}"
      fi
    done
  fi
else
  # The standard base carries Bun (pinned); the minimal "before" image stays Bun-free as it was.
  skip_bun=0; [ "$VAM_BASE" = minimal ] && skip_bun=1
  guest_bin="$(scripts/release/build-guest.sh)"
  case "$VAM_BASE" in python|node) std_base=standard ;; *) std_base="$VAM_BASE" ;; esac
  # The programs behind an app's data and apps made of files, as `vam node init` puts them in.
  doc_env=("VAM_ASK_PATH=$(scripts/release/build-reader.sh ask --out "$assets/reader" | tail -n 1)"
    "VAM_APP_PATH=$(scripts/release/build-reader.sh app --out "$assets/reader" | tail -n 1)")
  if [ "${VAM_ASSETS_DOC:-0}" = 1 ] && [ "$std_base" = standard ]; then
    doc_env+=("VAM_DOC_PATH=$(scripts/release/build-reader.sh doc --out "$assets/reader" | tail -n 1)")
  fi
  env "${doc_env[@]}" VAM_ROOTFS_OUT="$ROOTFS" VAM_BASE="$std_base" VAM_IMAGE="$VAM_DEFAULT_IMAGE" VAM_ROOTFS_SKIP_BUN="$skip_bun" scripts/build-rootfs.sh --runtime "$guest_bin" --no-doc
  # Extra images: one folder each (rootfs.ext4 and rootfs.base.json), the layout `vam node init
  # --image` writes and vamd reads from VAMD_IMAGES_DIR.
  if [ -n "$VAM_EXTRA_IMAGES" ]; then
    rm -rf "$assets/images"; mkdir -p "$assets/images"
    for img in ${VAM_EXTRA_IMAGES//,/ }; do
      mkdir -p "$assets/images/vam-$img"
      VAM_ROOTFS_OUT="$assets/images/vam-$img/rootfs.ext4" VAM_BASE=standard VAM_IMAGE="$img" scripts/build-rootfs.sh --runtime "$guest_bin" --no-doc
    done
  fi
  echo "$want" > "$STAMP"
fi

echo "VAMD_FIRECRACKER_BIN=$FC_BIN"
echo "VAMD_JAILER_BIN=$JAILER_BIN"
echo "VAM_KERNEL_PATH=$KERNEL"
echo "VAM_ROOTFS_PATH=$ROOTFS"
echo "VAM_BASE=$VAM_BASE"
echo "VAM_BASE_MANIFEST=$BASE_MANIFEST"
if [ -n "$VAM_EXTRA_IMAGES" ]; then echo "VAMD_IMAGES_DIR=$assets/images"; fi
if [ -n "$env_file" ]; then
  {
    echo "VAMD_FIRECRACKER_BIN=$FC_BIN"
    echo "VAM_FIRECRACKER_BIN=$FC_BIN"
    echo "VAMD_JAILER_BIN=$JAILER_BIN"
    echo "VAM_JAILER_BIN=$JAILER_BIN"
    echo "VAM_KERNEL_PATH=$KERNEL"
    echo "VAM_ROOTFS_PATH=$ROOTFS"
    echo "VAM_BASE_MANIFEST=$BASE_MANIFEST"
    if [ -n "$VAM_EXTRA_IMAGES" ]; then echo "VAMD_IMAGES_DIR=$assets/images"; fi
  } >> "$env_file"
fi
