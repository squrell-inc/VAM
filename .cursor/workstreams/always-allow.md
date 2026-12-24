# Workstream: Always allow

```yaml
status: active
slug: always-allow
current_phase: AA1 and AA4, side by side
design_docs:
  - design/always-allow.md
  - spec/features/always-allow/1-saved-choices.md
  - spec/features/always-allow/2-this-run-and-ask-every-time.md
  - spec/features/always-allow/4-richer-question-card.md
branch: feat/always-allow (VAM and Squrell-App)
```

## Goal

On a released agent, one press of "Always allow" or "Always deny" lasts for that workspace until its
owner resets it. It answers only a plain ask, skips no safety check, and does not count while the
words driving the run may not be the owner's. The owner can see and reset every saved choice.

## Out of scope

- AA1 leaves out: `REMEMBER_THIS_RUN`, `askEveryTime`, using up "Allow once" (AA2); all app work (AA3);
  richer question cards (AA4); telling the agent what was allowed (AA5); other card layouts (AA6).
- Organisation rules, the `vam` command line, Slack.

## Locked decisions

Do not re-litigate without editing this list. All by Roshan, 2026-12-24.

1. Approved deviation from `design/agent-experience.md` decision 7 and IV.7 ("released approvals are
   once only"): a choice is now saved for that workspace and that agent.
2. The agent asks about a riskier call with its own card. VAM's own card stays for words that are not
   yours, for the rest of that chat. With nobody there, the agent skips the risky step and reports it.
3. VAM gets the two new items of design section 6: the card fields and `instructions`.
4. VAM's approval card gets the shared layout, but no "Recommended" mark.
5. A background job shares the choices of the main workspace. Its files still wait for review.
6. A reset counts at once, even in a run that is going.
7. The six answers in the AA1 spec ("Answered by the owner") are final.
8. Build waves and lane branches run no CI in any repo. Local tests are the gate; CI runs at release
   to `main`. This overrides older playbook text.
9. AA4 spec, "Decided by the owner": one press sends an option; a skipped question is not asked again and
   three skips in a row end the questions; one more try at a playbook finish; Slack takes an option only.
10. AA1 and AA4 run beside each other, one wave at a time within each. Before a wave merges, it takes in the
   lane and re-runs the affected tests. VAM commits: DCO sign-off, no AI trailers (`AGENTS.md:257`).

## Status legend

`[ ]` not started, `[~]` in progress, `[x]` done

## Phases

- **AA1, saved choices (VAM):** Always allow and Always deny work on released agents, follow the firm rule, can be listed and reset. **Verified 2026-12-24**, in the lane.
- **AA2, this run and ask every time (VAM):** both new values work. After AA1. Spec approved 2026-12-24 (`2-this-run-and-ask-every-time.md`). Not planned.
- **AA3, the app:** new button, correct cards, saved choices with reset. After AA2. Not planned.
- **AA4, richer question card (VAM and app):** depends on nothing, runs beside AA1. Planned below.
- **AA5, the agent raises its hand (VAM):** after AA1 and AA4. Not planned.
- **AA6, same layout on other cards (app and VAM):** after AA3 and AA4. Not planned.

### Phase AA1: saved choices on released agents

**Spec:** approved 2026-12-24 (AA-R1 to AA-R28). **Plan:** approved by Roshan 2026-12-24 06:45Z.
**Exit:** every requirement has its named proof green, the must-stay-green list is green, docs are right.

Words: "owner" = owner of the workspace; "plain ask" = an ask only from the agent's own rule or default;
"paused" = saved choices do not count; "once only" = the card offers only Allow once and Deny.

#### Scenario delta

The list is fixed by the spec. It has 11 new scenarios, more than the usual 3 to 8, because the owner
approved the list. All are `process` scenarios.

| Scenario | Change | Agent or world | Proves |
|---|---|---|---|
| `always-allow-on-a-released-agent-stops-the-asking` | new | guarded-write agent | R1 R8 R10 R24 |
| `always-deny-on-a-released-agent-blocks-later-calls` | new | guarded-write agent | R2 R11 R24 |
| `a-saved-choice-is-listed-and-can-be-reset` | new | guarded-write agent, member | R21 R22 R23 |
| `a-saved-choice-is-only-the-owners` | new | admin, two members, App key | R5 R21 R22 R27 |
| `a-new-version-that-denies-the-tool-wins-over-a-saved-choice` | new | guarded-write agent, two releases | R12 |
| `a-saved-choice-pauses-after-the-chat-reads-flagged-text` | new | piece A | R6 R18 R19 |
| `an-outside-trigger-asks-despite-a-saved-choice` | new | piece C | R17 |
| `a-colleagues-request-asks-despite-a-saved-choice` | new | piece D | R17 |
| `a-shared-app-run-never-offers-always` | new | shared App, guarded-write agent | R17 |
| `a-schedule-uses-the-choices-of-its-workspace` | new | piece B | R13 |
| `a-background-job-uses-and-saves-the-main-workspaces-choices` | new | job agent | R14 |
| `always-allow-and-always-deny-are-remembered` | changed: last step has `alwaysOffered: true` | as today | R7 |
| `member-chats-with-a-released-agent` | changed: first card has `alwaysOffered: true` | as today | R8 |
| `released-agent-approvals-are-once-only` | retired | | replaced by the first two |

Must stay green ("the stay-green list"): the 17 scenarios listed in the spec under that heading.

#### World pieces

- Reuse: `agent-with-guarded-write`, `agent-with-guarded-write-and-delete`, `flagging-test-broker`,
  `schedule-broker`, `trigger-test-broker`, `agent-that-plans-and-starts-background-jobs`, `org-member`, `org-admin`, `shared-app`.
- New, all asking for `write_file`: **A** may read flagged text (`echo_read_page`); **B** schedule agent
  (today's `agent-with-schedule-tools` allows it); **C** trigger agent (today's allows it); **D** the agent
  a colleague's request reaches (today's `agent-that-answers-colleagues` has no `write_file`).
- No new runner step. Choice ids are kept with `identity-request` and `remember`.

#### Items

Paths are under `crates/vam-orchestrator/src/` unless they say otherwise. Lines are as of `89f8f5ce`.

