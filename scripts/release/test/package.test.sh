#!/usr/bin/env bash
# package.sh on dummy binaries: archive names and layout, the kit manifest, reproducibility, and
# what it refuses. No build, no network.
set -uo pipefail
. "$(dirname "$0")/helpers.sh"

pkg="$release_dir/package.sh"
v=0.1.0-rc.1
tgt=x86_64-unknown-linux-gnu
export SOURCE_DATE_EPOCH=1700000000
bins="$t_tmp/bins"; mkdir -p "$bins"
for b in vamd vam vam-web-broker vam-schedule-broker vam-notify-broker vam-memory-broker; do printf '#!/bin/sh\necho %s\n' "$b" > "$bins/$b"; chmod +x "$bins/$b"; done
printf 'dummy runtime\n' > "$t_tmp/vam-runtime"
# The document reader (harness-hardening HH-R10): two binaries and the PDFium directory.
printf 'dummy vam-doc\n' > "$t_tmp/vam-doc"; printf 'dummy vam-doc-render\n' > "$t_tmp/vam-doc-render"
pdfium="$t_tmp/pdfium"; mkdir -p "$pdfium/licenses"
printf 'dummy pdfium\n' > "$pdfium/libpdfium.so"; printf 'BSD-3\n' > "$pdfium/licenses/pdfium.txt"
printf 'dummy vam-ask\n' > "$t_tmp/vam-ask"
printf 'dummy vam-app\n' > "$t_tmp/vam-app"
reader=(--doc "$t_tmp/vam-doc" --doc-render "$t_tmp/vam-doc-render" --pdfium "$pdfium" --ask "$t_tmp/vam-ask" --app "$t_tmp/vam-app")

echo "node bundle"
out="$t_tmp/out"
expect_ok "builds the node bundle" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" "${reader[@]}" --out "$out"
asset="$out/vam-node-$v-$tgt.tar.gz"
[ -f "$asset" ] && ok "named vam-node-<v>-<target>.tar.gz" || bad "no $asset"
listing="$(tar -tzf "$asset" | sed "s#^vam-node-$v-$tgt/##" | sort)"
for want in vamd vam vam-web-broker vam-schedule-broker vam-notify-broker vam-memory-broker vam-runtime vam-doc vam-doc-render vam-ask vam-app scripts/assets.pins LICENSE-APACHE LICENSE-MIT NOTICE README.md \
  share/vam/base/build-rootfs.sh share/vam/base/Dockerfile share/vam/base/pins share/vam/base/resolve-pins.sh share/vam/base/images/python/Dockerfile share/vam/base/images/node/Dockerfile share/vam/base/manifest.json \
  share/vam/base/pdfium/libpdfium.so share/vam/base/pdfium/licenses/pdfium.txt; do
  expect_match "holds $want" "^$(printf '%s' "$want" | sed 's/\./\\./g')\$" "$listing"
done
expect_nomatch "has one top directory" "^(\.\.|/)" "$(tar -tzf "$asset")"
expect_eq "every path is under vam-node-<v>-<target>/" "0" "$(tar -tzf "$asset" | grep -vc "^vam-node-$v-$tgt/")"
x="$t_tmp/x"; mkdir -p "$x"; tar -xzf "$asset" -C "$x"
d="$x/vam-node-$v-$tgt"
kit="$d/share/vam/base"
expect_eq "the manifest names the base" "vam/base:2" "$(jq -r .name "$kit/manifest.json")"
expect_eq "the manifest names the version" "$v" "$(jq -r .version "$kit/manifest.json")"
expect_eq "the manifest lists exactly the kit files" "Dockerfile build-rootfs.sh images/node/Dockerfile images/python/Dockerfile pdfium/libpdfium.so pins resolve-pins.sh" "$(jq -r '.files | keys | join(" ")' "$kit/manifest.json")"
expect_ok "every manifest sha256 matches its file" bash -c "cd '$kit' && jq -r '.files | to_entries[] | \"\\(.value)  \\(.key)\"' manifest.json | sha256sum -c -"
[ -x "$d/vamd" ] && [ -x "$kit/build-rootfs.sh" ] && ok "binaries and build-rootfs.sh are executable" || bad "mode lost"
cmp -s "$d/vam-runtime" "$t_tmp/vam-runtime" && ok "vam-runtime is the file given" || bad "vam-runtime differs"
cmp -s "$d/vam-doc" "$t_tmp/vam-doc" && cmp -s "$d/vam-doc-render" "$t_tmp/vam-doc-render" && cmp -s "$kit/pdfium/libpdfium.so" "$pdfium/libpdfium.so" \
  && ok "the reader files are the files given" || bad "a reader file differs"
