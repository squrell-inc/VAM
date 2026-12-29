#!/bin/bash
# Build the guest rootfs (ext4) with vam-runtime injected as /sbin/init.
#
#   scripts/build-rootfs.sh             standard base: Debian slim + Python, git, curl, jq, Bun
#   scripts/build-rootfs.sh --image python|node   a curated image built on the standard base
#                                       (vam/python:1 or vam/node:1, scripts/images/<name>/Dockerfile)
#   scripts/build-rootfs.sh --minimal   the old busybox:musl image (deprecated; removed next release)
#   scripts/build-rootfs.sh --runtime PATH   inject PATH as /sbin/init instead of building it
#                                       (no cargo, no musl-gcc); PATH must be a static x86_64 ELF
#
# Without --runtime the guest init comes from scripts/release/build-guest.sh, the one way to build it.
# The recipe (Dockerfile, pins) is found beside this script (scripts/base/) or in the script's own
# directory (share/vam/base/ of a node bundle). sudo is used only when not root.
#
#   VAM_BASE=standard|minimal   same choice by environment (default standard)
#   VAM_IMAGE=base|python|node  same choice as --image by environment (default base)
#   VAM_ROOTFS_OUT=PATH         image path (default target/rootfs.ext4)
#   VAM_ROOTFS_SKIP_BUN=1       minimal only: leave Bun out
#   VAM_DOC_PATH=PATH           inject PATH as /usr/local/bin/vam-doc instead of building it
#                               (static x86_64 ELF). The standard base with --runtime needs it
#                               (and VAM_DOC_RENDER_PATH): without them the build stops, unless
#                               --no-doc asks for an image with no document reader (dev only)
#   VAM_DOC_RENDER_PATH=PATH    inject PATH as /usr/local/bin/vam-doc-render instead of building it
#                               (glibc x86_64 ELF); the standard base only, with the pinned PDFium
#                               from scripts/base/fetch-pdfium.sh as /usr/local/lib/vam-doc/libpdfium.so.
#                               Without either, view_page answers render_failed for PDF pages
#   VAM_PDFIUM_DIR=DIR          take libpdfium.so and licenses/ from DIR (a node kit's pdfium/)
#                               instead of fetching them; DIR is only read, never changed
#   VAM_ASK_PATH=PATH           inject PATH as /usr/local/bin/vam-ask instead of building it
#                               (static x86_64 ELF). With --runtime and without it the image is
#                               built too, but agents can't ask an app's data
#   VAM_APP_PATH=PATH           inject PATH as /usr/local/bin/vam-app instead of building it
#                               (static x86_64 ELF). With --runtime and without it the image is
#                               built too, but apps made of files can't run
#   --no-doc                    with --runtime: build the standard base without the reader (warns)
#
# Beside the image it writes <image without .ext4>.base.json (the base manifest vamd reads)
# and, for the standard base, <image without .ext4>.packages.txt. The standard base is built
# from scripts/base/Dockerfile at the pins in scripts/base/pins.
set -euo pipefail
export PAGER=cat

# 1. Paths and choices
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
if [ -f "$SCRIPT_DIR/base/Dockerfile" ]; then
  RECIPE_DIR="$SCRIPT_DIR/base"
elif [ -f "$SCRIPT_DIR/Dockerfile" ]; then
  RECIPE_DIR="$SCRIPT_DIR"
else
  echo "no recipe (Dockerfile) beside $SCRIPT_DIR" >&2; exit 1
fi
if [ -f "$WORKSPACE_ROOT/Cargo.toml" ]; then DEFAULT_OUT="$WORKSPACE_ROOT/target/rootfs.ext4"; else DEFAULT_OUT="$PWD/rootfs.ext4"; fi
ROOTFS_OUT="${VAM_ROOTFS_OUT:-$DEFAULT_OUT}"
SUDO=""
if [ "$(id -u)" != 0 ]; then SUDO=sudo; fi
RUNTIME_PATH=""
ROOTFS_STEM="${ROOTFS_OUT%.ext4}"
BASE_MANIFEST_OUT="$ROOTFS_STEM.base.json"
PACKAGES_OUT="$ROOTFS_STEM.packages.txt"

VAM_BASE="${VAM_BASE:-standard}"
VAM_IMAGE="${VAM_IMAGE:-base}"
USAGE="usage: $0 [--standard|--minimal] [--image base|python|node] [--runtime PATH] [--no-doc]"
NO_DOC=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --minimal) VAM_BASE=minimal; shift ;;
    --standard) VAM_BASE=standard; shift ;;
    --image) [ "$#" -ge 2 ] || { echo "$USAGE" >&2; exit 2; }; VAM_IMAGE="$2"; shift 2 ;;
    --image=*) VAM_IMAGE="${1#--image=}"; shift ;;
    --runtime) [ "$#" -ge 2 ] || { echo "$USAGE" >&2; exit 2; }; RUNTIME_PATH="$2"; shift 2 ;;
    --runtime=*) RUNTIME_PATH="${1#--runtime=}"; shift ;;
    --no-doc) NO_DOC=1; shift ;;
    *) echo "$USAGE" >&2; exit 2 ;;
  esac
