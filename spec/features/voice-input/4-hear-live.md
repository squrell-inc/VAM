---
feature: voice-input
code: VI
lane: feat/voice-input
phase: VI4
title: VAM hears live
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the project coordinator, under Roshan's delegation of 2026-12-24 19:31Z (all eight choices as recommended)
approved_at: 2026-12-24
spec_page: https://claude.ai/artifact/CsKfUaFKWF5p7JbU53crWu
design: design/voice-input.md (sections 2, 5, 6 and 7, the live parts; questions 1 and 3)
scope: https://claude.ai/artifact/7BhdVizqDujSSjmSjSgCdJ
tracker: this file
depends_on: VI1 (1-hear-a-recording.md)
new_routes:
  - GET /v1/voice/live (a WebSocket)
changed_routes:
  - PUT /v1/node/voice (takes `hearAs` `live`, and the new field `recordModel`)
  - GET /v1/node/voice (one more `problem`, and `recordModel`)
  - POST /v1/voice/transcribe (while `hearAs` is `live` it uses `recordModel`)
new_dependencies: # approved by Roshan, 2026-12-25 18:44Z. No crate that is new to the project
  - axum's `ws` feature in vam-orchestrator (brings tokio-tungstenite 0.29)
  - tokio-tungstenite in vam-inference, and in vam-e2e for the test step (today only in brokers/vam-notify, 0.30)
locked_decisions_relied_on:
  - Live text starts with Vercel only (design question 1).
  - The live path, and no other, takes the sign-in in the protocol header (design question 3).
  - The sound goes through VAM, and neither sound nor words are ever stored (scope).
  - Prices come only from records, and provider hosts are fixed (as in VI1).
---

# VI4: VAM hears live

## Intent

While a person speaks, the app sends the sound to VAM and gets the words back as they come. VAM opens the live
connection to Vercel with the right key, and keeps the same limits, counting and privacy as for a recording.

## Out of scope

- Anything in the app, nginx or its safety rules (VI5). The fix step (VI2) runs after `done`, unchanged.
- Live with OpenAI or OpenRouter directly, automatic reconnect, language hints, names sent to the voice model.
- Changes to recordings (VI1), except VI-R402, VI-R419 and VI-R420.

## Shapes

**Opening.** `GET /v1/voice/live`, no query, no body. Desktop sends the usual `Authorization` header. A browser
can't, so it offers two protocols, and VAM answers with the first one only:

```text
Sec-WebSocket-Protocol: vam-voice.v1, vam-auth.<the sign-in token>
```

Desktop may leave the protocols out; then the reply names none.

**Sound**: binary pieces of raw 16-bit little-endian sound, 16,000 Hz, one channel, no WAV header. One piece is 2 to
65,536 bytes and an even number. The app sends about 10 a second, 3,200 bytes each.

**Messages** are JSON text:

| Direction | Message |
|---|---|
| App to VAM | `{"type":"stop"}` |
| VAM to app | `{"type":"ready","maxSeconds":300}` |
| VAM to app | `{"type":"text","text":"Please check the deploy","tail":" for ser"}` |
| VAM to app | `{"type":"done","text":"Please check the deploy for Seraphs today.","seconds":12}` |
| VAM to app | `{"type":"error","code":"voice_minute_limit","message":"…","retryAfterSeconds":40}` |

`retryAfterSeconds` is there only for the two time limits. After `done` VAM closes with 1000, after `error` with 1011.

| `code` | When | `message` |
|---|---|---|
| `voice_not_ready` | VI-R401, VI-R402 | the `problem` sentence, or `Voice is set to recordings, not live.` |
| `live_already_open` | VI-R406 | `You are already speaking in another window or device.` |
| `live_server_full` | VI-R406 | `Too many people are speaking right now. Try again in a moment.` |
| `voice_minute_limit` | VI-R407 | `You have made 10 recordings in the last minute. Try again in a moment.` |
| `voice_day_limit` | VI-R407 | `You have used your 60 minutes of voice for today.` |
| `bad_message` | VI-R409 | `VAM could not read what the app sent.` |
| `no_sound` | VI-R410 | `No sound arrived for 10 seconds.` |
| `signed_out` | VI-R411 | `You are no longer signed in.` |
| `voice_provider_failed`, `voice_too_slow` | VI-R415 | as in VI-R14 |
| `voice_unavailable` | VI-R407, VI-R411 | `Voice is not available right now.` |