[ -x "$d/vam-doc" ] && [ -x "$d/vam-doc-render" ] && ok "the reader binaries are executable" || bad "reader mode lost"
cmp -s "$d/vam-ask" "$t_tmp/vam-ask" && [ -x "$d/vam-ask" ] && ok "vam-ask is the file given, executable" || bad "vam-ask differs"
cmp -s "$d/vam-app" "$t_tmp/vam-app" && [ -x "$d/vam-app" ] && ok "vam-app is the file given, executable" || bad "vam-app differs"
echo tampered >> "$kit/Dockerfile"
expect_fail "a changed kit file no longer matches the manifest" "FAILED|did NOT match" bash -c "cd '$kit' && jq -r '.files | to_entries[] | \"\\(.value)  \\(.key)\"' manifest.json | sha256sum -c -"
# The kit finds its recipe beside itself (no base/ subdirectory): the script gets past that and
# stops at the runtime check, before Docker is needed.
tar -xzf "$asset" -C "$x" --overwrite
expect_fail "build-rootfs.sh in the kit finds the recipe beside itself" "not an ELF file" bash "$kit/build-rootfs.sh" --runtime "$d/vam-runtime"

echo "reproducible"
touch -d '2020-01-01' "$bins"/* "$t_tmp/vam-runtime" "$t_tmp/vam-doc" "$t_tmp/vam-doc-render" "$t_tmp/vam-ask" "$t_tmp/vam-app" "$pdfium/libpdfium.so"
"$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" "${reader[@]}" --out "$t_tmp/out2" >/dev/null 2>&1
expect_eq "the same inputs give the same archive" "$(sha256sum "$asset" | awk '{print $1}')" "$(sha256sum "$t_tmp/out2/vam-node-$v-$tgt.tar.gz" | awk '{print $1}')"

echo "cli archive and the guest init"
expect_ok "builds the cli archive" "$pkg" --kind cli --target aarch64-apple-darwin --version "$v" --bins "$bins" --out "$out"
cli_list="$(tar -tzf "$out/vam-$v-aarch64-apple-darwin.tar.gz" | sort | tr '\n' ' ')"
expect_eq "the cli archive holds vam, the licences and NOTICE" "vam-$v-aarch64-apple-darwin/ vam-$v-aarch64-apple-darwin/LICENSE-APACHE vam-$v-aarch64-apple-darwin/LICENSE-MIT vam-$v-aarch64-apple-darwin/NOTICE vam-$v-aarch64-apple-darwin/vam " "$cli_list"
expect_ok "copies the guest init" "$pkg" --kind runtime --target x86_64-unknown-linux-musl --version "$v" --runtime "$t_tmp/vam-runtime" --out "$out"
[ -x "$out/vam-runtime-$v-x86_64-unknown-linux-musl" ] && ok "named vam-runtime-<v>-<target>, executable" || bad "no guest asset"

echo "refusals"
rm "$bins/vam-notify-broker"
expect_fail "a missing broker" "missing or empty: .*vam-notify-broker" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" "${reader[@]}" --out "$t_tmp/o3"
printf '#!/bin/sh\necho vam-notify-broker\n' > "$bins/vam-notify-broker"; chmod +x "$bins/vam-notify-broker"
expect_fail "a node bundle without --doc" "--doc, --doc-render and --pdfium are required" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc-render "$t_tmp/vam-doc-render" --pdfium "$pdfium" --out "$t_tmp/o4"
expect_fail "a node bundle without --pdfium" "--doc, --doc-render and --pdfium are required" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc "$t_tmp/vam-doc" --doc-render "$t_tmp/vam-doc-render" --out "$t_tmp/o4"
expect_fail "a node bundle without --ask" "--ask is required" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc "$t_tmp/vam-doc" --doc-render "$t_tmp/vam-doc-render" --pdfium "$pdfium" --out "$t_tmp/o4"
expect_fail "a node bundle without --app" "--app is required" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc "$t_tmp/vam-doc" --doc-render "$t_tmp/vam-doc-render" --pdfium "$pdfium" --ask "$t_tmp/vam-ask" --out "$t_tmp/o4"
: > "$t_tmp/empty-doc"
expect_fail "an empty vam-doc" "missing or empty: .*empty-doc" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc "$t_tmp/empty-doc" --doc-render "$t_tmp/vam-doc-render" --pdfium "$pdfium" --out "$t_tmp/o4"
mkdir -p "$t_tmp/no-pdfium"
expect_fail "a PDFium directory without libpdfium.so" "missing or empty: .*no-pdfium/libpdfium.so" "$pkg" --kind node --target "$tgt" --version "$v" --bins "$bins" --runtime "$t_tmp/vam-runtime" --doc "$t_tmp/vam-doc" --doc-render "$t_tmp/vam-doc-render" --pdfium "$t_tmp/no-pdfium" --out "$t_tmp/o4"
[ ! -e "$t_tmp/o4/vam-node-$v-$tgt.tar.gz" ] && ok "a refused node bundle writes no archive" || bad "an archive was written"
expect_fail "an invalid version" "not a release version" "$pkg" --kind cli --target "$tgt" --version 0.1 --bins "$bins" --out "$t_tmp/o3"
expect_fail "an unknown kind" "--kind must be" "$pkg" --kind zip --target "$tgt" --version "$v" --out "$t_tmp/o3"
: > "$t_tmp/empty"
expect_fail "an empty runtime" "missing or empty" "$pkg" --kind runtime --target x86_64-unknown-linux-musl --version "$v" --runtime "$t_tmp/empty" --out "$t_tmp/o3"
finish
