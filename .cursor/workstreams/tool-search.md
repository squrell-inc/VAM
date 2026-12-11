# Workstream: Tool search

```yaml
status: shipped
slug: tool-search
current_phase: shipped
branch: feat/tool-search
design_docs:
  - design/tool-search.md          # approved 2026-12-10
specs:
  - spec/features/tool-search/1-find-on-demand.md   # TS1, verified 2026-12-10 (TS-R1 to TS-R13)
  - spec/features/tool-search/2-keep-the-cache-on-claude.md   # TS2, approved 2026-12-10 (TS-R14 to TS-R21)
```

## Goal

Rarely used tools are found on demand: with `tools.deferred` on, MCP connection tools are held
back and loaded with `find_tools` (TS1); on Claude the cache holds through loads (TS2). Done means
the phases are released to `main` and nodes run the rebuilt guest image.

## Out of scope

- Holding back host tools, built-ins or skill tools; `tools.rank`, `tools.mask`; embeddings.
- Turning `tools.deferred` on in a profile (needs a benchmark row).
- Routes, tables, events, receipt fields, Squrell-App changes.

## Locked decisions

Do not re-litigate without editing this list.

1. `tools.deferred` is off in every profile until a benchmark row (harness decision 3).
2. Holding back is presentation only; Cedar gates every call (harness decision 6).
3. Found tools are appended after the offered ones; system messages never change (HB-R21).
4. TS1 has no proto change. TS2's two guest-host proto fields (`ToolSpec.deferred` 16,
   `ChatMessage.tool_references` 6) approved by Roshan 2026-12-10 18:07Z.

## Phases

### Phase list (design §8)

- TS1 Find on demand (M): this file.
- TS2 Keep the cache on Claude (S–M): after TS1 and Roshan's answer on the proto fields.

### Phase TS1 — Find on demand

**Spec:** `spec/features/tool-search/1-find-on-demand.md` (TS-R1 to TS-R13).
**Exit:** S1-S7 `active` and green on the process lane; spec unit tests green; every TS-R `met`.

#### Code map (VAM `main` 0117f335)

- Switch: `crates/vam-spec/src/harness.rs` `Tools` struct `:150`, `rule_for` `:374-412`
  (`tools.deferred` falls to `NotBuilt`), not-built test `:892-918`, profiles `:440+`, module
  table `:24-40`.
- Built-in name: `crates/vam-spec/src/validation.rs:3739` reserved names; digest test in
  `vam-runtime` primitives (`test_builtin_digest_constant`); `crates/vam-security/src/advertise.rs`
  fallback policy `:17-36` and `BUILTIN_TOOL_NAMES` `:73-84`.
- Catalog gate: `crates/vam-orchestrator/src/session.rs` `builtin_tool_catalog` `:1057` (side
  effect arm `:1066`), `gate_image_tools` `:1117` pattern; resolved harness is on the run spec
  (`run_context.rs` `resolve_harness`).
- Guest: `crates/vam-runtime/src/agent.rs` tool list at run start `:125-170`,
  `rebuild_tools_list`, `append_new_tools` `:3422`, `load_skill` branch `:1195`, replay
  (`replayed_output` `:1136`); `instruction.rs` `format_tools_inventory` `:73`, `is_mcp_host_tool`
  `:96`; `primitives.rs` `builtin_tool_specs` `:941` (schema, side effect).
- Docs: `docs/src/content/docs/runtime/tools.md`, `runtime/agent.md`; `design/harness.md` L2 row.

#### Scenario delta

| # | Scenario | Change | Layer | Proves | Why |
|---|---|---|---|---|---|
| S1 | `an-agent-finds-a-held-back-connection-tool` | new | process | TS-R1, R2, R3, R4, R5, R7 | Switch on, 12-tool mock MCP connection: first request offers `find_tools` and not the 12 (mock `offersTool`), system holds the connection line; `find_tools {query}` result lists the match and "Now available. Call them directly."; next request offers it; the call succeeds. Fails today: switch refused (not built). |
| S2 | `with-tool-search-off-every-connection-tool-is-offered` | new | process | TS-R2, R3 | Same agent, switch off: all 12 offered, `find_tools` not offered. Passes today (guard). |
| S3 | `a-small-connection-is-not-held-back` | new | process | TS-R3 | Switch on, 5-tool Linear mock: all offered, no `find_tools`. Fails today: switch refused. |
| S4 | `an-agent-loads-held-back-tools-by-name` | new | process | TS-R6 | `select:a,b,nope`: two loaded, `nope` reported not found. |
| S5 | `a-search-that-finds-nothing-names-the-connections` | new | process | TS-R7, R8 | No-match answer names the connection and count; empty query gives `invalid_arguments`. |
| S6 | `an-agent-calls-a-held-back-tool-without-searching` | new | process | TS-R9 | Mock calls a held-back tool (`unoffered: true`): it runs; next request offers it. |
| S7 | `tool-search-never-finds-a-denied-tool` | new | process | TS-R10 | Agent denies one of the 12; `select:` of it reports not found and a direct call is denied. |

Test scaffolding: a new runner-hosted mock MCP server piece with 12 tools (read-only, distinct
names and descriptions), following `mock-linear-server`. Unit tests named by the spec: R1, R4,
R5, R8, R11, R12.

