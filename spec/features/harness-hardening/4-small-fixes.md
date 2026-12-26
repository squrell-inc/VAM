---
feature: harness-hardening
code: HH
lane: fix/harness-hardening
phase: HH4
title: Small fixes (cancel, judge cut-off, App switches answer, plain reasons)
status: shipped (2026-12-15, release harness-hardening HH1-HH4, v0.1.0-rc.8)
approved_by: coordinator for Roshan (overnight go, 2026-12-14 19:16Z), 2026-12-14 19:22Z
approved_at: 2026-12-14
verified_at: 2026-12-14  # VAM #481 (2c3276c): CI green, spec review HH-R40 to R46 all met
design: design/harness-hardening.md (sections 2, 4, 5, 6, 7, 8 row HH4)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 1)
tracker: this file
depends_on: none (parallel with HH1 to HH3)
new_routes: []
changed_routes:
  - GET and PUT /v1/apps/{id}/surface answers gain read-only `effective` and `off` (approved in scope section 5 "Your choice" row, Roshan 2026-12-14 19:14Z; design section 4)
new_protocol: []
locked_decisions_relied_on:
  - AS-R9 and AS-R22: a shared App can't show pages, so `make` ends up off. Unchanged; HH4 only reports it.
  - Apps design (vam-apps-spaces.md section 4, Phase 5): a shared App uses its own connections, never the owner's. Unchanged.
  - JA-R26: only a first `fail` sends work back; the next finish is judged once more, then the run finishes.
  - JA-R27: a failed, refused or timed-out judge call (not a cut-off reply) finishes as without the judge.
  - Judge caps per task (2) and per run (6) stay as they are.
---

# HH4: Small fixes

## Intent

Four small faults from the rc.7 tests, each fixed at its cause. Cancelling a run that has no
session yet answers 200. A judge reply that was cut off counts as "not passed", with a larger
reply cap so it rarely happens. The App switches answer says what runs really get and why a switch
is off. A shared App's model gets plain words for pages and for tools the App has no connection for.

## Out of scope

- Pages on shared Apps (needs a new route; its own scope).
- Any change to the switch rules themselves (AS-R9, AS-R22, AS-R24, AS-R25) or to the answer preset.
- Giving a shared App the owner's connections, or listing the owner's missing tools to the model.
- Squrell App screens (it has no App switches screen today).
- A finish-reason field on the inference wire; the cut-off is read from the reply itself.
- New routes, tables, events, built-in tools or receipt lines.

## Requirements

**HH-R40** WHEN the owner cancels a run that has no session yet (queued or pending, `runs.session_id` empty or null) THE SYSTEM SHALL answer 200 with the run status in state `CANCELLED`, release its reservation, issue its receipt, and stop nothing else; a run with a session SHALL be cancelled as today.
Proves: cancelling-a-queued-run-answers-200; Unproven (unit test: catalog `a_run_with_no_session_yet_reads_as_none`)
Contract: existing cancel route, shape unchanged
Status: met

**HH-R41** WHEN a judge reply is cut off (after one optional code fence, it opens a JSON object that ends before it closes) THE SYSTEM SHALL read it as `fail` with the single reason `the review was cut off`, in the guest loop and in vamd's own reading for the receipt alike; so a first cut-off sends work back once (JA-R26) and a last one leaves `review.judge_verdict` as `fail`, never `error`. Any other unreadable reply stays `error` (JA-R25, JA-R27).
Proves: a-cut-off-judge-reply-sends-work-back-once; Unproven (unit tests: `judge_advisor.rs` `a_cut_off_reply_is_not_passed`; broker.rs `a_cut_off_judge_reply_reads_as_fail`)
Status: met

