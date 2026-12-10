---
feature: Tool search
code: TS
lane: tool-search (branch feat/tool-search)
phase: TS2
status: shipped
shipped_at: 2026-12-10
verified_at: 2026-12-10 (W2 #431; TS1 scenarios green; review by Sonnet high: all 8 met)
approved_by: coordinator for Roshan (owner), 2026-12-10 18:10Z, under Roshan's harness-lane delegation; proto fields approved by Roshan 18:07Z
design: design/tool-search.md (§2 "Cache", §3 TS2 fields, §6 TS2 rows, §8 TS2, §9 answer 5)
tracker: .cursor/workstreams/tool-search.md
new_routes: []
proto_changes:
  - "ToolSpec.deferred (bool, field 16), skills.proto — approved by Roshan 2026-12-10 18:07Z (decision card)"
  - "ChatMessage.tool_references (repeated string, field 6), inference.proto — same approval"
locked_decisions_relied_on:
  - Harness decision 6 (presentation only; Cedar gates every call)
  - Harness decision 7 (model-specific handling in the provider and catalog, never in the loop)
  - Harness basics HB-R17 (cache marks: never more than 4; static mark on the last tool when there is no system block)
  - TS1 TS-R3 to R12 (what is held back, found and appended), unchanged
---

# TS2: Keep the cache on Claude

Notes:
- Anthropic custom tool search (stable API, checked 2026-12-10): every deferred tool is sent in
  `tools` with `defer_loading: true` and stays out of the prompt; a client tool's `tool_result`
  whose content is `tool_reference` blocks makes the API expand those tools inline in the
  conversation, so the cached prefix (tools, system) is untouched. A deferred tool cannot carry
  `cache_control` (400). At least one tool must be non-deferred (`find_tools` always is).
- The docs do not say whether a `tool_result` may mix text and `tool_reference` blocks, so TS2
  sends references alone in the `tool_result` and the answer text as a text block right after it in
  the same user turn.
- Today the guest's tool list changes after each load (TS1 append), which changes the request's
  `tools` and re-bills the prefix. After TS2 the guest's list is fixed for the run; each provider
  decides how to render it.
- Thread recording keeps `ChatMessage.images` today (`thread_recorder.rs:249-272`); references
  ride the same way so resume and replay keep them.

## Intent

On Claude, loading a held-back tool no longer changes the request's tool list, so the prompt
cache holds through every `find_tools` load. The guest marks held-back tools as deferred and
says which tools each result loaded; the Anthropic provider sends `defer_loading` and
`tool_reference`; every other provider renders the same request the TS1 way.

## Out of scope

- Anthropic's server-side tool search tool (`tool_search_tool_*`): VAM keeps its own guest search.
- Gateway or OpenAI-compatible models: TS1 rendering only.
- Changing what is held back, the threshold, or the `find_tools` answer text (TS1).
- Turning `tools.deferred` on in a profile.

## Allowed routes

None. Two proto fields (above, approved). No event kind, table or receipt field.

## Requirements

### Wire fields

**TS-R14.** WHEN the guest and host exchange an inference request, THE SYSTEM SHALL carry
`ToolSpec.deferred` (bool, field 16) and `ChatMessage.tool_references` (repeated string, field 6);
unset values SHALL mean today's behaviour, so a request from an older guest renders exactly as
before.
Unproven in CI: proto shape; unit test `old_requests_render_unchanged` (new) on recorded bodies.
Status: met

### Guest

**TS-R15.** WHEN tools are held back (TS-R3), THE SYSTEM SHALL send every held-back tool in the
request's `tools` with `deferred: true`, after the offered tools in name order, from the run's
first request; a `find_tools` result or a direct call to a held-back tool (TS-R9) SHALL carry, in
`tool_references`, the names of the tools it loaded; and the request's `tools` SHALL then stay the
same for the rest of the run, except that a loaded tool none of whose references remain in the
request's messages (removed by compaction) SHALL be sent with `deferred: false`. The guest
detects this when it builds each request; compaction and clearing keep `tool_references` on every
message they retain. Undeferring after compaction is the one allowed change of `tools` in a run (a
compaction already starts a new cache). Playbook-start rebuilds and resume keep the same fixed list.
Scenario: `an-agent-finds-a-held-back-connection-tool` (unchanged `then`, must stay green); unit tests `held_back_tools_are_sent_deferred`, `tool_list_is_stable_across_loads`, `compacted_references_undefer_their_tools` (new)
Status: met

### Host

**TS-R16.** WHEN vamd receives an inference request, THE SYSTEM SHALL apply the advertised-tools
filter to `deferred` tools exactly as to the others; after that filter, in the same step as the
image check, it SHALL answer `InvalidArgument` naming `tool_references` if an entry names a tool
not left in the request's `tools`, or sits on a message whose role is not `tool`. The thread
recorder, the `WireMessage` form (`thread_context.rs`) and its digest SHALL carry
`tool_references` as they carry `images`, so resume and host-handed contexts keep them.
Unproven in CI: host validation; unit tests `unknown_tool_reference_is_refused`, `filtered_out_reference_is_refused`, `tool_references_round_trip_the_thread_log`, `resume_keeps_tool_references` (new)
Status: met

**TS-R17.** WHEN the Anthropic provider builds a body, THE SYSTEM SHALL send each `deferred` tool
with `defer_loading: true` and never with `cache_control` (the static mark goes on the last
non-deferred tool when there is no system block); and it SHALL render a tool message that has
`tool_references` as a `tool_result` whose content is one `tool_reference` block per name (each
name through `provider_wire_tool_name`, as tool definitions are); within one user turn every
`tool_result` block SHALL come first, then the text blocks of those messages, in message order.
Unproven in CI: provider wire; unit tests `anthropic_body_defers_held_back_tools`, `anthropic_tool_result_carries_tool_references`, `parallel_results_put_text_after_all_results`, `deferred_tools_never_carry_a_cache_mark` (new)
Status: met

**TS-R18.** WHEN any provider other than Anthropic (OpenAI-compatible, OpenRouter, the mock) builds
a request, THE SYSTEM SHALL, through one shared helper that every such provider and the mock
script matcher (`offersTool`, `toolDescribed`) use, offer the non-deferred tools plus each deferred tool that a message in
the request references, appended after them in order of first reference, and SHALL send no
reference on the wire; so the model sees the same tools it saw under TS1.
Scenario: all seven TS1 scenarios (unchanged, must stay green; they check `offersTool` before and after a load); unit tests `other_providers_render_the_ts1_list`, `mock_offers_only_rendered_tools` (new)
Status: met

**TS-R19.** WHEN the Anthropic endpoint answers 400 with error text naming `defer_loading` or
`tool_reference` (or `tool search` not supported), THE SYSTEM SHALL retry that request once rendered as in TS-R18 and render every
later request for that provider and model that way while vamd runs, kept in its own store keyed by provider and model, in the manner of the cache
downgrade (`cache.rs` `note_downgrade`); any other 400 does not trigger it.
Unproven in CI: provider retry; unit tests `rejected_defer_loading_falls_back_once`, `unrelated_400_keeps_deferral` (new)
Status: met

**TS-R20.** WHEN two consecutive Anthropic requests of one run straddle a `find_tools` load, THE
SYSTEM SHALL send byte-identical `tools` and `system` fields in both.
Unproven in CI: request bodies; unit test `tools_and_system_stay_byte_identical_across_a_load` (new). Real check (paid, needs Roshan's word): one Haiku 5.5 run with a 12-tool connection shows cache reads on the request after a load.
Status: met

**TS-R21.** WHEN TS2 ships, THE SYSTEM's docs (`runtime/tools.md`, `runtime/inference.md`) SHALL
describe deferred tools on Claude and the fallback.
Unproven: documentation (sections "Finding tools on demand" in `tools.md` and "Deferred tools" in
`inference.md`); checked in the spec review.
Status: met

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