## Requirements

### The setting

**VI-R400** WHEN `PUT /v1/node/voice` carries `hearAs` `live` THE SYSTEM SHALL take it, under all other rules of
VI-R6. This replaces VI-R6's refusal of `live`. (`chat` is VI2's.)
Proves: a-person-sees-words-while-speaking (new)
Contract: openapi and proto `NodeVoice.hearAs`, `PutNodeVoiceRequest.hearAs` (value `live`)
Status: met

**VI-R401** WHEN `hearAs` is `live` and the voice model's provider is not `vercel` (or `mock` on a scripted test
server) THE SYSTEM SHALL give the `problem` `Live words do not work with <provider> yet.` It takes the place of the
provider line in VI-R7. So `enabled` true with such a model is a 400 with that sentence.
Proves: live-refusals-say-why (new); (Rust unit test: `node_voice.rs` `live_works_with_vercel_only`)
Contract: openapi `NodeVoice.problem` (text)
Status: met

**VI-R402** WHEN the live route is called while `hearAs` is not `live` THE SYSTEM SHALL refuse with `voice_not_ready`; a
`problem` comes first. WHILE `hearAs` is `live` THE SYSTEM SHALL serve `transcribe` as in VI1, with the model of
`recordModel` in place of `hearModel`, also for the key, the count and the price. The app uses this when live stops.
When that model refuses recordings, the answer is VI-R14's 502 and VI-R15's log line names the model, the provider and the
status, so an admin can find the cause.
Proves: live-refusals-say-why, a-recording-is-taken-while-live (both new)
Contract: openapi `POST /v1/voice/transcribe` (description)
Status: met

**VI-R419** WHEN `PUT /v1/node/voice` carries `recordModel`, a model record id, THE SYSTEM SHALL save it when `hearAs` is
`live`, and save it as empty otherwise. A left-out one is empty. With `enabled` true and `hearAs` `live` it is a 400, and
nothing is saved, when it is empty (`Choose a model for recordings too.`) or has any problem of VI-R7 except a missing
key. It may use another provider than the live model, and it may be the same record. GET gives it back. WHILE `hearAs` is
`live`, `problem` is that of `hearModel`, or else that of `recordModel`, where an empty one gives the sentence above. So
`ready` means that both can be used.
Proves: a-recording-is-taken-while-live (new); (Rust unit test: `node_voice.rs` `live_needs_a_model_for_recordings`)
Contract: openapi and proto `NodeVoice.recordModel`, `PutNodeVoiceRequest.recordModel` (new)
Status: met

**VI-R420** WHEN the day limit is checked for a recording while `hearAs` is `live` THE SYSTEM SHALL not count (a) the seconds
an open live connection of the same person holds, and (b) the seconds of that person's last live connection when it ended
without `done` in the last 10 minutes. (b) counts for one recording only, and is forgotten at a restart. A `done` ends (b) only once the app has answered the
close, so words that never reached it are forgiven too; a connection that sent no sound is not that last one. All rows
stay, so the usage report shows everything. Without this rule a dropped live call could use up the day and block the
recording of the same words. The minute limit has no exception, because it only makes the person wait.
Proves: (Rust test: `voice_live_tests.rs` `a_dropped_live_call_never_blocks_its_recording`)
Status: met

### Opening

**VI-R403** WHEN a request for `/v1/voice/live` has no `Authorization` header and offers exactly one `vam-auth.<token>`
protocol THE SYSTEM SHALL treat the token as `Authorization: Bearer <token>`, for sign-in, key limits and
the limit per address alike. With an `Authorization` header, that one is used and `vam-auth.` is ignored. With two or
more `vam-auth.` entries and no header: 401. `vam-auth.` without `vam-voice.v1` beside it is a 400, because VAM could then
choose no protocol and the browser would drop the connection. On every other path `vam-auth.` means nothing, so the answer there stays 401.
A token in the address is never read.
Proves: a-browser-signs-in-to-live-and-nothing-repeats-the-token (new); (Rust test: `voice_live_tests.rs`
`the_protocol_sign_in_works_on_the_live_path_only`)
Contract: openapi `GET /v1/voice/live` (description, security)
Status: met

