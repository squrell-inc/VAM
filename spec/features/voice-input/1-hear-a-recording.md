---
feature: voice-input
code: VI
lane: feat/voice-input
phase: VI1
title: VAM hears a recording
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
verified_at: 2026-12-24 (tests run in the build thread, no CI; the real providers are not tried yet)
approved_by: the project coordinator, under Roshan's delegation of 2026-12-24 19:31Z (all seven choices as recommended)
approved_at: 2026-12-24
spec_page: https://claude.ai/artifact/JuBxwDmEoawbnxgv3Sv29a
design: design/voice-input.md (sections 4 to 8, 10 and 11, the parts for VI1)
scope: https://claude.ai/artifact/7BhdVizqDujSSjmSjSgCdJ
tracker: this file
depends_on: feat/models-screen (MS1, MS2)
new_routes:
  - GET /v1/node/voice
  - PUT /v1/node/voice
  - POST /v1/voice/transcribe
changed_routes:
  - GET /v1/models (field `unitPrices`; `allowed` is false for a model that cannot read text)
  - PUT /v1/node/models/{id} (field `unitPrices`, request and response)
  - GET /v1/node/model-usage (counts voice calls, field `audioSeconds`)
new_dependencies: [] # only reqwest's `multipart` feature in vam-inference; vam-cli already has it
locked_decisions_relied_on:
  - Prices come only from records, never from VAM's code (Roshan, 2026-12-24).
  - Organization admins may change models (MS-R50); the voice setting follows it (design question 7).
  - Provider hosts and key names are fixed per provider, never sent by a client (model records, decision 3).
  - A chat model must also read text (design question 2). One price list, `audioSeconds` (question 4).
---

# VI1: VAM hears a recording

## Intent

An admin picks a voice model and turns voice on. A signed-in person sends a recording and gets the words.
VAM checks limits, uses the right key, counts seconds and cost, and never keeps the sound or the words.

## Out of scope

- `/v1/voice/fix` and chat models that hear (VI2). The app and nginx (VI3, VI5). `/v1/voice/live` (VI4).
- Other price units, limits an admin can change, a voice command in the CLI, agent tools.

## Shapes

64-bit numbers are strings in answers; requests take a string or a number. Unknown JSON fields are a 400.

**`GET /v1/node/voice`**, also the answer of `PUT`. All fields are always there, except `last30Days` (VI-R5):

```json
{"enabled":true,"hearModel":"gemini-transcribe-1","hearAs":"recording","fixModel":"gpt-oss-120b",
 "ready":true,"problem":"","maxSeconds":300,"last30Days":{"seconds":"2520","costMicro":"268884"}}
```

Never set: `{"enabled":false,"hearModel":"","hearAs":"recording","fixModel":"","ready":false,"problem":"Voice is off.","maxSeconds":300}`

**`PUT /v1/node/voice`**, with `Idempotency-Key`. The models are record ids, not model names:

```json
{"enabled":true,"hearModel":"gemini-transcribe-1","hearAs":"recording","fixModel":""}
```

**`POST /v1/voice/transcribe`**: the body is the WAV file itself, `Content-Type: audio/wav`. Answer:

```json
{"text":"Please check the deploy for Seraphs today.","seconds":12}
```

**`unitPrices`** on a model record, beside `prices`: `"unitPrices":[{"unit":"audio_minute","micro":"6402"}]`.
An answer leaves the field out when the list is empty.

**Errors of `transcribe`** have the shape of `AppCallError`. `message` is always a sentence a person can read:

```json
{"code":"FailedPrecondition","message":"There is no key for openai.","retryable":false,
 "errorCode":"voice_not_ready"}
```

| Status | `code` | `errorCode` | `retryable` |
|---|---|---|---|
| 412 | `FailedPrecondition` | `voice_not_ready` | false |
| 400 | `InvalidArgument` | `bad_recording` or `empty_recording` | false |
| 413 | `ResourceExhausted` | `recording_too_long` | false |
| 429 | `ResourceExhausted` | `voice_minute_limit` or `voice_day_limit` | true |
| 502 | `Unavailable` | `voice_provider_failed` | false |
| 504 | `DeadlineExceeded` | `voice_too_slow` | false |

