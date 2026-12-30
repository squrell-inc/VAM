---
feature: harness-hardening
code: HH (HH5 uses HH-R50 to R59; HH6 uses R60 and up)
lane: fix/harness-hardening
phase: HH5
title: Node check (`vam node check`)
status: shipped (2026-12-16, release harness-hardening HH5-HH9 + HH12, v0.1.0-rc.9)
approved_by: Roshan (decision card, 2026-12-15 12:21Z: "Approve as recommended", answers 1 to 4 yes)
approved_at: 2026-12-15
verified_at: 2026-12-15 (VAM PR 487, merge 14db3cd; all of HH-R50 to R59 met, 4 scenarios active and green in CI)
design: design/harness-hardening-part-2.md (sections 1, 2 logic 1 to 3, 3, 4 `vam node check` row, 5, 6, 7 `vam node` CLI, base manifest and node status rows, 8 row HH5, 9 answers 2 and 3)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 2)
tracker: this file
depends_on: HH1 (shipped, v0.1.0-rc.8)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - Part 2 adds no table, route or proto field, and the check is CLI only for now (design sections 3, 7 node status row, 9 answer 3).
  - Route scopes stay as they are. GET /v1/node, /v1/node/allowed-models and /v1/models need `node:read` (every role default has it); GET /v1/hosted/brokers needs `catalog:write` (`api/mod.rs` `list_hosted_brokers`; operator, org admin and publisher defaults have it, member defaults do not).
  - "`vam node init --check` keeps its lines, statuses and exit codes (MB-1.8); HH5 reuses its `/dev/kvm` and kernel checks and adds nothing to it."
  - CLI exit codes never change meaning (`output.rs` contract); `--json` puts exactly one JSON document on stdout.
  - GK1, GK2 (shipped rc.8). The pinned guest kernel `vmlinux-6.18.65` has Landlock ABI 7, and in the VM guest a command that cannot get its folder rules is not started.
  - HH1 (shipped rc.8). The node kit carries `vam-doc`, `vam-doc-render` and the pinned PDFium; a standard base without the reader needs `--no-doc`.
  - JA-R24. The judge runs on the run's advisor when there is one, else on the run's model. JA-R4, JA-R5. An advisor or helper must be an enabled text record on the allowed list, and a helper's record must support tools. JA-R30. The node's document reader model (`documentReaderModel`) reads images for text-only runs.
  - MEB-R2. A memory broker that embeds is registered with the label `vam.embedding_model` naming its model record; without it recall is keyword only.
  - First-party broker ids `vam.web`, `vam.schedule`, `vam.notify`, `vam.memory`, installed by `vam node init --broker` (none by default).
---

# HH5: Node check

## Intent

An admin cannot tell "broken" from "not set up". `vam node check`, run on the node host, prints
one row per feature: working, off, not checked or unknown, with the reason and the fix. It reads
local files and existing routes only and changes nothing. It exits 1 when a feature that a default
run needs is not working, so a script can use it as a gate. The base manifest gains a `tools`
record so the check can see the document reader and the page renderer.

## Out of scope

- Tool answers in the guest (`read_file`, `view_page`, image reads) and the RA-R15 text: HH6.
- The triage `unblock` finding: HH6.
- Any field on GET /v1/node or any other route; any new route, table, event or proto field.
- Changes to `vam node init --check` or `vam node status`.
- Fixing anything. The check only reads.
- Curated images (`vam/python`, `vam/node`): the check reads the default base's manifest only.
- Whether a model's provider key works (no existing route says so).

## Feature rows

Fixed names, in this order. "Needed" means a default run uses it.

