#!/usr/bin/env bash
# Builds the guest document reader for the node bundle (harness-hardening HH-R12), the door to an
# app's data (agent-apps UA-R99) and the core that runs apps made of files (full-apps FA-R18), the
# way scripts/build-rootfs.sh builds them: profile release-guest, x86_64.
#
#   scripts/release/build-reader.sh doc|render|ask|app --out DIR
#
#   doc     vam-doc, static musl (x86_64-unknown-linux-musl, +crt-static); needs musl-gcc
#   render  vam-doc-render, glibc (x86_64-unknown-linux-gnu); build it in the AlmaLinux 9 container
#           like the other gnu binaries. It loads the pinned PDFium at run time.
#   ask     vam-ask, static musl like doc, with SQLite (C) built in
#   app     vam-app, static musl like ask
#
# Paths are remapped as build.sh remaps the host binaries, so scan.sh finds no build machine path.
# Env: RUST_TOOLCHAIN (default build.sh's), CARGO_TARGET_DIR honoured. The last stdout line is the
# binary's path.
set -euo pipefail
die() { echo "build-reader.sh: $*" >&2; exit 1; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
[ $# -eq 3 ] && [ "$2" = --out ] || die "usage: build-reader.sh doc|render|ask|app --out DIR"
which="$1"; out="$3"
case "$which" in
  doc) triple=x86_64-unknown-linux-musl; package=vam-doc; bin=vam-doc ;;
  render) triple=x86_64-unknown-linux-gnu; package=vam-doc; bin=vam-doc-render ;;
  ask) triple=x86_64-unknown-linux-musl; package=vam-ask; bin=vam-ask ;;
  app) triple=x86_64-unknown-linux-musl; package=vam-app; bin=vam-app ;;
  *) die "build doc, render, ask or app, not '$which'" ;;
esac
toolchain="${RUST_TOOLCHAIN:-$(sed -n 's/.*RUST_TOOLCHAIN:-\([0-9.]*\)}.*/\1/p' "$here/build.sh" | head -n 1)}"
[ -n "$toolchain" ] || die "no toolchain"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
flags="--remap-path-prefix=$repo=/vam-src --remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$rustup_home=/rustup"
# C code too, as in build.sh: the engine in vam-app keeps the paths of its sources in assertions.
export CFLAGS="${CFLAGS:+$CFLAGS }-ffile-prefix-map=$repo=/vam-src -ffile-prefix-map=$cargo_home=/cargo"
if [ "$triple" = x86_64-unknown-linux-musl ]; then
  flags="-C target-feature=+crt-static $flags"
  if [ -z "${CC_x86_64_unknown_linux_musl:-}" ] && ! command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
    command -v musl-gcc >/dev/null 2>&1 || die "musl-gcc (musl-tools) is required for $bin"
    export CC_x86_64_unknown_linux_musl=musl-gcc
  fi
fi
rustup toolchain install "$toolchain" --profile minimal >&2
rustup target add --toolchain "$toolchain" "$triple" >&2
echo "=== Building $bin ($triple, release-guest) ===" >&2
(cd "$repo" && CARGO_INCREMENTAL=0 RUSTFLAGS="$flags" cargo "+$toolchain" build --locked \
  --target "$triple" --profile release-guest -p "$package" --bin "$bin" >&2)
# Cargo ran in $repo, so a relative CARGO_TARGET_DIR is relative to it.
target_dir="${CARGO_TARGET_DIR:-target}"
case "$target_dir" in /*) ;; *) target_dir="$repo/$target_dir" ;; esac
built="$target_dir/$triple/release-guest/$bin"
[ -f "$built" ] || die "$built was not produced"
for p in "$repo/" "$cargo_home/" "$rustup_home/"; do
  if grep -aqF -- "$p" "$built"; then die "$bin still contains the build path $p"; fi
done
mkdir -p "$out"
install -m 755 "$built" "$out/$bin"
echo "$out/$bin"