The 429 has a `Retry-After` header in whole seconds. 502 and 504 say `retryable: false` so that no client sends a
recording again by itself; a person may. 401, 403, 503 and the 429 of the key limit (`RESOURCE_EXHAUSTED`) stay
as on every route, without `errorCode`. So do all errors of `/v1/node/voice`: a 400 is `InvalidArgument` and its
message names the field.

## Requirements

### Prices and chat models

**VI-R1** WHEN `PUT /v1/node/models/{id}` carries `unitPrices` THE SYSTEM SHALL save the list and show it on
`GET /v1/models`. Only the unit `audio_minute` is taken, once, with `micro` from 1 to 10,000,000,000 (millionths
of a dollar per minute). Anything else is a 400 that names `unitPrices` and saves nothing.
Proves: an-operator-adds-a-model-and-members-see-it-in-the-list,
a-bad-model-record-is-refused-and-nothing-is-saved (both existing, extended)
Contract: openapi and proto `ModelRecord` (field 15), `PutNodeModelRequest` (field 12), `UnitPrice` (new)
Status: met

**VI-R2** WHEN `unitPrices` is left out of a PUT THE SYSTEM SHALL save an empty list, because PUT replaces the
whole record (as MS-R16). The audit event names a change to it. Rows from before and new built-in rows get an
empty list, and a restart never changes a stored list.
Proves: (Rust unit tests: `model_records.rs` `left_out_unit_prices_are_cleared_and_audited`,
`rows_from_before_get_no_unit_prices`, `a_restart_keeps_unit_prices`)
Status: met

**VI-R3** WHEN an operator runs `vam node models add` or `set` with `--price-audio-minute <dollars>` THE SYSTEM
SHALL send it as `audio_minute`; 0 removes the price. Without the flag, `set`, `disable` and `enable` SHALL keep
the stored list.
Proves: an-operator-manages-models-from-the-cli (existing, extended); (Rust unit test: `vam-cli` `node.rs`
`the_audio_price_is_sent_kept_and_removed`)
Status: met

**VI-R4** WHEN a run's model is chosen THE SYSTEM SHALL use a record only if it makes text and reads text; an empty
`inputModalities` counts as text. A model the caller names, or a default, is refused with today's 400 `model
'<name>' can't be used for chat`. A preferred model, helper, advisor or document reader is left out as one that
makes no text is today. A fallback candidate that a run could not name is skipped. The allowed list still takes
any name, but `allowed` in `GET /v1/models` SHALL be false for a model that does not read text.
Proves: a-voice-model-is-refused-for-chat (new); (Rust unit tests: `allowed_models.rs`
`a_model_that_reads_no_text_is_never_chosen`, `a_fallback_skips_a_model_a_run_could_not_name`)
Contract: openapi `POST /v1/runs` (400), `ModelRecord.allowed`; proto comment
Status: met

### Voice setting

A VAM server has one organization and one voice setting. The allowed list is for chat runs only and does not
apply to the voice model, which an admin picks by hand.

**VI-R5** WHEN a caller with `node:read` reads `GET /v1/node/voice` THE SYSTEM SHALL answer as in Shapes. Only a
caller with `users:admin` or `brokers:admin` gets `last30Days`: seconds and cost of the calls VI-R16 counts, on
the last 30 UTC days with today.
Proves: an-admin-turns-voice-on-and-a-member-is-heard (new)
Contract: openapi and proto `NodeVoice` (new)
Status: met