**VI-R404** WHEN VAM answers or logs anything about such a request THE SYSTEM SHALL never include the token. Every
`vam-auth.` entry is taken out of the request before any log, trace, limit or sign-in code sees it. The reply names
`vam-voice.v1` when the app offered it, and never another protocol. This holds for refused requests and at every log
level.
Proves: a-browser-signs-in-to-live-and-nothing-repeats-the-token (new); (Rust test: `voice_live_tests.rs`
`the_token_is_in_no_log_and_no_reply_at_trace_level`, for an accepted, a refused and an unknown sign-in)
Status: met

**VI-R405** WHEN the route is called THE SYSTEM SHALL answer in plain HTTP, before any connection, the first of these that
holds: 401 without a working sign-in or with a run grant; 429 for the limit per key or address; 403 for an App key; 400 when
it is not a proper WebSocket request, or when VI-R403 says so; 503 while draining; 403 without `runs:write`. WHEN these pass THE SYSTEM SHALL accept the connection and give every later refusal as an `error`
message, because a browser can't read the status or body of a refused WebSocket.
Proves: live-refusals-say-why (new); an-app-key-cannot-use-voice (VI1's, extended to this route);
(Rust test: `voice_live_tests.rs` `a_run_grant_and_a_plain_get_are_refused_before_the_connection`)
Contract: openapi `GET /v1/voice/live` (101, 400, 401, 403, 429, 503)
Status: met

**VI-R406** WHEN the connection is accepted THE SYSTEM SHALL check in this order and stop at the first failure:
ready and fitting (VI-R401, VI-R402), one live connection per person, 20 on this server, minute limit, day limit. The
two counts are in memory, taken in one step, and given back however the connection ends.
Proves: live-refusals-say-why, a-second-live-connection-is-refused (both new);
(Rust unit test: `voice_live.rs` `places_are_taken_once_and_always_given_back`, with the 21st)
Status: met

**VI-R407** WHEN the limits are checked THE SYSTEM SHALL use those of VI-R11, counting live and recordings together,
and insert the `voice_use` row (step `hear`, `ok` 0) in the same step as in VI-R12. The length is not known yet, so the
row first holds this connection's most seconds: 300, or what is left of the 3,600 if less. That number is `maxSeconds`.
With nothing left: `voice_day_limit`. At the end the row gets the real seconds (VI-R416). If VAM crashes in between, the
held seconds stay counted for that day and the call is missing from the usage report. If the write fails: `voice_unavailable`, and no provider is called.
Proves: live-and-recordings-share-the-minute-limit (new); (Rust unit tests: `voice_use.rs`
`a_live_connection_holds_its_most_seconds_and_gives_back_the_rest`, `the_last_40_seconds_of_the_day_are_the_limit`)
Status: met

**VI-R408** WHEN all checks pass THE SYSTEM SHALL connect to the provider and send `ready` once that connection is open
and its start message is sent, within 10 seconds, else `voice_too_slow`. Sound that arrives before `ready` is kept,
up to 1 MiB, and passed on after it; VAM reads no further until then. So an app that closes in this time is noticed at once.
Proves: a-person-sees-words-while-speaking (new); (Rust test: `voice_live_tests.rs` `early_sound_is_kept`)
Status: met

### While speaking

**VI-R409** WHEN a sound piece arrives THE SYSTEM SHALL pass it on unchanged and in order, before it reads the next.
WHEN a message is not a sound piece as in Shapes and not `stop` THE SYSTEM SHALL end with `bad_message`. Pings are answered.
Sound and messages after `stop` are ignored. Sound may come faster than speech, so the app can catch up after `ready`.
Proves: a-person-sees-words-while-speaking, live-refusals-say-why (both new); (Rust test: `voice_live_tests.rs`
`pieces_arrive_whole_and_in_order`; a table of bad messages)
Status: met

**VI-R410** WHEN the sound reaches `maxSeconds`, or 330 seconds have passed since `ready`, THE SYSTEM SHALL drop any
sound past that and go on as if `stop` had come. WHEN no sound arrives for 10 seconds, counted from `ready` and before
`stop`, THE SYSTEM SHALL end with `no_sound`. WHEN the app takes no message for 10 seconds, or does not answer the close
in that time, THE SYSTEM SHALL drop the connection as in VI-R414.
Proves: (Rust tests with a short clock: `voice_live_tests.rs` `the_longest_recording_ends_with_done`,
`silence_from_the_app_ends_the_connection`, `an_app_that_stops_reading_is_dropped`)
Status: met

**VI-R411** WHILE a connection is open THE SYSTEM SHALL check every 15 seconds that the sign-in that opened it still
works, belongs to the same person, and still has `runs:write`, as `GET /v1/stream` does. If not, or if this can't be
checked, it ends with `signed_out`, so at most 30 seconds after the sign-in was removed. A login that runs out or is
renewed ends it too: the app must open with a login that has at least 6 minutes left (VI5). WHEN VAM starts to shut down
THE SYSTEM SHALL end every open connection with `voice_unavailable` within 1 second and save its seconds.
Proves: (Rust tests with a short clock: `voice_live_tests.rs` `a_removed_sign_in_ends_the_connection`, for a revoked
key, a deactivated person and a renewed login; `a_shutdown_ends_and_counts_open_connections`)
Status: met

**VI-R412** WHEN the provider sends words THE SYSTEM SHALL send a `text` message with all words so far, not only
new ones, at most 10 a second, always including the latest state, and none when nothing changed. The app replaces what
it shows. The words are kept by segment, in the order the segments first came. A part without `id` belongs to the
newest segment that is not final, or starts a new one. A part for a segment that is already final is ignored.

| Provider's part | Effect |
|---|---|
| `transcript-delta` | Added to the segment's settled words; its uncertain words go |
| `transcript-partial` | Replaces the segment's uncertain words |
| `transcript-final` | Replaces everything in the segment; the segment is final |

`text` is the settled words of all segments, `tail` the uncertain ones. Segments are joined with one space unless there
is already one, and `tail` starts with that space itself, so the app shows `text` + `tail` as they are. Both are always
there and may be empty. Unknown parts, binary messages, and parts that are not readable or have a wrong type are ignored.
Proves: a-person-sees-words-while-speaking (new); (Rust unit test: `voice/live.rs`
`parts_become_text_and_tail`, a table with the orders Google, AssemblyAI and OpenAI models give)
Status: met

### The end

**VI-R413** WHEN `stop` comes THE SYSTEM SHALL tell the provider that the sound is over and wait for its `finish`, at most 15
seconds, else `voice_too_slow`. WHEN `finish` comes, also before `stop`, THE SYSTEM SHALL send `done` with its
text, or with all words so far (`text` and `tail`) when it is empty, blanks at both ends removed. `seconds` is as in VI-R416.
Silence is `"text":""`. With `stop` and no sound at all, VAM sends `done` with empty text and 0 seconds and does not wait.
Proves: a-person-sees-words-while-speaking (new); (Rust test: `voice_live_tests.rs` `an_empty_finish_uses_the_words_so_far`,
`stop_without_sound_is_done`)
Status: met

**VI-R414** WHEN the app closes or drops the connection before `done`, also before `ready` or after `stop`, THE SYSTEM SHALL close the provider's connection
at once, without the end-of-sound message, throw the words away, and count the call (VI-R416).
Proves: a-cancelled-live-call-is-still-counted (new)
Status: met

**VI-R415** WHEN VAM connects to Vercel THE SYSTEM SHALL use the protocol of Vercel's own SDK (`@ai-sdk/gateway`
4.0.180):