done
case "$VAM_BASE" in
  standard|minimal) ;;
  *) echo "VAM_BASE must be standard or minimal, got '$VAM_BASE'" >&2; exit 2 ;;
esac
case "$VAM_IMAGE" in
  base|python|node) ;;
  *) echo "--image must be base, python or node, got '$VAM_IMAGE'" >&2; exit 2 ;;
esac
if [ "$VAM_IMAGE" != base ] && [ "$VAM_BASE" = minimal ]; then
  echo "--image $VAM_IMAGE is built on the standard base; it cannot be combined with --minimal" >&2; exit 2
fi
# The curated images' recipes sit in images/ beside the base recipe's parent: scripts/images in a
# checkout, share/vam/base/images in a node kit.
if [ -d "$SCRIPT_DIR/images" ]; then IMAGES_DIR="$SCRIPT_DIR/images"; else IMAGES_DIR="$SCRIPT_DIR/../images"; fi
if [ "$VAM_BASE" = minimal ]; then
  echo "DEPRECATED: the minimal base (busybox:musl, vam/base:1) is kept for one release only; use the standard base." >&2
fi

# The injected binary is checked before anything else runs: a static x86_64 ELF (no
# interpreter), or PID 1 would not start.
check_runtime() {
  local f="$1" h
  [ -f "$f" ] || { echo "--runtime: $f is not a file" >&2; return 1; }
  [ "$(head -c 4 "$f" | od -An -c | tr -d ' ')" = '177ELF' ] || { echo "--runtime: $f is not an ELF file" >&2; return 1; }
  command -v readelf >/dev/null 2>&1 || { echo "--runtime: readelf (binutils) is required to check $f" >&2; return 1; }
  h="$(readelf -h "$f" 2>/dev/null)" || { echo "--runtime: $f is not a readable ELF file" >&2; return 1; }
  printf '%s\n' "$h" | grep -q 'Class:.*ELF64' || { echo "--runtime: $f is not 64-bit" >&2; return 1; }
  printf '%s\n' "$h" | grep -q 'Machine:.*X86-64' || { echo "--runtime: $f is not x86_64" >&2; return 1; }
  printf '%s\n' "$h" | grep -Eq 'Type:.*(EXEC|DYN)' || { echo "--runtime: $f is not an executable" >&2; return 1; }
  if readelf -lW "$f" 2>/dev/null | grep -q ' INTERP '; then
    echo "--runtime: $f is dynamically linked (has an interpreter); a static binary is required" >&2; return 1
  fi
}

if [ -n "$RUNTIME_PATH" ]; then
  check_runtime "$RUNTIME_PATH" || exit 2
  BINARY_PATH="$RUNTIME_PATH"
  RUNTIME_SOURCE=injected
else
  BINARY_PATH="$("$SCRIPT_DIR/release/build-guest.sh" --target x86_64)"
  RUNTIME_SOURCE=built
fi
RUNTIME_SHA256="$(sha256sum "$BINARY_PATH" | cut -d' ' -f1)"

# The document reader read_file runs as a child process (read-anything RA-R15): static musl,
# release-guest profile, injected beside vam-runtime at the end.
VAM_DOC_BINARY=""
if [ -n "${VAM_DOC_PATH:-}" ]; then
  check_runtime "$VAM_DOC_PATH" || exit 2
  VAM_DOC_BINARY="$VAM_DOC_PATH"
elif [ -z "$RUNTIME_PATH" ]; then
  echo "=== Building static vam-doc (x86_64-unknown-linux-musl, release-guest) ===" >&2
  if [ -z "${CC_x86_64_unknown_linux_musl:-}" ] && ! command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
    if command -v musl-gcc >/dev/null 2>&1; then export CC_x86_64_unknown_linux_musl=musl-gcc; fi
  fi
  RUSTFLAGS="-C target-feature=+crt-static" cargo build \
    --manifest-path "$WORKSPACE_ROOT/Cargo.toml" \
    --target x86_64-unknown-linux-musl --profile release-guest \
    -p vam-doc --bin vam-doc >&2
  VAM_DOC_BINARY="${CARGO_TARGET_DIR:-$WORKSPACE_ROOT/target}/x86_64-unknown-linux-musl/release-guest/vam-doc"
  check_runtime "$VAM_DOC_BINARY" || exit 2
elif [ "$VAM_BASE" = standard ] && [ "$NO_DOC" != 1 ]; then
  # harness-hardening HH-R18: a standard image with no reader reads documents as binary files.
  echo "the image would have no document reader: VAM_DOC_PATH is not set (pass the kit's vam-doc, or --no-doc for a dev image without it)" >&2
  exit 2
elif [ "$VAM_BASE" = standard ]; then
  echo "WARNING: --no-doc: the image has no document reader (vam-doc, vam-doc-render)" >&2
else
  echo "WARNING: --runtime without VAM_DOC_PATH: the image has no vam-doc" >&2
fi