**VI-R6** WHEN a caller with `users:admin` (an organization admin) or `brokers:admin` (the operator) sends `PUT
/v1/node/voice` THE SYSTEM SHALL replace the whole setting, write the audit event `vam.v1.voice.put` with the
changed field names, and answer as GET. Others get a 403. A left-out `hearModel` or `fixModel` is empty. It is a
400 and nothing is saved when:
- `Idempotency-Key`, `enabled` or `hearAs` is missing, or a model is not in the form of a record id;
- `hearAs` is not `recording`. `live` and `chat` get `hearAs '<value>' is not available yet: use recording`;
- `enabled` is true and `hearModel` has any problem of VI-R7 except a missing key; the message is that sentence;
- `enabled` is true and `fixModel` is set but is not an enabled record that reads and makes text.

A missing key does not stop the save, because keys differ per person. With `enabled` false the records are not
checked, so voice can always be turned off. VI1 only stores `fixModel`; it never changes `ready`.
Proves: an-admin-turns-voice-on-and-a-member-is-heard,
a-bad-voice-setting-is-refused-and-nothing-is-saved (both new); (Rust test: `voice_tests.rs`
`a_voice_change_is_audited`)
Contract: openapi and proto `PutNodeVoiceRequest` (new; `optional bool enabled`, so a missing one can be told apart)
Status: met

**VI-R7** WHEN the setting is read or used THE SYSTEM SHALL work out `problem` at that moment for that caller: the
sentence of the first line below that holds, or empty. `ready` is true when none does. The app shows it as it is,
and the 412 of `transcribe` uses the same sentence as its message.

| Holds when | `problem` |
|---|---|
| `enabled` is false | `Voice is off.` |
| `hearModel` is empty | `No voice model is chosen.` |
| No record has this id | `The voice model '<id>' is no longer in the model list.` |
| The record is disabled | `The voice model '<id>' is turned off.` |
| It does not read audio, or does not make text | `The model '<id>' can't turn sound into text.` |
| Not `vercel`, `openai` or `openrouter` (or `mock` on a scripted test server) | `Voice does not work with <provider> yet.` |
| Neither the caller nor the organization has the provider's key | `There is no key for <provider>.` |

Proves: voice-says-why-it-is-not-ready (new); (Rust unit test: `node_voice.rs` `the_first_problem_wins`)
Contract: openapi `NodeVoice.problem` (text)
Status: met

### Recording to words

**VI-R8** WHEN an App key calls one of the three voice routes THE SYSTEM SHALL answer 403, and a run grant 401. An
agent's machine holds no other key. `transcribe` needs `runs:write`; a person's own API key counts as the person.
Proves: an-app-key-cannot-use-voice (new); (Rust tests: `apps_api.rs`
`an_app_key_reads_its_own_app_and_is_refused_everywhere_else`, existing, extended; `voice_tests.rs`
`a_run_grant_cannot_use_voice`)
Status: met

**VI-R9** WHEN a recording arrives THE SYSTEM SHALL check in this order and stop at the first failure: draining
(503), scope (403), `ready` (412), body size (413), WAV (400), length (413), minute limit, day limit (429). No
provider is called before all pass. `Content-Type` is not checked. `spaceId` and `threadId` in the address are
ignored in VI1. `Idempotency-Key` is not needed and does nothing: the words are not stored, so an answer cannot
be replayed, and each call is a new one.
Proves: voice-says-why-it-is-not-ready, a-bad-recording-is-refused (both new); (Rust test: `voice_tests.rs`
`checks_run_in_order_and_before_any_provider_call`)
Contract: openapi `POST /v1/voice/transcribe`, `VoiceTranscript`, `VoiceError` (new)
Status: met

**VI-R10** WHEN the WAV is read THE SYSTEM SHALL need `RIFF`, `WAVE`, and before `data` a `fmt ` part that says
plain PCM (format 1), one channel, 16,000 Hz, 16 bit; else `bad_recording`. Other parts are skipped with their
padding byte, and the RIFF size is not used. The sound is the `data` part's stated size when the body holds that
many bytes, or all bytes to the end when the size is 0, `0xFFFFFFFF` or more than is there. An odd last byte is
dropped. An empty body or no `data` part is `bad_recording`; a `data` part without sound is `empty_recording`.
Seconds are the sound's bytes / 32,000, rounded up. A body over 10,000,000 bytes, or sound over 9,600,000 bytes (300
seconds), is a 413. Exactly 9,600,000 passes, so the app must cut there.
Proves: a-bad-recording-is-refused (new); (Rust unit test: `voice/wav.rs` `the_sound_is_what_the_body_holds`,
a table with extra parts, false and streaming sizes, cut-off files and the exact bounds)
Status: met

