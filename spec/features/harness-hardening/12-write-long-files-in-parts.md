---
feature: Harness hardening
code: HH (HH12 uses HH-R120 to R139)
lane: harness-hardening (branch fix/harness-hardening)
phase: HH12
title: Write long files in parts
status: shipped (2026-12-16, release harness-hardening HH5-HH9 + HH12, v0.1.0-rc.9)
approved_by: Roshan (owner), decision card in thread "Spec section-by-section file writes (HH12)", 2026-12-15 13:06Z, all four recommended answers
approved_at: 2026-12-15
design: design/harness-hardening-hh12.md (all sections; phase list section 8)
findings: https://claude.ai/artifact/9KpJNngL8r888UZdu5GwME (approved by Roshan 2026-12-15 12:56Z)
tracker: .cursor/workstreams/harness-hardening.md (made at /build)
depends_on: none (builds after HH5 and HH6 merge into the lane)
new_routes: []
changed_routes: []
new_protocol: []
changed_tools:
  - write_file gains optional `append` (boolean). Approved by Roshan 2026-12-15 12:56Z.
locked_decisions_relied_on:
  - No new route, table, proto message or proto field (design sections 3 and 4). The cut-off travels on the existing `ErrorStatus` of `InferenceResponseChunk` with a stable text prefix, like `context_too_long:` (`broker.rs:199`).
  - Repair budget stop text stays `repair_budget_exhausted: N invalid calls in a row to <tool>` (`call_check.rs:26`, `agent.rs:1065`); gap notes and the receipt read it as today.
  - write_file keeps its workspace jail, path checks, owner hand-over and 10 MiB decoded cap per call (FU-R5, FU-R6).
  - Approved deviations (Roshan, 2026-12-15 12:56Z): HB-R11's 4,096 default is replaced; `base` turns on `calls.repairBudget` 3 and `loop.detect` without a benchmark row (harness locked decisions 2 and 3, design/agent-experience.md).
---

# HH12: Write long files in parts

Notes: line numbers are VAM `fix/harness-hardening` at `7098bd0` (same code as `main` `920b09d`).

## Intent

On Beast and Lite, a long `write_file` or a `run` with a big heredoc is cut off at the output
limit, reaches the guest as "not valid JSON", and the model repeats the same huge call for 20+
minutes. HH12 tells the model plainly that its reply was cut off, lets it write a file in parts
with `append`, stops endless retries after 3, removes the 4,096 output limit that causes most
cut-offs, and stops the OpenAI-style stream from dropping pieces that split a character.

## Out of scope

- A note for a cut-off reply with no tool call (plain text): unchanged, tracked for later.
- Ollama's own small output default and a `vam node check` row for it.
- A "write in parts" example in the open-model tool examples (`tools.examples`).
- A `stop_reason` field in `inference.proto` or any new route.
- The Beast and Lite model records at 32,000: Roshan adds them in the model records admin (setup, no code).
- Run token ceilings (HH7) and any change to `open-strong`, `open-small` or `standard` switches.
- Squrell App screens.

## Requirements

### Tools

**HH-R120** WHEN `write_file` is called with `append: true` and exactly one of `content` or
`content_base64` THE SYSTEM SHALL add the bytes to the end of the file (creating it and its parent
folders when it does not exist) and answer `Appended <n> bytes to <path> (now <m> bytes)`; WHEN
`append` is missing or false THE SYSTEM SHALL write the file as today and answer `Wrote <n> bytes to <path>`.
The same jail, path checks, owner hand-over and 10 MiB decoded cap per call apply; a non-boolean
`append` is an invalid argument.
Proves: an-agent-is-told-its-write-was-cut-off-and-writes-in-parts; unit tests in `primitives.rs` (append to an existing file, append creates a missing file, append with `content_base64`, append outside the workspace refused, non-boolean `append` refused)
Status: met

**HH-R121** WHEN the guest describes its built-in tools THE SYSTEM SHALL list `append` (boolean) in
the `write_file` input schema, add to its description "For long files, write about 150 lines per
call: the first call creates the file, later calls add parts with append: true.", and add to the
`run` description "To write a file use write_file, not a heredoc or echo." (shown when `write_file` is offered;
wording from tool-use TU-R201 and TU-R203)
Proves: an-agent-is-told-its-write-was-cut-off-and-writes-in-parts (its mock matches on the offered `write_file` description holding `append: true`); unit test on the descriptions in `primitives.rs` (line 951)
Status: met

### Cut-off signal (host)

**HH-R122** WHEN an OpenAI-compatible stream (gateway, open models, OpenAI) ends with
`finish_reason` `length` after at least one tool call delta THE SYSTEM SHALL send none of that
reply's tool calls, send the reply's usage chunk, and then send one error chunk with code
`OUT_OF_RANGE`, `retryable: true` and message
`output_truncated: the reply stopped at the output limit while writing a call to <tool>; nothing ran`,
where `<tool>` is the last (unfinished) call's name. The usage chunk may come after
`finish_reason`, so the error chunk goes out when the stream ends.
Proves: Unproven (unit tests in `provider.rs` with a local SSE server: one cut-off call; two calls with the cut in the second, so neither is sent and the message names the second; usage chunk comes before the error chunk. The process lane only serves the scripted mock, so the real stream cannot be scenario-tested)
Status: met