# The page renderer view_page runs as a child process (read-anything RA-R34): a separate glibc
# binary that loads the pinned PDFium, so vam-doc stays static musl. The standard base only
# (glibc); the minimal base has no renderer and view_page answers render_failed for PDF pages.
VAM_DOC_RENDER_BINARY=""
if [ "$VAM_BASE" = standard ]; then
  if [ -n "${VAM_DOC_RENDER_PATH:-}" ]; then
    VAM_DOC_RENDER_BINARY="$VAM_DOC_RENDER_PATH"
  elif [ -z "$RUNTIME_PATH" ]; then
    echo "=== Building vam-doc-render (x86_64-unknown-linux-gnu, release-guest) ===" >&2
    cargo build \
      --manifest-path "$WORKSPACE_ROOT/Cargo.toml" \
      --target x86_64-unknown-linux-gnu --profile release-guest \
      -p vam-doc --bin vam-doc-render >&2
    VAM_DOC_RENDER_BINARY="${CARGO_TARGET_DIR:-$WORKSPACE_ROOT/target}/x86_64-unknown-linux-gnu/release-guest/vam-doc-render"
  elif [ "$NO_DOC" != 1 ]; then
    echo "the image would have no document reader: VAM_DOC_RENDER_PATH is not set (pass the kit's vam-doc-render, or --no-doc for a dev image without it)" >&2
    exit 2
  fi # else --no-doc: warned once above
fi
# PDFium comes from VAM_PDFIUM_DIR (a node kit ships it, HH-R17), read only, or is fetched by its
# pin into a temporary directory of our own, the only one removed afterwards.
PDFIUM_OWN=0
if [ -n "$VAM_DOC_RENDER_BINARY" ]; then
  [ -f "$VAM_DOC_RENDER_BINARY" ] || { echo "no vam-doc-render at $VAM_DOC_RENDER_BINARY" >&2; exit 2; }
  if [ -n "${VAM_PDFIUM_DIR:-}" ]; then
    [ -s "$VAM_PDFIUM_DIR/libpdfium.so" ] || { echo "VAM_PDFIUM_DIR: no libpdfium.so at $VAM_PDFIUM_DIR/libpdfium.so" >&2; exit 2; }
    PDFIUM_DIR="$VAM_PDFIUM_DIR"
  else
    PDFIUM_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vam-pdfium.XXXXXX")"
    PDFIUM_OWN=1
    "$SCRIPT_DIR/base/fetch-pdfium.sh" x86_64 "$PDFIUM_DIR" >/dev/null
  fi
fi

# The read-only door to an app's data (agent-apps UA-R99): static musl like vam-doc. An image
# without it still works; use_app then says that the image must be updated.
VAM_ASK_BINARY=""
if [ -n "${VAM_ASK_PATH:-}" ]; then
  check_runtime "$VAM_ASK_PATH" || exit 2
  VAM_ASK_BINARY="$VAM_ASK_PATH"
elif [ -z "$RUNTIME_PATH" ]; then
  echo "=== Building static vam-ask (x86_64-unknown-linux-musl, release-guest) ===" >&2
  if [ -z "${CC_x86_64_unknown_linux_musl:-}" ] && ! command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
    if command -v musl-gcc >/dev/null 2>&1; then export CC_x86_64_unknown_linux_musl=musl-gcc; fi
  fi
  RUSTFLAGS="-C target-feature=+crt-static" cargo build \
    --manifest-path "$WORKSPACE_ROOT/Cargo.toml" \
    --target x86_64-unknown-linux-musl --profile release-guest \
    -p vam-ask --bin vam-ask >&2
  VAM_ASK_BINARY="${CARGO_TARGET_DIR:-$WORKSPACE_ROOT/target}/x86_64-unknown-linux-musl/release-guest/vam-ask"
  check_runtime "$VAM_ASK_BINARY" || exit 2
else
  echo "NOTE: VAM_ASK_PATH is not set: the image has no vam-ask, so agents can't ask an app's data" >&2
fi

# The core that runs apps made of files (full-apps FA-R18): static musl like vam-ask. An image
# without it still works, but such apps can't run.
VAM_APP_BINARY=""
if [ -n "${VAM_APP_PATH:-}" ]; then
  check_runtime "$VAM_APP_PATH" || exit 2
  VAM_APP_BINARY="$VAM_APP_PATH"
elif [ -z "$RUNTIME_PATH" ]; then
  echo "=== Building static vam-app (x86_64-unknown-linux-musl, release-guest) ===" >&2
  if [ -z "${CC_x86_64_unknown_linux_musl:-}" ] && ! command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
    if command -v musl-gcc >/dev/null 2>&1; then export CC_x86_64_unknown_linux_musl=musl-gcc; fi
  fi
  RUSTFLAGS="-C target-feature=+crt-static" cargo build \
    --manifest-path "$WORKSPACE_ROOT/Cargo.toml" \
    --target x86_64-unknown-linux-musl --profile release-guest \
    -p vam-app --bin vam-app >&2
  VAM_APP_BINARY="${CARGO_TARGET_DIR:-$WORKSPACE_ROOT/target}/x86_64-unknown-linux-musl/release-guest/vam-app"
  check_runtime "$VAM_APP_BINARY" || exit 2
else
  echo "NOTE: VAM_APP_PATH is not set: the image has no vam-app, so apps made of files can't run" >&2
fi