**VI-R11** WHEN a person already has 10 recordings in the last 60 seconds THE SYSTEM SHALL refuse the next with
`voice_minute_limit`; `Retry-After` is the wait until one leaves that window. WHEN this recording and the person's
others of the UTC day are together over 3,600 seconds THE SYSTEM SHALL refuse it with `voice_day_limit`;
`Retry-After` runs to 00:00 UTC, and the message is `This recording is longer than the <n> seconds you have left
today.` or, with none left, `You have used your 60 minutes of voice for today.` `VAMD_RATE_LIMIT=off` does not turn
these off.
Proves: an-eleventh-recording-in-a-minute-is-told-to-wait (new); (Rust unit test: `voice_use.rs`
`the_day_limit_counts_seconds_and_starts_again_at_midnight_utc`; `voice_tests.rs`
`the_day_limit_is_a_429_even_with_the_rate_limit_off`, with rows put in first)
Status: met

**VI-R12** WHEN the limits are checked THE SYSTEM SHALL count and insert the `voice_use` row (its seconds, `ok` 0) in
one step under the database lock, before the provider call. So two calls at once cannot share the last place, and
a restart keeps the count. If this write fails: 503, no provider call. A refused call leaves no row. A failed one
counts for the minute, and for the day too, unless no connection was made or the provider answered with an error
status: then its seconds become 0. A connection lost after that keeps them.
Proves: (Rust unit tests: `voice_use.rs` `two_calls_at_once_cannot_share_the_last_place`,
`the_count_survives_a_restart`, `a_refused_provider_call_gives_the_seconds_back`)
Status: met

**VI-R13** WHEN VAM calls the provider THE SYSTEM SHALL send a new WAV: a plain 44-byte header and only the counted
sound. The model is the record's `modelName`. The key is the caller's own, else the organization's, under the
record's key name as in chat, sent as `Authorization: Bearer`. Redirects are not followed.

| Provider | Request |
|---|---|
| Vercel | `https://ai-gateway.vercel.sh/v4/ai/transcription-model`, JSON `audio` (base64), `mediaType: audio/wav`; headers `ai-model-id`, `ai-gateway-auth-method: api-key`, `ai-gateway-protocol-version: 0.0.1`, `ai-transcription-model-specification-version: 4` |
| OpenAI | `https://api.openai.com/v1/audio/transcriptions`, multipart `model`, `response_format=json`, `file` (`recording.wav`, `audio/wav`) |
| OpenRouter | `https://openrouter.ai/api/v1/audio/transcriptions`, JSON `model`, `input_audio` with `data` (base64) and `format: wav` |

Proves: (Rust tests with a local stand-in server: `voice.rs` `each_provider_gets_its_own_request` (also reads its
tokens), `a_redirect_is_not_followed`; `voice_tests.rs` `the_callers_key_comes_before_the_organizations`)
Unproven: that the real providers take these requests; only the voice test can show it.
Status: met

**VI-R14** WHEN the provider answers 200 with a `text` THE SYSTEM SHALL answer 200 with it, blanks at both ends
removed. Empty text is `"text":""`, still counted. WHEN 50 seconds pass from the start of the provider call without
a whole answer THE SYSTEM SHALL drop it: 504. Any other failure is a 502: not reached, another status, an answer
over 1 MiB or without `text`. The message is one of these, never the provider's text, the key or the address: 401 or
403 from the provider `<provider> refused the key.`; 429 `<provider> is busy. Try again in a moment.`; all else
`<provider> could not turn the recording into text.`; the 504 `<provider> took too long.` A recording is sent once,
never again after any failure. WHEN the caller leaves early THE SYSTEM SHALL still finish and count the call.
Proves: an-admin-turns-voice-on-and-a-member-is-heard, a-failing-voice-model-gives-a-plain-error (both new);
(Rust tests: `voice.rs` `a_failure_is_sent_once_and_mapped_to_a_fixed_text`, `a_slow_provider_is_dropped`;
`voice_tests.rs` `silence_is_an_empty_text_and_still_counted`, `a_call_is_counted_when_the_caller_leaves`)
Status: met