| Row | Needed | Source |
|---|---|---|
| `kvm` | needed | local: `/dev/kvm` (the `vam node init --check` rule) |
| `guest kernel` | needed | local: the asset `vmlinux` and its recorded pin (the `--check` row `kernel`) |
| `folder sandbox` | needed | local: follows the guest kernel (Landlock, GK1) |
| `suspend` | optional | local: `VAMD_SUSPEND` in `/etc/vam/vamd.env` |
| `document reader` | needed | local: base manifest `tools.vamDoc` |
| `page renderer` | optional | local: base manifest `tools.vamDocRender` and `tools.pdfium` |
| `main model` | needed | routes: `/v1/node/allowed-models`, `/v1/models` |
| `advisor` | optional | routes: `/v1/node/allowed-models`, `/v1/models` |
| `helper` | optional | routes: `/v1/node/allowed-models`, `/v1/models` |
| `judge` | optional | follows `main model` (JA-R24) |
| `vision` | optional | routes: `/v1/node/allowed-models`, `/v1/models` |
| `embedding` | optional | routes: `/v1/hosted/brokers`, `/v1/models` |
| `broker web`, `broker schedule`, `broker notify`, `broker memory` | optional | route `/v1/hosted/brokers` plus a connect to the socket it lists |

States, the same in text and JSON:

| Text | JSON `state` | Meaning |
|---|---|---|
| `working` | `working` | Checked and usable. |
| `off` | `off` | Checked and not usable. |
| `not checked` | `not_checked` | A route row the CLI could not read: no key, a key without the scope, or vamd not answering. |
| `unknown` | `unknown` | The facts are not there: a base manifest with no `tools`, or a kernel that is not this vam's pinned one. |

## Requirements

**HH-R50** WHEN `scripts/build-rootfs.sh` writes the base manifest (`<image>.base.json`) THE SYSTEM SHALL add `"tools": {"vamDoc": "<v>", "vamDocRender": "<v>", "pdfium": "<v>"}`, where each `<v>` is `sha256:<64 hex>` of the file put into the image (`vam-doc`, `vam-doc-render`, `libpdfium.so`, whether PDFium came from `VAM_PDFIUM_DIR` or was fetched), with `""` for each one the image does not hold (for example with `--no-doc`), and SHALL print the same object as a `TOOLS_JSON=` log line before its first Docker call; every other manifest field stays as it is.
Proves: Unproven (script test: `scripts/release/test/rootfs-reader.test.sh` gains two sections, "tools line with the reader" and "tools line with --no-doc": with all reader inputs the `TOOLS_JSON=` line holds three sha256 values; with `--no-doc` three empty strings; both seen before the run stops at the `docker` stub, which both paths reach. vamd ignores the new field: unit test in `node_base.rs` `a_manifest_with_tools_still_reads`)
Status: met

**HH-R51** WHEN an admin runs `vam node check` THE SYSTEM SHALL print one row per feature in the order of the feature rows table, each as `<state> <name> [needed|optional]: <reason>` followed, for any row not `working`, by `  fix: <command or setting name>`, SHALL change no file, setting or registration on the node, and SHALL never print a key or secret value; `--root DIR` looks every local path (`/dev/kvm`, the assets, the base manifest, `/etc/vam/vamd.env`) up under DIR, the same test seam as `vam node init --check`.
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing; Unproven (unit test: `node_check.rs` `no_fix_line_holds_the_key`)
Status: met

**HH-R52** WHEN `vam node check --json` runs THE SYSTEM SHALL print exactly one JSON document on stdout, `{"features":[{"name","state","needed","reason","fix"}]}`, with the rows in the same order, `state` one of `working`, `off`, `not_checked`, `unknown`, `needed` a boolean and `fix` `""` for a working row, also when it exits 1 (no second error document).
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing
Status: met

**HH-R53** WHEN every needed row is `working` THE SYSTEM SHALL exit 0, whatever the optional rows say; WHEN any needed row is `off`, `not checked` or `unknown` it SHALL exit 1 and end the text output with `needed features not working (<n>): <names>`; the JSON output has no such line.
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing, node-check-says-when-vamd-is-not-answering; Unproven (unit test: `node_check.rs` `only_optional_rows_off_exits_0`; the fixture kernels are never the pinned one, so no scenario reaches exit 0)
Status: met

