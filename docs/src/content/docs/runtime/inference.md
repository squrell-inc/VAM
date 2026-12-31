---
title: Inference
description: How a model call leaves the guest, the model catalog and its prices, prompt caching, the cost record and the mock model.
status: shipped
proves:
  - crates/vam-e2e/tests/usage_recorded.rs
  - crates/vam-orchestrator/tests/allowed_models_tests.rs
  - crates/vam-inference/src/catalog.rs::claude_5_5_models_are_in_the_catalog_and_the_default_is_unchanged
  - crates/vam-inference/src/catalog.rs::no_built_in_entry_has_a_price
  - crates/vam-inference/src/catalog.rs::the_exact_record_prices_a_vercel_call
  - crates/vam-inference/src/catalog.rs::a_name_without_a_record_uses_the_makers_price
  - crates/vam-inference/src/catalog.rs::an_openrouter_name_uses_the_makers_price_and_keeps_its_route
  - crates/vam-inference/src/catalog.rs::a_record_without_a_price_prices_nothing
  - crates/vam-inference/src/catalog.rs::one_hour_writes_cost_the_records_long_price_or_the_normal_one
  - crates/vam-inference/src/catalog.rs::an_own_vercel_record_keeps_the_makers_thinking_settings
  - crates/vam-inference/src/budget.rs::the_call_that_crosses_the_limit_is_kept_and_the_next_is_refused
  - crates/vam-inference/src/budget.rs::no_limit_never_refuses
  - an-admin-turns-voice-on-and-a-member-is-heard
  - a-voice-model-is-refused-for-chat
  - a-cancelled-live-call-is-still-counted
  - crates/vam-orchestrator/tests/voice_live_tests.rs
  - heard-words-are-fixed-from-the-thread
  - a-chat-model-that-hears-gives-both-texts
  - a-run-stops-at-its-money-limit
  - an-operator-sets-the-money-limit-per-run
  - a-resumed-run-takes-the-new-money-limit
  - crates/vam-inference/src/cache.rs::default_modes
  - crates/vam-inference/src/catalog.rs::claude_5_5_entries_carry_a_64k_output_cap
  - crates/vam-inference/src/catalog.rs::operator_records_get_no_output_cap
  - crates/vam-inference/src/provider.rs::anthropic_max_tokens_comes_from_the_entry
  - crates/vam-inference/src/provider.rs::openai_compatible_sends_no_max_tokens_without_a_cap
  - crates/vam-inference/src/provider.rs::a_max_tokens_refusal_resends_with_16000_and_is_remembered
  - crates/vam-inference/src/provider.rs::openai_cut_off_call_sends_usage_then_the_error_and_no_call
  - crates/vam-inference/src/provider.rs::anthropic_max_tokens_stop_drops_the_calls
  - crates/vam-inference/src/provider.rs::openai_split_multibyte_characters_arrive_whole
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