**VI-R15** WHEN a recording is handled THE SYSTEM SHALL keep the sound and the words in memory only for the call: not
in the database, files, logs, traces, events or audit. A failure logs the model id, provider, kind of failure and
HTTP status, nothing else.
Proves: (Rust test: `voice_tests.rs` `the_sound_words_and_key_are_in_no_log_and_no_table`, which reads every table
and all captured log lines after a good and a failed call)
Status: met

### Counting

**VI-R16** WHEN `GET /v1/node/model-usage` is read THE SYSTEM SHALL add each `voice_use` row with `ok` 1, step `hear`
or `fix`, on the UTC day it started, to the rows of run calls (same provider, or same provider, record id and
model name) and to the totals: calls, tokens, cost and the new `audioSeconds`, 0 for a `fix` row. One with cost 0
and no record id counts in `unpricedCalls`. Order, dates and who may read stay. Failed calls are in no row. Like
the other numbers there, `audioSeconds` is left out when 0.
Proves: voice-calls-are-in-the-usage-report (new); an-operator-sees-cost-by-model-after-a-run (existing,
unchanged); (Rust unit test: `model_usage.rs` `voice_rows_add_to_rows_totals_and_unpriced_calls`)
Contract: openapi and proto `ModelUsageRow` (field 8), `ModelUsageTotals` (field 5)
Status: met

**VI-R17** WHEN a call succeeds THE SYSTEM SHALL price it from the record as it was when the call started:
1. With an `audio_minute` price: seconds x `micro` / 60, rounded down.
2. Else, when the provider reported tokens (`usage.input_tokens` and `usage.output_tokens`; from Vercel also
   `usage.inputTokens` and `usage.outputTokens`) and the record has an input or output price: input tokens x input
   price plus output tokens x output price, / 1,000,000, rounded down.
3. Else it is unpriced: cost 0 and an empty record id on the row.

A cost the provider names is ignored. If saving this fails, it is logged and the caller still gets the words.
Proves: (Rust unit test: `voice_use.rs` `cost_is_by_the_minute_else_by_token_else_unpriced`)
Status: met

**VI-R18** WHEN VAM starts on an older database THE SYSTEM SHALL add the column and the two tables, with voice off.
Proves: (Rust unit test: `voice_use.rs` `an_older_database_starts_with_voice_off`)
Status: met

**VI-R19** WHEN someone reads the docs on the API, inference and the CLI THE SYSTEM SHALL describe the routes, limits,
errors, `unitPrices` and cost rule, and say that voice is outside the money limit per run.
Proves: documents; checked in the wave PR review and by the docs lint
Status: met

## New scenarios

All `needs: process`, written first as `pending`. Voice records use provider `mock`, read `audio`, make `text`.

| Scenario | What it shows |
|---|---|
| `an-admin-turns-voice-on-and-a-member-is-heard` | Off at first, then on by an organization admin. A member sees no `last30Days`, sends one second, gets words; the admin then sees 1 second. A member's PUT is 403 |
| `a-bad-voice-setting-is-refused-and-nothing-is-saved` | Each 400 of VI-R6; GET is unchanged. Off with a missing model is saved |
| `voice-says-why-it-is-not-ready` | Off, disabled after saving, an `openai` record with no key: GET and the 412 agree |
| `a-bad-recording-is-refused` | Not a WAV, two channels, no sound: 400. 301 seconds, and a body too big: 413 |
| `an-eleventh-recording-in-a-minute-is-told-to-wait` | Ten pass, then 429 with `Retry-After`. Another member still passes |
| `a-failing-voice-model-gives-a-plain-error` | 502 with VAM's sentence and without the marker text of the mock |
| `a-voice-model-is-refused-for-chat` | Even on the allowed list: `allowed` is false, refused by name and as default |
| `an-app-key-cannot-use-voice` | All three routes are 403 |
| `voice-calls-are-in-the-usage-report` | Row and totals show calls, cost and `audioSeconds` |