- [x] **AA-1.1 Scenarios and world pieces** (all rows above). Files: `e2e/scenarios/`, `e2e/world/`.
  Accept: 11 new ones are `pending` and each fails at the step AA1 adds (Always press answers 409, the
  shared App reason text differs, or `savedChoices` is missing), not in setup. The two changed scenarios and the
  retirement wait for AA-1.13, so today's suite stays green.
  `Decide: NOW — proof 3, cost 1, line launch proof: test first`

- [x] **AA-1.2 Storage** (R3 table part, R16 part). New `saved_choices.rs`: table `tool_choices` as design
  section 5, unique on workspace, run (empty) and tool; column `approvals.remember`; both added in
  `hitl.rs:102`. A row with a `run_id` is ignored. The lookup needs a "clear" value that only AA-1.3 can
  build, so no code can read a choice without running the firm rule first.
  Tests: `unreadable_choices_ask`, `a_row_with_a_run_is_ignored`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [x] **AA-1.3 Firm rule for one chat** (R16 R17 R18 R19). New `whose_words.rs`. Input is the run bound to
  the session (`security.rs` ~1385), never the lease. Causes: shared App (`catalog.rs:2675`; do not use
  `app_spaces.rs:52`, it reads an error as "not shared"), run source (`api/run_start.rs:20-95`), a thread
  opened by a request (`spaces.rs:175-218`), a flagged mark (`host_tools.rs:2968`, `:3021`). Anything
  unknown or unreadable is "could not check". A lasting chat mark is written when the session starts
  (beside `manager.rs:2551`), when text is flagged, and in `apply_thread_start` (`api/mod.rs:3953`) for
  chats from before the update. A failed flag save is remembered in memory and tried again.
  Tests: `each_outside_source_pauses_choices`, `unreadable_source_asks`, `unknown_source_asks`,
  `call_without_a_run_asks`, `unsaved_mark_asks`, `pause_survives_a_shortened_chat`, `pause_survives_a_restart`.
  `Decide: NOW — proof 3, cost 3, line security floor`

- [x] **AA-1.4 Reasons on cards** (R17 R18 text; nothing offered). `session_targets.rs:27`, `:436`,
  `workflow.rs:965-1024`: a paused released card carries the exact text from spec answer 4; all others keep
  today's text; `alwaysOffered` stays false everywhere.
  Tests: `paused_card_says_why`. Green: `a-shared-app-run-never-offers-always`.
  `Decide: NOW — proof 2, cost 1, line launch proof`

- [x] **AA-1.5 Firm rule across runs** (R20, R13 source part). `whose_words.rs` follows `delegate:` to the
  parent, `report:` to **every** child with that `delegations.report_run_id` (`delegation/report.rs` ~440
  names only one), and `background:` to the starting run (`background.rs:108`). A run grant made in a
  paused run carries the mark to each run it fires (`grants.rs` ~608-658). `broker:vam.schedule` exactly is the
  owner's (`delegation.rs:36`). `continue_thread_fresh` (`spaces.rs:761`) copies the mark.
  Tests: `hand_off_from_a_paused_run_is_paused`, `background_job_from_a_paused_run_is_paused`,
  `report_from_a_paused_run_pauses_the_reader`, `schedule_from_a_paused_run_is_paused`,
  `joined_report_checks_every_child`.
  `Decide: NOW — proof 3, cost 2, line security floor`

  Also here, from the wave 1 review: scan `http_get`/`http_write` for the pause only (spec change to AA-R18,
  approved 2026-12-24); a clean chat continued after an agent upgrade stays clean; a named cause replaces "unchecked".

- [x] **AA-1.6 Which workspace, and erase** (R13 R14 R25). Take the workspace from the run's own spec
  (`caller_context.rs:72-80`), since `runs.space_id` is empty on queued runs. A strict main-workspace
  lookup beside `background.rs:1177`, which today gives "none" for an error too. Delete choices in
  `app_retention.rs:330`.
  Tests: `hand_off_uses_its_own_workspaces_choices`, `unknown_main_workspace_asks`, `erasing_a_space_deletes_its_choices`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [x] **AA-1.7 List** (R21). `permissions_view.rs:57,157`, `api/permissions.rs`: `savedChoices` on the
  effective route, only the caller's, `[]` when none, also for a missing tool or the old policy format.
  Tests: `choice_for_a_missing_tool_is_still_listed`, `another_persons_choice_is_not_listed`.
  `Decide: NOW — proof 3, cost 1, line launch proof`

- [x] **AA-1.8 Reset** (R22, R27 reset part). `DELETE /v1/agents/{urn}/permissions/choices/{choice_id}`,
  matched before the catalog delete (`api/mod.rs` ~823, which needs `catalog:write` and answers 405). Needs
  `approvals:write`. 204, 404, 403 as the spec says. Audit row in the same transaction (`workflow.rs:3296`).
  Tests: `reset_is_in_the_audit_log`, `reset_of_another_persons_choice_is_404`, `trigger_credential_cannot_save_or_reset`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [x] **AA-1.9 Receipt** (R24). `receipt.rs:636,687`, `run_facts.rs:34`: resolutions `approved-always` and
  `rejected-always` from `approvals.remember`; a call that a choice decided is its own line with
  `decidedBy: saved_choice` (allowed calls are only counted today). `decidedBy` already exists on the line.
  Tests: `saved_choice_call_is_not_shown_as_approved`, `always_press_reads_approved_always`.

  For wave 4: when a choice decides a call, build the run's decision row as for any call, with the plain ask's
  scope and rule, then call `Decision::record_on` (`saved_choices.rs`). Nothing else is written for the receipt.
  For wave 5: set `approvals.remember` to `Decision::as_str()` in the press's transaction, on released runs only.
  The receipt then reads approved or denied always, and puts the waiting call (same tool and arguments) on that line.
  `Decide: NOW — proof 2, cost 1, line launch proof`