- `wss://ai-gateway.vercel.sh/v4/ai/transcription-model?ai-model-id=<the record's modelName>`, with the headers of
  VI-R13 for Vercel, the key also as protocol `ai-gateway-auth.<key>` after `ai-gateway-transcription.v1`. The key is chosen as in
  VI-R13. Redirects are not followed.
- First `{"type":"transcription-stream.start","inputAudioFormat":{"type":"audio/pcm","rate":16000}}`, then the
  sound as binary, then `{"type":"transcription-stream.audio-done"}`.
- Back come JSON parts: those of VI-R412, `finish` with `text` and maybe `usage`, and `error`.

A refused or lost connection, an `error` part, a close without `finish`, a message over 1 MiB, or a send that is stuck for 10
seconds is `voice_provider_failed`. A refusal with 401, 403 or 429, or an `error` part of type `authentication_error`, `forbidden` or
`rate_limit_exceeded`, gets the matching sentence of VI-R14; all else gets its general one. The provider's
own text, the key and the address are never passed on. VAM never connects a second time by itself.
Proves: a-failing-live-model-gives-a-plain-error (new); (Rust tests with a local stand-in server: `voice/live.rs`
`vercel_gets_its_own_protocol`, `each_live_failure_has_a_fixed_text`)
Unproven: that the real gateway takes this; a wrong key gives the expected 401 (24 December 2026), and the rest needs
the voice test.
Status: met

