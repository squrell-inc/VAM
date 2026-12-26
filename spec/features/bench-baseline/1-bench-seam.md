---
feature: bench-baseline
code: BB (BB1 uses BB-R1 to BB-R16; BB2 starts at BB-R20)
lane: feat/bench-baseline
phase: BB1
title: Bench seam (test-only `bench-bridge` build feature)
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (thread "Spec the benchmark bench seam (BB1)", 2026-12-18 18:31Z: "OK", questions 1 to 3 as recommended)
approved_at: 2026-12-18
design: design/bench-baseline-part-1.md (sections 3 issues 1 and 3, 6 "New test-only build feature", 7 "Normal nodes", 12, 13 row BB1, 15 answer 1)
scope: https://claude.ai/artifact/L8wUxiWnahfjrBRXA5ajd1 (Part 1)
design_page: https://claude.ai/artifact/WGG6AN7QJqNVmS3j2dJBDQ
tracker: this file
depends_on: lane cut from main 06309a1 (v0.1.0-rc.9 prepared)
new_routes: []
changed_routes: []
new_protocol: []
new_build_options:
  - "vam-orchestrator/bench-bridge cargo feature and the VAMD_BENCH_MCP_URL setting, test-only (approved by Roshan by name, decision card 2026-12-18 18:12Z; design approved 18:16Z)"
locked_decisions_relied_on:
  - The process lane runs guests as host processes with no isolation and serves the mock model only (`process_mode.rs` mock-only rule); BB1 does not change that.
  - A normal vamd reaches a remote MCP server only over https, pinned to the connection's one exact host (`mcp_client.rs` `connect`, `reject_lax_allowlist`, `PinnedUrl`).
  - Test seams never ship. `scripts/e2e/check-manifests.sh` and `scripts/e2e/check-release-gate.sh` (manifests, `check-vamd-build.sh`, default dependency tree) guard every test-only feature, and a release needs them green.
  - A vamd built without a test seam refuses to start when that seam's setting is set (the `VAMD_PROCESS_*` rule in `bin/vamd.rs` `reject_process_env`).
  - The connection refresh route takes `approveDrift` and accepts a changed tool list only with it (`mcp_registry.rs`); used as is.
  - VAM commits carry no AI attribution (AGENTS.md), only Roshan's Signed-off-by.
---

# BB1: Bench seam

## Intent

The baseline bench must run real models in microVMs (the process lane is mock-only) and reach a
small MCP server on the runner's loopback, which a normal vamd never may. BB1 adds a test-only
build feature, off in every release build, that maps exactly one fake URL,
`https://bench-bridge.invalid/mcp`, to a loopback address set in `VAMD_BENCH_MCP_URL`, and the
checks that keep it out of releases. It also brings the HH10 `bench.yml` fixes into the lane.

## Out of scope

- The Python bench bridge, the BFCL slice, the runner's public-slice driver, failure classes and
  result fields: BB2.
- `bench.yml` inputs `slices` and `cases`, the Python install step, building the bench vamd in
  `bench.yml`, the card and findings files: BB3.
- Any change to the process lane, to how a normal vamd treats MCP URLs, to OAuth or connector
  discovery fetches, to the egress gate, prompts, tools or profiles.
- Mapping more than one URL, any https or non-loopback target, or a wildcard.
- Any new route, proto field, table or event.
- The HH10 and HH11 draft spec files on branch `claude/project-thread-tdmb8a` (commit `4001aac`,
  `spec/features/harness-hardening/10-paid-switch-grid.md` and `11-standard-default.md`): they stay there.
- A vamd with both `process-guest` and `bench-bridge`: refused at compile time (BB-R6).

## Requirements

### Build feature

**BB-R1** WHEN any Cargo manifest in the workspace is checked THE SYSTEM SHALL allow
`bench-bridge` only as a feature definition under `[features]` in
`crates/vam-orchestrator/Cargo.toml`, never in a `default` list and never enabled by another
crate's dependency or feature list, and `scripts/e2e/check-manifests.sh` SHALL fail with
`file:line` on anything else.
Proves: (script test: new `scripts/e2e/test-check-manifests.sh`, run in the `checks` job
next to `check-manifests.sh`; fixture manifests show that `default = ["bench-bridge"]` and a
dependency with `features = ["bench-bridge"]` both fail, and the real tree passes)
Status: met