**HH-R54** WHEN the local rows are built THE SYSTEM SHALL set `kvm` and `guest kernel` from the existing `--check` rules (`ok` is `working`, `missing` or `wrong` is `off` with that line's detail and fix); `folder sandbox` to `working` when the kernel has a recorded pin equal to this vam's `KERNEL_SHA256` and the file's sha256 matches it, `off` when `guest kernel` is off, and otherwise (another pin, or no recorded pin) `unknown` with `the guest kernel is not the one this vam pins, so its folder sandbox is not known` and fix `vam node init`; and `suspend` to `working` when `/etc/vam/vamd.env` sets `VAMD_SUSPEND` on (`1`, `true`, `yes`, `on`, as vamd reads it), else `off` with fix `set VAMD_SUSPEND=1 in /etc/vam/vamd.env and restart vamd`.
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing, node-check-shows-models-and-brokers-to-an-admin; Unproven (unit test: `node_check.rs` `the_pinned_kernel_has_the_folder_sandbox`, since a fixture cannot hold the real kernel)
Status: met

**HH-R55** WHEN the base manifest (`/var/lib/vam/assets/rootfs.base.json`) has `tools` THE SYSTEM SHALL set `document reader` to `working` when `vamDoc` is not empty and to `off` otherwise (reason `the base image has no document reader, so documents read as binary`), and `page renderer` to `working` when `vamDocRender` and `pdfium` are both not empty and to `off` otherwise, naming the missing one, each `off` with fix `rebuild the base with vam node init from a 0.1.0-rc.8 or later bundle`; WHEN the manifest is missing, unreadable or has no `tools` both rows SHALL be `unknown` with reason `the base manifest does not list its tools` and fix `rebuild the base with vam node init`.
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing (no `tools`: unknown), node-check-shows-models-and-brokers-to-an-admin (reader working, renderer off)
Status: met

**HH-R56** WHEN the route rows are built THE SYSTEM SHALL read GET /v1/node first (only as the key and reachability probe; no row uses its body), then GET /v1/node/allowed-models and GET /v1/models, then GET /v1/hosted/brokers, with the host and key `vam` already resolves (`--host`, `--token`, `VAM_API_KEY`, the signed-in config) and a 3-second limit on each read; with no key every route row is `not checked` with `needs an admin key`; on a 401 or 403 from GET /v1/node the same; when vamd does not answer in time or refuses the connection every route row is `not checked` with `vamd is not answering` and fix `systemctl start vamd`.
Proves: node-check-with-no-key-shows-the-local-features-and-changes-nothing, node-check-says-when-vamd-is-not-answering
Contract: GET /v1/node, GET /v1/node/allowed-models, GET /v1/models, GET /v1/hosted/brokers, used as is
Status: met

**HH-R57** WHEN the model routes answer THE SYSTEM SHALL read `effectiveDefaultModel` and `documentReaderModel` from GET /v1/node/allowed-models and each record's `allowed`, `inputModalities`, `outputModalities` and `supportsTools` from GET /v1/models (an empty allowed list means every enabled record is `allowed`, as that route already computes), and SHALL set `main model` to `working` when `effectiveDefaultModel` names a record in GET /v1/models that is `allowed` with `text` in `outputModalities` (reason `runs get <model>`), else `off` with fix `vam node models enable <id>, or set the node's defaultModel`; `advisor` to `working` when an allowed text record other than `effectiveDefaultModel` exists (reason lists them, at most five), `helper` the same with `supportsTools`, each else `off` with reason `no second model is allowed, so an agent's <role> is left out`; `judge` to the same state as `main model` (when working, reason `uses the run's advisor, else its model`); and `vision` to `working` when `documentReaderModel` is set or the main model's record has `image` in `inputModalities`, else `off` with reason `no allowed model reads images` and fix `set the node's documentReaderModel`.
Proves: node-check-shows-models-and-brokers-to-an-admin (main model and judge working, advisor off), node-check-tells-a-member-it-cannot-see-the-brokers (model rows checked with a member key); Unproven (unit test: `node_check.rs` `model_rows_follow_the_records`)
Contract: GET /v1/node/allowed-models, GET /v1/models, used as is
Status: met

**HH-R58** WHEN GET /v1/hosted/brokers answers THE SYSTEM SHALL set each `broker <name>` row to `off` with `not registered` and fix `vam node init --broker <name>` when its id (`vam.<name>`) is not listed, to `working` when it is listed and its `unixPath` (an absolute path) accepts a Unix-socket connection within 3 seconds (the test `vam node init` already uses, nothing sent), to `not checked` with `the broker is on a TCP address, not probed` when its `unixPath` is not an absolute path, and else to `off` with `registered but not answering on its socket` and fix `systemctl restart vam-broker@<name>`; WHEN that read is refused (403: the key lacks `catalog:write`, as a member key does) every broker row and `embedding` SHALL be `not checked` with `needs an admin key`.
Proves: node-check-shows-models-and-brokers-to-an-admin (schedule working, web off), node-check-tells-a-member-it-cannot-see-the-brokers; Unproven (unit test: `node_check.rs` `a_listed_broker_with_no_listener_is_not_answering`)
Contract: GET /v1/hosted/brokers, used as is
Status: met

**HH-R59** WHEN the broker list is read THE SYSTEM SHALL set `embedding` to `working` when `vam.memory` is listed with the manifest label `vam.embedding_model` naming a record that is `allowed` with `embedding` in `outputModalities`, and else to `off` with reason `memory recall uses keywords only` (or `the memory broker is not registered`) and fix `vam node init --broker memory --embedding-model <record id>`.
Proves: node-check-shows-models-and-brokers-to-an-admin (embedding off); Unproven (unit test: `node_check.rs` `embedding_follows_the_memory_label`)
Contract: GET /v1/hosted/brokers, GET /v1/models, used as is
Status: met

## Notes for the build

- New file `crates/vam-cli/src/cmd/node_check.rs`; `NodeCmd::Check { root }` in `node.rs`, handled
  before the config is resolved (like `Init`), so a missing key or a down vamd still prints the
  local rows. Make `check_kvm`, `asset`, `recorded_pin` and `sha256_file` in `node_init.rs`
  `pub(crate)` and reuse them; their `Line` stays as it is for `--check`. `asset` answers `ok` with
  "(no recorded pin)" for an unpinned kernel, so `folder sandbox` does its own pin comparison.
- The socket test is `node_broker.rs` `socket_alive` (make it `pub(crate)`; it has no timeout of
  its own), run on a thread with the 3-second limit. The
  `unixPath` is the host path vamd dials; it is not moved under `--root`.
- Exit 1 without a second JSON document: print the features, then fail with an error that
  `output::report` does not print again (or exit 1 directly after the print).
- Rows the routes cannot judge never guess: a missing field reads as `off` only where the table
  says so; anything else unexpected in an answer is `not checked` with `vamd gave an answer this vam cannot read`.
- HH-R50: compute the `tools` object once, right after the reader inputs are known (after the
  `--runtime` and `VAM_DOC_PATH` checks), echo `TOOLS_JSON=`, then write it in the manifest block.
  `BaseManifestFile` in `node_base.rs` has no `deny_unknown_fields`, so vamd reads the new manifest
  unchanged.
- Fix lines name commands and setting names (`defaultModel`, `documentReaderModel`, `VAMD_SUSPEND`)
  only. The key itself is held only by the client.

## New scenarios (W0)

| Scenario | Fixture, identity | Proves |
|---|---|---|
| `node-check-with-no-key-shows-the-local-features-and-changes-nothing` | `node-init/ready` (manifest without `tools`), no key; a second step with `--json` | HH-R51, R52, R53, R54, R55 (unknown), R56 (no key) |
| `node-check-shows-models-and-brokers-to-an-admin` | new `node-check/reader-only` (manifest `tools` with `vamDoc` set, `vamDocRender` and `pdfium` empty; `etc/vam/vamd.env` with `VAMD_SUSPEND=1`), `given: [org-admin, schedule-broker]`, `as: org-admin` | HH-R54 (suspend), R55, R57, R58, R59 |
| `node-check-tells-a-member-it-cannot-see-the-brokers` | `node-init/ready`, `given: [org-member]`, `as: org-member` | HH-R57, R58 |
| `node-check-says-when-vamd-is-not-answering` | `node-init/ready`, no world identity; the step passes its own `--host https://127.0.0.1:9 --token unused`, so the shared node is never asked | HH-R53, R56 |

All are `needs: process`, `unchanged: true`, `exitCode: 1` (the fixture kernel makes `folder
sandbox` unknown). The admin scenario asserts only on the brokers it gives (`schedule` working,
`web` off), since other scenarios may register brokers on the shared node. No existing scenario's
`then` changes.

## Later, tracked

- A real broker probe (an HSP call, not a socket connect). Needs no route, but it is a new client of
  the broker protocol; medium, left out.
- Whether a model's provider key is set and works (needs a route field).
- The same rows on GET /v1/node for the app (design answer 3).
- Rows for curated images and their manifests.
- Reading the Landlock level from the kernel itself rather than from the pin.

## Questions for the owner (answered: Roshan approved all four recommendations, 2026-12-15)

1. **Read GET /v1/models as well as the three routes the design names?** The design's three routes
   cannot tell whether a model is enabled, reads images, supports tools or makes embeddings, so
   the advisor, helper, vision, embedding and main rows would be guesses. It is an existing route
   with the same `node:read` scope, used as is. Recommended: yes.
2. **Does a needed row that is `not checked` or `unknown` fail the exit?** The design said exit 1
   only when a needed feature is `off`, and listed only `working` and `off`. Its own failure paths
   add "not checked" and "unknown", so the spec has four states. Recommended: yes, exit 1 for any
   needed row that is not `working`. A gate should pass only on proof; the last line says which
   rows, and the fixes are cheap (a key, start vamd, rebuild the base).
3. **Which rows are needed?** The design named the document reader and the main model. The spec
   adds `kvm`, `guest kernel` and `folder sandbox`, because no run starts without the first two,
   and since GK2 a VM guest without Landlock refuses every shell command. Recommended: yes.
4. **Tool "version" in the manifest.** Recommended: the file's `sha256:` for all three
   (`vam-doc`, `vam-doc-render`, `libpdfium.so`). Neither binary prints a version, and a hash is
   right whether PDFium came from the kit or was fetched.

## Spec changes to earlier phases

None. HH-R50 adds a manifest field; no earlier requirement's text changes.

## Changes to the approved design (approved by Roshan, 2026-12-15, questions 1 to 3)

| Design text | Spec | Why |
|---|---|---|
| Routes read: three (section 2) | Also GET /v1/models, used as is | The three can't say what a model can do |
| States `working`, `off` (section 4) | Adds `not checked`, `unknown` | The design's own failure paths need them |
| Exit 1 only when a needed feature is off (section 2, answer 2) | Exit 1 when a needed row is not `working` | A gate passes only on proof |
| Needed: reader, main model (section 2) | Also `kvm`, `guest kernel`, `folder sandbox` | No default run works without them |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | HH-R50, HH-R51 | B | coordinator 2026-12-24 20:06Z | #544 | The base manifest's `tools` gains `vamAsk`, and `vam node check` gains one optional row (UA-R99). From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-29 | HH-R50, HH-R51 | B | coordinator 2026-12-29 11:16Z | | `tools` gains `vamApp`, and `vam node check` one optional row (FA-R18). From FA1, `full-apps/1-the-core.md`. |
