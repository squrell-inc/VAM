---
title: Inference
description: How a model call leaves the guest, the model catalog and its prices, prompt caching, the cost record and the mock model.
status: shipped
proves:
  - crates/vam-e2e/tests/usage_recorded.rs
  - crates/vam-orchestrator/tests/allowed_models_tests.rs
  - crates/vam-inference/src/catalog.rs::claude_5_5_models_are_in_the_catalog_and_the_default_is_unchanged
  - crates/vam-inference/src/catalog.rs::vercel_gateway_prices_at_the_makers_list_price
  - crates/vam-inference/src/cache.rs::default_modes
  - crates/vam-inference/src/catalog.rs::claude_5_5_entries_carry_a_64k_output_cap
  - crates/vam-inference/src/catalog.rs::operator_records_get_no_output_cap
  - crates/vam-inference/src/provider.rs::anthropic_max_tokens_comes_from_the_entry
  - crates/vam-inference/src/provider.rs::openai_compatible_keeps_4096_without_a_cap
  - crates/vam-inference/src/provider.rs::a_guest_value_never_exceeds_the_entry_cap
  - crates/vam-inference/src/provider.rs::anthropic_body_sends_each_system_message_as_a_marked_block
  - crates/vam-inference/src/provider.rs::moving_mark_sits_before_the_recitation_note
  - the-pinned-brief-rides-in-the-second-system-message
  - crates/vam-inference/src/provider.rs::test_openai_sse_parsing
  - crates/vam-inference/src/provider.rs::test_anthropic_sse_parsing
  - crates/vam-inference/src/provider.rs::vercel_gateway_auto_sets_provider_options
  - named-profile-prints-on-the-receipt-with-its-own-digest
  - model-task-runs-k-trials-on-the-mock
---

The guest never holds a model key. It sends the request over vsock port 53 (`crates/vam-runtime/src/agent.rs:82`,
client in `src/inference.rs`) and the host broker (`crates/vam-inference/src/broker.rs`) calls the provider with
the key from the vault ([Secrets](/security/secrets-proxy/)). `vam-inference` holds the providers, the catalog,
the cache plan and the budget.

## Providers

`provider.rs` has an OpenAI-compatible provider (`OpenAiProvider`, line 562; OpenRouter, the Vercel gateway
and the open-weight vendors in the catalog use it), an Anthropic provider (line 1565) and a scripted `MockProvider` (line 180).
`RetryPolicy` (line 94) sets the retries.

## The model catalog

`ModelCatalog::new()` (`catalog.rs:133`) lists the models a node knows, with price per million tokens, context
window, tool and structured-output support, cache prices and cache mode. Catalog version `2026-v3`
(`catalog.rs:374`); the default model when nothing is named is `claude-3-5-sonnet-latest` (`catalog.rs:373`).

| Entry | Provider | Profile |
|---|---|---|
| `claude-sonnet-5-5`, `claude-haiku-5-5` | anthropic | none (`base`) |
| `gpt-4o` | openai | none |
| `openai/gpt-4o`, `openai/gpt-4o-mini` | openrouter | none |
| gateway entry (`GATEWAY_ENDPOINT`, `catalog.rs:7`) | vercel | none |
| `glm-5`, `deepseek-v4-pro` | zai, deepseek | `open-strong` |
| `qwen3.6-27b` | alibaba | `open-small` |
| `mock-model` | mock | none |

The profile column is the harness profile that belongs to the model (`catalog.rs:308,336,366`). It applies only when a
run or the benchmark names it ([Agent loop](/runtime/agent/)). An open-weight entry also carries an adapter spec for
the model boundary, for example the name of the reasoning field, whether thinking is stripped, kept or turned off, and whether `tool_choice` is accepted (`catalog.rs:21`). The Claude 5.5 entries and the unchanged default are
checked by `claude_5_5_models_are_in_the_catalog_and_the_default_is_unchanged`.

An operator can limit which models a node accepts (`/v1/node/allowed-models`); see
[Catalog](/orchestrator/catalog/). Proved by `crates/vam-orchestrator/tests/allowed_models_tests.rs`.

## Output room

The guest asks for "the model's cap": it sends `max_completion_tokens` 0. Each built-in catalog
entry carries a code-only output cap, `max_output_tokens`: 64,000 for `claude-sonnet-5-5` and
`claude-haiku-5-5`, 0 (none) for every other entry. The broker fills in the number it sends:

| The guest asks for | Entry has a cap | Entry has none |
|---|---|---|
| 0 (the model's cap) | the entry's cap | Anthropic: `max_tokens` 16,000; OpenAI-compatible (gateway, open and OpenAI models): `max_tokens` 4,096 |
| a number (an older guest image) | the smaller of the two | the number |

The cap is harness-only. It is not stored in model records and not shown on `GET /v1/models`. A
model record with a built-in id (exact match) gets that entry's cap; any other record, and every
gateway entry, gets none. The harness records it as `sampling.maxOutputTokens` 0, fixed (profiles
`base`, `open-strong` and `open-small` 0.1.1). Thinking tokens count inside the cap.

## Cost

`ModelCatalogEntry::cost_micro` (`catalog.rs:71`) prices one call as the uncached input, the cache reads, the cache
writes and the output, summed and divided once. Cache usage a provider does not report is charged at the full input
price. A call through the Vercel gateway is priced at the maker's list price, not the gateway's
(`vercel_gateway_prices_at_the_makers_list_price`). `SessionBudget` (`budget.rs:41`) adds up the cost and refuses the
next call once the financial limit is reached (`check_preflight`, `budget.rs:99`). The usage counters read from a run's
recorded events are checked on recorded smoke runs by `crates/vam-e2e/tests/usage_recorded.rs`. Export of the cost records is in
[Telemetry](/telemetry/overview/).

## Prompt caching

`default_cache_mode` (`cache.rs:118`) picks how the host helps the provider cache the stable prefix: explicit
breakpoints for Anthropic (and Anthropic models through OpenRouter), a cache key for OpenAI, gateway `auto` for
Anthropic and MiniMax models through Vercel, and nothing extra for any other provider. Proved by the unit test
`default_modes`.

The guest sends its system prompt as two `system` messages: a static one (the template, the agent's
instructions, tools and skills inventory, the playbook offer) and a per-run one (the pinned context, then the
memory map), the second only when it has text. Joined with nothing they are the single prompt older guests sent,
so the host's system digest is unchanged. The Anthropic provider sends each system message as its own block, in
order. Under explicit breakpoints the first and the last system block each carry a mark with the static TTL (tools
render before system, so the first mark caches the tools too); blocks between them carry none, and a body never
carries more than four marks. Two people running the same agent version, with the same tools, therefore send the
same static block and can share its cache, unless the agent offers `delegate_run` or `ask_person`, whose text
differs per person.

The moving mark sits on the last block that may carry one (text, tool use or tool result, never a thinking
block) of the last stored message. A todo recitation note on the note lane is not stored: the mark sits on the
message before it, so the note always comes after the mark and never breaks the cache. The OpenAI-compatible
provider sends both system messages as they are, with its own marking rule. Proved by the unit tests
`anthropic_body_sends_each_system_message_as_a_marked_block`, `anthropic_body_never_carries_more_than_four_marks`,
`two_people_send_the_same_static_block`, `moving_mark_sits_before_the_recitation_note` and
`openai_body_keeps_both_system_messages`, and by the scenario `the-pinned-brief-rides-in-the-second-system-message`.

## Claude keeps its thinking

Claude thinks between tool calls, and the Messages API requires the assistant's earlier content blocks to be sent
back unchanged. The Anthropic provider reads every block of a reply (thinking, redacted thinking, text, tool use)
in order and leaves the list in a host-only slot; nothing about it goes to the guest, the thread, the receipt or
any log, and the broker treats the thinking blocks as opaque bytes. The broker stores each reply in memory, per
session (at most 32 replies of 64 KiB each, oldest first out), found again by the digest of the reply as the guest
saw it or by a call id. The next request sends the stored blocks in place of the rebuilt message. A reply with no
thinking is stored the same way and replays as the same bytes the rebuild would have written.

Every such request carries `thinking: {"type": "adaptive", "block_binding": {"prefix_mismatch_behavior":
"drop_block"}}` and the header `anthropic-beta: thinking-binding-controls-2026-08-01`, always together. VAM edits
its own history (compaction, clearing, a resumed run), and with `drop_block` the API drops a stored block whose
prefix changed instead of failing. The response lists each drop in `input_transformations`, and
`inference.completed` carries the count as the note `thinking_dropped:n`. If the endpoint answers 400 naming the
header, `block_binding` or `thinking`, the request goes once more without them and without replayed blocks, the
model is remembered for the life of the vamd process, and the note is `thinking_binding_downgraded`.

Notes on `inference.completed` (field `adapterNotes`): `reply_too_large` (the reply was over 64 KiB and not
stored), `reasoning_missing:n` (n assistant messages were rebuilt because nothing was stored, for example after a
vamd restart), `thinking_dropped:n`, `thinking_binding_downgraded`, `thinking_off_unsupported` and
`effort_unsupported`. `reasoningMode` is `keep` on every such request, and `reasoningBytes` is the size of the stored
thinking blocks. `adapter.thinking: off` cannot be honoured on Claude 5.5 (the API refuses to disable thinking), so
the request goes as normal and the note says so. `adapter.effort` `low`, `medium` and `high` go out as
`output_config.effort`; `default` sends nothing and any other value is not sent (`effort_unsupported`). Gateway and
OpenAI-compatible requests, Claude through a gateway included, are unchanged. Proved by the scenarios
`claude-thinking-is-replayed-on-the-next-request`, `claude-thinking-never-reaches-the-guest`,
`a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on`, `dropped-claude-thinking-is-counted-on-the-event`,
`claude-effort-is-sent-only-when-the-run-sets-it` and `claude-thinking-off-is-noted-and-still-replayed` (the test
node serves a `claude-*` model from the scripted mock on this same path), and by unit tests in `provider.rs` and
`wire.rs`.

## The mock model

A node started for tests reads scripted replies from `VAMD_E2E_MOCK_SCRIPTS`
(`crates/vam-orchestrator/src/process_mode.rs:27`, `crates/vam-inference/src/mock_script.rs`). A script rule matches
on the `e2e-step:<label>` in the user text and replies with text or a tool call. Every process-mode scenario uses it.
The benchmark runner can run on it; a mock result proves the runner, not a model
([Benchmark results](/runtime/benchmark-results/)).

## Not proved

- The Anthropic and OpenAI providers against the live APIs: no test calls them. One run by hand does for Claude thinking (`claude-thinking-survives-a-real-tool-loop`).
- The adapter behaviour of each open-weight model: only the profile name on the receipt is proved.