# The tools this image will hold, for the base manifest's `tools` (harness-hardening
# HH-R50): `sha256:<hex>` of each file put into the image, "" for one it does not hold.
tool_sha() { if [ -n "$1" ] && [ -f "$1" ]; then printf 'sha256:%s' "$(sha256sum "$1" | cut -d' ' -f1)"; fi; }
TOOL_PDFIUM=""
if [ -n "$VAM_DOC_RENDER_BINARY" ]; then TOOL_PDFIUM="$PDFIUM_DIR/libpdfium.so"; fi
TOOLS_JSON="$(printf '{"vamDoc": "%s", "vamDocRender": "%s", "pdfium": "%s", "vamAsk": "%s", "vamApp": "%s"}' \
  "$(tool_sha "$VAM_DOC_BINARY")" "$(tool_sha "$VAM_DOC_RENDER_BINARY")" "$(tool_sha "$TOOL_PDFIUM")" \
  "$(tool_sha "$VAM_ASK_BINARY")" "$(tool_sha "$VAM_APP_BINARY")")"
echo "TOOLS_JSON=$TOOLS_JSON"

echo "=== Creating staging directory ($VAM_BASE base) ==="
STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vam-rootfs-staging.XXXXXX")"
trap '$SUDO rm -rf "$STAGING_DIR"' EXIT
mkdir -p "$(dirname "$ROOTFS_OUT")"

BASE_NAME=""
BASE_VERSION=""
BASE_EXTRA_JSON=""
RUNTIMES_JSON=""

