#!/usr/bin/env bash
# Fetch the pinned PDFium build, check its sha256 and unpack libpdfium.so and its licences.
#
#   scripts/base/fetch-pdfium.sh x86_64|aarch64 DEST
#
# Writes DEST/libpdfium.so and DEST/licenses/ (PDFium's BSD-3 licence and the licences of the
# libraries built into it). The archive is cached under ${VAM_PDFIUM_CACHE:-~/.cache/vam/pdfium};
# a cached archive is checked again before use. Pins come from the pins file beside this script.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ "$#" -eq 2 ] || { echo "usage: $0 x86_64|aarch64 DEST" >&2; exit 2; }
ARCH="$1"
DEST="$2"
# shellcheck disable=SC1091
. "$SCRIPT_DIR/pins"
case "$ARCH" in
  x86_64) ASSET=pdfium-linux-x64.tgz; SHA="$PDFIUM_X86_64_SHA256" ;;
  aarch64) ASSET=pdfium-linux-arm64.tgz; SHA="$PDFIUM_AARCH64_SHA256" ;;
  *) echo "architecture must be x86_64 or aarch64, got '$ARCH'" >&2; exit 2 ;;
esac
URL="https://github.com/bblanchon/pdfium-binaries/releases/download/${PDFIUM_VERSION}/${ASSET}"

CACHE_DIR="${VAM_PDFIUM_CACHE:-${XDG_CACHE_HOME:-${HOME:-/tmp}/.cache}/vam/pdfium}"
mkdir -p "$CACHE_DIR"
ARCHIVE="$CACHE_DIR/${PDFIUM_VERSION//\//-}-$ASSET"
if [ ! -f "$ARCHIVE" ]; then
  echo "=== Downloading PDFium $PDFIUM_VERSION ($ASSET) ===" >&2
  curl -fsSL "$URL" -o "$ARCHIVE.part"
  mv "$ARCHIVE.part" "$ARCHIVE"
fi
GOT="$(sha256sum "$ARCHIVE" | cut -d' ' -f1)"
if [ "$GOT" != "$SHA" ]; then
  rm -f "$ARCHIVE"
  echo "PDFium sha256 mismatch for $ASSET: want $SHA, got $GOT" >&2
  exit 1
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
tar -xzf "$ARCHIVE" -C "$TMP" lib/libpdfium.so licenses
mkdir -p "$DEST/licenses"
install -m 0644 "$TMP/lib/libpdfium.so" "$DEST/libpdfium.so"
install -m 0644 "$TMP"/licenses/* "$DEST/licenses/"
echo "$DEST/libpdfium.so"