**HH-R42** WHEN the broker serves a `LANE_JUDGE` request THE SYSTEM SHALL cap its output at 1024 tokens (was 512); the per-task and per-run judge caps stay 2 and 6.
Proves: Unproven (unit test: `judge_advisor.rs` `a_cut_off_reply_is_not_passed` asserts `JUDGE_MAX_TOKENS` is 1024; the broker sets the judge's `max_completion_tokens` from that constant; mocks ignore the cap, so a scenario cannot see it)
Status: met

**HH-R43** WHEN the owner, an org admin or the App's own key reads (`GET`) or sets (`PUT`) a shared App's switches THE SYSTEM SHALL add to the answer `effective`: the switches a run of this App gets before any run narrowing, that is the stored record (or the answer preset) after the show rules of AS-R22, in the same shape as `surface`. Every existing field stays as it is.
Proves: the-app-switches-answer-shows-what-runs-get; Unproven (unit test: `app_surface.rs` `the_answer_shows_effective_switches_and_why_each_is_off`)
Contract: openapi.yaml `/v1/apps/{id}/surface` GET and PUT answers
Status: met

**HH-R44** WHEN such an answer is built THE SYSTEM SHALL add `off`: a list of `{switch, reason}`, in switch order, one for each of `ask_user`, `ask_person`, `delegate`, `make` that is off in `effective`, and for `memory` when it is `off`. The reason is `a shared App can't show pages yet` for `make`; `the App's show list has no asks` for `ask_user` when the record has it on; otherwise `set off in this App`.
Proves: the-app-switches-answer-shows-what-runs-get; Unproven (unit test: `app_surface.rs` `the_answer_shows_effective_switches_and_why_each_is_off`)
Contract: openapi.yaml `/v1/apps/{id}/surface` GET and PUT answers
Status: met

**HH-R45** WHEN a shared-App call to `page_publish` is denied by the `make` switch THE SYSTEM SHALL answer the model with `a shared App can't show pages yet; answer in text` in place of the general switch text; every other switch keeps the AS-R27 text.
Proves: Unproven (unit test: `app_surface.rs` `a_make_denial_says_pages_are_not_shown_yet`; `page_publish` is not offered to a shared App's model, so a scenario cannot call it)
Status: met

**HH-R46** WHEN a shared-App run starts THE SYSTEM SHALL add to `surface_note` (AS-R30, still at most 600 bytes) the line `This App uses its own connections, not its owner's. If a tool you need is not in your list, say that this App has no connection for it.`
Proves: a-shared-app-run-is-told-it-uses-its-own-connections; Unproven (unit test: `surface_note_follows_the_switches` also checks the 600-byte bound with every line on)
Status: met

## Notes for the build

- HH-R40: the 500 comes from `catalog.rs` `get_run_session_id` reading a NULL `session_id` as a
  `String` (`.optional()` only covers a missing row). Read it as `Option<String>` and treat an
  empty string as none; every caller (`cancel_run_by_id`, `stop.rs`, `suspend.rs`, `evidence.rs`)
  benefits without other changes.
- HH-R41: decide the cut-off in `vam-spec` (`parse_verdict`), so the guest (`review.rs`) and the
  broker (`broker.rs`) share one reading. `serde_json::Error::is_eof()` tells a cut-off object from
  a bad one.
- HH-R43, R44: compute in `api/apps.rs` `surface_json` from a clone of the record with
  `apply_show()`; no change to what is stored or stamped.
- The existing App switches scenarios keep passing because no field is removed.

## New scenarios (W0)

`cancelling-a-queued-run-answers-200`, `a-cut-off-judge-reply-sends-work-back-once`,
`the-app-switches-answer-shows-what-runs-get`, `a-shared-app-run-is-told-it-uses-its-own-connections`.
No existing scenario's `then` changes.

## Spec changes to earlier phases (declared, approved through the design and scope)

| Earlier requirement | Change | Class | Approval |
|---|---|---|---|
| JA-R24 | Judge output cap 512 to 1024 tokens (HH-R42) | B | Scope "Your choice" row and design question 4, 2026-12-14 |
| JA-R25, JA-R27 | A cut-off reply is `fail`, not `error` (HH-R41) | B | Scope "Your choice" row, Roshan 2026-12-14 19:14Z |
| AS-R3, AS-R4 | Answers gain `effective` and `off` (HH-R43, R44) | B | Scope "Your choice" row, Roshan 2026-12-14 19:14Z |
| AS-R27 | Plain reason for `make` (HH-R45) | A | Scope Part 1 "clear messages"; wording only |
| AS-R30 | One more note line (HH-R46) | A | Scope Part 1 "clear messages"; wording only |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | HH-R45 | B | coordinator 2026-12-24 19:53Z | #531 | `make` off also refuses `try_app`, with the same answer (UA-R42 (`agent-apps/3-try-app.md`)). |