**HH-R123** WHEN a Claude (Anthropic) stream holds `tool_use` blocks THE SYSTEM SHALL send its tool
calls only after `message_delta` gives the `stop_reason` (not at `content_block_stop`, `provider.rs:2046`);
WHEN that `stop_reason` is `max_tokens` THE SYSTEM SHALL drop every tool call of the reply and send the
usage and the `output_truncated:` error chunk as in HH-R122. WHEN the stream ends with no
`message_delta` THE SYSTEM SHALL send the held calls at stream end, as today's no-stop-reason case.
Proves: Unproven (unit tests in `provider.rs`: a `tool_use` reply ending in `stop_reason` `tool_use` sends its calls as today; the same reply ending in `max_tokens` sends no call and the error chunk; a stream with no `message_delta` still sends its calls; reason as HH-R122)
Status: met

**HH-R124** WHEN a stream ends with any other finish or stop reason, or with none, THE SYSTEM SHALL
send its tool calls and text as today, and WHEN a cut-off reply holds no tool call THE SYSTEM SHALL
keep its text as today (no error chunk).
Proves: Unproven (unit tests in `provider.rs`: `finish_reason` `tool_calls`, `stop`, missing; `length` with text only); existing tool-loop scenarios stay green
Status: met

**HH-R125** WHEN the broker passes on an `output_truncated:` error chunk THE SYSTEM SHALL not move the
request to a fallback model (the fallback pick, `broker.rs` ~675-700, excludes it), end the exchange
the way any failed stream ends it (abort, not a finished exchange), and count the reply's tokens
toward the run's spend and receipt as for any other reply. The prefix is one shared constant
(`OUTPUT_TRUNCATED = "output_truncated"`) in `vam-spec`, read by both vamd and the guest.
Proves: three-cut-off-writes-stop-the-run-with-a-clear-reason (the receipt shows the cut-off replies' tokens); unit tests in `broker.rs` (an `output_truncated` chunk with a fallback plan set does not try a candidate; the exchange observer sees an abort)
Status: met

### Guest

**HH-R126** WHEN the guest receives an `output_truncated:` error chunk THE SYSTEM SHALL keep the run
going and add, as a `user` message with no assistant tool-call message before it (a dropped call
has no call id, so a tool result would be refused by the provider), the note
`Your last reply was cut off at the output limit while writing the arguments for <tool>. Nothing ran and nothing was written. Write long files in parts of about 150 lines: write_file for the first part, then write_file with append: true for each next part.`,
and count one invalid call to `<tool>` toward `calls.repairBudget` (the same streak as an unparsable
call, so 3 in a row stop the run with today's `repair_budget_exhausted:` text). The loop detector is
not fed (it needs the call's arguments, which were dropped). In job mode the chunk ends job mode as
any failed job request does today (LV-R24) and the note goes to the main loop.
Proves: an-agent-is-told-its-write-was-cut-off-and-writes-in-parts; three-cut-off-writes-stop-the-run-with-a-clear-reason; unit test in `agent.rs` (the request after a cut-off ends with the note as a `user` message and holds no orphan tool message)
Status: met

### Output limit (OpenAI-compatible path)

**HH-R127** WHEN an OpenAI-compatible request's model entry has `max_output_tokens` above 0 THE
SYSTEM SHALL send `max_tokens` as today (the request's cap when smaller, else the entry's); WHEN the
entry has no cap THE SYSTEM SHALL send the request's own cap when above 0, otherwise no `max_tokens`
at all, unless HH-R128 has marked that provider and model, in which case it SHALL send 16,000. The
Claude path is unchanged (16,000 default, HB-R11).
Proves: Unproven (unit tests in `provider.rs` replacing `openai_compatible_keeps_4096_without_a_cap` (line 3102): entry cap 32,000 sends 32,000; no entry cap sends no `max_tokens`; marked model sends 16,000; request cap 2,000 sends 2,000)
Status: met

**HH-R128** WHEN an OpenAI-compatible request sent without `max_tokens` is answered 400 or 422 with a
body that names `max_tokens` THE SYSTEM SHALL mark that provider and model in memory until vamd
restarts and send the same request once more with `max_tokens` 16,000; WHEN that second request
also fails THE SYSTEM SHALL pass the error on as today. Nothing is written to disk.
Proves: Unproven (unit tests in `provider.rs` with a local server: first answer 400 naming `max_tokens`, second request carries 16,000 and the next request for that model starts at 16,000; a 400 not naming `max_tokens` is not retried; a second failure is returned)
Status: met

**HH-R129** WHEN an OpenAI-compatible stream delivers a network piece that ends inside a multibyte
character THE SYSTEM SHALL keep the raw bytes and decode only whole lines, so the character arrives
whole and no piece is dropped (replacing the per-piece `from_utf8` at `provider.rs:936`).
Proves: Unproven (unit test in `provider.rs`: a local server sends `₹` and an em dash split across writes inside a text delta and inside tool arguments; the text and the parsed arguments match the original)
Status: met

### Default profile

**HH-R130** WHEN a run resolves profile `base` (named or by default through `resolve`) THE SYSTEM
SHALL use `calls.repairBudget` 3 and `loop.detect` true, record `base` as version `0.1.2`, and leave
every other switch and the `open-strong` and `open-small` profiles as they are. Only
`profile_base()` changes (`harness.rs:522`); `Harness::default()` stays as today, so a stored run
with no harness record (`from_inputs`, `harness.rs:714`) keeps today's switches. The pinned `base`
digest test (`harness.rs:1410`) and the tests that assert `base` equals `Harness::default()` or
version 0.1.1 are updated and say why.
Proves: three-cut-off-writes-stop-the-run-with-a-clear-reason (no harness override in the run); unit tests in `harness.rs` (base switches, version, digest; open profiles' digests unchanged; `from_inputs(None)` unchanged)
Status: met

### Test support

**HH-R131** WHEN a mock script reply has `stop: "length"` and a `toolCall` THE SYSTEM SHALL have the
mock provider send the reply's usage (estimated as for any reply) and then the `output_truncated:`
error chunk of HH-R122 instead of the calls; WHEN `stop` is set on a reply with no tool call, or to
any other value, THE SYSTEM SHALL refuse the script when it loads. Mock scripts only; no real
provider reads it.
Proves: Unproven (unit tests in `mock_script.rs`: parsed; refused without a tool call; refused for another value; emits usage then the error chunk with code `OUT_OF_RANGE`); both new scenarios use it
Status: met

## Unchanged on purpose

Design section 6 rows that stay as today: a provider error after the one 16,000 resend, an older
guest image getting the new chunk (fails the step as any provider error; the node rollout ships both
together), crash, timeout, revoked agent, deleted Space. `append` has a 10 MiB cap per call and no
total file-size cap of its own (the workspace's limits apply as today).

## New scenarios (W0)

Both use the mock field of HH-R131.

- `an-agent-is-told-its-write-was-cut-off-and-writes-in-parts`: `needs: process`, given
  `agent-with-file-tools`. On the `e2e-step:` start message the mock sends a `write_file` for `report.md`
  with `stop: "length"` (that rule matches only while the last message is the user's request).
  When the last message holds `cut off at the output limit`, it writes part 1 with `write_file`, then
  part 2 with `append: true`, then answers `done`. `then`: run succeeded; a tool message holds
  `Appended`; reading `report.md` gives part 1 followed by part 2. Guards:
  `vam:crates/vam-runtime/src/agent.rs`, `vam:crates/vam-runtime/src/primitives.rs`,
  `vam:crates/vam-inference/src/mock_script.rs`.
- `three-cut-off-writes-stop-the-run-with-a-clear-reason`: `needs: process`, given
  `agent-with-builtins`, no `harness` in the chat step. The mock always sends a cut-off `write_file`. `then`:
  run failed with `repair_budget_exhausted: 3 invalid calls in a row to write_file`; the run's
  receipt shows tokens above 0. Guards: `vam:crates/vam-runtime/src/agent.rs`,
  `vam:crates/vam-spec/src/harness.rs`, `vam:crates/vam-inference/src/broker.rs`.

Existing scenarios: `base` now stops a run after 3 invalid calls in a row and turns on the loop
detector. A scenario whose mock repeats invalid calls 3+ times or repeats the same call may change
outcome; /build lists them in W0 and pins the old switches in that scenario's `harness:` only where
its subject is not the repair budget, never by changing its `then`.

## Spec changes to earlier phases (declared)

| Earlier requirement | Change | Class | Approval |
|---|---|---|---|
| HB-R11 (harness-basics 1) | OpenAI-compatible body with no entry cap and no request cap sends no `max_tokens` (16,000 once refused) instead of 4,096 (HH-R127, R128). | B | Roshan, 2026-12-15 12:56Z (findings card) and 12:59Z (design card) |
| Harness locked decisions 2 and 3 (design/agent-experience.md) | `base` 0.1.2 turns on `repairBudget` 3 and `loop.detect` without a benchmark row (HH-R130). | B | Roshan, 2026-12-15 12:56Z |
| Design HH12 section 4 ("the note ... as the result of the dropped call") | The note is a `user` message, since a dropped call has no call id; the loop detector is not fed (HH-R126). Same words, same effect. | A | Spec author; shown to Roshan with this spec |
| FU-R5, FU-R6 (file-update 1) | `write_file` gains optional `append`; old calls unchanged (HH-R120). | B (tool shape) | Roshan, 2026-12-15 12:56Z |

The HB-R11 text edit goes into `spec/features/harness-basics/1-measure-and-room.md` in the same
commit as this spec's approval, with a line in that file's change table.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-15 | HB-R11 (harness-basics 1) | B | Roshan | spec commit (no PR) | No default 4,096 on the OpenAI-compatible path; 16,000 once refused. |
| 2026-12-24 | HH-R121 | B | coordinator for Roshan | tool-use TU2 | The `run` sentence has new words, and needs `write_file` (TU-R201, TU-R203). |
