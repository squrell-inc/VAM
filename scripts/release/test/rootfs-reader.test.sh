#!/usr/bin/env bash
# build-rootfs.sh and the document reader (harness-hardening HH1: HH-R17, R18, R19), up to the
# first docker call: a docker stub on PATH stops the run there, so no Docker, no network.
set -uo pipefail
. "$(dirname "$0")/helpers.sh"

rootfs="$repo_root/scripts/build-rootfs.sh"
command -v readelf >/dev/null || { echo "readelf (binutils) is required"; exit 1; }

# A minimal static ELF64 x86-64 executable header: passes check_runtime (no program headers, so
# no interpreter). It never runs.
elf="$t_tmp/static.elf"
{
  printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000'   # e_ident
  printf '\002\000\076\000\001\000\000\000'                           # EXEC, x86-64, version 1
  printf '\000\000\100\000\000\000\000\000'                           # e_entry
  printf '\000\000\000\000\000\000\000\000\000\000\000\000\000\000\000\000' # e_phoff, e_shoff
  printf '\000\000\000\000\100\000\070\000\000\000\100\000\000\000\000\000' # flags, sizes, counts
} > "$elf"
printf 'dummy vam-doc-render\n' > "$t_tmp/vam-doc-render"

# Stubs: docker stops the run where the image build would start; curl must never be called.
stubs="$t_tmp/stubs"; mkdir -p "$stubs"
printf '#!/bin/sh\necho "docker stub called"\nexit 97\n' > "$stubs/docker"
printf '#!/bin/sh\necho "curl stub called" >&2\nexit 98\n' > "$stubs/curl"
chmod +x "$stubs/docker" "$stubs/curl"

