# Workstream: Live answers in the chat

```yaml
status: shipped
slug: live-stream
current_phase: LS3
branch: feat/live-stream
design_docs:
  - design/live-stream.md
specs:
  - spec/features/live-stream/1-live-answer-text.md
```

## Goal

The person who starts a chat run sees the answer appear while the model writes it: secrets masked, helper text
and tool calls left out, nothing extra saved. Done when LS1 to LS3 are verified and released, node first.

## Out of scope

- The spec's "Out of scope": `task_complete` answers, a new rule for JSON tool calls, masking saved answers,
  live text for pages, job steps, the CLI and shared Apps.
- Any change in `crates/vam-runtime`; a new route, table or setting; a new guest image.

## Locked decisions

By pointer; do not re-litigate here.

1. `design/live-stream.md` sections 3 to 8 and questions 1 to 4; the spec's `locked_decisions_relied_on`.
2. Wave PRs run no CI (owner). The wave agent runs the local checks in the wave table; a separate Sonnet reviewer
   checks the PR against the spec. CI runs on the release PR into `main`.
3. One wave at a time. Commits: DCO sign-off, no AI trailers.

## Status legend

`[ ]` not started · `[~]` in progress · `[x]` done (code + tests, or merged)

## Phases

| Phase | Name | Repo | Depends on | Plan |
|---|---|---|---|---|
| LS1 | VAM sends live answer text | VAM | none | built and verified 2026-12-25, not released |
| LS2 | The web app shows it | app | LS1 | built and verified 2026-12-25, not released |
| LS3 | The desktop app shows it | app | LS2 | built and verified, below |

### Phase LS1: VAM sends live answer text

**Goal:** `GET /v1/stream` carries `reply.delta` for the main answer of the caller's own chat runs.
**Spec:** `spec/features/live-stream/1-live-answer-text.md` (LS-R1 to LS-R22).
**Depends on:** none.
**Plan:** approved by the owner 2026-12-24 (card in thread "Build live answer streaming (LS1)"), Q1 and Q2 at their defaults.
**Exit:** all 22 requirements verified; 7 new scenarios active and green; 4 existing ones green;
`git diff origin/main -- crates/vam-runtime` shows nothing from this lane.

Line numbers are from `02f5007`; search by name if they moved. [V] = verified by reading the code, [I] = inferred.
No cargo build or test ran while planning. One thing was run: a throwaway Python model of the masking method (see LS-1.1).

#### Scenario delta (wave 0)

All are new, `layer: process`, `pending` with `expectFail {step, class: product}`. All are red today for one reason: no
`reply.delta` exists, so the `stream-text` step that expects the main text times out. The "never live" ones must therefore
also assert the positive main text, or they would pass today. All turn green in W2.

| Scenario | Requirements | Given (existing world pieces) | Checks |
|---|---|---|---|
| `an-answer-arrives-live-while-it-is-written` | R1, R2 | `org-member`, `agent-plain` | several pieces, no `id`, `at` joins, all before the run ends |
| `text-before-a-tool-call-arrives-before-the-tool-step` | R3, R7, R15 | `org-member`, `agent-with-builtins` | first text complete before `tool.invoked`; the second text has a larger `reply`; no call name or argument |
| `a-reopened-stream-gets-the-answer-from-its-beginning` | R16 | `org-member`, `agent-plain` | close mid-answer, reopen: same `reply`, from `at` 0 |
| `a-helper-agents-text-is-not-live` | R5 | `org-member`, `agent-that-delegates-without-asking` | assistant's text live; the helper's marker absent |
| `job-steps-and-reasoning-are-never-live` | R6, R7 | `org-member`, agent with `loop: {jobMode: long, jobMinSteps: 2}` as in `a-long-plan-runs-step-by-step-in-job-mode` | main answer live; step and reasoning markers absent |
| `a-stored-secret-in-a-live-answer-is-masked` | R9 | `org-member`, `agent-plain`; `identity-request` puts a user secret with a fixed dummy value | text equals the `***` form; no part of the value |
| `a-tool-call-written-as-text-runs-and-stays-hidden` | R12 | `org-member`, `agent-with-write-file` | file written; main text live; the JSON absent |

Must stay green in W1 and W2 ("the four guards"): `the-app-stream-carries-a-runs-events-live`,
`a-dropped-stream-resumes-without-missing-events`, `a-stream-never-shows-another-persons-run`,
`stop-ends-a-running-task-cleanly`.

