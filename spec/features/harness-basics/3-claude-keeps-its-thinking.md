---
feature: Harness basics
code: HB
lane: harness-basics (branch fix/harness-basics)
phase: HB3
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-09 20:27Z, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/harness-basics.md (§1 correction, §2 sequence diagram and logic item 4, §3 Data row "Reply store", §4 Interfaces bullet "Claude wire", §5, §6 rows "Store misses a turn", "History edited", "Model fallback", "Endpoint rejects the beta header", §7 harness.md L1 rows, §8 HB3 and Later, §9 answers 2 and 4)
tracker: .cursor/workstreams/harness-basics.md
new_routes: []
locked_decisions_relied_on:
  - Harness decision 1 (switches are recorded on the receipt) and decision 3 note (no default effort without a benchmark row; design §9 answer 2)
  - Harness decision 7 (model-specific handling lives in the catalog and the provider, never in the loop)
  - Reasoning stays on the host and never reaches the guest (today's `keep` path, `broker.rs`)
  - Paid check: one real thinking run on `claude-haiku-5-5` at the end of HB3, approved by Roshan on a decision card 2026-12-09 20:13Z
---

# HB3: Claude keeps its thinking

Notes: "Anthropic path" means `AnthropicProvider` (catalog provider `anthropic`); gateway and
OpenAI-compatible requests, Claude through a gateway included, are unchanged. Today the parser drops
thinking deltas (`provider.rs:1555`), assistant turns are rebuilt from text and calls (`:1294-1311`),
and only the OpenAI provider implements `infer_with` (`:737`; the default ignores `WireOptions`,
`:162-176`). The guest chunk is a proto message and no proto field is added, so the provider hands
the reply's blocks and drop count to the broker through a host-only slot in `WireOptions`.
`adapter.thinking` (default `drop`): on Anthropic entries, storing and replaying thinking is API
conformance (Anthropic requires the blocks to be passed back unchanged), not an optional harness
lever, so it needs no benchmark row. The values `drop`, `strip`, `keep` and `catalog` do not change
the Claude path. `off` cannot be honoured on Claude 5.5 (the API rejects disabling thinking), so the
request goes as normal and the note `thinking_off_unsupported` is recorded. The existing scenario
`reasoning-is-recorded-and-never-replayed-when-stripped` runs on the OpenAI-compatible mock path
(checked: it uses `agent-plain` and the reasoning mock reply, no Anthropic entry) and stays unchanged.
System rewrites that remain (resume and `start_playbook`, see HB2 HB-R24) and compaction or clearing
are history edits. With `drop_block` the API drops the affected thinking and the drop is counted as
`thinking_dropped:n`. That is expected, not an error.
Confirm at build: the beta header and `block_binding` shape, the `input_transformations` entry
shape, no `cache_control` on thinking blocks.

## Intent

Claude's thinking survives between tool calls. The Anthropic provider keeps each reply's
thinking and redacted thinking blocks with their signatures, the broker stores the whole reply
on the host, and the next request sends that reply back unchanged. Every such request asks the
API to drop stale thinking instead of failing when VAM's own history edits change the prefix.
A run that sets `adapter.effort` to `low`, `medium` or `high` gets it sent as `output_config.effort`.

## Out of scope

- Showing thinking (display `summarized` or `updates`) anywhere in the app (lane 3).
- An effort default, or new `adapter.effort` values in the harness (§9 answer 2). The setting accepts only `default`, `low`, `medium` and `high` today; `xhigh` and `max` are later, tracked.
- Gateway and OpenAI-compatible path changes; recitation note handling (lane 3); inline tools.

## Allowed routes

None. No new route, tool, event kind or proto field. Notes use the existing `adapter_notes`.

## Requirements

### Keep

**HB-R27.** WHEN an Anthropic stream carries `thinking` or `redacted_thinking` blocks, THE SYSTEM SHALL assemble each block (thinking text from `thinking_delta`, signature from `signature_delta`, `data` of a redacted block as received) and keep every content block of the reply (thinking, redacted thinking, text, tool use) in reply order, reading blocks by type and skipping unknown types, on the host only; text and tool-call chunks to the guest stay byte-for-byte as today.
Scenario: `claude-thinking-never-reaches-the-guest` (new); unit tests on recorded streams `anthropic_stream_keeps_thinking_blocks_in_order`, `thinking_between_tool_calls_keeps_its_place`, `redacted_thinking_is_kept_verbatim` (new)
Status: met

**HB-R28.** WHEN an Anthropic reply ends without error, THE SYSTEM SHALL store its ordered block list, with or without thinking, in the session's reply store, keyed like `ReasoningStore` (digest of the reply text and calls as given to the guest, and each call id), in memory only, at most 32 replies of at most 64 KiB each, oldest out first. A reply without thinking replays byte-identical to today's rebuild.
Unproven: store detail; unit tests `reply_store_matches_by_digest_or_call_id_and_keeps_32`, `reply_without_thinking_replays_like_todays_rebuild` (new).
Status: met

**HB-R29.** WHEN a reply's stored form would exceed 64 KiB, THE SYSTEM SHALL not store it and add the note `reply_too_large` to that call's `inference.completed`.
Scenario: `a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on` (new); unit test `oversized_reply_is_not_stored` (new)
Status: met

### Replay

**HB-R30.** WHEN a request goes on the Anthropic path with replay on, THE SYSTEM SHALL send, for each assistant message with a stored reply, the stored block list unchanged (order, thinking text, signatures, redacted data) as that message's content instead of rebuilding it, and SHALL never put `cache_control` on a thinking or redacted block (the moving mark then goes on the last block that may carry one).
Scenario: `claude-thinking-is-replayed-on-the-next-request` (new); unit test on recorded bodies `stored_reply_is_sent_verbatim_instead_of_rebuilt` (new)
Status: met

**HB-R31.** WHEN an assistant message with tool calls has no stored reply (vamd restarted, store full, reply too large), THE SYSTEM SHALL rebuild it from text and calls as today and add the note `reasoning_missing:n`, where n counts such assistant messages in the request.
Scenario: `a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on` (new; next request notes `reasoning_missing:1`)
Status: met

**HB-R32.** WHEN a request goes on the Anthropic path with replay on, THE SYSTEM SHALL send `thinking: {"type": "adaptive", "block_binding": {"prefix_mismatch_behavior": "drop_block"}}` and the header `anthropic-beta: thinking-binding-controls-2026-08-01` together, never one without the other. The request never sends `thinking.display`, so the thinking text stays omitted by the API default.
Unproven: provider wire; unit test on recorded bodies `binding_field_and_header_go_together` (new).
Status: met

**HB-R33.** WHEN a response carries `input_transformations` (top level, or on `message_start` when streaming), THE SYSTEM SHALL count the entries of type `thinking_dropped`, ignore other types, and add the note `thinking_dropped:n` when n is above 0.
Scenario: `dropped-claude-thinking-is-counted-on-the-event` (new); unit test `input_transformations_count_only_thinking_dropped` (new)
Status: met

**HB-R34.** WHEN the endpoint answers 400 naming the beta header, `block_binding` or `thinking`, THE SYSTEM SHALL retry once with no header, no `thinking` field and no replayed blocks, remember that per (provider, model) for the life of the vamd process (log once, like `cache.rs:141-166`), add the note `thinking_binding_downgraded`, and from then on neither send these nor store replies for that model.
Unproven: needs an endpoint that rejects the field; unit tests `binding_rejection_retries_once_without_it`, `binding_rejection_is_remembered_per_model` (new).
Status: met

### Switches

**HB-R35.** WHEN `adapter.thinking` is `off` on the Anthropic path, THE SYSTEM SHALL send the request as normal (with replay, the `thinking` field and the header) and add the note `thinking_off_unsupported`. On every Anthropic request with replay on, whatever the `adapter.thinking` value, THE SYSTEM SHALL record `reasoning_mode` `keep`.
Scenario: `claude-thinking-off-is-noted-and-still-replayed` (new), `claude-thinking-is-replayed-on-the-next-request` (new; asserts `keep`)
Status: met

**HB-R36.** WHEN `adapter.effort` is `low`, `medium` or `high` on the Anthropic path, THE SYSTEM SHALL send `output_config: {"effort": <value>}`. WHEN it is any other value except `default`, THE SYSTEM SHALL send nothing and add the note `effort_unsupported`. WHEN it is `default`, THE SYSTEM SHALL send no `output_config`.
Scenario: `claude-effort-is-sent-only-when-the-run-sets-it` (new); unit test `unknown_effort_is_noted_not_sent` (new)
Status: met

### Safety and the rest

**HB-R37.** THE SYSTEM SHALL keep thinking text, signatures and redacted data out of guest chunks, the thread log, receipts, events and logs; `inference.completed` carries only `reasoning_bytes` (the stored thinking and redacted blocks' bytes, signatures included) and notes.
Scenario: `claude-thinking-never-reaches-the-guest` (new; marker absent from the guest's messages, the thread and the receipt)
Status: met

**HB-R38.** WHEN a request is not on the Anthropic path, THE SYSTEM SHALL build it as before HB3.
Scenario: `thinking-model-tool-calls-are-not-dropped`, `reasoning-is-recorded-and-never-replayed-when-stripped`, `harness-switches-print-on-the-receipt` (existing, still pass)
Status: met

**HB-R39.** WHEN HB3 ships, THE SYSTEM SHALL document Claude thinking replay, the notes above and `adapter.effort` on Claude in `docs/src/content/docs/runtime/inference.md`, and update the `harness.md` L1 thinking and effort rows (design §7).
Unproven: docs; checked by `vam-e2e check` and the spec review.
Status: met

**HB-R40.** WHEN HB3's other requirements pass, THE SYSTEM SHALL pass one real run on `claude-haiku-5-5`, once, at phase end: a short multi-tool task whose second request replays the first reply's thinking and whose responses report no `thinking_dropped` note.
Scenario: `claude-thinking-survives-a-real-tool-loop` (new, `model:` block; run by hand with `--firecracker --bench --real --model claude-haiku-5-5 -k 1`, not in CI)
Status: pending

### Wiring and fallback

**HB-R41.** THE SYSTEM SHALL make `AnthropicProvider` implement `infer_with` and receive `WireOptions`, and the provider SHALL hand the parsed reply blocks and drop count to the broker through a host-only slot in `WireOptions` (no proto change).
Unproven: host wiring; unit test `anthropic_provider_fills_the_host_slot_through_infer_with` (new)
Status: met

**HB-R42.** WHEN a run falls back to another model (design §6), THE SYSTEM SHALL send the stored blocks unchanged and let the API drop the ones that model cannot read, counted as `thinking_dropped:n`.
Unproven: needs a second real model; unit test on the recorded body `fallback_sends_stored_blocks_unchanged` (new)
Status: met

## Scenarios

New, written first as `pending`, `needs: process`, mock model unless noted:

| Scenario | Proves |
|---|---|
| `claude-thinking-is-replayed-on-the-next-request` | HB-R30, R35: reply 1 has a thinking block (signature `sig-marker-1`) and a tool call; the request after the tool matches only if it replays that block; `reasoningMode` is `keep` |
| `claude-thinking-never-reaches-the-guest` | HB-R27, R37: thinking text `think-marker-3` never appears in a guest message (`anyContains` rule replies `leaked`), the thread or the receipt; `reasoningBytes` present |
| `a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on` | HB-R29, R31: an over-64 KiB thinking block gives `reply_too_large`, the next request `reasoning_missing:1`, and the run finishes |
| `dropped-claude-thinking-is-counted-on-the-event` | HB-R33: the reply reports two `thinking_dropped` entries and one unknown type; note `thinking_dropped:2` |
| `claude-effort-is-sent-only-when-the-run-sets-it` | HB-R36: with `harness: {adapter: {effort: high}}` the request carries effort `high`; without it, none |
| `claude-thinking-off-is-noted-and-still-replayed` | HB-R35: with `thinking: off` the reply is still replayed and the note is `thinking_off_unsupported` |
| `claude-thinking-survives-a-real-tool-loop` | HB-R40: paid, real model, `model:` block, once by hand |

Deliverable for wave 0: a test-only mock model id served on the Anthropic path. The mock
implements `infer_with` and fills the host slot; its reply gains `thinking: {text, signature}`,
`redactedThinking` and `inputTransformations` options, and its rules gain `replayedThinking:
<signature>` and `effort: <value>` conditions that read the `WireOptions` it was given.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-09 | HB-R29, HB-R34, HB-R35, HB-R36 | A | coordinator for Roshan | (spec approval) | Notes beyond the design: `reply_too_large`, `thinking_binding_downgraded`, `effort_unsupported`, `thinking_off_unsupported`. |
| 2026-12-09 | HB-R36 | A | coordinator for Roshan | (spec approval) | Unknown effort values are not sent. |
| 2026-12-09 | HB-R34 | A | coordinator for Roshan | (spec approval) | The 400-match retry rule (header, `block_binding` or `thinking` named) is beyond the design. |
| 2026-12-09 | HB-R28 | A | coordinator for Roshan | (spec approval) | Every Claude reply is stored, not only replies with thinking. |
| 2026-12-09 | HB-R35 | A | coordinator for Roshan | (spec approval) | `reasoning_mode` is `keep` on Claude; `off` cannot be honoured and is noted. |
| 2026-12-09 | HB-R36 | A | coordinator for Roshan | (spec approval) | `adapter.effort` accepts only `default`, `low`, `medium`, `high` today; `xhigh` and `max` are later, tracked. |
| 2026-12-09 | HB-R33 | A | coordinator for Roshan | (HB3 PR) | Current Anthropic docs: after a mid-stream fallback the final `message_delta` carries the `input_transformations` that count; it replaces the `message_start` count. |
| 2026-12-09 | Wave 0 deliverable | A | coordinator for Roshan | (HB3 PR) | Process nodes serve only `mock-model`, so the "test-only mock model id on the Anthropic path" is a script-level `wire: anthropic` (scenario `mockWire: anthropic`) on `mock-model`. The mock thinking reply also takes `fillerBytes` for the over-64 KiB scenario. |