# run <env...> -- <args...>: build-rootfs.sh with the stubs first on PATH, output in a temp dir
run() {
  local envs=()
  while [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
  env PATH="$stubs:$PATH" TMPDIR="$t_tmp" VAM_PDFIUM_CACHE="$t_tmp/no-cache" VAM_ROOTFS_OUT="$t_tmp/out/rootfs.ext4" \
    "${envs[@]}" bash "$rootfs" "$@"
}

echo "no reader"
expect_fail "the standard base with --runtime and no VAM_DOC_PATH stops" "no document reader: VAM_DOC_PATH is not set" \
  run -- --runtime "$elf"
[ "$T_RC" = 2 ] && ok "it exits 2" || bad "exit $T_RC, want 2" "$T_OUT"
expect_nomatch "it stops before docker" "docker stub called" "$T_OUT"
expect_fail "a curated image with no reader stops too" "no document reader" run -- --image python --runtime "$elf"
expect_fail "no VAM_DOC_RENDER_PATH stops" "no document reader: VAM_DOC_RENDER_PATH is not set" \
  run VAM_DOC_PATH="$elf" -- --runtime "$elf"
expect_nomatch "it stops before docker" "docker stub called" "$T_OUT"
expect_fail "the runtime check still comes first" "not an ELF file" run -- --runtime "$t_tmp/vam-doc-render"

echo "--no-doc"
expect_fail "--no-doc builds without the reader and reaches docker" "docker stub called" run -- --runtime "$elf" --no-doc
expect_match "it warns that the image has no reader" "WARNING: --no-doc: the image has no document reader" "$T_OUT"
expect_eq "it warns once" "1" "$(grep -c WARNING <<< "$T_OUT")"
expect_nomatch "it never says the reader is missing as an error" "would have no document reader" "$T_OUT"

echo "VAM_PDFIUM_DIR"
mkdir -p "$t_tmp/empty-pdfium"
expect_fail "an empty VAM_PDFIUM_DIR stops, naming libpdfium.so" "no libpdfium.so at .*empty-pdfium/libpdfium.so" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$t_tmp/empty-pdfium" -- --runtime "$elf"
[ "$T_RC" = 2 ] && ok "it exits 2" || bad "exit $T_RC, want 2" "$T_OUT"
expect_nomatch "it stops before docker" "docker stub called" "$T_OUT"
pd="$t_tmp/kit-pdfium"; mkdir -p "$pd/licenses"
printf 'dummy pdfium\n' > "$pd/libpdfium.so"; printf 'BSD-3\n' > "$pd/licenses/pdfium.txt"
before="$(cd "$pd" && find . -type f -exec sha256sum {} + | sort)"
expect_fail "a filled VAM_PDFIUM_DIR gets past the reader steps to docker" "docker stub called" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" -- --runtime "$elf"
expect_nomatch "nothing is downloaded" "curl stub called|Downloading PDFium" "$T_OUT"
expect_eq "VAM_PDFIUM_DIR is unchanged" "$before" "$([ -d "$pd" ] && cd "$pd" && find . -type f -exec sha256sum {} + | sort)"

echo "tools line with the reader"
# HH-R50: the base manifest's `tools` record, echoed as TOOLS_JSON= before the first docker call.
expect_fail "a build with every reader input reaches docker" "docker stub called" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" -- --runtime "$elf"
tools="$(grep '^TOOLS_JSON=' <<< "$T_OUT" || true)"
want="TOOLS_JSON={\"vamDoc\": \"sha256:$(sha256sum "$elf" | cut -d' ' -f1)\", \"vamDocRender\": \"sha256:$(sha256sum "$t_tmp/vam-doc-render" | cut -d' ' -f1)\", \"pdfium\": \"sha256:$(sha256sum "$pd/libpdfium.so" | cut -d' ' -f1)\", \"vamAsk\": \"\", \"vamApp\": \"\"}"
expect_eq "the TOOLS_JSON line holds the three file hashes, and no vam-ask or vam-app" "$want" "$tools"
expect_eq "it comes before the docker call" "TOOLS_JSON" \
  "$(grep -oE '^TOOLS_JSON|docker stub called' <<< "$T_OUT" | head -1)"
expect_match "the manifest block writes the same record" '"tools": %s' "$(cat "$rootfs")"

echo "vam-ask"
# agent-apps UA-R99: the image is built without it too, and says so.
expect_match "a build without VAM_ASK_PATH says what is missing" "NOTE: VAM_ASK_PATH is not set: .*agents can't ask an app's data" "$T_OUT"
expect_fail "a build with VAM_ASK_PATH reaches docker" "docker stub called" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" VAM_ASK_PATH="$elf" -- --runtime "$elf"
expect_match "the TOOLS_JSON line holds its hash" "^TOOLS_JSON=.*\"vamAsk\": \"sha256:$(sha256sum "$elf" | cut -d' ' -f1)\", \"vamApp\": \"\"}\$" "$T_OUT"
expect_nomatch "nothing is missing then" "VAM_ASK_PATH is not set" "$T_OUT"
expect_fail "a VAM_ASK_PATH that is no static program stops" "not an ELF file" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" VAM_ASK_PATH="$t_tmp/vam-doc-render" -- --runtime "$elf"
expect_nomatch "it stops before docker" "docker stub called" "$T_OUT"

echo "vam-app"
# full-apps FA-R18: the image is built without it too, and says so.
expect_fail "a build without VAM_APP_PATH reaches docker" "docker stub called" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" -- --runtime "$elf"
expect_match "a build without VAM_APP_PATH says what is missing" "NOTE: VAM_APP_PATH is not set: .*apps made of files can't run" "$T_OUT"
expect_fail "a build with VAM_APP_PATH reaches docker" "docker stub called" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" VAM_APP_PATH="$elf" -- --runtime "$elf"
expect_match "the TOOLS_JSON line holds its hash" "^TOOLS_JSON=.*\"vamApp\": \"sha256:$(sha256sum "$elf" | cut -d' ' -f1)\"}\$" "$T_OUT"
expect_nomatch "nothing is missing then" "VAM_APP_PATH is not set" "$T_OUT"
expect_fail "a VAM_APP_PATH that is no static program stops" "not an ELF file" \
  run VAM_DOC_PATH="$elf" VAM_DOC_RENDER_PATH="$t_tmp/vam-doc-render" VAM_PDFIUM_DIR="$pd" VAM_APP_PATH="$t_tmp/vam-doc-render" -- --runtime "$elf"
expect_nomatch "it stops before docker" "docker stub called" "$T_OUT"

echo "tools line with --no-doc"
expect_fail "--no-doc reaches docker" "docker stub called" run -- --runtime "$elf" --no-doc
expect_eq "the TOOLS_JSON line holds empty strings" \
  'TOOLS_JSON={"vamDoc": "", "vamDocRender": "", "pdfium": "", "vamAsk": "", "vamApp": ""}' "$(grep '^TOOLS_JSON=' <<< "$T_OUT" || true)"
expect_eq "it comes before the docker call" "TOOLS_JSON" \
  "$(grep -oE '^TOOLS_JSON|docker stub called' <<< "$T_OUT" | head -1)"

echo "CI microVM assets"
fc="$repo_root/scripts/e2e/firecracker-assets.sh"
calls="$(grep -E 'build-rootfs\.sh --runtime' "$fc" | grep -v '^#' || true)"
expect_eq "firecracker-assets.sh builds the rootfs twice with --runtime" "2" "$(grep -c . <<< "$calls")"
expect_eq "every such call passes --no-doc" "0" "$(grep -vc -- '--no-doc' <<< "$calls")"

finish
