---
feature: Harness hardening
code: HH (HH1 uses HH-R10 to R19)
lane: harness-hardening (branch fix/harness-hardening)
phase: HH1
title: Reader in the node kit
status: shipped (2026-12-15, release harness-hardening HH1-HH4, v0.1.0-rc.8)
verified_at: 2026-12-14  # VAM #483 (a13ff58): CI green incl. release-build (node bundle with the reader, assemble scan, install-smoke); spec review 10/10 met after one fix
approved_by: coordinator for Roshan (owner), under his overnight go-ahead of 2026-12-14 19:16Z
approved_at: 2026-12-14
design: design/harness-hardening.md (sections 1, 2 "HH1", 3 node package row, 4 `vam node init` and `build-rootfs.sh` rows, 6 old kit and PDFium rows, 7 release artifacts row, 8 HH1, 9 answer 3)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 1, "Your choice" row: vam-doc + vam-doc-render in the node kit)
tracker: .cursor/workstreams/harness-hardening.md (made at /build)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - No new route, table, tool or guest protocol change in Part 1 (design section 2).
  - The reader runs in the guest only, as a child process of read_file and view_page (read-anything RA-R15, RA-R34); this phase only ships it.
  - vam-doc stays static musl; vam-doc-render stays a separate glibc binary loading the pinned PDFium (RA-R34).
  - The PDFium pin stays the one in scripts/base/pins (PDFIUM_VERSION and its archive sha256).
  - Release builds keep their rules: no caches, no secrets, pinned actions, AlmaLinux 9 for glibc binaries (release-build.yml header, locked decisions 8 and 9).
  - The kit manifest lists every kit file with its sha256 and `vam node init` refuses a mismatch (existing Kit::load).
---

# HH1: Reader in the node kit

Notes: line numbers are VAM `fix/harness-hardening` at `ffcdfa2` (same as `main` 540216c).

## Intent

A node installed from a release bundle builds a guest image with no document reader, so every
PDF, Word file, deck or sheet reads as "[binary file]". This phase puts `vam-doc`,
`vam-doc-render` and the pinned PDFium library into the node bundle, has `vam node init` hand
them to the image build, and makes a standard image without a reader a build error instead of
a warning.

## Out of scope

- Any change to how `read_file` or `view_page` parse or render (read-anything RA1, RA2).
- The aarch64 Lima path (`scripts/build-rootfs-lima.sh`) and macOS bundles.
- Putting the reader into the CI microVM images (`scripts/e2e/firecracker-assets.sh`): they keep
  today's content and pass `--no-doc` (follow-up, not this phase).
- A `vam node check` line for the reader (Part 2, node check).
- The guest kernel and the rc.8 release itself (fix/guest-kernel lane, rc.8 release step).

## Requirements

**HH-R10.** WHEN `scripts/release/package.sh --kind node` runs with `--doc PATH`, `--doc-render PATH` and `--pdfium DIR`, THE SYSTEM SHALL place `vam-doc` and `vam-doc-render` (mode 755) at the bundle top beside `vam-runtime`, place `share/vam/base/pdfium/libpdfium.so` and `share/vam/base/pdfium/licenses/*`, and list `pdfium/libpdfium.so` with its sha256 in `share/vam/base/manifest.json`.
Unproven: script test `scripts/release/test/package.test.sh`, "node bundle" section (extended: every existing node call gains the three flags; the "holds" list and the "manifest lists exactly the kit files" check gain the new items; the sha256 check passes; the files equal the inputs; the archive stays reproducible).
Status: met

**HH-R11.** WHEN `package.sh --kind node` is missing `--doc`, `--doc-render` or `--pdfium`, or a named file is missing or empty (including `libpdfium.so` in the `--pdfium` directory), THE SYSTEM SHALL refuse, name what is missing and write no archive.
Unproven: script test `scripts/release/test/package.test.sh`, "refusals" section (extended; the existing missing-broker refusal still names the broker).
Status: met

**HH-R12.** WHEN the release build workflow builds the x86_64 node bundle, THE SYSTEM SHALL build `vam-doc` as a static x86_64 musl binary in the Ubuntu `guest` job (beside `vam-runtime`, uploaded with it) and `vam-doc-render` as an x86_64 glibc binary in the AlmaLinux `node-x86_64` job, both with the `release-guest` profile as `build-rootfs.sh` builds them; run `scripts/base/fetch-pdfium.sh x86_64` (its pinned download and sha256 check) in the node job; pass all three to `package.sh`; and its "Check the bundle" step SHALL fail unless `vam-doc` is statically linked, `vam-doc-render` is an x86-64 ELF and the manifest sha256 check (which now covers `pdfium/libpdfium.so`) passes. Workflow rules stay as they are (pinned actions, `if-no-files-found: error`, short retention).
Unproven: one `release-build` run on the wave PR (`CI: release-build=yes`), plus `scripts/release/test/workflow.test.sh`.
Status: met

**HH-R13.** WHEN `vam node init` builds the base image or a curated image (`--image`) from a kit, THE SYSTEM SHALL find `vam-doc` and `vam-doc-render` the way it finds `vam-runtime` (beside `vam`, else at the bundle top) and run the kit's `build-rootfs.sh` with `VAM_DOC_PATH`, `VAM_DOC_RENDER_PATH` and `VAM_PDFIUM_DIR=<kit>/pdfium` set to absolute paths. Building from a checkout is unchanged.
Scenario: `node-init-from-a-release-bundle-hands-the-reader-to-the-image-build` (new); regression: `node-init-from-a-release-bundle-needs-no-checkout`, `node-init-from-a-newer-bundle-keeps-the-state` (unchanged, still green)
Status: met