- [x] **AA-1.10 Use a choice** (R9 R10 R11 R12 R13 R16, R7 part). `security.rs:1198`, at the ask branch ~1615-1745,
  before the card is made (`:1710`). Order: released run, plain ask, firm rule clear, then the choice.
  "Plain ask" also needs a what-if check that the call would pass if only the agent's rule said allow; this
  finds attached policies (`:445`, `:541`), which the tool's row does not show. Not plain: `ask_user`,
  `propose_change`, `ask_person`, `background_start`, colleague replies, page buttons (lease step
  `outside-action`), pinned-card and card-refresh runs. An allow still meets every later check
  (`:2460-3221`). A deny gives the exact text of R11 (`denials.rs:103`, `:748`).
  Tests: `saved_allow_still_meets_the_safety_checks`, `saved_deny_beats_an_earlier_allow_once`,
  `saved_deny_pauses_too`, `agent_allow_rule_ignores_a_saved_deny`, `attached_policy_ask_beats_a_saved_allow`,
  `legacy_policy_is_once_only`, `page_button_ignores_saved_choices`, `card_refresh_ignores_saved_choices`,
  `draft_run_ignores_saved_choices`, `reset_counts_in_a_run_that_is_going`.
  `Decide: NOW — proof 3, cost 3, line security floor`

- [x] **AA-1.11 One pass for one waiting call** (R15, R1 part). An approval today leaves a pass that the same
  call can use again for the whole session (`workflow.rs:1818`). When a saved deny exists, "Allow once" on an
  open card lets only that waiting call through, once; the mark is used up in one step and moves with
  `copy_session_hitl_grants` (`:1866`).
  Tests: `allow_once_on_an_open_card_after_always_deny_runs_once`, `other_open_card_still_needs_its_answer`,
  `one_pass_survives_a_resume_and_is_used_once`.
  `Decide: NOW — proof 3, cost 2, line security floor`

  Built in `choice_use.rs`. The pass is single-use whenever any choice, allow or deny, exists for the
  workspace and tool. A choice that cannot be read also sets aside the session grant. One exception:
  an Allow once of `run_step` stays a session grant, so a saved deny refuses it even when pressed later.
  For wave 5: in the press's transaction call `choice_use::revoke_passes` when "Always deny" keeps a
  deny (and drop its `allow(dead_code)`), and leave no grant for the pressed call. Offer Always only for
  `Ask::Plain`, not on the page-button step, with a clear verdict and a `choice_workspace`; all four
  are at hand in `register_hitl_suspend_inner`. `choice_workspace` wants the workspace's owner and
  agent to be the run's: confirm chat, job, hand-off and schedule runs all pass it.

- [x] **AA-1.12 Offer and press** (R1 to R8, R27 R28). The switch-on. Offer Always on clear plain asks
  (`session_targets.rs:436`, `:721`). Save choice, decision and `approvals.remember` in one transaction inside
  `decide_approval_with_surface`; today `api/decide.rs:133` and `:154` are two steps. "Always allow" makes no
  pass: the resumed call (`crates/vam-runtime/src/agent.rs:3536`) goes through because of the saved choice, so a
  reset in between asks again. Drafts keep today's path. Cards already open keep their old stamp.
  Tests: `always_press_grants_only_the_waiting_call`, `losing_always_press_saves_nothing`,
  `failed_decision_leaves_no_choice_and_an_open_card`, `same_always_press_changes_nothing`,
  `opposite_always_press_replaces_the_choice`, `admin_cannot_save_for_the_owner`, `slack_press_cannot_save`,
  `always_not_offered_is_409_with_the_reason`, `no_agent_tool_saves_or_resets_a_choice`,
  `card_from_before_the_update_stays_once_only`. Replace the old check at `security.rs:7272` and the
  "once only" ones in `session_targets.rs` and `tests/api_tests.rs:1244`.
  `Decide: NOW — proof 3, cost 3, line security floor`

- [x] **AA-1.13 Turn the scenarios on** (all scenario proofs). The other 10 new ones go `active`; edit the two changed
  ones; retire the old one and drop its name from `e2e/docs-features.yaml:261,487`, `security/permissions.md`,
  `runtime/workflow.md` and `orchestrator/catalog.md`, so `vam-e2e check` stays green.
  `Decide: NOW — proof 3, cost 1, line launch proof`

  All 10 are `active`: the two lines that could not pass as written were corrected in `a6b9cf78`, and both
  pass.

- [x] **AA-1.14 Docs and full check** (R26). `docs/src/content/docs/`: `security/permissions.md:7,59-61`,
  `runtime/workflow.md:15,116-117`, `orchestrator/catalog.md:6,40-41`, `orchestrator/member-agents.md:130`;
  `docs/api/openapi.yaml:3788,8697,10155`; `design/scenarios.md:555` (row A.9); spec statuses.
  Also: the audit event `vam.v1.permission.choice_reset` in `telemetry/event-catalog.md` (the two
  `openapi.yaml` additions of wave 3 are in already).
  Accept: no page says released agents are once only; the stay-green list passes.
  `Decide: NOW — proof 2, cost 1, line launch proof`

#### Coverage

| Requirement | Item | Wave | | Requirement | Item | Wave |
|---|---|---|---|---|---|---|
| R1 | 1.12, 1.11 | 5 | | R15 | 1.11 | 4 |
| R2 | 1.12 | 5 | | R16 | 1.2, 1.3, 1.10 | 1, 4 |
| R3 | 1.2, 1.12 | 1, 5 | | R17 | 1.3, 1.4 | 1 (scenarios 5) |
| R4 | 1.12 | 5 | | R18 | 1.3, 1.4, 1.10 | 1, 4 |
| R5 | 1.12 | 5 | | R19 | 1.3 | 1 |
| R6 | 1.12 | 5 | | R20 | 1.5 | 2 |
| R7 | 1.10, 1.12 | 4, 5 | | R21 | 1.7 | 3 |
| R8 | 1.12 | 5 | | R22 | 1.8 | 3 |
| R9 | 1.10 | 4 | | R23 | 1.8, 1.10 | 3, 4 |
| R10 | 1.10 | 4 | | R24 | 1.9 | 3 (scenarios 5) |
| R11 | 1.10 | 4 | | R25 | 1.6 | 2 |
| R12 | 1.10 | 4 | | R26 | 1.14 | 6 |
| R13 | 1.5, 1.6, 1.10 | 2, 4 | | R27 | 1.8, 1.12 | 3, 5 |
| R14 | 1.6 | 2 (scenario 5) | | R28 | 1.12 | 5 |

#### Waves