Rules: ids, files and fixtures hold no plan numbers. Build waves only remove `pending`/`expectFail`; they never edit a `then`.

#### Items

**W0: scenarios and test tools**

- [x] `LS-1.0` **Scenarios, `stream-text`, mock pieces** (test side of R1-R3, R5-R7, R9, R12, R15, R16).
  - Mock: `crates/vam-inference/src/mock_script.rs` (`stream_pieces` ~:1163, `validate_rule` ~:592) and
    `provider.rs:337 stream_plan`. Today `delayMs` cuts the text in 4 equal pieces [V], so a cut inside a secret cannot be
    chosen. Add `pieces: [..]`: replaces `text` (not with `text` or `fillerBytes`), pause = `delayMs` / count after each piece,
    the last included. Unit tests for the cuts, the pauses and each refused mix.
  - Check: `crates/vam-e2e/src/stream.rs`, `scenario.rs:258, :623`, `engine.rs:3307`, `check.rs:1604`, plus the text in
    `e2e/README.md` ~:1416. `stream-text: {name, run?, reply, equals | startsWith | absent, before: {event, fields}, minPieces,
    within}`. It groups `reply.delta` by run and `reply`, and fails on an `id`, on an `at` that is not the UTF-16 length so far, and
    on a reply number that goes down. It reads `reply.delta` only (mismatch 9). Unit tests on made-up frames.
  - Add this lane's row to `.cursor/workstreams/README.md`.
  - Accept: check A passes; each of the seven is red at its named `stream-text` step, not at an earlier one.

**W1: the text engine (no wiring, nothing reaches a stream yet)**

- [x] `LS-1.1` **Masking a text that arrives in pieces** (R9). New type `RedactStream` beside `SecretRedactor` in
  `crates/vam-security/src/secret_forms.rs`, feature `secret-forms`; the guest is not built with it [V].
  - Buffer everything since the last release. Release up to the start of the longest tail that could still begin a match,
    moved back to a character boundary; do this for the exact view and the whitespace-free view.
  - The whitespace-tolerant pass runs only if the text holds whitespace *anywhere* [V], so a match only that pass finds is held
    until the first whitespace or the end.
  - Touching or overlapping matches are one `***`: remember where the last sent mask ends.
  - Build the patterns in one function shared with `with_replacement`, so the two cannot drift.
  - Feasibility: a Python model (window 4 for 12, stand-ins for the encoded forms, multi-byte text, several secrets, random cuts)
    gave 60,000 cases with 0 differences and nothing taken back. It proves the method, not the Rust code.
  - Test `any_cut_gives_the_same_masked_text`: every form (raw, both base64 alphabets at 3 alignments, hex, percent, JSON,
    12-byte part, whitespace-split), touching secrets, multi-byte neighbours, one-character cuts, fixed random seeds, compared
    with `redact_str` of the whole.
  - Accept: a release build with 40 secrets of 2 KB prepares in at most 250 ms; report time and memory in the PR.
- [x] `LS-1.2` **Reading secrets for masking** (R10, R11). `crates/vam-orchestrator/src/secrets.rs`.
  - Every public decrypt path calls `touch_host_secret_used` :1269 [V]. Add one function that reads binding, nonce and ciphertext of
    the organisation's and the owner's secrets, all kinds, in one statement (scope as in `list_host_secrets_visible` :1116) and
    decrypts with the private `decrypt_value` :1617. No touch, no `secret.accessed` event.
  - Read at every reply start. If the rows are unchanged, reuse the built redactor (shared by content hash); else build again.
    Work runs off the async threads.
  - Any failure (no vault, list, decrypt, build) is one error value, never a partial list.
  - Tests: `a_rotated_secret_is_masked_in_the_next_reply`, `reading_for_masking_leaves_no_trace`,
    `unreadable_secret_means_no_live_text` (the read half).
- [x] `LS-1.3` **The JSON gate** (R12, R13; R14 by not touching the parser). New module under
  `crates/vam-orchestrator/src/live_reply/`.
  - Judge outermost objects only: `{`, optional whitespace, `"`. A brace in prose is no object. Hold while the first key can still
    become one of the seven; send the object when it cannot.
  - A held, complete object goes through `extract_tool_calls_from_text` (`crates/vam-spec/src/text_tool_calls.rs:7`) alone.
    No call: send it. Call: hold it and everything after it until the reply ends.
  - At the end, use the result the recorder already has (`thread_recorder.rs:2029`): calls read from the text, so drop the held
    part; otherwise send it in place.
  - Mask first, then hide: masking sees the whole raw reply and the gate says up to which raw offset text may go.
  - Tests: `json_is_held_only_when_it_starts_like_a_call`, `held_json_that_is_no_call_is_sent_in_place`; also `{"cmd": "ls"}`, which
    the parser does not read as a call [V].