**HH-R14.** WHEN `vam node init` would build from a kit that lacks `vam-doc`, `vam-doc-render` or `pdfium/libpdfium.so`, THE SYSTEM SHALL stop before the stamp check and before running `build-rootfs.sh` (in both the base and the image steps), say `this kit has no document reader`, name the missing file and name the first bundle version that has it (0.1.0-rc.8); and `vam node init --check` SHALL show the kit line with status `Missing` and the same reason.
Scenario: `node-init-from-a-bundle-without-the-reader-stops-and-says-so` (new)
Status: met

**HH-R15.** WHEN a kit's `pdfium/libpdfium.so` does not match the sha256 in its manifest, THE SYSTEM SHALL refuse the kit with the existing "does not match its manifest" error naming the file (`vam node init --check`: kit line `Wrong`).
Unproven: unit test `a_changed_pdfium_fails_the_kit` (new) in `node_install.rs`.
Status: met

**HH-R16.** WHEN the `vam-doc` or `vam-doc-render` in a bundle changes and everything else stays the same, THE SYSTEM SHALL treat the built base and images as stale and rebuild them (the kit stamp includes both sha256 values).
Unproven: unit test `kit_stamp_changes_with_the_reader` (new; the existing `the_kit_stamp_follows_the_manifest_and_the_runtime` is updated for the new stamp inputs).
Status: met

**HH-R17.** WHEN `scripts/build-rootfs.sh` runs with `VAM_PDFIUM_DIR` set, THE SYSTEM SHALL take `libpdfium.so` and `licenses/` from that directory, download nothing and never change or remove that directory (only a temporary directory it made itself is removed); WHEN `VAM_PDFIUM_DIR` has no `libpdfium.so`, it SHALL exit 2 naming the missing file before Docker runs.
Unproven: script test `scripts/release/test/rootfs-reader.test.sh` (new): a minimal static ELF64 x86-64 header written by the test stands in for `vam-runtime` and `vam-doc`; with an empty `VAM_PDFIUM_DIR` the script stops naming `libpdfium.so`; with a filled one and `PATH` holding a `docker` and `curl` stub that fail loudly, it gets past the reader steps without calling `curl` and the directory is byte for byte unchanged after the run stops at the `docker` stub.
Status: met

**HH-R18.** WHEN `scripts/build-rootfs.sh` builds the standard base (any `--image`) with `--runtime` and `VAM_DOC_PATH` or `VAM_DOC_RENDER_PATH` is not set, THE SYSTEM SHALL exit 2 after the existing `--runtime` and `VAM_DOC_PATH` ELF checks and before any Docker call, with a line saying the image would have no document reader and naming the variable; WHEN `--no-doc` is given it SHALL instead build as today without a reader and print one warning. This replaces the two warnings for the standard base; the minimal base keeps its `vam-doc` warning, and builds without `--runtime` keep building the reader themselves.
Unproven: script test `scripts/release/test/rootfs-reader.test.sh` (new): no reader stops with the reader line and exit 2 before the `docker` stub; `--no-doc` passes that point and reaches the `docker` stub.
Status: met

**HH-R19.** WHEN the CI microVM assets are built (`scripts/e2e/firecracker-assets.sh`, the base and every extra image), THE SYSTEM SHALL pass `--no-doc`, so the CI images keep today's content.
Unproven: script test `scripts/release/test/rootfs-reader.test.sh` checks that every `build-rootfs.sh --runtime` call in `firecracker-assets.sh` carries `--no-doc`.
Status: met

## Scenarios

| Scenario | Requirements |
|---|---|
| `node-init-from-a-release-bundle-hands-the-reader-to-the-image-build` (new) | HH-R13 |
| `node-init-from-a-bundle-without-the-reader-stops-and-says-so` (new) | HH-R14 |

Both use the `node-init/bundle` fixture tree. Its stub `build-rootfs.sh` gains a line that writes
the sha256 of `VAM_DOC_PATH`, `VAM_DOC_RENDER_PATH` and `$VAM_PDFIUM_DIR/libpdfium.so` into the
base manifest it writes; `kit-1` and `kit-2` gain fixture reader files and list `pdfium/libpdfium.so` in their manifests (so the two existing
bundle scenarios keep passing with their `then` unchanged), and a new `kit-3` has none.

HH-R10, R11, R12 and R15 to R19 are proven by the script tests, unit tests and the release-build run named on them.

New flags (all inside the design's interface rows): `package.sh --doc`, `--doc-render`, `--pdfium`; `build-rootfs.sh --no-doc`; `VAM_PDFIUM_DIR`.

## Deploy note

Ships in rc.8. A node installed from the rc.8 bundle (or re-initialised with it) rebuilds its
base image with the reader. `design/release-artifacts.md` gets the three new node package items, and `NOTICE` says the node bundle carries PDFium too.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | HH-R12, HH-R13, HH-R16 | B | coordinator 2026-12-24 20:06Z | #544 | The bundle also ships `vam-ask`, `vam node init` hands it to the image build, and a new one rebuilds the image (UA-R99). A bundle without it does not stop the install; HH-R14 stays as it is. From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-29 | HH-R12, HH-R13, HH-R16 | B | coordinator 2026-12-29 11:16Z | | The bundle and the image also get `vam-app`, and a new one rebuilds the image (FA-R18). From FA1, `full-apps/1-the-core.md`. |