### Counting and privacy

**VI-R416** WHEN a connection that got its row ends THE SYSTEM SHALL save its seconds: the bytes sent to the provider / 32,000,
rounded up. `ok` is 1 when at least one piece was sent and the provider did not fail. So a call the person cancelled, a
lost app, `no_sound`, `bad_message`, `signed_out` and a shutdown are in the usage report, because the provider
charges for them; `voice_provider_failed` and
`voice_too_slow` are not, as in VI-R16, but their seconds still count for the day. The cost is worked out as in VI-R17,
with tokens from `finish` when it has them. If saving fails, it is logged and the app still gets `done`.
Proves: a-cancelled-live-call-is-still-counted (new), voice-calls-are-in-the-usage-report (VI1's, extended);
(Rust unit test: `voice_use.rs` `each_live_ending_is_counted_right`)
Status: met

**VI-R417** WHEN live sound is handled THE SYSTEM SHALL keep VI-R15 as it is: sound and words only in memory, only
while the connection is open, and in no log at any level, also not in the logs of the WebSocket library. The provider
key is held to the same rule.
Proves: (Rust test: `voice_live_tests.rs` `sound_words_and_keys_are_in_no_log_and_no_table_at_trace_level`, after a good
and a failed call)
Status: met

**VI-R418** WHEN someone reads the docs on the API THE SYSTEM SHALL describe the route, the messages, codes and limits, the
browser sign-in, and what a proxy in front must do (pass on the upgrade, and not log the protocol header).
Proves: documents; checked in the wave PR review and by the docs lint
Status: met

## New scenarios

All `needs: process`, written first as `pending`. Voice records use provider `mock`, read `audio`, make `text`.

| Scenario | What it shows |
|---|---|
| `a-person-sees-words-while-speaking` | An admin sets `live`. A member opens, gets `ready` with 300, sends two seconds in pieces, gets `text` with a `tail`, sends `stop`, gets `done` with 2 seconds |
| `live-refusals-say-why` | Voice off, set to recordings, an `openai` record, an odd-sized piece: each code and sentence. No sign-in is a plain 401 |
| `a-recording-is-taken-while-live` | Live without `recordModel` is a 400 and nothing is saved. With it, a member's recording gives the words of the second model, and the usage report counts it there |
| `a-browser-signs-in-to-live-and-nothing-repeats-the-token` | Sign-in by protocol works; the reply names only `vam-voice.v1`; the server log lacks the token; the same header on `/v1/me` is a 401 |
| `a-second-live-connection-is-refused` | The second gets `live_already_open`; after the first ends it works |
| `live-and-recordings-share-the-minute-limit` | Ten calls of both kinds, then `voice_minute_limit` with `retryAfterSeconds` |
| `a-cancelled-live-call-is-still-counted` | One second sent, then closed without `stop`: the usage report shows it |
| `a-failing-live-model-gives-a-plain-error` | `voice_provider_failed` with VAM's sentence, without the marker text of the mock |

## Notes for the build

- **Files.** New: `vam-inference/src/voice/live.rs` (Vercel, the mock, parts to words), `vam-orchestrator/src/voice_live.rs`
  (places, clock, the loop), `api/voice_live.rs`, `tests/voice_live_tests.rs`. Changed: `node_voice.rs`,
  `voice_use.rs`, `api/voice.rs`, `bin/vamd.rs` (shutdown), `api/mod.rs`, `vam-telemetry` `subscriber.rs`, `openapi.yaml`, `sdk/typescript` types,
  `vam-e2e` (a `voice-live` step), `e2e/docs-features.yaml`.
- **Sign-in.** One outermost layer, outside `TraceLayer` and `ip_layer`, for this path only: it moves the token into
  `Authorization` (marked sensitive) and rewrites the protocol header. Then sign-in, both rate limits and App key refusal
  work untouched. `rate_limit.rs` and `stream.rs` read `Authorization` themselves. Reuse `stream::still_valid`.
- **Library logs.** tungstenite writes the whole handshake, key included, and every message at `trace`. Neither
  `RUST_LOG=trace` nor a directive for that crate may bring them back: cap `tungstenite` and `tokio_tungstenite` in the
  subscriber itself, not in the default filter. The two
  `trace` tests must capture through that same exported filter with `RUST_LOG=trace,tungstenite=trace`, else they prove nothing.
- **Connecting.** Preferred: do the upgrade with `reqwest` (HTTP/1.1 only, bundled roots, no redirects, then
  `Response::upgrade`) and hand the stream to `WebSocketStream::from_raw_socket`. That keeps proxy settings and roots
  the same as for every other provider call and gives the refusal's status. Check `Sec-WebSocket-Accept`.
- **One library version.** axum 0.8.9 is the newest and needs tokio-tungstenite 0.29. Use 0.29 in the new places too, and
  move `brokers/vam-notify` from 0.30 to 0.29 if it builds and its tests pass with only the version line changed. If not,
  leave the broker on 0.30 and keep two versions; do no more work for it.
- **Loop.** One task per connection, waiting on app, provider and clock. No unbounded queue: a slow provider slows the app's
  sound. Give back the place and settle the row in one guard that also runs on panic.
- **Clock and stand-in** are set only by test code, as in VI1. TLS serving already allows upgrades (axum-server 0.9).
- **Mock.** `mock-voice-down` fails after the first piece with a marker text, `mock-voice-silent` finishes empty, `mock-voice-slow`
  never finishes, other names give a delta and a partial on the first piece, and a final and `finish` only after the end of the sound.
- **For VI5.** Record from the press, send what waited after `ready`. Open with a login that has 6 minutes left. Replace the shown
  words on every `text`. nginx must pass the upgrade on this path. A browser sees no reason for a refused opening (VI-R405).
- Size M. Tests and clippy run in the thread; no CI before the release PR. No paid call.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | VI-R405, VI-R406; design section 5, "Errors" | B | the coordinator for Roshan, with this spec | - | Choice 1. After sign-in, refusals are `error` messages, not 412 or 429 |
| 2026-12-24 | VI-R407, VI-R408 | B | the coordinator for Roshan, with this spec | - | Choice 2. New fields `maxSeconds` and `retryAfterSeconds`, and the list of codes |
| 2026-12-24 | VI-R402; VI1 `transcribe` | B | the coordinator for Roshan, with this spec | - | Choice 3. A route that does not fit the setting is refused. Taken back for `transcribe` by the next line |
| 2026-12-24 | VI-R402, VI-R419 (new); VI1 `NodeVoice` | B | the coordinator for Roshan, 2026-12-24 20:33Z | - | From VI5. Live needs a second model, for recordings, so that nothing said is lost when live stops. New field `recordModel`, chosen by the coordinator, not by Roshan himself |
| 2026-12-24 | VI-R420 (new); VI-R11 | B | the coordinator for Roshan, 2026-12-24 20:33Z | - | From VI5. The day limit does not block the recording of a dropped live call |
| 2026-12-24 | VI-R407 | B | the coordinator for Roshan, with this spec | - | Choice 4. Up to 300 seconds of the day are held while a person speaks |
| 2026-12-24 | VI-R416 | B | the coordinator for Roshan, with this spec | - | Choice 5. Cancelled live calls are in the usage report |
| 2026-12-24 | VI-R411 | B | the coordinator for Roshan, with this spec | - | Choice 6. A renewed or ended login ends the connection |
| 2026-12-24 | new_dependencies | B | the coordinator for Roshan, with this spec | - | Choice 7. The coordinator's pick, not Roshan's word: **Roshan confirms both before release** |
| 2026-12-24 | VI-R408, VI-R410, VI-R413 | B | the coordinator for Roshan, with this spec | - | Choice 8. 10 s to connect, 10 s without sound, 15 s for the last words, 330 s in total |
| 2026-12-24 | VI-R400, VI-R401; VI-R6, VI-R7 | B | the coordinator for Roshan, with this spec | - | `live` is taken and has its own provider line, as planned in VI1 |
| 2026-12-25 | VI-R420 | A | found in the review of PR 536; the coordinator is told | 536 | When (b) ends, made exact: `done` must have reached the app, and a try without sound does not replace the lost call |
| 2026-12-25 | new_dependencies | - | Roshan, 2026-12-25 18:44Z | - | Choice 7 is confirmed: Roshan approved the voice libraries. For voice only; using them elsewhere is brainstormed separately |