**BB-R2** WHEN the release gate checks the default workspace dependency tree THE SYSTEM SHALL fail
if any crate enables `bench-bridge` (`check-release-gate.sh` `tree_check` names it beside
`process-guest`, `uds-transport` and `upgrade-seam`), and `check-vamd-build.sh` SHALL fail if
`cargo tree -p vam-orchestrator -e normal,features` for the default build shows `bench-bridge`.
Proves: (script check: run by the release gate on PRs into main; the wave PR runs
`check-vamd-build.sh` once and pastes its summary)
Status: met

### Startup

**BB-R3** WHEN a vamd built without `bench-bridge` starts with `VAMD_BENCH_MCP_URL` set to any
value, including an empty one, THE SYSTEM SHALL exit 1 right after the flag check and before
`--preflight`, `--init`, its database or its listener, printing exactly one line
`vamd: VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled into this vamd (a test-only build option)`;
`--version` stays as it is (it opens nothing).
Proves: (integration test: `crates/vam-orchestrator/tests/bench_bridge_bin.rs`
`a_default_vamd_refuses_the_bench_setting`, also with `--preflight`, the pattern of `process_mode_bin.rs`)
Status: met

**BB-R4** WHEN a vamd built with `bench-bridge` starts with `VAMD_BENCH_MCP_URL` set THE SYSTEM SHALL
accept it only as an `http` URL whose host is `127.0.0.1` or `[::1]`, with an explicit port from
1 to 65535, a path, and no user info, query or fragment; for any other value (including empty,
`https`, `localhost`, another address or a missing port) it SHALL exit 1 at the same point as BB-R3,
printing `vamd: VAMD_BENCH_MCP_URL must be a loopback http URL such as http://127.0.0.1:PORT/mcp`.
Proves: (unit test: `bench_bridge.rs` `only_a_loopback_http_url_is_accepted`, one case per
refused form; integration test: `bench_bridge_bin.rs` `a_bench_vamd_refuses_a_non_loopback_url`)
Status: met

**BB-R5** WHEN a vamd built with `bench-bridge` accepts `VAMD_BENCH_MCP_URL` THE SYSTEM SHALL log one
warning at startup, `BENCH BRIDGE MODE: https://bench-bridge.invalid/mcp is served by <value>; test node only`;
WHEN the setting is not set it SHALL log nothing about the bench bridge (and map nothing, BB-R8).
Proves: (integration test: `bench_bridge_bin.rs` `a_bench_vamd_says_it_is_a_bench_node`)
Status: met

### Mapping

**BB-R6** WHEN a vamd with an accepted `VAMD_BENCH_MCP_URL` opens an MCP client for a URL that equals
`https://bench-bridge.invalid/mcp` exactly (string compare; connect, the refresh's tools list and
every tool call all go through `McpClient::connect`) THE SYSTEM SHALL send the request to the
loopback URL instead, with the connection's own headers and no DNS lookup or pin for
`bench-bridge.invalid`; a build with both `bench-bridge` and `process-guest` SHALL fail to compile
(`compile_error!`), so the two seams never meet.
Proves: (unit test: `mcp_client.rs` `the_bench_url_reaches_the_loopback_bridge`, a loopback
MCP mock answers `initialize` and `tools/list` and records one `tools/call`; the compile guard is
seen by both clippy feature steps staying separate, BB-R12)
Status: met

**BB-R7** WHEN the bench mapping is on and a URL is not exactly `https://bench-bridge.invalid/mcp`
THE SYSTEM SHALL apply the normal rules unchanged: `http://bench-bridge.invalid/mcp` fails with
`remote MCP url must use https`; another path, a port, a trailing slash or a query on
`bench-bridge.invalid` fails at the pin as an unresolvable host; any other host behaves as today.
Proves: (unit test: `mcp_client.rs` `only_the_exact_bench_url_is_mapped`, one case per form
with its expected error)
Status: met