One after another, each on the lane tip. A wave that fails twice stops and comes back to the orchestrator.

| Wave | Items | Turns green | Model | Budget | Needs | Local tests | Status |
|---|---|---|---|---|---|---|---|
| 0 | 1.1 | none (pending, red for the right reason) | Sonnet 5.5 low | 60 min | | L0 | [x] |
| 1 | 1.2 1.3 1.4 | `a-shared-app-run-never-offers-always` | Sonnet 5.5 high: security boundary | 120 min | 0 | L1 | [x] |
| 2 | 1.5 1.6 | unit tests only | Sonnet 5.5 high: security boundary across runs | 90 min | 1 | L2 | [x] |
| 3 | 1.7 1.8 1.9 | unit tests only | Sonnet 5.5 medium: adds a route and API field | 75 min | 2 | L3 | [x] |
| 4 | 1.10 1.11 | unit tests only | Sonnet 5.5 high: security boundary | 110 min | 3 | L4 | [x] |
| 5 | 1.12 1.13 | the other 10 new, 2 changed | Sonnet 5.5 high: security boundary, one-step save under races | 110 min | 4 | L5 | [x] |
| 6 | 1.14 | the stay-green list | Sonnet 5.5 low | 60 min | 5 | L6 | [x] |

Progress:

- W5 (2026-12-24): closed. Fixed before closing: an Always press with amended arguments (400) or on a card past
  its deadline (409) saves nothing, and a press deletes the call's older grants in every session of the run.
- W6 (2026-12-24): docs, `openapi.yaml` with its generated types and the `--always` help done. Local L6 green:
  orchestrator lib 3676 (2 ignored), `api_tests` 204, the 30 scenarios, docs build. No CI run.

**Why the lane is safe after every wave.** Until wave 5 every "Always" press on a released run still
answers 409 and no card offers it, so no choice can exist outside a unit test. Waves 1 and 2 only add the rule that
pauses, plus card reasons. Wave 3 can only show and remove choices. Wave 4 reads choices, but only
through the "clear" value from wave 1, and there are none to read. Wave 5 starts only when the tests of waves
1 to 4 are green on the lane tip. If wave 5 is not finished, it is not merged into the lane.

**Local tests.** No CI. Run once per shell, from the repo root:

```
export CARGO_TARGET_DIR=/home/user/VAM/target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
```

Every wave that touches Rust (1 to 5) runs this "base" first, then its own line:

```
cargo fmt --all --check
cargo +1.97.0 clippy -p vam-orchestrator --all-targets -- -D warnings
cargo +1.97.0 clippy -p vam-orchestrator --all-targets --features vam-orchestrator/process-guest -- -D warnings
```

`T x` means `cargo test -p vam-orchestrator --lib x`, one call per name (cargo takes one filter); run every
test named in the wave's items. `S a,b` means `scripts/e2e/run.sh --scenarios a,b`.
**Never run `cargo test --tests` for the whole vam-orchestrator: it fills the disk.** Name one test file at a time.

- **L0:** `cargo run -p vam-e2e -- check`; `S` with the 11 new names, each red at the expected step.
- **L1:** base; `T whose_words`; `T saved_choices`; `T session_targets`; `S a-shared-app-run-never-offers-always,released-agent-approvals-are-once-only,remember-asks-after-the-run-reads-flagged-text`
- **L2:** base; `T whose_words`; `T background`; `T delegation`; `T grants`; `T app_retention`; `S a-background-job-comes-back-for-review-and-applies,a-delegated-agent-asks-the-member-in-its-own-thread,a-scheduled-assistant-hands-work-off-and-reports-back,erasing-a-space-scrubs-what-its-runs-held`
- **L3:** base; `T saved_choices`; `T receipt`; `cargo test -p vam-orchestrator --test permissions_api_tests`; the same with `--test permissions_view_tests`; `S receipt-shows-denial-before-approval`
- **L4:** base; `T security`; `T hitl`; `T saved_choices`; `S approval-suspends-and-resumes,parked-approval-survives-a-restart,released-agent-approvals-are-once-only,booking-asks-with-the-skills-card-and-approve-books-it-unchanged,an-outside-action-the-policy-asks-about-waits-for-approval`
- **L5:** base; `T security`; `T session_targets`; `T workflow`; `T decide`; `cargo test -p vam-orchestrator --test api_tests decide_always_on_a_run_without_a_draft` (or its new name); `cargo run -p vam-e2e -- check`; `S` with the 11 new and 2 changed names, then `slack-decision-needs-the-handle-and-the-linked-account,an-app-approval-reaches-the-app-owner`
- **L6:** `cargo fmt --all --check`; `cargo run -p vam-e2e -- check`; `(cd docs && npm ci && npm run build)`; `S` with the whole stay-green list, the 11 new and the 2 changed.

#### Risks

1. **An approval leaves a reusable pass** (`workflow.rs:1818`). It would outlive a reset or beat a saved deny
   (R1 R11 R15 R23). Answer: no pass on "Always allow"; one-use pass in AA-1.11.
2. **Page buttons look like the owner** (`outside_action_confirm.rs` ~590, ~845). They run with an empty source,
   or inside a run that is already going. Only the lease step tells them apart (R9). Answer: check the step, with its own test.
3. **Facts about whose words are thin.** They are kept per run, write errors are dropped (`trajectory.rs:171`), a
   shortened chat forgets old runs (`crates/vam-storage/src/thread_log/read.rs:281`), and a joined report names one child
   (R16 R19 R20). Answer: lasting marks and a "not saved" list.
4. **Attached policies are not in the tool's row** (`security.rs:541`), so an ask can look plain (R9). Answer: the what-if check.
5. **Lookups that hide errors:** `background.rs:1177`, `app_spaces.rs:52`. The new code must not call them.
6. **No pass after "Always allow"** may show a second card when a call's earlier result is unknown (`security.rs:2460`). Rare and safe.
7. `security.rs` is about 8,900 lines. Waves 4 and 5 keep new logic in the new modules, with only calls in `security.rs`.

#### Answered by the owner (2026-12-24 06:45Z)

Internal storage beyond the design's "one new table" is approved: one small internal table of paused chats, runs and
grants (R19, R20), and one internal column on `hitl_grants` for the single-use pass (R15). Neither shows in the API.
The defaults of the seven questions below are approved too, as shown on the plan page.