- [x] `LS-1.4` **Live replies in memory** (R2, R3, R4, R8, R18; the store side of R16, R17, R19, R20).
  `crates/vam-orchestrator/src/live_reply.rs`, one field `live` on the store beside `streams` (`workflow.rs:443, :671`).
  - Per run: owner, last number, previous reply, current reply, "off" flag. Per reply: raw text not yet clear, masked text, done
    or dropped. After the end only masked text stays. `Debug` never prints text.
  - Number = the largest of now in ms, last + 1 and, for the first reply in this process, the run's newest outbox `emitted_at` + 1 s
    in ms. That holds after a node restart and a clock set back; ms are far below 2^53.
  - Cap: 256 KB of masked bytes per reply, cut on a character. Keep previous and current only, so at most 512 KB per run.
  - Tests: `at_counts_utf16_units`, `each_reply_gets_a_larger_number`, `long_text_is_split_on_characters`,
    `live_text_stops_at_256_kb`.

**W2: wiring, order, end of life, docs**

- [x] `LS-1.5` **From the model to memory** (R5, R6, R7, R11, R20).
  - `crates/vam-inference/src/broker.rs`: `ExchangeObserver` :215 gets `on_text(&self, exchange_id, text)` with an empty default; one
    call at `accumulated_assistant.push_str` :1929. Reasoning is stripped just above and native calls never enter `delta` [V].
    Hot path: one map lookup and one push; no database, no masking.
  - `thread_recorder.rs` `record_request` :1001: mark an exchange live only where its rows were written, or where a repeated request
    had nothing new to write, for the main conversation, with no refused or unknown label. **Never decide from the returned
    lane:** `Ok(Main)` also means sealed, no scope or a failed write [V] (mismatch 1).
  - Then one query: `runs.source IS NULL` (NULL only for a person's start [V], `api/run_start.rs:71`), owner known, not a shared App
    (`catalog.rs:2675`), not ended. Any error means not live. Read the run id fresh with
    `find_run_id_for_session` (`catalog.rs:2482`): the recorder caches it for the session, which can serve several runs [V].
  - `record_response` :1972 finishes the reply and waits for its masking, at most 2 s, then drops that reply's live text.
    `on_abort` :2725 drops it. An unreadable secret turns live text off for the run.
  - Tests: `live_text_only_for_runs_the_person_started`, `only_recorded_main_replies_are_live`,
    `reasoning_and_native_calls_are_not_live`, `a_failed_reply_is_dropped`, `unreadable_secret_means_no_live_text` (whole path).
- [x] `LS-1.6` **From memory to the stream** (R1, R4, R15, R16, R17, R21). `crates/vam-orchestrator/src/stream.rs`: a `Frame` for
  `reply.delta` :58, `encode` :75, `Feed` ~:352.
  - Each look: read the outbox first, then live memory, so an event that was read implies its reply is already marked finished. Queue:
    rest of finished replies (previous, then current), stored events, then the open reply once the outbox is caught up.
  - Per stream and run: a floor (the newest reply at open or `stream.reset`), the reply and offset sent so far.
  - `next()` re-checks the token before every queued frame [V], which covers R21. Before a `reply.delta` also re-check: not dropped,
    run still the caller's, person-started and not ended.
  - Tests: `reply_delta_has_no_id`, `finished_text_then_events_then_new_text`, `reset_sends_the_reply_again`,
    `slow_stream_gets_previous_then_current`, `no_live_text_after_the_token_ends`.
- [x] `LS-1.7` **End of a run; nothing stored** (R8, R19).
  - The state check in LS-1.6 is the guarantee that nothing is sent afterwards. Memory is dropped where `write_gap_notes`
    (`gap_notes.rs:527`) is called after a run ends, in `expire_over_active_budget` (`workflow.rs:2866`), which does not call it [V],
    and by a sweep of ended runs when a reply starts.
  - Tests: `an_ended_run_has_no_live_text` (finished, failed, stopped, expired, background job stopped by revoked access, run row gone),
    `live_text_is_never_stored` (marker in a reply that fails halfway; search every table, captured logs, receipt, usage).
- [x] `LS-1.8` **Docs and closing** (R22, R14). `docs/api/openapi.yaml` ~:5839; `docs/src/content/docs/orchestrator/stream.md` (table and
  `proves`); `e2e/docs-features.yaml` ~:920; regenerate `sdk/typescript/src/generated/openapi.d.ts`; the seven scenarios to active; spec
  `Status` lines. R14: existing parser and recorder tests unchanged; no diff in `crates/vam-runtime` or `text_tool_calls.rs`.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI: (none; local checks) | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| W0 | LS-1.0 | none (seven pending, red for the right reason) | VAM | Sonnet low | 75 min | none | A; B with the seven; C with `-p vam-inference -p vam-e2e` | [x] | #521 |
| W1 | LS-1.1 to 1.4 | none (unit tests) | VAM | Sonnet **high**: secret boundary, exact equality under any cut | 120 min | W0 | A; B with the four guards; C with `-p vam-security -p vam-orchestrator` | [x] | #529 |
| W2 | LS-1.5 to 1.8 | all seven | VAM | Sonnet **high**: decides whose text may be sent; ordering and concurrency | 120 min | W1 | A; B with the seven and the four guards; C with `-p vam-inference -p vam-orchestrator`; D | [x] | #545 |

- **A** `cargo run -p vam-e2e -- check`
- **B** `scripts/ci/local.sh --fast --base origin/feat/live-stream --scenarios <list, comma separated>`. W1 edits `vam-security`, so there
  it tests the whole workspace; the other waves avoid that cost.
- **C** `cargo +1.97.0 clippy <packages> --all-targets -- -D warnings`, and once more with
  `--features vam-runtime/process-guest,vam-orchestrator/process-guest`. B does not run clippy.
- **D** in `sdk/typescript`: `npm ci && npm run gen && npm run typecheck && npm test`; in `docs`: `pnpm install --frozen-lockfile && pnpm build`;
  `git diff --stat origin/feat/live-stream -- crates/vam-runtime` is empty.

VM lane: not needed, no guest change. If W1 outgrows one agent, split after LS-1.2; LS-1.3 and LS-1.4 do not need it to compile.
CI: `.github/workflows/rust.yml:11` starts on every non-draft PR until VAM PR #504 is in the lane. `[skip ci]` is not allowed
(`working-agreement.md:297`), and a draft runs no jobs. So until then a wave PR stays a draft through checks and review, and is merged with a local
merge commit into the lane and a push (GitHub then marks the PR merged; a push to the lane starts no Rust CI).

**Coverage:** R1 1.6 · R2 1.4 · R3 1.4 · R4 1.4, 1.6 · R5 1.5 · R6 1.5 · R7 1.5 · R8 1.4, 1.7 · R9 1.1 · R10 1.2 · R11 1.2, 1.5 · R12 1.3 ·
R13 1.3 · R14 1.3, 1.8 · R15 1.6 · R16 1.6 · R17 1.6 · R18 1.4 · R19 1.7 · R20 1.5 · R21 1.6 · R22 1.8. Scenario proof for all: 1.0.

#### Spec against code

No finding blocks a requirement or needs a spec edit. Numbers 2, 4, 6 and 7 show where the words and the behaviour differ a little.

1. R6: the recorder's `Ok(Main)` does not mean "recorded". Handled by an explicit mark (LS-1.5).
2. R19 "agent revoked, Space deleted": today neither ends a chat run. Revoked access lets a live run finish
   (`design/agent-access.md:127`, locked A7), except background jobs; deleting a Space with a live run is refused (409,
   `app_retention.rs:168`). Live text follows the run (Q2).
3. R10: every public decrypt path stamps "last used", so a new read function is needed (LS-1.2).
4. R9: the redactor also masks any 12-byte part of a secret. A stored address such as `https://acme.atlassian.net` masks part of every link to
   it, and `https://acme` alone is 12 bytes. That is wider than the release note's "ordinary word" (Q1).
5. R9: a match can depend on whitespace that comes later, so a few words can wait until the next space.
6. R9 with R12: "exactly the masked whole reply" cannot hold when JSON is hidden. Read as: the masked whole reply without the hidden part.
7. R12: only outermost objects are judged. An unclosed `{"total": ...` before a real call would show that call (rare). A "```json" line before a
   hidden call stays visible. In a forced final answer VAM's log reads JSON as a call although the agent does not; live text follows the log.
8. R15 as written lets a slow stream get two finished replies before the step between them. LS2 must join by `reply`, not by arrival order.
9. Already today, a node with `VAMD_TELEMETRY_CAPTURE=redacted-full` puts a preview of every reply, helpers included, in `inference.completed` on
   the same stream. The default `digest` does not; the e2e node uses `redacted-full` (`vam-e2e/src/vamd.rs:149`). Not changed by LS1.

#### Overlap with other unreleased lanes

No other lane touches `stream.rs`, `thread_recorder.rs`, `secrets.rs`, `secret_forms.rs` or `mock_script.rs` (checked 2026-12-24).

| Lane | Shared files |
|---|---|
| `feat/models-screen` | `broker.rs` (its change is right below our one line), `brokers.rs`, `workflow.rs`, openapi, `e2e/README.md`, `vam-e2e/engine.rs` |
| `feat/always-allow` | `lib.rs`, `workflow.rs`, openapi, `docs-features.yaml` |
| `fix/run-names` | `vam-e2e` `check.rs`, `engine.rs`, `scenario.rs`; `e2e/README.md` |
| `feat/read-threads`, `fix/app-repairs`, `feat/bench-baseline` | `lib.rs`, openapi, e2e README, `docs-features.yaml`, `engine.rs` (one or two each) |

Small separate hunks; never merge `openapi.d.ts` by hand, generate it again. The lane that releases later re-runs its checks.

#### Risks

- **Masking cost.** Many long tokens make a large pattern set, maybe tens of MB [I]. Limit: LS-1.1's 250 ms; the set is shared per owner. If the
  limit fails, W1 stops and reports.
- **Short wait for the run.** `on_response` waits for masking before the agent gets its final frame, so that R15 holds. Usually ms, at most 2 s,
  and then that reply is not live. Tested with a slow vault.
- **Database load.** One small query per look that has live text, on the store's one connection. W2 reports queries per second for one stream.
- **Runs waiting for approval** keep up to 512 KB each in memory until they end.
- **e2e timing.** Scenarios need a pause after the last piece (mock `delayMs` gives it), because the last 250 ms may be lost when a run ends.
- **Shared e2e node.** Secrets stored by one scenario mask text in others: use unique dummy values and marker words.

#### Open questions

For the owner (behaviour):

- **Q1** Links and words that share 12 or more characters with a stored secret or stored address show as `***` live and in full in the saved
  answer. **Default:** accept; it is what R9 says.
- **Q2** A person loses access to an agent while their run is going. **Default:** the live text continues until that run ends, as its events do
  today (A7).

Technical, decided here: 2 s limit on the wait for masking; outermost JSON only; number floor from the outbox; patterns prepared when a reply starts;
wave PRs stay drafts until #504; docs and SDK types in W2.

#### Phase close

- [x] All 22 requirements met with their proofs; spec `verified`; no spec change.
- [x] The seven scenarios and the four guards green on the lane head. `main` had nothing new to merge (`51058d0`).
- [x] A separate review of the whole phase: nothing to fix before merging.
- [ ] Release: one VAM release with the other lanes, on the owner's word. Merge `main` in, then re-run B with the eleven scenarios.

Release note, beyond the spec's list: a link or word that shares 12 or more characters with a stored secret or a stored address
shows partly as `***` while the answer is live, and in full once it is saved.

Follow-ups, not needed for the release: up to 8 prepared secret sets stay in memory until newer ones push them out; an open stream
waits for its own masking with no time limit (the model path has 2 s).

**Team checklist** (after the node is upgraded; the app shows live text only from LS2)

1. Setup: a member's API token in `T`, the node's address in `N`.
2. Run `curl -N -H "Authorization: Bearer $T" -H "Accept: text/event-stream" $N/v1/stream` and leave it open.
3. In the app, as the same person, ask an agent for a 300-word story. Expect several `reply.delta` messages before the run ends.
4. Ask the agent to say a sentence and then write a file. Expect the sentence before the tool step, and no file content in `reply.delta`.
5. Open a second stream in the middle of an answer. Expect the answer from its beginning (`"at":0`).
6. As another person, open a stream while the first person chats. Expect none of the first person's text.
7. Report: pass, or the step number with the output.

### Phase LS2: the web app shows live answers

**Repo:** Squrell-App, branch `feat/live-stream`. **Spec:** `spec/features/live-stream/2-live-text-in-the-web-app.md`
(LS-R31 to LS-R54, verified). **PRs:** App #138 (scenarios), #139 (saved notes), #140 (growing text, end of a run, Stop).

Checked on a node built from `f6d0ca9` with a scripted model, in Chromium. Not checked: a real model, Safari, Firefox,
phone sizes; a dropped connection and a message sent while the agent works were checked on a mocked server only.

What the app relies on: a stopped run ends as `RUN_STATE_FAILED` with `finalOutputs.reason: "stopped"`.

**Team checklist** (after the node upgrade and the new web app)

1. Ask an agent for a 300-word story. Expect the text to grow above the live line, then the same answer with its copy button.
2. Ask it to say a sentence and then read a file. Expect the sentence to turn small when the step starts. Reload: still small.
3. During a long answer open another chat, then come back. Expect the whole text so far, still growing.
4. During a long answer press Stop. Expect the text with "Stopped, not saved" and no red message. Leave and come back: "Run cancelled."
5. During a long answer scroll up. Expect the page to stay where you read.
6. Ask for something that needs your approval. Expect the agent's sentence above the card; approve, and the answer comes.
7. During a long answer switch the network off and on. Expect "Reconnecting", the text kept, then more text.
8. Send a second message while the agent works. Expect its answer under that message.
9. Do 1, 4 and 5 again in Safari, in Firefox and on a phone.
10. Report: pass, or the step number with a screenshot.

### Phase LS3: the desktop app shows live answers

**Repo:** Squrell-App, branch `feat/live-stream`. **Spec:** `spec/features/live-stream/3-live-text-in-the-desktop-app.md`
(LS-R71 to LS-R82, verified). **PRs:** App #145 (the connection in the desktop program), #146 (the window uses it).

Checked in the real desktop app on Linux against a stub node (`yarn desktop:check --stub`). Not checked: macOS, Windows, a real
node, a real model, real computer sleep. Before the release run `cargo test --lib --features desktop-check` and the desktop check again:
no workflow runs the new cargo tests by itself.

**Merging with `feat/voice-input`:** both change `refresh_shared`, `logout`, the window-closed handler and the client builder in
`vamd.rs`. Keep both: the session check under the lock (this lane), `IfRefused` (voice), and both closers.

**Team checklist** (after the node upgrade, with the new desktop version, on a Mac and on Windows)

1. Do steps 1 to 8 of the LS2 checklist in the desktop app.
2. During a long answer let the computer sleep for a minute. Expect "Reconnecting", the text kept, then the rest.
3. Leave the app open past a login renewal, then ask something. Expect live text and no sign-in screen.
4. Sign out during an answer and sign in again. Expect the chat with the saved answer, and live text on the next question.
5. Report: pass, or the step number with a screenshot.

Follow-ups, not needed for the release: a sign-out during a login renewal leaves the renewed login valid on the node until it expires;
a live line opened right after a reconnect can say "Reconnecting" until the next change (older than LS3, web too).

## Progress log

- 2026-12-24: LS1 plan drafted against `02f5007` and approved; nothing built.
- 2026-12-24: W0 merged (#521): seven scenarios red at `stream-text`, 0 green, 0 fix cycles; three review fixes (order scenario pieces, `absent` across a reset, a panic in a report).
- 2026-12-24: LS-1.1 to 1.4 built, unit tests only; nothing is wired, so no requirement is met yet. Release build, 40
  secrets of 2 KB: prepared in about 90 to 150 ms, about 22 MB peak.
- 2026-12-24: W1 merged (#529): unit tests only, 0 scenarios moved. The review found one gap in the JSON gate (a stray `{"` hid the calls after it from the gate); fixed with a JSON reader that starts over at the first impossible character.
- 2026-12-25: LS-1.5 to 1.8 built on `claude/ls1-w2`: the seven scenarios are active and green three times in a row. Open
  streams mask new text before each look; the end of a reply masks the rest (at most 2 s). Not yet reviewed or merged.
- 2026-12-25: W2 merged (#545): 7 scenarios green, 4 guards green, 0 fix cycles. Phase LS1 verified. Next: LS2 (web app).
- 2026-12-25: LS2 built and verified in Squrell-App (#138, #139, #140). A check on a real node found that a stopped run ends as failed, not cancelled; the app handles it. Next: LS3 (desktop app).
- 2026-12-25: LS3 built and verified in Squrell-App (#145, #146). All three phases are done; the lane waits for the one VAM release.