#### Waves

| Wave | Items | Turns green | Requirements | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| W0 | 12-tool mock MCP server piece; S1-S7 as `pending` with `expectFail { step, class: product }` (S2 `active`) | none (red for the right reason) | all, as tests | Sonnet 5.5 medium | 45 min | spec | `CI: scenarios=<S1..S7 ids>` | [x] | #424 |
| W1 | TS1.1 switch free + profiles off (R1); TS1.2 built-in name, policy, catalog gate (R2); TS1.3 guest hold-back, prompt lines, `find_tools` BM25 + `select:`, answers, errors, direct calls, resume replay, clearing (R3-R12); TS1.4 docs (R13). Flip S1-S7 `active`, TS-R `met` | S1-S7 | TS-R1 to R13 | Sonnet 5.5 high | 2 h | W0 | W0 line plus `tests=workspace` (vam-spec, vam-security change) | [x] | #427 |

Reviewer: Sonnet 5.5 high (TS-R10 is a security requirement). Cost: two PRs into the lane, fast
tier plus seven process scenarios; W1 runs the workspace tests once.

#### Open questions (defaults taken)

1. Connection name in the prompt line: the preloaded skill's name (the connection's skill dir).
   Default: yes.
2. BM25 tokenisation: lowercase, split on non-alphanumerics and `_`, k1 1.2, b 0.75. Default: yes.
3. Deferrable count is taken after the advertised filter, across all connections together (10+
   in total, not per connection). Default: yes.

### Phase TS2 — Keep the cache on Claude

**Spec:** `spec/features/tool-search/2-keep-the-cache-on-claude.md` (TS-R14 to TS-R21).
**Exit:** every TS-R14..R21 `met` by its unit tests; the seven TS1 scenarios stay green unchanged.

No new scenarios: request bodies are not visible to a scenario, so TS2 is proven by unit tests on
recorded bodies, and the TS1 scenarios (mock provider, `offersTool` before and after a load) guard
TS-R18. One wave:

| Wave | Items | Requirements | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|
| W2 | Proto fields; guest fixed list + references + compaction undefer; broker filter + reference check + recorder/WireMessage/digest; Anthropic rendering + fallback store; shared TS1 renderer for OpenAI-compatible, OpenRouter, mock; docs. Flip TS-R14..R21 `met` | TS-R14 to R21 | Sonnet 5.5 high | 2.5 h | TS1 | `CI: scenarios=<7 TS1 ids> tests=workspace` (proto change) | [x] | #431 |

Paid check after release (Roshan's Mac): one Haiku 5.5 run with a 12-tool connection and
`tools.deferred: true`; the receipt shows cache reads on the request after `find_tools`.

## Progress log

| Date | Wave | PR | Scenarios green/red | Fix cycles | Wall |
|---|---|---|---|---|---|
| 2026-12-10 | W0 | #424 | 1/6 (S2 green, others red for the right reason) | 0 | about 30 min |
| 2026-12-10 | W1 | #427 | 7/0 (S1-S7 green on the process lane) | 0 | about 1 h 10 min (disk filled once, cleared ts-w0 target) |
| 2026-12-10 | W2 | #431 | 7/0 (the seven TS1 scenarios green, unchanged, on the process lane) | 0 | about 2 h |

TS1 verified 2026-12-10: every TS-R met; S1-S7 active and green; spec `status: verified`.

### Follow-ups (TS1)

- `find_tools` answers print the first line of an MCP tool's description without its vendor-text
  fence (`tool_search.rs` `description_body`). The full fenced text still arrives in the tool
  definition. Consider printing the fenced line, or only the name, for vendor descriptions.
- vamd gates `find_tools` once per session from the latest run's harness; a later run on the same
  session with the switch off still holds tools back (same pattern as `gate_image_tools`).
- Admin permission views list `find_tools` even when the switch is off (cosmetic).

### Team checklist (deploy, with the lane release)

- Roll out the new vamd and rebuild the guest image (vam-runtime changed).
- Nothing turns on by itself: `tools.deferred` is off in every profile until a benchmark row.

TS2 verified 2026-12-10: TS-R14..R21 met; spec `status: verified`.

### Follow-ups (TS2)

- A tool message with `tool_references` never carries `is_error` (a direct call to a held-back
  tool with invalid arguments); the error text reaches the model as plain text. Anthropic does not
  document `is_error` with `tool_reference` content.
- Fixed after release (CodeRabbit on #438, one PR): references to tools a run no longer holds
  back are dropped at run start (a removed connection no longer blocks the thread); an approved
  `find_tools` under an ask rule runs and loads; a resume loads only searches with a result;
  results carry their references before a suspend and after an approval or denial; references
  are in name order; a refused result with references keeps `is_error`; e2e outcomes reads name a
  receipt that never came.
- Still open: a crash resume after compaction removed a load's call and result offers that tool
  deferred again (the model searches or calls it again). A real fix keeps the loaded names in the
  host's crash state: a thread-context field, so it goes to the owner first.
- Token estimates in the guest use the offered view, not the request's full deferred list (minor).
- Paid check (Roshan's Mac, after release): one Haiku 5.5 run with a 12-tool connection and
  `inputs.harness: {tools: {deferred: true}}`; the receipt shows cache reads on the request after
  `find_tools`.