#### Questions, all answered with the default

1. The spec gives no text for once-only causes other than the five. Default: `an attached policy asks every time`,
   `a card refresh asks every time`, `a page button asks every time`; today's text stays where it is still true. Decide before wave 4.
2. Receipt of an "Always" press on a draft run? Default: as today, since R7 says drafts do not change.
3. A paused chat that continues after an agent upgrade (`spaces.rs:761`)? Default: stays paused.
4. A paused chat that edits an existing schedule? Default: pauses it only when it replaces what the schedule
   runs, because only that makes a new grant (`brokers/vam-schedule/src/ops.rs:717`). A change of time does not.
5. A chat that becomes paused after it made a schedule? Default: the schedule is not paused; its state is fixed when made.
6. A colleague request that expires, so the report holds no colleague words? Default: still paused, by its source.
7. A chat paused after a card offered Always, but before the press? Default: the press saves the choice, and the
   waiting call asks once more, once only.

**Phase close (2026-12-24):** all 28 requirements met, 30 of 30 scenarios and 3,676 lib tests green, each wave and the
whole phase reviewed by a separate read-only agent (in place of `/code-review`). Spec verified. Release to `main` waits for the whole lane decision; CI runs then.

**Team checklist, AA1**

1. Chat with a released agent that must ask to write a file; press Always allow. **See:** a new chat in that workspace does not ask.
2. Read the agent's effective permissions. **See:** the choice, with the workspace's name.
3. Reset it. **See:** the next call asks.
4. Let the agent read a page with suspicious text. **See:** the card offers no Always and says why; a new chat is clean.

### Phase AA4: the richer question card

**Goal:** a question can carry background, points, two to four options with a recommendation; the person
presses an option, writes own words, or skips, and a skip no longer stops the agent.
**Spec:** `spec/features/always-allow/4-richer-question-card.md` (AA-R400 to AA-R424).
**Depends on:** none (order against AA1: see "Conflicts with AA1").
**Plan:** approved by Roshan 2026-12-24, with the paid run of Q1.
**Exit:** all 25 requirements verified; the six scenarios below active and green; app and VAM give the
same result on the same card; the paid `tr2-route-ask` run reported (Q1).

Line numbers are from VAM `42b396e` and Squrell-App `c374a85`; search by name if they moved.
[V] = verified by reading the code, [I] = inferred. Nothing was run while planning.

#### Scenario delta (wave 0)

All are `layer: process`, set `pending` with `expectFail {step, class: product}`, and each must be red at the
named step. Existing world pieces are enough [I]: `org-admin`, `agent-with-builtins`, `agent-plain`,
`playbook-with-gate`, `agent-with-every-route`.

| Scenario | Change | Given | Red today because | Green in |
|---|---|---|---|---|
| `a-question-with-options-takes-an-option-or-own-words` | new | `agent-with-builtins` | the schema refuses `options`, so no approval opens | W1 |
| `a-question-card-with-a-wrong-shape-is-not-shown` | new | `agent-with-builtins` | the corrected card is refused too, so none opens | W1 |
| `a-skipped-question-lets-the-agent-carry-on` | new | `agent-with-builtins` | a skip turns the tools off, so the other file is not written | W2 |
| `a-skipped-question-is-not-asked-again` | new | `agent-with-builtins` | the run is told to stop; the refusal text never appears | W2 |
| `rejected-question-ends-the-run-within-three-turns` | changed: ask, skip, one "Playbook finish is incomplete", second finish, failed naming `prepare`; the "absent" check becomes "present" | `playbook-with-gate`, `agent-plain` | the message never appears after a refusal | W2 |
| `a-request-missing-a-key-detail-is-asked-first` | changed: the mock's last rule matches `toolName: ask_user`, not "denied your tool request"; description says "skipped"; the checks stay | `agent-with-every-route` | no mock rule answers: the last message is the "denied" note, not the tool result [I] | W2 |

The last row is red with `class: scenario`, not product: no mock rule answers until a skip is the question's result.

Must stay green in every wave: `question-waits-for-an-answer-and-resumes`,
`decision-on-a-warm-session-resumes-once`, `a-denied-delegation-starts-nothing`,
`a-request-needing-a-missing-tool-proposes-the-change` (below: "the four guards").

- [x] `AA-4.0`: write the six files above in `e2e/scenarios/`, and their rows in `design/scenarios.md` if that
  page lists them. Use `answer: {response, refused: true}` for blank text, `thread-record` with min/max for
  "exactly one question", `receipt.metering.approvals` for "no second card". Build waves only remove `pending`;
  they never edit a `then`.

#### Items

**W1: the card's data and Slack (VAM)**

- [x] `AA-4.1` **Fields and rules** (AA-R400, R401, R402, R403, R404; R423 VAM half).
  - `spec/jig/builtins/question.json`: add `context`, `points`, `options`, `recommended`, `recommendedReason` with
    the spec's limits; the `ir` part does not change.
  - `crates/vam-spec/src/jig.rs`: `check_data` :1461 gets the cross-field rules of R401 after the schema check, each
    error naming the field; `check_result` :1504 (rule at :1526) accepts 1 to 4,000 non-blank characters when
    `options` is present; update the comment at :1492.
  - Define "blank" and "ignoring case and outer spaces" once, in words, in that comment (see Risks) and add cases
    the app can copy.
  - No edit expected in `crates/vam-spec/src/outbox.rs` or `crates/vam-orchestrator/src/hitl.rs`
    (`question_approval` :400, `validate_question_answer` :427): both go through the checker [V].
  - Tests: `question_data_takes_the_new_fields`, `question_data_rules`, `options_take_a_label_or_own_words`,
    `an_options_card_keeps_the_old_shape`; existing `question_data_and_result_rules`
    (`crates/vam-spec/src/jig/tests.rs:305`) stays; the digest test (:412) takes the new value.
  - Accept: a card without new fields gives the same bytes and results as before.
- [x] `AA-4.2` **What the agent is told** (AA-R405). `crates/vam-runtime/src/outbox.rs:88` (`ask_user` description; it
  already embeds the schema). Test `ask_user_says_how_to_fill_the_card` beside :493. Short: it is paid on every turn.
