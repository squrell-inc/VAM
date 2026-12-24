# Workstream: Always allow

```yaml
status: active
slug: always-allow
current_phase: 1
design_docs:
  - design/always-allow.md
  - spec/features/always-allow/1-saved-choices.md
branch: feat/always-allow (VAM; the app repo joins at AA3)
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

## Status legend

`[ ]` not started, `[~]` in progress, `[x]` done

## Phases

- **AA1, saved choices (VAM):** Always allow and Always deny work on released agents, follow the firm rule, can be listed and reset. Planned below.
- **AA2, this run and ask every time (VAM):** both new values work. After AA1. Not planned.
- **AA3, the app:** new button, correct cards, saved choices with reset. After AA2. Not planned.
- **AA4, richer question card (VAM and app):** depends on nothing, may run beside AA1. Not planned.
- **AA5, the agent raises its hand (VAM):** after AA1 and AA4. Not planned.
- **AA6, same layout on other cards (app and VAM):** after AA3 and AA4. Not planned.

### Phase AA1: saved choices on released agents

**Spec:** approved 2026-12-24 (AA-R1 to AA-R28). **Plan:** drafted 2026-12-24, not yet approved.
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

- [ ] **AA-1.1 Scenarios and world pieces** (all rows above). Files: `e2e/scenarios/`, `e2e/world/`.
  Accept: 11 new ones are `pending` and each fails at the step AA1 adds (Always press answers 409, the
  shared App reason text differs, or `savedChoices` is missing), not in setup. The two changed scenarios and the
  retirement wait for AA-1.13, so today's suite stays green.
  `Decide: NOW — proof 3, cost 1, line launch proof: test first`

- [ ] **AA-1.2 Storage** (R3 table part, R16 part). New `saved_choices.rs`: table `tool_choices` as design
  section 5, unique on workspace, run (empty) and tool; column `approvals.remember`; both added in
  `hitl.rs:102`. A row with a `run_id` is ignored. The lookup needs a "clear" value that only AA-1.3 can
  build, so no code can read a choice without running the firm rule first.
  Tests: `unreadable_choices_ask`, `a_row_with_a_run_is_ignored`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [ ] **AA-1.3 Firm rule for one chat** (R16 R17 R18 R19). New `whose_words.rs`. Input is the run bound to
  the session (`security.rs` ~1385), never the lease. Causes: shared App (`catalog.rs:2675`; do not use
  `app_spaces.rs:52`, it reads an error as "not shared"), run source (`api/run_start.rs:20-95`), a thread
  opened by a request (`spaces.rs:175-218`), a flagged mark (`host_tools.rs:2968`, `:3021`). Anything
  unknown or unreadable is "could not check". A lasting chat mark is written when the session starts
  (beside `manager.rs:2551`), when text is flagged, and in `apply_thread_start` (`api/mod.rs:3953`) for
  chats from before the update. A failed flag save is remembered in memory and tried again.
  Tests: `each_outside_source_pauses_choices`, `unreadable_source_asks`, `unknown_source_asks`,
  `call_without_a_run_asks`, `unsaved_mark_asks`, `pause_survives_a_shortened_chat`, `pause_survives_a_restart`.
  `Decide: NOW — proof 3, cost 3, line security floor`

- [ ] **AA-1.4 Reasons on cards** (R17 R18 text; nothing offered). `session_targets.rs:27`, `:436`,
  `workflow.rs:965-1024`: a paused released card carries the exact text from spec answer 4; all others keep
  today's text; `alwaysOffered` stays false everywhere.
  Tests: `paused_card_says_why`. Green: `a-shared-app-run-never-offers-always`.
  `Decide: NOW — proof 2, cost 1, line launch proof`

- [ ] **AA-1.5 Firm rule across runs** (R20, R13 source part). `whose_words.rs` follows `delegate:` to the
  parent, `report:` to **every** child with that `delegations.report_run_id` (`delegation/report.rs` ~440
  names only one), and `background:` to the starting run (`background.rs:108`). A run grant made in a
  paused run carries the mark to each run it fires (`grants.rs` ~608-658). `broker:vam.schedule` exactly is the
  owner's (`delegation.rs:36`). `continue_thread_fresh` (`spaces.rs:761`) copies the mark.
  Tests: `hand_off_from_a_paused_run_is_paused`, `background_job_from_a_paused_run_is_paused`,
  `report_from_a_paused_run_pauses_the_reader`, `schedule_from_a_paused_run_is_paused`,
  `joined_report_checks_every_child`.
  `Decide: NOW — proof 3, cost 2, line security floor`

- [ ] **AA-1.6 Which workspace, and erase** (R13 R14 R25). Take the workspace from the run's own spec
  (`caller_context.rs:72-80`), since `runs.space_id` is empty on queued runs. A strict main-workspace
  lookup beside `background.rs:1177`, which today gives "none" for an error too. Delete choices in
  `app_retention.rs:330`.
  Tests: `hand_off_uses_its_own_workspaces_choices`, `unknown_main_workspace_asks`, `erasing_a_space_deletes_its_choices`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [ ] **AA-1.7 List** (R21). `permissions_view.rs:57,157`, `api/permissions.rs`: `savedChoices` on the
  effective route, only the caller's, `[]` when none, also for a missing tool or the old policy format.
  Tests: `choice_for_a_missing_tool_is_still_listed`, `another_persons_choice_is_not_listed`.
  `Decide: NOW — proof 3, cost 1, line launch proof`

- [ ] **AA-1.8 Reset** (R22, R27 reset part). `DELETE /v1/agents/{urn}/permissions/choices/{choice_id}`,
  matched before the catalog delete (`api/mod.rs` ~823, which needs `catalog:write` and answers 405). Needs
  `approvals:write`. 204, 404, 403 as the spec says. Audit row in the same transaction (`workflow.rs:3296`).
  Tests: `reset_is_in_the_audit_log`, `reset_of_another_persons_choice_is_404`, `trigger_credential_cannot_save_or_reset`.
  `Decide: NOW — proof 3, cost 1, line security floor`

- [ ] **AA-1.9 Receipt** (R24). `receipt.rs:636,687`, `run_facts.rs:34`: resolutions `approved-always` and
  `rejected-always` from `approvals.remember`; a call that a choice decided is its own line with
  `decidedBy: saved_choice` (allowed calls are only counted today). `decidedBy` already exists on the line.
  Tests: `saved_choice_call_is_not_shown_as_approved`, `always_press_reads_approved_always`.
  `Decide: NOW — proof 2, cost 1, line launch proof`

- [ ] **AA-1.10 Use a choice** (R9 R10 R11 R12 R13 R16, R7 part). `security.rs:1198`, at the ask branch ~1615-1745,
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

- [ ] **AA-1.11 One pass for one waiting call** (R15, R1 part). An approval today leaves a pass that the same
  call can use again for the whole session (`workflow.rs:1818`). When a saved deny exists, "Allow once" on an
  open card lets only that waiting call through, once; the mark is used up in one step and moves with
  `copy_session_hitl_grants` (`:1866`).
  Tests: `allow_once_on_an_open_card_after_always_deny_runs_once`, `other_open_card_still_needs_its_answer`,
  `one_pass_survives_a_resume_and_is_used_once`.
  `Decide: NOW — proof 3, cost 2, line security floor`

- [ ] **AA-1.12 Offer and press** (R1 to R8, R27 R28). The switch-on. Offer Always on clear plain asks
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

- [ ] **AA-1.13 Turn the scenarios on** (all scenario proofs). The other 10 new ones go `active`; edit the two changed
  ones; retire the old one and drop its name from `e2e/docs-features.yaml:261,487`, `security/permissions.md`,
  `runtime/workflow.md` and `orchestrator/catalog.md`, so `vam-e2e check` stays green.
  `Decide: NOW — proof 3, cost 1, line launch proof`

- [ ] **AA-1.14 Docs and full check** (R26). `docs/src/content/docs/`: `security/permissions.md:7,59-61`,
  `runtime/workflow.md:15,116-117`, `orchestrator/catalog.md:6,40-41`, `orchestrator/member-agents.md:130`;
  `docs/api/openapi.yaml:3788,8697,10155`; `design/scenarios.md:555` (row A.9); spec statuses.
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
| 0 | 1.1 | none (pending, red for the right reason) | Sonnet 5.5 low | 60 min | | L0 | [ ] |
| 1 | 1.2 1.3 1.4 | `a-shared-app-run-never-offers-always` | Sonnet 5.5 high: security boundary | 120 min | 0 | L1 | [ ] |
| 2 | 1.5 1.6 | unit tests only | Sonnet 5.5 high: security boundary across runs | 90 min | 1 | L2 | [ ] |
| 3 | 1.7 1.8 1.9 | unit tests only | Sonnet 5.5 medium: adds a route and API field | 75 min | 2 | L3 | [ ] |
| 4 | 1.10 1.11 | unit tests only | Sonnet 5.5 high: security boundary | 110 min | 3 | L4 | [ ] |
| 5 | 1.12 1.13 | the other 10 new, 2 changed | Sonnet 5.5 high: security boundary, one-step save under races | 110 min | 4 | L5 | [ ] |
| 6 | 1.14 | the stay-green list | Sonnet 5.5 low | 60 min | 5 | L6 | [ ] |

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

#### Needs the owner

1. **Internal storage beyond the design's "one new table".** R19 and R20 must hold after a chat is shortened or the
   node restarts, and today nothing lasting records that. The plan adds one small internal table of paused chats,
   runs and grants, and (R15) one internal column on the existing pass table `hitl_grants`. Neither is visible in the API.
   Waves 1, 2 and 4 depend on this. No other route, field, protocol value or locked decision changes.

#### Open questions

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

**Phase close:** all of L6 green on the lane tip, `/code-review` of waves 1, 2, 4 and 5 by a fresh session, spec
statuses set. Release to `main` waits for the whole lane decision; CI runs then.

**Team checklist, AA1**

1. Chat with a released agent that must ask to write a file; press Always allow. **See:** a new chat in that workspace does not ask.
2. Read the agent's effective permissions. **See:** the choice, with the workspace's name.
3. Reset it. **See:** the next call asks.
4. Let the agent read a page with suspicious text. **See:** the card offers no Always and says why; a new chat is clean.

## Explicitly later

- Links and file previews on cards, the rich layout in Slack, a second checker model, organisation rules, allowing only
  some commands of `run`, "ask every time" as an agent's default, `vam` commands for all this.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-24 | AA1 | Tracker opened, plan drafted |