if [ "$VAM_BASE" = standard ]; then
  # ---- Standard base: docker build, export, then the same injection steps ----
  # shellcheck disable=SC1091
  . "$RECIPE_DIR/pins"
  for v in DEBIAN_TAG DEBIAN_DIGEST SNAPSHOT_TIMESTAMP BUN_VERSION BUN_SHA256 BASE_NAME BASE_REVISION; do
    case "${!v:-UNRESOLVED}" in
      UNRESOLVED*) echo "scripts/base/pins: $v is unresolved; run scripts/base/resolve-pins.sh --write" >&2; exit 1 ;;
    esac
  done
  BASE_VERSION="$BASE_REVISION"

  echo "=== Building the standard base image (scripts/base/Dockerfile) ==="
  BASE_IMAGE="vam-base-build:${BASE_REVISION}-${DEBIAN_DIGEST#sha256:}"
  BASE_IMAGE="${BASE_IMAGE:0:60}"
  docker build \
    -f "$RECIPE_DIR/Dockerfile" \
    --build-arg "DEBIAN_TAG=$DEBIAN_TAG" \
    --build-arg "DEBIAN_DIGEST=$DEBIAN_DIGEST" \
    --build-arg "SNAPSHOT_TIMESTAMP=$SNAPSHOT_TIMESTAMP" \
    --build-arg "BUN_VERSION=$BUN_VERSION" \
    --build-arg "BUN_SHA256=$BUN_SHA256" \
    -t "$BASE_IMAGE" \
    "$RECIPE_DIR"

  if [ "$VAM_IMAGE" != base ]; then
    # A curated image: its recipe starts FROM the base just built and adds to it.
    UPPER="$(printf '%s' "$VAM_IMAGE" | tr '[:lower:]' '[:upper:]')"
    NAME_VAR="${UPPER}_IMAGE_NAME"; REV_VAR="${UPPER}_IMAGE_REVISION"
    [ -f "$IMAGES_DIR/$VAM_IMAGE/Dockerfile" ] || { echo "no recipe $IMAGES_DIR/$VAM_IMAGE/Dockerfile" >&2; exit 1; }
    IMAGE_ARGS=()
    for v in "$NAME_VAR" "$REV_VAR"; do
      case "${!v:-UNRESOLVED}" in
        UNRESOLVED*) echo "scripts/base/pins: $v is unresolved; run scripts/base/resolve-pins.sh --write" >&2; exit 1 ;;
      esac
    done
    if [ "$VAM_IMAGE" = node ]; then
      for v in NODE_VERSION NODE_SHA256; do
        case "${!v:-UNRESOLVED}" in
          UNRESOLVED*) echo "scripts/base/pins: $v is unresolved; run scripts/base/resolve-pins.sh --write" >&2; exit 1 ;;
        esac
      done
      IMAGE_ARGS+=(--build-arg "NODE_VERSION=$NODE_VERSION" --build-arg "NODE_SHA256=$NODE_SHA256")
    fi
    echo "=== Building the $VAM_IMAGE image ($IMAGES_DIR/$VAM_IMAGE/Dockerfile) ==="
    DERIVED_IMAGE="vam-${VAM_IMAGE}-build:${!REV_VAR}-${DEBIAN_DIGEST#sha256:}"
    DERIVED_IMAGE="${DERIVED_IMAGE:0:60}"
    docker build \
      -f "$IMAGES_DIR/$VAM_IMAGE/Dockerfile" \
      --build-arg "BASE_IMAGE=$BASE_IMAGE" \
      --build-arg "SNAPSHOT_TIMESTAMP=$SNAPSHOT_TIMESTAMP" \
      ${IMAGE_ARGS[@]+"${IMAGE_ARGS[@]}"} \
      -t "$DERIVED_IMAGE" \
      "$IMAGES_DIR/$VAM_IMAGE"
    BASE_IMAGE="$DERIVED_IMAGE"
    BASE_NAME="${!NAME_VAR}"
    BASE_VERSION="${!REV_VAR}"
  fi

  echo "=== Reading versions and packages from the built image ==="
  FACTS="$(docker run --rm --entrypoint /bin/sh "$BASE_IMAGE" -c '
    echo "python=$(python3 -c "import platform; print(platform.python_version())")"
    echo "git=$(git --version | awk "{print \$3}")"
    echo "bun=$(/usr/local/bin/bun --version)"
    echo "curl=$(curl --version | head -n 1 | awk "{print \$2}")"
    echo "jq=$(jq --version | sed "s/^jq-//")"
    if [ -x /usr/local/bin/node ]; then echo "node=$(/usr/local/bin/node --version | sed "s/^v//")"; fi
  ')"
  echo "$FACTS"
  fact() { printf '%s\n' "$FACTS" | sed -n "s/^$1=//p" | head -n 1; }
  RUNTIMES_JSON="$(printf '"python": "%s", "git": "%s", "bun": "%s", "curl": "%s", "jq": "%s"' \
    "$(fact python)" "$(fact git)" "$(fact bun)" "$(fact curl)" "$(fact jq)")"
  if [ -n "$(fact node)" ]; then RUNTIMES_JSON="$RUNTIMES_JSON$(printf ', "node": "%s"' "$(fact node)")"; fi
  { docker run --rm --entrypoint /bin/sh "$BASE_IMAGE" -c 'dpkg-query -W; echo "--- pip freeze"; pip list --format=freeze'; } > "$PACKAGES_OUT"
  echo "wrote $PACKAGES_OUT ($(wc -l < "$PACKAGES_OUT") lines)"
  BASE_EXTRA_JSON="$(printf '  "from": "debian:%s@%s",\n  "snapshot": "%s",\n  "bunVersion": "%s",\n  "bunSha256": "%s",\n' \
    "$DEBIAN_TAG" "$DEBIAN_DIGEST" "$SNAPSHOT_TIMESTAMP" "$BUN_VERSION" "$BUN_SHA256")"
  if [ "$VAM_IMAGE" != base ]; then
    BASE_EXTRA_JSON="$BASE_EXTRA_JSON$(printf '\n  "image": "%s",\n  "baseImage": "%s",' "$VAM_IMAGE" "$(. "$RECIPE_DIR/pins"; printf '%s' "$BASE_NAME")")"
  fi

  echo "=== Exporting the image filesystem ==="
  CONTAINER_ID=$(docker create "$BASE_IMAGE")
  # Keep ownership and modes (Debian's system users, shadow group): extract as root.
  docker export "$CONTAINER_ID" | $SUDO tar -x -p --numeric-owner -C "$STAGING_DIR"
  docker rm "$CONTAINER_ID"
  $SUDO rm -f "$STAGING_DIR/.dockerenv"

  echo "=== Configuring users and groups (Debian's kept, guest 1000:100 added) ==="
  $SUDO mkdir -p "$STAGING_DIR/etc"
  if ! $SUDO grep -q '^guest:' "$STAGING_DIR/etc/passwd"; then
    echo "guest:x:1000:100:guest:/home/guest:/bin/bash" | $SUDO tee -a "$STAGING_DIR/etc/passwd" >/dev/null
  fi
  if [ -f "$STAGING_DIR/etc/shadow" ] && ! $SUDO grep -q '^guest:' "$STAGING_DIR/etc/shadow"; then
    echo "guest:*:19000:0:99999:7:::" | $SUDO tee -a "$STAGING_DIR/etc/shadow" >/dev/null
  fi
  # gid 100 is Debian's `users` group, so guest's primary group already exists.
  if ! $SUDO grep -q '^[^:]*:[^:]*:100:' "$STAGING_DIR/etc/group"; then
    echo "users:x:100:" | $SUDO tee -a "$STAGING_DIR/etc/group" >/dev/null
  fi
  printf 'vam-guest\n' | $SUDO tee "$STAGING_DIR/etc/hostname" >/dev/null
  printf '127.0.0.1\tlocalhost\n::1\t\tlocalhost\n' | $SUDO tee "$STAGING_DIR/etc/hosts" >/dev/null
  printf 'passwd:     files\ngroup:      files\nhosts:      files\n' | $SUDO tee "$STAGING_DIR/etc/nsswitch.conf" >/dev/null