- [x] `AA-4.3` **Slack** (AA-R414, R415). `crates/vam-orchestrator/src/notify_delivery.rs`: question arm of
  `build_rendering` :1540-1562, `question_ir` :1481 (labels from `options`), a new text builder with the spec's cut
  order, 2,500 bytes for a question with new fields; `agent_text` :1343 and the 1,024 limit :61 stay for the rest.
  Count the size after escaping `&`, `<`, `>`: the broker cuts the finished block at 3,000 characters
  (`brokers/vam-notify/src/slack/render.rs:19`, :101-110) and a cut there loses the closing fence. No broker code
  change expected [I]. Correct "at most 1 KiB" in `docs/src/content/docs/hosted/notify.md:57` and the comment at
  `proto/vam/v1/hosted_services.proto:483` (Q5). Tests in `notify_delivery/tests.rs`:
  `an_options_card_is_a_pick_list_in_slack`, `slack_text_has_background_and_options`,
  `long_slack_text_keeps_every_option_name`.

**W2: Skip (VAM)**

- [x] `AA-4.4` **A skip resumes like an answer** (AA-R406, R407, R408, R409, R413). One switch decides it:
  `hitl_resume_kind`, `crates/vam-orchestrator/src/api/mod.rs:4607`. Kind `question` with `REJECTED` goes the answer
  way; `change_proposal` with `REJECTED` stays a refusal, so do not reuse `is_answer_kind` (it covers both).
  `api/question.rs:46` `answer_resume_inputs` builds the R406 result instead of reading a stored answer. The guest needs
  no change for this [V]: `agent.rs:351-505` gives `hitl_answer` to the model as the tool result.
  Record, receipt and decide path stay as today: no edit in `workflow.rs:1567-1592` or `api/decide.rs`.
  Tests: `a_skip_resumes_like_an_answer` (both ask cards), `every_client_skips_the_same_way`, `only_a_press_is_a_skip`,
  `a_skip_needs_nothing_new_in_the_guest`; existing `declining_answers_the_user_declined_to_answer` and
  `a_denied_resume_keeps_the_conversation_and_answers_the_real_call` stay.
- [x] `AA-4.5` **A gate and a skip together** (AA-R412). `crates/vam-orchestrator/src/api/resume_decisions.rs`:
  `describe` question arm :226-236 says "skipped"; `attach_note` :~255 must send a skipped question to
  `hitl_decisions_note`, not `hitl_denied_note` (that key would bring the stop message back). Test
  `a_skip_and_a_gate_are_one_resume`; pattern in `workflow.rs:7942`.
- [x] `AA-4.6` **Not asked again** (AA-R410). `gate_ask_user`, `crates/vam-orchestrator/src/security.rs:2787`: after
  `plan_ask_user`, before parking. Read the run's `question` rows in a new small module (for example
  `question_skips.rs`), not in `workflow.rs`. Rows in order of decision: `REJECTED` adds one, `SUBMITTED` resets, `EXPIRED`
  and `CANCELLED` do not count. Compare `data.question`, never the approval message (mismatch 3).
  The refusal reaches the agent without "denied by security policy" in front (mismatch 1; `denied_observation`,
  `crates/vam-runtime/src/agent.rs:3428`). Test `three_skips_in_a_row_end_the_questions`.
- [x] `AA-4.7` **One more try at a playbook finish** (AA-R411). `crates/vam-runtime/src/agent.rs`: finish checks at
  :1176-1230 (`task_complete`) and :2008-2060 (text reply), `FinishReport` :~2497, `decide_playbook_finish` :~2520,
  `parse_finish_report` :~2663. The host already returns `missing_steps` (`host_tools.rs:1885`) [V]; the guest must read
  it. State comes from the messages, so it survives a pause: a skip result, then a later "Playbook finish is incomplete"
  message and its number of missing steps. Give the judge calls beside them (:1198, :2039) the same limit. Only
  missing steps count; an open gate or a schema error stays as today [I]. Move
  `a_denied_call_ends_a_playbook_run_at_the_first_incomplete_finish` (:8972) to a denied tool.
  Test `a_skip_gets_one_more_try_at_the_playbook`, also with a gate pause in between.
- [x] `AA-4.8` **Docs and help** (AA-R424). `docs/api/openapi.yaml` :6338, :10074, :10147, :10152;
  `docs/src/content/docs/runtime/jig.md` :83, :129-151; `runtime/inbox-outbox.md` :74-98; `orchestrator/notifications.md`;
  `hosted/notify.md:76`; `sdk/typescript/README.md` :18, :40; `crates/vam-cli/src/cmd/run.rs` :149-161. Regenerate
  `sdk/typescript/src/generated/openapi.d.ts` with `npm run gen`.

**W3: the card in the app (Squrell-App)**

- [x] `AA-4.9` **Same checker** (AA-R423 app half). Copy `question.json` from the merged W1 byte for byte to
  `src/jig/spec/builtins/`; same rules in `src/jig/check.ts` (`checkData` :~630, `checkResult` :~655-680); new
  `PINNED_SPEC_DIGEST` in `src/jig/specDigest.ts`; the W1 cases in `src/jig/fixtures/parity.json`; `check.test.ts`.
- [x] `AA-4.10` **The card** (AA-R416, R417, R418, R420, R422). `src/components/chat/HitlActionCard.tsx` (question block);
  `approvalToActionCard` in `src/services/approvals.ts` reads the new fields; `src/types/hitl.ts:42-71`. The chat title is a
  new optional prop, passed where the card is used (`DashboardChatView.tsx:1835-1858`, from `threadName` :269); no title
  means no line, not "Untitled". Tests in new `HitlActionCard.question.test.tsx`, named as in the spec; fix the old
  texts in `HitlActionCard.test.tsx:253-323` and `HitlActionCard.questionWording.test.tsx`.
- [x] `AA-4.11` **Sent, skipped, failed** (AA-R419). New card state "skipped": `approvals.ts` `decidedCardStatus` :83,
  `mergeRunApprovals` :118, `selectApprovalCardMessages` :279; `src/context/WorkspaceChatContext.tsx:2864` must count
  decision 2 on a question as a resume, and must not on other kinds. Tests as named in the spec.