`ModelCatalog::new()` (`catalog.rs`) lists the models VAM knows how to call, with context window, tool and
structured-output support and cache mode. It holds no price: prices live in the node's model records
([Prices](#prices)). Catalog version `2026-v3`; the default model when nothing is named is
`claude-3-5-sonnet-latest`.

| Entry | Provider | Profile |
|---|---|---|
| `claude-sonnet-5-5`, `claude-haiku-5-5` | anthropic | none (`base`) |
| `gpt-4o` | openai | none |
| `openai/gpt-4o`, `openai/gpt-4o-mini` | openrouter | none |
| gateway entry (`GATEWAY_ENDPOINT`) | vercel | none |
| `glm-5`, `deepseek-v4-pro` | zai, deepseek | `open-strong` |
| `qwen3.6-27b` | alibaba | `open-small` |
| `mock-model` | mock | none |

The profile column is the harness profile that belongs to the model (`catalog.rs`). It applies only when a
run or the benchmark names it ([Agent loop](/runtime/agent/)). An open-weight entry also carries an adapter spec for
the model boundary, for example the name of the reasoning field, whether thinking is stripped, kept or turned off, and whether `tool_choice` is accepted (`catalog.rs`). The Claude 5.5 entries and the unchanged default are
checked by `claude_5_5_models_are_in_the_catalog_and_the_default_is_unchanged`.

An organization admin or the operator can limit which models a node accepts (`/v1/node/allowed-models`); see
[Catalog](/orchestrator/catalog/). Proved by `crates/vam-orchestrator/tests/allowed_models_tests.rs`.

## Output room

The guest asks for "the model's cap": it sends `max_completion_tokens` 0. Each built-in catalog
entry carries a code-only output cap, `max_output_tokens`: 64,000 for `claude-sonnet-5-5` and
`claude-haiku-5-5`, 0 (none) for every other entry. The broker fills in the number it sends:

| The guest asks for | Entry has a cap | Entry has none |
|---|---|---|
| 0 (the model's cap) | the entry's cap | Anthropic: `max_tokens` 16,000; OpenAI-compatible (gateway, open and OpenAI models): no `max_tokens` (the provider's own limit), or 16,000 once that provider and model refused a body without it |
| a number (an older guest image) | the smaller of the two | the number |

`VAMD_MAX_OUTPUT_TOKENS` (unset by default) is a ceiling for every call of a node: the broker sends at most that many,
and sends that many where the table says none. It is for a run whose money is watched, such as a paid test.

The cap is harness-only. It is not stored in model records and not shown on `GET /v1/models`. A
model record with a built-in id or model name gets that entry's cap; any other record, and every
call sent to Vercel, gets none. The harness records it as `sampling.maxOutputTokens` 0, fixed (profiles
`base` from 0.1.1, `open-strong` and `open-small` from 0.1.1). Thinking tokens count inside the cap.

When an OpenAI-compatible provider answers 400 or 422 naming `max_tokens` to a body sent without it, the broker
sends the same request once more with 16,000 and remembers that provider and model until vamd restarts (nothing
is written to disk). The stream is decoded a whole line at a time, so a network piece that ends inside a
multibyte character such as `₹` loses nothing.

**A reply cut off at the output limit.** When a reply ends with `finish_reason` `length` (OpenAI-compatible) or
`stop_reason` `max_tokens` (Claude) while it is writing tool calls, none of its calls are sent: the guest gets the
usage, then one error chunk with code `OUT_OF_RANGE` and the text `output_truncated: the reply stopped at the output
limit while writing a call to <tool>; nothing ran`. On the Claude path the calls are held until `message_delta`
gives the stop reason. The broker never moves a cut-off reply to a fallback model, and its tokens count on the run
as for any reply. The guest tells the model its reply was cut off and to write long files in parts with
`write_file` `append: true` ([Agent loop](/runtime/agent/)). A cut-off reply with no tool call keeps its text.

## Prices

Every price comes from a model record (`GET /v1/models`, `PUT /v1/node/models/{id}`, `vam node models`), in
micro-USD per million tokens: input, output, cache read, cache write and long cache write. VAM's code holds
none. A restart leaves the prices in the database as they are, and a new node starts with every built-in
record unpriced.

A call is priced from the record whose `modelName` is exactly the call's model name. Without one, a gateway
name uses the maker's record (`anthropic/claude-haiku-5.5` uses `claude-haiku-5-5`), on Vercel and on
OpenRouter. Without either, the call is unpriced. A record whose input and output prices are both 0 is
unpriced too, whatever its cache prices are, and the maker's record is not looked at. An unpriced call costs
0, has no record id and counts in `unpricedCalls`.

A record can also carry `unitPrices`, prices per unit of something other than tokens. The one unit is
`audio_minute`: `"unitPrices": [{"unit": "audio_minute", "micro": "6402"}]` is 6,402 micro-USD per minute of
sound. `PUT` replaces the whole record, so a list that is left out is cleared. In the CLI it is
`vam node models add` or `set` with `--price-audio-minute <dollars>`; 0 removes it, and `set` without the flag keeps it.

A call sent to Vercel stays on Vercel whatever provider its record names. It takes price, context size,
types and support flags from the record with its exact name, and its thinking settings and harness profile
from the maker's entry in the code.

## Cost

`ModelCatalogEntry::cost_micro` (`catalog.rs`) prices one call as the uncached input, the cache reads, the cache
writes and the output, summed and divided once. Cache usage a provider does not report is charged at the full input
price. A one-hour cache write costs the record's long cache price, else its cache write price, else its input
price. `SessionBudget` (`budget.rs`) adds up the cost ([Money limit per run](#money-limit-per-run)). The usage counters read from a run's
recorded events are checked on recorded smoke runs by `crates/vam-e2e/tests/usage_recorded.rs`. Export of the cost records is in
[Telemetry](/telemetry/overview/).

## Voice

`POST /v1/voice/transcribe` turns a recording into text with the model an admin chose in `/v1/node/voice`
([API](/orchestrator/api/#voice)). The host makes the call (`voice.rs`); no machine or agent takes part. It goes to
Vercel, OpenAI or OpenRouter, once, with the caller's own provider key, else the organization's. The model must read
`audio` and make `text`. The list of allowed models is for chat and does not apply to it. A model that does not read
`text` can't be used for chat: `allowed` on `GET /v1/models` is false and a run that names it is a 400.

The sound and the words are in memory for the call only: they are in no table, log, trace or audit event. One row per
call keeps the person, model, seconds, tokens and cost. An answered call costs its seconds times the record's
`audio_minute` price, divided by 60. Without that price it costs the tokens the provider reported at the record's input
and output prices, and without either it is unpriced. Answered calls count in `GET /v1/node/model-usage`, their sound
in `audioSeconds`.

`POST /v1/voice/fix` asks a chat model (`voice/fix.rs`) to correct the words with the help of the thread. It works with
Vercel, OpenAI, OpenRouter and Anthropic. The call has no tools and as little reasoning as the model can be told to do;
the text and the thread sit between tags with a random id, as material to read. vamd then checks that the answer still
is what the person said (`voice_fix.rs`): more than half of the words must be there in order, and the length must be
close. A fix costs its tokens, never a price per minute.

With `hearAs` `live`, `GET /v1/voice/live` sends the sound to Vercel's live gateway while the person speaks (`voice/live.rs`,
`voice_live.rs`) and the words come back as they are heard. A live call is counted by the sound that was sent, also when
the person cancels it. The log filter keeps the WebSocket library quiet at every `RUST_LOG`, because it would write keys and words.

With `hearAs` `chat` a chat model that reads `audio` and `text` hears and corrects in one call. It gets the sound and
the thread both, and its corrected words pass the same check. That call is counted and priced as a recording.

Voice is outside the money limit per run, because it belongs to no run. The limits per person hold it instead.

The requests to the providers, live ones included, are checked against a stand-in server only, not yet against the real ones.

## Money limit per run

A run stops at its money limit. The node's is `runCostLimitMicro` on `GET` and `PUT /v1/node/allowed-models`
([API](/orchestrator/api/#money-limit-per-run)): 5 USD until one is set, 0 for no limit. A run whose
spec has its own `maxFinancialBudget` uses that amount alone, higher or lower than the node's, also when the node
has no limit; 0 lets no call through. A run started by delegation gets the node's limit, as does a session with no
run; a background run copies its parent's own amount.

The answer that takes the run's cost to or over the limit finishes, and is charged and recorded like any other.
The next model call of the run, of any role but memory embedding, is refused before a provider is called
(`check_preflight`). The run fails with `Stopped: this run reached its money limit of $5.00.` (the currency code
instead of `$` for an own budget in another currency), also inside a job step, and has one `budget.hit`
notification. A refused document reader, advisor or judge call does not end the run by itself. An unpriced call
adds nothing to the cost; memory embedding calls do not count.

A running session keeps the prices and the limit it started with. A run resumed on a new session (after a pause,
a crash or a restart) takes those of that moment and starts from the cost of all its recorded calls.

## Prompt caching

`default_cache_mode` (`cache.rs:118`) picks how the host helps the provider cache the stable prefix: explicit
breakpoints for Anthropic (and Anthropic models through OpenRouter), a cache key for OpenAI, gateway `auto` for
Anthropic and MiniMax models through Vercel, and nothing extra for any other provider. Proved by the unit test
`default_modes`.

The guest sends its system prompt as two `system` messages: a static one (the template with VAM's
rules, the agent's instructions, the skills list, the playbook offer; no list of the offered tools) and a per-run one (the pinned context, then the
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
`effort_unsupported`. Every main call (not an advisor, judge, summary, note or job step) also carries
`prompt_bytes:<system>,<tools>,<history>`, last: the bytes of its system messages, tool definitions and other messages, for the benchmark's prompt size. `reasoningMode` is `keep` on every such request, and `reasoningBytes` is the size of the stored
thinking blocks. `adapter.thinking: off` cannot be honoured on Claude 5.5 (the API refuses to disable thinking), so
the request goes as normal and the note says so. `adapter.effort` `low`, `medium` and `high` go out as
`output_config.effort`; `default` sends nothing and any other value is not sent (`effort_unsupported`). Gateway and
OpenAI-compatible requests, Claude through a gateway included, are unchanged. Proved by the scenarios
`claude-thinking-is-replayed-on-the-next-request`, `claude-thinking-never-reaches-the-guest`,
`a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on`, `dropped-claude-thinking-is-counted-on-the-event`,
`claude-effort-is-sent-only-when-the-run-sets-it` and `claude-thinking-off-is-noted-and-still-replayed` (the test
node serves a `claude-*` model from the scripted mock on this same path), and by unit tests in `provider.rs` and
`wire.rs`.

## Deferred tools

With tool search on ([Tools](/runtime/tools/#finding-tools-on-demand)) the guest sends each held-back tool in the
request's `tools` marked `deferred`, and a tool result that loaded tools names them in `tool_references`. Both are
internal fields of the guest-to-host request; an older guest sets neither and every body is built as before. The host
applies the advertised-tools filter to a deferred tool as to any other, then, in the same step as the image check,
answers `InvalidArgument` (`tool_references_invalid`) if a reference names a tool not left in the request or sits on a
message that is not a tool result.

On Claude through the Anthropic provider each deferred tool is sent with `defer_loading: true` and never with
`cache_control`; with no system block the static mark goes on the last tool that is not deferred. A tool message with
references becomes a `tool_result` whose content is one `tool_reference` block per name (each through the same wire
alias as tool definitions), and its answer text follows as a text block. In one user turn every `tool_result` comes
first and the text blocks of those messages follow, in message order. The API expands a referenced tool inline in the
conversation, so `tools` and `system` are byte-identical on the request before and after a load and the cached prefix
holds. At least one tool is never deferred (`find_tools`).

Every other provider (OpenAI-compatible, OpenRouter, Vercel, the mock) goes through one helper
(`vam_spec::tool_defer`): it offers the plain tools, then each deferred tool a message references, in order of first
reference, and sends no reference. The mock script conditions `offersTool` and `toolDescribed` read that same list, so
a scenario sees what a model without deferred loading would see.

If the Anthropic endpoint answers 400 with text naming `defer_loading` or `tool_reference` (or tool search as not
supported), the request is sent once more rendered the same way, and every later request for that provider and model
is rendered that way until vamd restarts. The memory is its own store, apart from the cache and thinking-binding
downgrades; any other 400 is returned as it is and keeps deferral. Proved by the unit tests
`anthropic_body_defers_held_back_tools`, `anthropic_tool_result_carries_tool_references`,
`parallel_results_put_text_after_all_results`, `deferred_tools_never_carry_a_cache_mark`,
`tools_and_system_stay_byte_identical_across_a_load`, `old_requests_render_unchanged`,
`other_providers_render_the_ts1_list`, `mock_offers_only_rendered_tools`, `rejected_defer_loading_falls_back_once`,
`unrelated_400_keeps_deferral`, `unknown_tool_reference_is_refused` and `filtered_out_reference_is_refused`. Not proved:
cache reads on the live API after a load (one paid run of a 12-tool connection on a Haiku model, by hand).

## The mock model

A node started for tests reads scripted replies from `VAMD_E2E_MOCK_SCRIPTS`
(`crates/vam-orchestrator/src/process_mode.rs:27`, `crates/vam-inference/src/mock_script.rs`). A script rule matches
on the `e2e-step:<label>` in the user text and replies with text or a tool call. Every process-mode scenario uses it.
The benchmark runner can run on it; a mock result proves the runner, not a model
([Benchmark results](/runtime/benchmark-results/)).

## Not proved

- The Anthropic and OpenAI providers against the live APIs: no test calls them. One run by hand does for Claude thinking (`claude-thinking-survives-a-real-tool-loop`).
- The adapter behaviour of each open-weight model: only the profile name on the receipt is proved.