## Notes for the build

- **Files.** `vam-inference/src`: new `voice.rs`, `voice/wav.rs`. `vam-orchestrator/src`: new `voice_use.rs`,
  `node_voice.rs`, `api/voice.rs`, new `tests/voice_tests.rs`, and the files named above. Also `workflow.rs`,
  `secrets.rs`, `api/mod.rs`, `orchestrator.proto`, `openapi.yaml`, the types in `sdk/typescript`, `vam-e2e`,
  `e2e/docs-features.yaml`. An organization admin in a scenario is `org-administrator`; `org-admin` is the operator.
- **Tables.** `models.unit_prices` (JSON, default `[]`). `node_voice`, one row. `voice_use` as in design section 4,
  with an index on `user_id, at`. The limits count step `hear` only; VI2 has its own.
- **Use what exists.** `authorize_model_change`, `decrypt_secret_for_caller` (GET needs a new lookup that does not
  decrypt), `page_calls::Reply` (but `retryable` false on 504), `proto_to_json_with_defaults`: without it `false` and
  `""` go missing. An unset `last30Days` is then left out, not `null`.
- **Body.** `DefaultBodyLimit::max` on this route only, and take `Result<Bytes, BytesRejection>`, else axum answers
  the 413 itself, too early and not in our shape.
- **Traps.** `send_with_retry` sends again: do not use it. Run the provider call and its count in a spawned task. The
  record's `endpoint` is the chat address. The seed must not write `unit_prices`. The CLI's `merge_model` copies known
  fields only and would drop the list. Fallback candidates are the raw allowed list today: filter in
  `fallback_plan_for_session`. Vercel's token field names are not confirmed: the voice test shows them.
- **Tests.** Provider `mock` needs no key and works only with scripts loaded: `mock-voice-down` fails like a
  provider's 500 with a marker text in it, `mock-voice-silent` hears nothing, `mock-voice-slow` answers late, other
  names answer one fixed sentence. After a scenario that wrote `/v1/node/voice` the runner puts it back to never set
  (`enabled` false, both models empty). Tests reach a stand-in provider through a base address and a time limit that
  only test code can set. Fixtures in `e2e/world/fixtures/voice`: one second, the same with a streaming size
  (`padTo` makes the long ones), two channels, no sound.
- Size M. Tests and clippy run in the thread; no CI before the release PR. No paid call.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | VI-R11 | B | the coordinator for Roshan, with this spec | - | Choice 1. The 60 minutes a day restart at midnight UTC |
| 2026-12-24 | VI-R12 | B | the coordinator for Roshan, with this spec | - | Choice 2. Failed calls count for the minute, and for the day unless the provider surely did not charge |
| 2026-12-24 | VI-R7 | B | the coordinator for Roshan, with this spec | - | Choice 3. The allowed list does not apply to the voice model |
| 2026-12-24 | VI-R4 | B | the coordinator for Roshan, with this spec | - | Choice 4. `allowed` in GET /v1/models is false for a model that can't read text |
| 2026-12-24 | VI-R2 | B | the coordinator for Roshan, with this spec | - | Choice 5. A PUT without `unitPrices` clears the list |
| 2026-12-24 | VI-R6 | B | the coordinator for Roshan, with this spec | - | Choice 6. `live` and `chat` are a 400 until VI4 and VI2 |
| 2026-12-24 | VI-R6, VI-R7 | B | the coordinator for Roshan, with this spec | - | Choice 7. Voice may be turned on while a key is missing |
| 2026-12-24 | VI-R7, VI-R9 | A | the coordinator for Roshan, with this spec | - | `problem` is a sentence; limits are checked after the length; errors carry `errorCode` |