- [x] `AA-4.12` **The drawer** (AA-R421). `src/components/notifications/NotificationsPanel.tsx`: replace the question
  block :553-597 with the same card; hide the agent text :520 for questions, so the question shows once; `decide` :338-352
  swallows errors today and must throw for the card. `src/types/vamNotifications.ts` `QuestionView` :167.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Local checks (no CI) | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| W0 | AA-4.0 | none (six pending, red for the right reason) | VAM | Sonnet 5.5 low | 45 min | none | A; `scripts/e2e/run.sh --scenarios <the six>`; the four guards | [x] | #505 |
| W1 | AA-4.1 to 4.3 | the two options scenarios | VAM | Sonnet 5.5 medium | 90 min | W0 | A; B; C with `-p vam-spec -p vam-runtime -p vam-orchestrator -p vam-notify` | [x] | #509 |
| W2 | AA-4.4 to 4.8 | the four skip scenarios | VAM | Sonnet 5.5 medium | 90 min | W1 | A; B; C with `-p vam-runtime -p vam-orchestrator -p vam-cli`; D | [x] | #512 |
| W3 | AA-4.9 to 4.12 | none (vitest) | app | Sonnet 5.5 low | 90 min | W1 merged | E | [x] | Squrell-App #127, #129 |

- **A** `cargo run -p vam-e2e -- check`
- **B** `scripts/ci/local.sh --fast --base origin/feat/always-allow --scenarios <the wave's scenarios and the four guards>`
  (format, protos, manifests, `cargo check`, tests of the affected crates, then those scenarios). W1
  edits `vam-spec` and `proto/`, so there it tests the whole workspace
- **C** `cargo +1.97.0 clippy <packages> --all-targets -- -D warnings`, and once more with
  `--features vam-runtime/process-guest,vam-orchestrator/process-guest`; script B does not run clippy
- **D** in `sdk/typescript`: `npm ci && npm run gen && npm run typecheck && npm test`
- **E** `yarn install --frozen-lockfile && yarn tsc --noEmit && CI=1 yarn test` (as `pr-tests.yml` does)

Why not low everywhere: W1 crosses `vam-spec`, `vam-runtime` and `vam-orchestrator`, and freezes a contract the app copies.
W2 changes how a parked run resumes and the guest's finish loop. W3 is one app area with every place named.

W3 may run beside W2: it needs only W1's `question.json`, digest and parity cases [V]. Nothing in the app may run
before W1. W0 may instead be W1's first commit to save a session; the default is a separate wave, so that the scenarios are
not written by the agent that must pass them. W1 and W2 touch VM paths (`lane: yes`): the guest image must be rebuilt with the
release.

Coverage: W1 R400 to R405, R414, R415, R423 (VAM) · W2 R406 to R413, R424 · W3 R416 to R422, R423 (app).

#### Conflicts with AA1

AA1's files are inferred from its spec and design §10, not from its branch.

| Place | AA1 | AA4 | How to keep it small |
|---|---|---|---|
| `security.rs` | the tool decision flow | only `gate_ask_user` :2787 (W2) | different functions; the query lives in its own file; merge the lane in first and re-run |
| `workflow.rs`, `api/decide.rs`, `receipt.rs` | saving a choice when a card is decided | no edit planned | if W2 needs one, stop and report |
| `api/mod.rs`, `api/resume_decisions.rs` | perhaps, for resumes | `hitl_resume_kind`, notes (W2) | same order |
| `lib.rs` | a new `mod` line | a new `mod` line (W2) | trivial |
| `docs/api/openapi.yaml` and the generated SDK types | new routes | decide and question text (W2) | the later one rebases and regenerates; never merge the generated file by hand |
| `design/scenarios.md`, `e2e/docs-features.yaml`, this file | rows | rows | add rows only |

Order: no wave waits for AA1. W1 shares no source file with it. W2 shares files but not functions, so whoever merges second
merges the lane in and re-runs its tests. No conflict in the app: AA1 has no app work. AA3 later edits the same card as W3.

#### Spec mismatches

Default in each case: build as written here; no spec edit unless the owner wants one.

1. **The refusal text has words in front** [V]. The guest shows any refusal as "Error: Tool 'ask_user' was denied by security
   policy: ..." (`agent.rs:3428-3441`). So R410's "The person skipped this..." arrives behind "denied", close to what
   R412 forbids for notes. Decision: build R410 as written. W2 gives this one refusal a marker, as `JOURNAL_UNAVAILABLE_MARKER`
   does, so the result is only the contract text. An older guest image still shows the prefix. R401 keeps its wrapper "as today".
2. **R424 leaves out a page that R415 makes wrong** [V]. `hosted/notify.md:57` and `hosted_services.proto:483` say agent text is at
   most 1 KiB. Default: W1 corrects both.
3. **R410 "same question text" does not fit the approve card** [V]. `vam.approve` has no `question` and its message is a
   constant (`hitl.rs:402-405`); comparing messages would block every second approve card. Default: only the three-in-a-row
   rule applies to it.
4. **R415 says two things about a plain question** [V]. Its first line is about questions with new fields, its contract says
   2,500 bytes "for a question", and R403 says plain cards stay as today (1,024, `notify_delivery.rs:61`). Default: plain stays at 1,024.
5. **R413 "uses only `hitl_resume` and `hitl_answer`"** [V]. The resume also carries `approved_tool`, `approved_tool_args` and a
   `hitl_resume_note` ("Human approval was granted...") that the guest ignores for a question (`agent.rs:354`). Default:
   the test checks that no `hitl_denied*` key is there.
6. **R408 "a Skip sent after that is refused"** [V]. Expiry counts from the sweep that marks the row. A press after the
   deadline but before the sweep is accepted, as answers are today. Default: keep; the test marks the row expired first.
7. **R406 "tools still on" has one exception** [V code, I reach]. If the saved conversation is missing, the guest forces a final answer
   (`agent.rs:3293`), as for an answered question today. Default: leave.
8. **R421 and R419** [I]. The drawer closes after a decision, so "You skipped this question" is seen in the chat only. Default: accept.

#### Risks

- **Two checkers, two string rules.** Rust and JavaScript trim and lower-case some characters differently (U+0085, U+FEFF, some
  capitals). W1 writes one explicit rule and parity cases; W3 follows it.