else
  # ---- Minimal base (deprecated): busybox:musl, Bun musl baseline, musl libs ----
  BASE_NAME="vam/base:1"
  BASE_VERSION="1"

  echo "=== Exporting busybox:musl filesystem ==="
  CONTAINER_ID=$(docker create busybox:musl)
  docker export "$CONTAINER_ID" | tar -x -C "$STAGING_DIR"
  docker rm "$CONTAINER_ID"

  if [ "${VAM_ROOTFS_SKIP_BUN:-0}" = "1" ]; then
    echo "=== Skipping Bun (VAM_ROOTFS_SKIP_BUN=1) ==="
  else
    echo "=== Injecting Bun (musl baseline) ==="
    BUN_ZIP_NAME="bun-linux-x64-musl-baseline.zip"
    if [ -n "${BUN_VERSION:-}" ]; then
      BUN_URL="https://github.com/oven-sh/bun/releases/download/${BUN_VERSION}/bun-linux-x64-musl-baseline.zip"
      BUN_ZIP_NAME="${BUN_VERSION}-${BUN_ZIP_NAME}"
    else
      BUN_URL="https://github.com/oven-sh/bun/releases/latest/download/bun-linux-x64-musl-baseline.zip"
    fi
    CACHE_DIR="${VAM_BUN_CACHE:-${XDG_CACHE_HOME:-${HOME:-/tmp}/.cache}/vam/bun}"
    if ! mkdir -p "$CACHE_DIR" 2>/dev/null; then
      CACHE_DIR="${HOME:-/tmp}/.cache/vam/bun"
      mkdir -p "$CACHE_DIR"
    fi

    if [ ! -f "$CACHE_DIR/$BUN_ZIP_NAME" ]; then
      echo "=== Downloading Bun musl baseline ==="
      curl -fL "$BUN_URL" -o "$CACHE_DIR/$BUN_ZIP_NAME"
    fi

    mkdir -p "$STAGING_DIR/usr/local/bin"
    unzip -o -p "$CACHE_DIR/$BUN_ZIP_NAME" "bun-linux-x64-musl-baseline/bun" > "$STAGING_DIR/usr/local/bin/bun"
    chmod +x "$STAGING_DIR/usr/local/bin/bun"
    RUNTIMES_JSON="\"bun\": \"${BUN_VERSION:-latest}\""
  fi

  echo "=== Injecting musl dynamic loader, libc, libstdc++, and libgcc_s ==="
  CONTAINER_ID_ALPINE=$(docker run -d alpine:latest sh -c "apk add --no-cache libstdc++ && sleep 3600")
  sleep 3

  mkdir -p "$STAGING_DIR/lib"
  mkdir -p "$STAGING_DIR/usr/lib"

  docker cp "$CONTAINER_ID_ALPINE:/lib/ld-musl-x86_64.so.1" "$STAGING_DIR/lib/ld-musl-x86_64.so.1"
  docker cp "$CONTAINER_ID_ALPINE:/usr/lib/libgcc_s.so.1" "$STAGING_DIR/usr/lib/libgcc_s.so.1"

  STD_BACKING=$(docker exec "$CONTAINER_ID_ALPINE" find /usr/lib -name "libstdc++.so.6.*" | head -n 1)
  docker cp "$CONTAINER_ID_ALPINE:$STD_BACKING" "$STAGING_DIR/usr/lib/"
  STD_FILENAME=$(basename "$STD_BACKING")

  docker rm -f "$CONTAINER_ID_ALPINE"

  ln -sf ld-musl-x86_64.so.1 "$STAGING_DIR/lib/libc.musl-x86_64.so.1"
  ln -sf "$STD_FILENAME" "$STAGING_DIR/usr/lib/libstdc++.so.6"

  echo "=== Configuring users and groups ==="
  mkdir -p "$STAGING_DIR/etc"
  cat <<EOF > "$STAGING_DIR/etc/passwd"
root:x:0:0:root:/root:/bin/sh
guest:x:1000:100:guest:/home/guest:/bin/sh
EOF

  cat <<EOF > "$STAGING_DIR/etc/group"
root:x:0:
guest:x:100:
EOF

  cat <<EOF > "$STAGING_DIR/etc/hostname"
vam-guest
EOF

  cat <<EOF > "$STAGING_DIR/etc/nsswitch.conf"
passwd:     files
group:      files
hosts:      files
EOF
fi

echo "=== Creating necessary empty directories for mountpoints ==="
# The root drive is attached read-only, so every mount point must exist in the image.
$SUDO mkdir -p \
  "$STAGING_DIR/proc" "$STAGING_DIR/sys" "$STAGING_DIR/dev" "$STAGING_DIR/tmp" \
  "$STAGING_DIR/work" "$STAGING_DIR/home/guest" "$STAGING_DIR/mnt/drive9"

# Set permissions for tmp and guest home in staging
$SUDO chmod 1777 "$STAGING_DIR/tmp"
$SUDO chmod 755 "$STAGING_DIR/home/guest"

# vam-runtime goes in LAST, so nothing the image holds can replace PID 1 (locked decision 4).
echo "=== Injecting vam-runtime as /sbin/init ==="
$SUDO mkdir -p "$STAGING_DIR/sbin"
$SUDO rm -f "$STAGING_DIR/sbin/init"
$SUDO cp "$BINARY_PATH" "$STAGING_DIR/sbin/init"
$SUDO chmod +x "$STAGING_DIR/sbin/init"
# vam-doc goes in with it, so no image content can replace the document reader either.
if [ -n "$VAM_DOC_BINARY" ]; then
  echo "=== Injecting vam-doc as /usr/local/bin/vam-doc ==="
  $SUDO mkdir -p "$STAGING_DIR/usr/local/bin"
  $SUDO rm -f "$STAGING_DIR/usr/local/bin/vam-doc"
  $SUDO cp "$VAM_DOC_BINARY" "$STAGING_DIR/usr/local/bin/vam-doc"
  $SUDO chmod 0755 "$STAGING_DIR/usr/local/bin/vam-doc"
  $SUDO chown root:root "$STAGING_DIR/usr/local/bin/vam-doc"
  ls -l "$STAGING_DIR/usr/local/bin/vam-doc"