**BB-R8** WHEN a vamd built with `bench-bridge` runs without `VAMD_BENCH_MCP_URL` THE SYSTEM SHALL map
no URL, so `https://bench-bridge.invalid/mcp` fails at the pin like on a normal vamd.
Proves: (unit test: `mcp_client.rs` `no_setting_no_mapping`)
Status: met

**BB-R9** WHEN the bench mapping is on THE SYSTEM SHALL use it only in `McpClient::connect`, never for
OAuth discovery, token exchange or refresh, marketplace fetches, the guest egress gate or web
fetches (the bench connection has no auth).
Proves: (script check: `check-vamd-build.sh` fails unless `bench_bridge::map` has exactly one
caller, in `mcp_client.rs`; unit test `connector_discovery.rs` `discovery_on_the_bench_host_still_pins`
with the feature on and the setting set)
Status: met

**BB-R10** WHEN a vamd with an accepted `VAMD_BENCH_MCP_URL` receives POST `/v1/mcp/connections` for
`https://bench-bridge.invalid/mcp` with no auth, and later POST `/v1/mcp/connections/{id}/refresh`
with `approveDrift: true` after the loopback server changed its tool list THE SYSTEM SHALL store the
connection (its allowlist the one host `bench-bridge.invalid`, as today) with the loopback server's
tools and then with the new list, through the existing routes with no change to their shapes.
Proves: (in-process API test: `crates/vam-orchestrator/tests/bench_bridge_api.rs`
`a_bench_connection_lists_and_refreshes_loopback_tools`, whole file behind
`#![cfg(feature = "bench-bridge")]`; the end-to-end microVM run is BB2's mock run)
Contract: POST /v1/mcp/connections, POST /v1/mcp/connections/{id}/refresh, used as is
Status: met

### Build check and CI

**BB-R11** WHEN `scripts/e2e/check-vamd-build.sh` runs THE SYSTEM SHALL build the default vamd, then the
`bench-bridge` vamd, then the `process-guest` vamd (so the script still leaves the process build in
place), inspecting each right after its build, and SHALL fail if the default vamd contains
`bench-bridge.invalid` or `BENCH BRIDGE MODE` or lacks the BB-R3 refusal text, or if the bench vamd
lacks either string; the release gate runs it as today.
Proves: (script check: the wave PR runs it once and pastes the summary; the release gate
runs it on PRs into main)
Status: met

**BB-R12** WHEN `rust.yml` runs its clippy job THE SYSTEM SHALL run a third step,
`clippy (bench-bridge)`, with `--features vam-orchestrator/bench-bridge` and `-D warnings`; and WHEN the
test job's scope includes `vam-orchestrator` it SHALL run, as a step of its own (so features are not
unified), `cargo test -p vam-orchestrator --features bench-bridge --lib bench_bridge --test bench_bridge_bin --test bench_bridge_api`
plus the BB-R6 to BB-R9 unit tests by name.
Proves: (CI: the new steps are green on the wave PR)
Status: met

### Building the bench node