- **A long run can lose the skip.** Compaction may summarise away the skip or the first try; then the turn limit ends the
  run instead of R411. R410 is safe: it counts from the database.
- **Repeated refusals.** An agent that keeps asking gets the same error each time; the loop check may stop it first [I].
- **The app's race guards.** A skip must count as sent, not denied, in `mergeRunApprovals`, or the card flips back.
- **A wave PR still starts CI today.** `rust.yml:11` and the app's `pr-tests.yml:7` run on PRs into any branch until VAM #504
  and Squrell-App #125 reach the lane. Until then the last commit of each wave PR carries `[skip ci]`, which GitHub honours
  for `pull_request` runs. This phase does not change workflows.
- **No CI until release.** Clippy, the affected tests and the guards must really be run by each wave. All six scenarios must be
  active before the release PR.
- **`tr2-route-ask` may turn red for a good reason** (Q2).

#### Open questions

- **Q1. The paid run of `tr2-route-ask`.** It needs KVM and a model key; this cloud machine has no `/dev/kvm`. Way A: the manual
  workflow `bench.yml`, which builds the guest image and uses the repo secret `VERCEL_AI_GATEWAY_API_KEY` (not checked
  that it is set):
  `gh workflow run bench.yml --ref feat/always-allow -f task_set=0.6.0 -f scenarios=a-request-missing-a-key-detail-is-asked-first -f models=anthropic/claude-haiku-5.5 -f k=5 -f max_usd_per_job=0.25`.
  Way B: the owner's Mac (`vamlima`, `e2e/README.md`) after an image rebuild. Cost about 0.01 to 0.02 USD, capped at 0.25 [I].
  It is a GitHub Action, though not CI. No earlier real result for set 0.6.0 is in `bench/results`, so there is
  nothing to compare with. **Answered 2026-12-24:** way A, once, after W2 (needs the GitHub billing lock cleared).
- **Q2. If that run is red only because of `turns: 2`.** With tools on, a real model may use one more tool and still behave well.
  **Default:** report it and propose a spec change for that check; do not change it silently.
- **Q3. Slack length of a plain question.** **Default:** stays at 1,024 bytes (mismatch 4).
- **Q5. Correct `hosted/notify.md` and the proto comment in W1.** **Default:** yes (mismatch 2).

**Phase close (2026-12-24):** all 25 requirements met, all six scenarios active and green, final spec review done. Open: the paid run
of Q1. Run 51558199424 did not start, because the GitHub account is locked by a billing issue. The spec becomes `verified` after
that run. The lane then waits for the combined release, which must rebuild the guest image.

**Team checklist, AA4** (after the nodes run the new vamd and guest image, and the app is updated)

1. Ask an agent to tidy a folder and to ask before it deletes. **See:** a card with background and lettered options; perhaps a recommendation.
2. Press an option. **See:** "You answered this question", then the agent follows it.
3. Repeat, and answer in your own words. **See:** the agent follows your words.
4. Repeat, and press Skip. **See:** "You skipped this question"; the agent goes on, does not delete, and says what it left out.
5. Open a waiting question from the notifications drawer. **See:** the same card.
6. With Slack connected, look at the same question there. **See:** the background and options as text, and a pick list.

**Report:** pass, or the step number with a screenshot.

## Explicitly later

- Seen while building AA1, older than it: an "approved" decision that carries `amendedArgs` stores and uses them without the
  "amended" checks (`api/decide.rs`). No scenario takes an approved `run_step` through a real resume.
- Links and file previews on cards, the rich layout in Slack, a second checker model, organisation rules, allowing only
  some commands of `run`, "ask every time" as an agent's default, `vam` commands for all this.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-24 | AA1 | Tracker opened, plan drafted and approved |
| 2026-12-24 | AA4 | Plan approved; W0: 0 green, 6 red as expected (4 new, 2 changed), 4 guards green; 0 fix cycles; 11 min |
| 2026-12-24 | AA4 | W1: card fields, agent text, Slack; 2 scenarios green, 4 still red for W2; 8,025 workspace tests pass; review: all met, one cut-order test added; 57 min |
| 2026-12-24 | AA1 | W0: 11 scenarios pending, all red for the right reason; review found 5 gaps, all closed; 0 fix cycles |
| 2026-12-24 | AA1 | W1: tables, firm rule for one chat, card reasons; 1 scenario green; 361 unit tests; spec review passed, 5 follow-ups go to W2; 1 fix cycle; 43 min |
| 2026-12-24 | AA4 | W2: Skip, limits, docs; 4 scenarios green (all six active); review found 3 gaps in the playbook limit, closed in 1 fix cycle; 57 min |
| 2026-12-24 | AA1 | W2: hand-offs, reports, jobs, schedules, main workspace, erase, skill web scan; no scenario due, 5 checked green; 458 unit tests; review found 7 points, all fixed; accepted: a mark that fails to save is lost if the node restarts before the next check |
| 2026-12-24 | AA1 | W3: list, reset with audit record, receipt words; no scenario due, 1 checked green; 141 tests; spec review: no defect, 3 test gaps go to W4; 0 fix cycles; 16 min |
| 2026-12-24 | AA4 | W3: the card in the chat and the drawer; 2,271 app tests pass; review bugs fixed in 1 cycle. Phase review: 24 met, 1 partly (a card vanished after the answer when the agent had already written text), fixed |
| 2026-12-24 | AA1 | W4: a saved choice answers a plain ask, one-use pass, deny text, card reasons, W3 test gaps (a failing audit write cannot be forced in the ledger, so no test); nothing saves or offers yet; no scenario due, 8 checked green; 398 unit tests; six rules each shown to fail a test when removed |
| 2026-12-24 | AA1 | W4: saved choices are read and used, one-use pass, card reasons; no scenario due, 8 checked green; 455 unit tests; review found 2 gaps (a paused chat honoured an old Allow once past a saved deny; run_step), both fixed; 1 fix cycle; 100 min |
| 2026-12-24 | AA1 | W5: offer and press, the switch-on; 17 spec requirements newly met; 11 of the 13 wave scenarios green, 2 pending on a scenario line each, all 17 stay-green ones green; 425 unit tests; seven rules each shown to fail a test when removed; no CI |