fi
if [ -n "$VAM_ASK_BINARY" ]; then
  echo "=== Injecting vam-ask as /usr/local/bin/vam-ask ==="
  $SUDO mkdir -p "$STAGING_DIR/usr/local/bin"
  $SUDO rm -f "$STAGING_DIR/usr/local/bin/vam-ask"
  $SUDO cp "$VAM_ASK_BINARY" "$STAGING_DIR/usr/local/bin/vam-ask"
  $SUDO chmod 0755 "$STAGING_DIR/usr/local/bin/vam-ask"
  $SUDO chown root:root "$STAGING_DIR/usr/local/bin/vam-ask"
  ls -l "$STAGING_DIR/usr/local/bin/vam-ask"
fi
if [ -n "$VAM_APP_BINARY" ]; then
  echo "=== Injecting vam-app as /usr/local/bin/vam-app ==="
  $SUDO mkdir -p "$STAGING_DIR/usr/local/bin"
  $SUDO rm -f "$STAGING_DIR/usr/local/bin/vam-app"
  $SUDO cp "$VAM_APP_BINARY" "$STAGING_DIR/usr/local/bin/vam-app"
  $SUDO chmod 0755 "$STAGING_DIR/usr/local/bin/vam-app"
  $SUDO chown root:root "$STAGING_DIR/usr/local/bin/vam-app"
  ls -l "$STAGING_DIR/usr/local/bin/vam-app"
