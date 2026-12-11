---
feature: Tool search
code: TS
lane: tool-search (branch feat/tool-search)
phase: TS1
status: shipped
shipped_at: 2026-12-10
verified_at: 2026-12-10 (W0 #424, W1 #427; S1-S7 green; phase review by Sonnet high: all 13 met)
approved_by: coordinator for Roshan (owner), 2026-12-10 15:48Z, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/tool-search.md (§2, §4, §5, §6, §8 TS1, §9 answers 1 to 4)
tracker: .cursor/workstreams/tool-search.md
new_routes: []
locked_decisions_relied_on:
  - Harness decision 1 (every lever is a named switch with a default, recorded on the run and the receipt)
  - Harness decision 3 (a lever is on by default only with a benchmark row): `tools.deferred` stays off in every profile
  - Harness decision 6 (the harness never loosens security): holding back is presentation; Cedar gates every call
  - Harness basics HB-R21 (tools added mid-run go after the offered ones; the system messages are never rewritten)
---

# TS1: Find on demand

Notes:
- MCP connection tools reach the guest as preloaded skills (`mcp_registry.rs`, manifest
  `"preloaded": true`) whose tools carry a `host_exec` adapter id starting `mcp:`. That prefix is
  what `instruction.rs` `is_mcp_host_tool` already reads. "Deferrable" below means exactly those
  tools, after the advertised-tools filter.
- `load_skill` already appends new tools with `append_new_tools` (`agent.rs`, HB-R21). TS1 reuses it.
- `find_tools` side-effect class is read (1), like `view_page`, so an agent on
  `tools.default: bySideEffect` (the publish default) is allowed it with no rule. An agent on
  `tools.default: deny` needs a `builtin:find_tools` allow rule; without one nothing is held back.
- No mock MCP server in `e2e/world` has 10 tools today (Linear has 5). The W0 scenarios need a new
  mock MCP server piece with at least 12 tools; that is test scaffolding, not product scope.

## Intent

When a run's `tools.deferred` switch is on, the guest holds back the tools of MCP connections
(when there are 10 or more) and offers a read-only `find_tools` built-in instead. The model
searches, and the matching tools are added at the end of its tool list. Nothing changes for runs
with the switch off.

## Out of scope

- Claude's `defer_loading` and `tool_reference` (TS2), and any proto change.
- Holding back host tools, built-ins, playbook tools or skill tools loaded with `load_skill`.
- `tools.rank`, `tools.mask`, embedding search, token-size thresholds (design §8 Later).
- Turning the switch on in any profile (needs a benchmark row).
- Receipt or event changes beyond the switch line the receipt already prints.

## Allowed routes

None. One new built-in tool name (`find_tools`, approved in the scope). No new event kind, table
or proto field.

## Requirements

### Switch

**TS-R1.** WHEN a run's `inputs.harness` sets `tools.deferred` to `true` or `false`, THE SYSTEM
SHALL accept it as a free switch (today it is "not built" and `true` is refused, `harness.rs`
`rule_for`) and record it on the run like the other switches; every built-in profile (`base`,
`open-strong`, `open-small`) SHALL keep `tools.deferred: false` and its profile digest unchanged.
Scenario: `an-agent-finds-a-held-back-connection-tool` (new); unit tests `tools_deferred_is_a_free_switch`, `profiles_keep_tools_deferred_off` (new)
Status: met

### Offering find_tools

**TS-R2.** WHEN vamd builds a session's tool catalog, THE SYSTEM SHALL include the built-in
`find_tools` (side-effect class read in `builtin_tool_catalog`, in the reserved built-in names,
the built-in fallback policy and `BUILTIN_TOOL_NAMES`) only if the run's resolved `tools.deferred` is `true`; otherwise it SHALL leave it out, so
the guest does not offer it and the PEP denies a call to it.
Scenario: `an-agent-finds-a-held-back-connection-tool`, `with-tool-search-off-every-connection-tool-is-offered` (new)
Status: met

**TS-R3.** WHEN a run starts or resumes with `find_tools` advertised and 10 or more deferrable
tools advertised, THE SYSTEM SHALL offer every advertised tool except the deferrable ones, plus
`find_tools`; WHEN fewer than 10 deferrable tools are advertised or `find_tools` is not advertised,
THE SYSTEM SHALL hold nothing back and SHALL NOT offer `find_tools`. This holds the same on every
provider (Anthropic and OpenAI-compatible); the guest decides, not the provider.
Scenario: `an-agent-finds-a-held-back-connection-tool`, `with-tool-search-off-every-connection-tool-is-offered`, `a-small-connection-is-not-held-back` (new)
Status: met

**TS-R4.** WHEN tools are held back, THE SYSTEM SHALL leave them out of the tools inventory in
the static system message and add one line per held-back connection naming the connection, its
held-back tool count and that `find_tools` finds them; this text SHALL be set at run start and
SHALL NOT change when tools are found or called.
Scenario: `an-agent-finds-a-held-back-connection-tool`; unit test `held_back_connections_are_one_line_each` (new)
Status: met

### Searching and loading

**TS-R5.** WHEN the model calls `find_tools` with `query` (1 to 500 characters) and an optional
`limit` (1 to 10, default 5), THE SYSTEM SHALL rank the held-back tools with BM25 over each
tool's name, description and argument names, return at most `limit`
tools with a score above zero (highest first, ties by name), and append the returned tools not
yet offered to the end of the tool list in name order, as HB-R21 does after a skill load.
Scenario: `an-agent-finds-a-held-back-connection-tool`; unit tests `find_tools_ranks_by_bm25`, `found_tools_append_after_offered_tools` (new)
Status: met

**TS-R6.** WHEN `query` starts with `select:`, THE SYSTEM SHALL treat the rest as a
comma-separated list of at most 10 exact tool names and load each named held-back tool without
ranking; a name that is not held back is listed in the answer as not found.
Scenario: `an-agent-loads-held-back-tools-by-name` (new)
Status: met

**TS-R7.** WHEN `find_tools` returns, THE SYSTEM SHALL answer with one line per returned tool
(`<name>: <first line of its description>`), marking a tool already offered as already available,
followed by the line `Now available. Call them directly.`; WHEN nothing matches, it SHALL
answer, as a normal result and not an error, with the query and the held-back connections with
the count of their tools still held back.
Scenario: `an-agent-finds-a-held-back-connection-tool`, `a-search-that-finds-nothing-names-the-connections` (new)
Status: met

**TS-R8.** WHEN `find_tools` gets an empty or over-long `query`, a `limit` outside 1 to 10, or an
unknown field, THE SYSTEM SHALL answer with the usual typed `invalid_arguments` error naming the
field and load nothing.
Scenario: `a-search-that-finds-nothing-names-the-connections`; unit test `find_tools_rejects_bad_arguments` (new)
Status: met

**TS-R9.** WHEN the model calls a held-back tool that is not yet offered, THE SYSTEM SHALL handle
the call exactly as for an offered tool (argument check, PEP and Cedar, execution or the typed
error) and then append that tool to the end of the tool list, also when the call was refused for
invalid arguments, so the model sees the tool's schema on its next turn.
Scenario: `an-agent-calls-a-held-back-tool-without-searching` (new)
Status: met

### Safety and lifecycle

**TS-R10.** WHEN `find_tools` searches or a held-back tool is called, THE SYSTEM SHALL consider
only tools that were advertised to the run (Cedar filtered) in the list taken at run start; a
connection revoked later is still denied by Cedar when called; a tool not advertised SHALL never be
returned, appended or executed by this path, and every call to a found tool SHALL go through the
PEP as before.
Scenario: `tool-search-never-finds-a-denied-tool` (new)
Status: met

**TS-R11.** WHEN a run resumes from a recorded history that contains `find_tools` results or
direct calls to held-back tools, THE SYSTEM SHALL re-apply those loads in their recorded order, so
the resumed tool list equals the one the model last saw.
Unproven in CI: resume order is a guest internal. Unit test `resume_reapplies_found_tools_in_order` (new)
Status: met

**TS-R12.** WHEN clearing or compaction removes a `find_tools` result from the messages, THE
SYSTEM SHALL keep the tools it loaded in the tool list.
Unproven in CI: guest internal. Unit test `found_tools_survive_clearing` (new)
Status: met

**TS-R13.** WHEN TS1 ships, THE SYSTEM's docs SHALL describe `find_tools` and the `tools.deferred`
switch (`docs/src/content/docs/runtime/tools.md`, `runtime/agent.md` harness switches) and the
`harness.md` L2 row SHALL show `tools.deferred` as built.
Unproven: documentation; checked in the spec review.
Status: met

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