**BB-R13** WHEN `scripts/e2e/run.sh --firecracker --bench-bridge` runs THE SYSTEM SHALL remove
`--bench-bridge` from the arguments passed to `vam-e2e` (it is not `vam-e2e`'s `--bench`), build vamd
with `--features vam-orchestrator/bench-bridge` and no `process-guest`, copy it with `vam` and
`hsp-echo-broker` to `$CARGO_TARGET_DIR/e2e-bin-bench/`, and use that vamd for the run;
`VAM_E2E_BUILD_ONLY=1` stops after the build and names the path; with `VAM_E2E_SKIP_BUILD=1` it needs
`VAM_E2E_VAMD` as today; `e2e-bin-vm/vamd` stays the default build.
Proves: (script: the wave PR shows `VAM_E2E_BUILD_ONLY=1 scripts/e2e/run.sh --firecracker --bench-bridge`
output and `strings` on both binaries; BB2's mock run uses it in CI)
Status: met

**BB-R14** WHEN `scripts/e2e/run.sh` gets `--bench-bridge` without `--firecracker` THE SYSTEM SHALL exit 2
before any build, with `run.sh: --bench-bridge needs --firecracker (the bench runs real models in microVMs)`;
WHEN `--bench-bridge` is absent it SHALL build and run exactly as before.
Proves: (script: the wave PR shows the exit 2 line; every existing microVM scenario run in
CI is the "absent" case)
Status: met

### HH10 bench fixes

**BB-R15** WHEN BB1 lands in the lane THE SYSTEM SHALL carry these eight commits of branch
`claude/project-thread-tdmb8a`, in order and unchanged: `356a8f1` (bench.yml `grid` input, rows between
`BENCH-RESULTS-JSON-BEGIN`/`-END`), `9d6af55` (standard base, cache key), `8a18a9a` (repeat-trap task on
the `failing-sync-broker` world, document reader in the bench image, failed-trial diagnostics),
`ecacbda` (a failed sync writes no ledger line), `58ee047`, `2ca9d60`, `94cff13` (diagnostics), `c746ccb`
(280-minute run budget, a mock-pinned setup chat never reaches the gateway, a real-model file check
reads past one trailing newline); and SHALL not carry `4001aac` (draft specs).
Proves: bench-agent-stops-a-repeating-failure (the carried scenario, microVM lane); unit test
carried from HH10: `engine.rs` `a_step_pinned_to_the_mock_drops_the_bench_provider`; CI: a free
`bench.yml` dispatch with `mock=true` on the lane branch is green and its log shows the rows between
the markers)
Status: met

**BB-R16** WHEN BB1 is done THE SYSTEM SHALL leave a release vamd, a normal node's MCP rules, the process
lane, prompts, tools and profiles unchanged.
Proves: (BB-R2 and BB-R11 checks; the existing default and process-lane scenario runs stay
green on the wave PR)
Status: met

## Notes for the build

- New module `crates/vam-orchestrator/src/bench_bridge.rs`, whole file behind
  `#[cfg(feature = "bench-bridge")]`: parse and hold the setting (`OnceLock`), `map(url) -> Option<Url>`.
  Call it in `McpClient::connect` next to the process-guest seam, same `cfg` pattern.
- In `bin/vamd.rs`: `#[cfg(not(feature = "bench-bridge"))] fn reject_bench_env()` called right after
  `one_shot_flag_error`, before `run_preflight`; with the feature, parse and install there.
- The build-check marker is the mapped URL `bench-bridge.invalid` and the banner, not
  `VAMD_BENCH_MCP_URL`: the default build must hold that name in its refusal (BB-R3). See Spec changes.
- `check-manifests.sh`: add `bench-bridge` the way `upgrade-seam` is handled (definition only, in one file).
- Cherry-pick the eight HH10 commits in order first (W1), then the seam. Commits: Roshan's
  Signed-off-by only, no AI trailers (AGENTS.md).
- Size S: W0 tests first (unit, bin and API tests failing for the right reason), W1 HH10 carry,
  W2 seam, scripts and CI. One wave PR is fine.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-18 | BB-R11 | A | Roshan, with this spec (2026-12-18) | — | Design §6 names `VAMD_BENCH_MCP_URL` as the build-check marker; the default vamd must contain that name in its refusal, so the marker is `bench-bridge.invalid` and the banner. Same intent. |
| 2026-12-18 | BB-R15 | A | Roshan, with this spec (2026-12-18) | — | Design §3 issue 3 says "the HH10 `bench.yml` fixes"; those commits also touch `engine.rs`, the test broker, one scenario and two world files. All test-only; carried unchanged. |
| 2026-12-18 | BB-R10 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB1 wave PR | The connect route is `PUT /v1/mcp/connections` (the spec said POST); the test uses the route as it is. |
| 2026-12-18 | BB-R12 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB1 wave PR | The spec's one `cargo test` line filters the integration tests away (`bench_bridge` matches no test name in them), so CI runs two lines: `--lib -- bench_bridge connector_discovery::tests::discovery_on_the_bench_host_still_pins`, then `--test bench_bridge_bin --test bench_bridge_api`. Same tests. |
| 2026-12-18 | BB-R15 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB1 wave PR | The eight commits are carried unchanged; one extra commit only runs rustfmt over two of their files, which the `checks` job needs. |
| 2026-12-18 | BB-R6 | A | Roshan, with this spec (2026-12-18) | — | Not in the design: a compile guard so `bench-bridge` and `process-guest` are never built together. Narrows, adds no behaviour on any node. |