fi
# The page renderer and its PDFium go in with them, for the same reason.
if [ -n "$VAM_DOC_RENDER_BINARY" ]; then
  echo "=== Injecting vam-doc-render and PDFium ==="
  $SUDO mkdir -p "$STAGING_DIR/usr/local/bin" "$STAGING_DIR/usr/local/lib/vam-doc/licenses"
  $SUDO rm -f "$STAGING_DIR/usr/local/bin/vam-doc-render" "$STAGING_DIR/usr/local/lib/vam-doc/libpdfium.so"
  $SUDO cp "$VAM_DOC_RENDER_BINARY" "$STAGING_DIR/usr/local/bin/vam-doc-render"
  $SUDO chmod 0755 "$STAGING_DIR/usr/local/bin/vam-doc-render"
  $SUDO cp "$PDFIUM_DIR/libpdfium.so" "$STAGING_DIR/usr/local/lib/vam-doc/libpdfium.so"
  $SUDO cp "$PDFIUM_DIR"/licenses/* "$STAGING_DIR/usr/local/lib/vam-doc/licenses/"
  $SUDO chmod 0644 "$STAGING_DIR/usr/local/lib/vam-doc/libpdfium.so" "$STAGING_DIR"/usr/local/lib/vam-doc/licenses/*
  $SUDO chown -R root:root "$STAGING_DIR/usr/local/bin/vam-doc-render" "$STAGING_DIR/usr/local/lib/vam-doc"
  if [ "$PDFIUM_OWN" = 1 ]; then rm -rf "$PDFIUM_DIR"; fi
  ls -l "$STAGING_DIR/usr/local/bin/vam-doc-render" "$STAGING_DIR/usr/local/lib/vam-doc/libpdfium.so"
fi

echo "=== Adjusting ownerships to root:root inside rootfs ==="
# Since mke2fs -d preserves the source files' uid/gid, the minimal image (extracted as the
# caller) is set to root:root. The standard image keeps its own ownership; only what this
# script wrote or copied is handed to root.
if [ "$VAM_BASE" = minimal ]; then
  $SUDO chown -R root:root "$STAGING_DIR"
else
  $SUDO chown root:root "$STAGING_DIR/sbin/init" "$STAGING_DIR/etc/hostname" "$STAGING_DIR/etc/hosts" \
    "$STAGING_DIR/etc/nsswitch.conf" "$STAGING_DIR/tmp" "$STAGING_DIR/work" "$STAGING_DIR/home/guest" \
    "$STAGING_DIR/mnt/drive9" "$STAGING_DIR/proc" "$STAGING_DIR/sys" "$STAGING_DIR/dev"
fi

echo "=== Creating the ext4 image via mke2fs ==="
rm -f "$ROOTFS_OUT"
if [ "$VAM_BASE" = standard ]; then
  # Content-sized: on-disk use of the tree plus 25%, rounded up to 64 MiB.
  USED_BYTES_TREE=$($SUDO du -s --block-size=1 "$STAGING_DIR" | cut -f1)
  MIB64=$((64 * 1024 * 1024))
  WANT=$((USED_BYTES_TREE + USED_BYTES_TREE / 4))
  IMAGE_BYTES=$(((WANT + MIB64 - 1) / MIB64 * MIB64))
  echo "tree uses $USED_BYTES_TREE bytes; image is $IMAGE_BYTES bytes"
  truncate -s "$IMAGE_BYTES" "$ROOTFS_OUT"
  # Fixed UUID, hash seed and clock make the layout repeatable. Inode ctimes still come from
  # the build host (mke2fs -d copies them), so the image bytes can differ between builds; the
  # package list beside the image is what two builds on the same pins must agree on.
  FIXED_UUID="7a3f1c52-5d0e-4b86-9a41-0c6e2d8b1f37"
  $SUDO env E2FSPROGS_FAKE_TIME=1700000000 mke2fs -t ext4 -F -O ^has_journal -m 0 \
    -U "$FIXED_UUID" -E "hash_seed=$FIXED_UUID,lazy_itable_init=0" \
    -d "$STAGING_DIR" "$ROOTFS_OUT"
else
  truncate -s 256M "$ROOTFS_OUT"
  # Format ext4 without journal (for speed and size) and copy staging directory
  $SUDO mke2fs -t ext4 -F -O ^has_journal -m 0 -d "$STAGING_DIR" "$ROOTFS_OUT"
fi

echo "=== Repairing permissions on the host file ==="
# mke2fs ran as sudo; hand the image back to the caller
$SUDO chown "$(id -u):$(id -g)" "$ROOTFS_OUT"

echo "=== Verifying the rootfs image ==="
# 1. Clean check
e2fsck -fn "$ROOTFS_OUT"

# 2. debugfs assertions
echo "=== debugfs: Verify sbin/init exists and is root-owned ==="
$SUDO env PAGER=cat debugfs -R "stat /sbin/init" "$ROOTFS_OUT"

echo "=== debugfs: Verify etc/passwd contains guest ==="
PASSWD_IN_IMAGE="$($SUDO env PAGER=cat debugfs -R "cat /etc/passwd" "$ROOTFS_OUT")"
echo "$PASSWD_IN_IMAGE"
printf '%s\n' "$PASSWD_IN_IMAGE" | grep -q '^guest:x:1000:100:'

if [ "$VAM_BASE" = standard ]; then
  verify_files="/usr/bin/python3 /usr/bin/git /usr/local/bin/bun"
  if [ "$VAM_IMAGE" = node ]; then verify_files="$verify_files /usr/local/bin/node"; fi
  for f in $verify_files; do
    echo "=== debugfs: Verify $f exists ==="
    $SUDO env PAGER=cat debugfs -R "stat $f" "$ROOTFS_OUT"
  done
  echo "=== debugfs: Verify /bin/busybox exists (PID 1 brings up loopback with it) ==="
  BB_STAT="$($SUDO env PAGER=cat debugfs -R "stat /bin/busybox" "$ROOTFS_OUT" 2>/dev/null || true)"
  if ! printf '%s\n' "$BB_STAT" | grep -q 'Inode:'; then
    $SUDO env PAGER=cat debugfs -R "stat /usr/bin/busybox" "$ROOTFS_OUT"
  fi
  echo "=== debugfs: Verify the mount points exist ==="
  for d in /proc /sys /dev /tmp /work /home/guest /mnt/drive9; do
    D_STAT="$($SUDO env PAGER=cat debugfs -R "stat $d" "$ROOTFS_OUT")"
    printf '%s\n' "$D_STAT" | grep -q 'Type: directory' || { echo "mount point $d missing" >&2; exit 1; }
  done
elif [ "${VAM_ROOTFS_SKIP_BUN:-0}" != "1" ]; then
  echo "=== debugfs: Verify usr/local/bin/bun exists ==="
  $SUDO env PAGER=cat debugfs -R "stat /usr/local/bin/bun" "$ROOTFS_OUT"
fi

echo "=== Writing the base manifest beside the image ==="
IMAGE_SHA256="$(sha256sum "$ROOTFS_OUT" | cut -d' ' -f1)"
IMAGE_SIZE="$(stat -c %s "$ROOTFS_OUT")"
USED_BYTES="$($SUDO dumpe2fs -h "$ROOTFS_OUT" 2>/dev/null | awk -F: '
  /^Block count:/ {b=$2+0} /^Free blocks:/ {f=$2+0} /^Block size:/ {s=$2+0}
  END {print (b-f)*s}')"
{
  printf '{\n'
  printf '  "name": "%s",\n' "$BASE_NAME"
  printf '  "version": "%s",\n' "$BASE_VERSION"
  printf '  "digest": "sha256:%s",\n' "$IMAGE_SHA256"
  if [ -n "$BASE_EXTRA_JSON" ]; then printf '%s\n' "$BASE_EXTRA_JSON"; fi
  printf '  "runtimeSha256": "%s",\n' "$RUNTIME_SHA256"
  printf '  "runtimeSource": "%s",\n' "$RUNTIME_SOURCE"
  printf '  "imageBytes": %s,\n' "$IMAGE_SIZE"
  printf '  "usedBytes": %s,\n' "$USED_BYTES"
  printf '  "runtimes": {%s},\n' "$RUNTIMES_JSON"
  printf '  "tools": %s\n' "$TOOLS_JSON"
  printf '}\n'
} > "$BASE_MANIFEST_OUT"
cat "$BASE_MANIFEST_OUT"

echo "=== Successfully built rootfs ($BASE_NAME) at $ROOTFS_OUT ==="
echo "BASE_NAME=$BASE_NAME"
echo "BASE_DIGEST=sha256:$IMAGE_SHA256"
echo "IMAGE_BYTES=$IMAGE_SIZE"
echo "USED_BYTES=$USED_BYTES"
