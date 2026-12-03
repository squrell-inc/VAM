# Workstream: Daily start and Monday brief

```yaml
status: active
slug: daily-start
current_phase: DS1
branch: feat/daily-start            # VAM lane; DS2 builds on the same name in vam-marketplace
design_docs:
  - design/daily-start.md            # approved 2026-12-03
specs:
  - spec/features/daily-start/1-scheduled-hand-off.md   # DS1, approved 2026-12-03 (DS-R1 to DS-R8)
  # DS2: spec/features/daily-start/2-routines.md in vam-marketplace (design Q5)
  # DS3: checklist, no spec
```

## Goal

A schedule wakes the person's assistant; the assistant hands read-only jobs to other agents with
`delegate_run` under its own policy, and writes one brief from their reports on the routine thread.
Done means DS1 is released to `main` with its two scenarios active and green, DS2 (Squrell PA
1.1.0 and the `squrell-routines` skill) is merged and tagged in vam-marketplace, and the DS3 pilot
checklist has passed with one engineer and one head.

## Out of scope

- Any new notification ("brief ready", design Q2) and any Squrell App screen.
- Delegation from any other trigger, from a child, from a report turn or from a shared App run.
- Changes to schedule tools, the schedule broker, onBusy or missed-fire handling (LATEST, design Q6).
- New routes, tables, columns, fields, proto messages or Jig cards (design §4, §5).

## Locked decisions

Do not re-litigate without editing this list.

1. Primary-agent locked decision 2 / PA-R204 is amended (owner, 2026-12-03, design §8): a run whose
   `runs.source` is exactly `broker:vam.schedule` may call `delegate_run`; every other sourced run,
   and every shared App run, is still refused with `delegate_not_from_person:`.
2. PA3 owner decision 14 is extended (design Q1): a schedule grant copy is re-checked as a grant
   (the queued-fire gate) and given the person's live role scopes, never read as an API key.
3. A disabled schedule broker also stops waiting children and report turns (DS1 owner decision 1).
4. Proof is two scenarios; revoked, expired, deleted, broker-disabled and deactivated cases are unit
   tests, to keep CI small (DS1 owner decision 2).
5. PA-R218 loop guard unchanged: schedule tools stay refused in every sourced run.
6. PA3 decision 12 unchanged: no `run.finished` for child or report runs.
7. No per-agent permission targets; each agent's own policy decides ask or allow (PA locked 3).
8. Delegations per task default 4, 24-hour queue limit, depth one (PA locked 5).
9. Squrell PA PR 25 stays 1.0.0; 1.1.0 goes on top; both merge and tag together at rollout (design Q4).
10. A new child thread each day (design Q3).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|

### Phase list (design §9)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| DS1 | Scheduled hand-off (VAM): schedule-started runs may delegate; queued children and reports keep the person's permissions; PA-R204 amended | S | primary-agent release on `main` | verified 2026-12-03 (VAM #299, #300); shipped 2026-12-03 (release PR feat/daily-start into main) |
| DS2 | Routines (vam-marketplace): Squrell PA 1.1.0 with schedule tools, `squrell-routines` skill | S | builds alongside DS1 | not drafted (spec in vam-marketplace) |
| DS3 | Pilot rollout: deploy vamd with DS1, merge and tag PR 25 and DS2, setup note, one engineer and one head | S | DS1, DS2 | checklist, not a spec |

### Phase DS1 — Scheduled hand-off

**Goal:** a run the person's schedule started may hand a job to another agent with `delegate_run`,
under the assistant's own policy and approval card; the child and the report turn keep the person's
permissions even when they start later, so the report arrives on the routine thread.  
**Depends on:** the primary-agent release (VAM #297) on `main`; lane `feat/daily-start` at 61bc042.  
**Spec:** `spec/features/daily-start/1-scheduled-hand-off.md` (approved 2026-12-03, DS-R1 to DS-R8,
owner decisions 1 and 2).  
**Plan:** not approved (breakdown below).  
**Exit:** both new scenarios `active` and green in CI; the spec-named unit tests green; every DS-R
`Status: met`; the regression set below green.

#### Code map (verified on `lane` = `origin/feat/daily-start` at 61bc042)

Spec line refs hold except where noted.

- Source check: `delegation::check_with_limit` (`delegation.rs:551`), refusal text at `:557-562`
  ("only a run a person started may hand a job to another agent"), source match `:568-572` (holds),
  shared App check right after `:573-577`. The child's caller copy is made at `:712-718`: source set to
  `Delegate`, **`credential_id = None` (`:717`)**, `key_id` kept (the grant id, `gateway.rs:782`).
  No constant for `broker:vam.schedule` exists outside tests.
- `QueuedCaller::to_caller` (`inbox.rs:152`, holds; the PA3 tracker called it `QueuedStart`): the
  grant-holder test is at **`inbox.rs:166-170`** (spec says `:162-166`), `Trigger` source plus
  `credential_id` only. Any other copy with a non-empty `key_id` goes to `store.get_api_key`, which
  reads only `http`-holder rows (`keys.rs:633`), so a grant copy is refused "API key has been revoked"
  today (design §3 says "empty scopes"; same result, nothing starts). Existing test
  `inbox::queued_grant_holder_keeps_stored_scopes` (`:1054`).
- Callers of `to_caller` on a `delegate:`/`report:` copy: queued child `api/queue.rs:217` (holds;
  `recheck_queued_fire` at `:232`), report delivery `delegation/report.rs:310` (holds; `transient` at
  `:275`), and two the spec does not cite: a child started at once, `delegation::prepare_child_start`
  (`delegation.rs:1543`, `to_caller` at `:1564`), and the report start `delegation/report.rs:999`.
  A fix inside `to_caller` covers all four.
- Queued-fire gate: `gateway::recheck_queued_fire` (`gateway.rs:1032`, holds), early return unless
  `Trigger` (`:1037-1039`, the spec's `:1038`); checks grant row for the owner
  (`get_api_key_for_owner`), revoked or expired, broker approval enabled, user active, live-role scopes
  allow a run. Fire-time scopes `default_scopes_for_role` (`gateway.rs:667`, holds). The broker id
  comes from the `Trigger` source; a grant row's `holder` is `broker:<id>` (`gateway.rs` `grant_possession`).
- Loop guard: `grants::check_call` (`grants.rs:239`, refusal `:257`), test
  `grants::loop_guard_refuses_delegate_and_report_runs` (`:947`, already covers `broker:vam.schedule`). Untouched.
- Unit tests named by the spec that exist: `delegation::refused_in_schedule_and_report_runs`
  (`delegation.rs:2352`, to be replaced), `…::a_queued_child_is_not_started_when_access_is_removed_the_key_revoked_or_the_user_deactivated`
  (`:3618`), `…::undelivered_report_is_an_outbox_event` (`:4579`).
- Failure mapping already in place: queue start `Err` → `fail(…, REASON_NO_ACCESS)` → `not_started`;
  `prepare_child_start` `Err` → `child_not_started(REASON_NO_ACCESS)`; report `Err` non-transient →
  `Delivery::Undelivered(REASON_NO_ACCESS)` → `vam.v1.delegation.report_undelivered`.
- e2e: `wait-scheduled-run` (`crates/vam-e2e/src/schedule.rs:243`) adds the fired run to the seen runs
  (identity and agent alias of the run before it), so a later `wait-run: { agent: <assistant> }` finds
  the report run; `wait-run` (`delegation.rs:105`); `approve` acts on the latest run. No runner change needed.
- CI line: `scripts/ci/parse-ci-line.sh` (first `CI:` line at line start; ids `^[a-z0-9-]+$` with a file
  in `e2e/scenarios/`, at most 20). PRs into the lane run the fast tier, which runs the microVM lane
  only with `lane=yes`; DS1 changes no guest, vsock or VM code, so both waves are `lane: no`.

#### Scenario delta (design/scenarios.md §9)

Both new, layer `process`, `needs: process`, ids verbatim from the spec. Identity `org-member` (as
`member`) throughout; the schedule is the member's, as in
`morning-triage-runs-on-schedule-as-the-member-who-approved-it`.

New world piece (W0) **`agent-that-schedules-and-delegates`** (`e2e/world/`, `kind: agent`,
`release: true`, `requires: [schedule-broker]`): `default: deny`; `builtin:schedule_list` and
`builtin:schedule_get` allow; `builtin:schedule_create` ask; `builtin:delegate_run` ask. Nothing else
(no `run`, no other schedule tool), so the policy is exactly what the spec names. System instructions as
`agent-that-delegates` ("hand a job … with delegate_run when asked, then end the turn").

| # | Scenario | Change | Proves | Given | Why |
|---|---|---|---|---|---|
| S1 | `a-scheduled-assistant-hands-work-off-and-reports-back` | new | DS-R1, DS-R4 (report turn), DS-R6 | member, `schedule-broker`, `agent-that-schedules-and-delegates` (boss), `agent-plain` (kid) | member approves `schedule_create` once ten seconds ahead (thread NEW, workspace SAME); at the fire the fired run asks `delegate_run`, member approves; tool answers `started`; child (`wait-run` kid) succeeds with `task_start` `source.kind: delegate`, `parentRunId` = the scheduled run, `origin.kind: sub_agent`; one report run (`wait-run` boss) succeeds with `task_start` `source.kind: report` (any, max 1), user message `<vam:report` with `author.kind: your_agent`, on the routine thread (`thread-info` `origin.kind: schedule`); the scheduled run's receipt has `requestTrigger.grantId` (`rg_`) and `delegations.0.childRunId` = the child |
| S2 | `a-scheduled-hand-off-to-a-busy-space-waits-and-reports` | new | DS-R1, DS-R4 (queued child), DS-R6 | as S1, but the kid is `agent-with-shell` (it needs a tool to hold its Space, as in `a-delegation-to-a-busy-space-waits-its-turn`) | a slow chat holds the kid's default Space at the fire; tool answers `queued`; `children.0.state: queued`; the child starts after the live task ends and succeeds; one report run arrives on the routine thread |

Run indices: S1 chat 0, scheduled 1, child 2, report 3; S2 chat 0, slow 1, scheduled 2, child 3,
report 4. Authoring notes for W0: the kid's name reaches the fired run through the schedule's
`run.message` (built with `{{last:kid-}}` from the chat text `{{name:kid}}`), and the fired step's
`delegate_run` args read it again with `{{last:kid-}}`; every child and fired message carries
`e2e-step:<label> mock-script:<id>`; report turns match `contains: "<vam:report"`; after the tool
result use a rule keyed on `toolName: delegate_run` so the fired run ends the same way whatever the
answer. S2 holds the Space with a slow chat (`sleep` long enough to cover the ten-second window and
the approval, about 30 s) started after the schedule is approved and before `wait-scheduled-run`,
because `approve` acts on the latest run (open question 4).

Unit-test proven, no scenario (spec Proves lines): DS-R2 (plus existing
`a-delegated-agent-cannot-delegate-again`), DS-R3, DS-R5, DS-R7; DS-R8 is docs (the docs check).

**Must stay green** (all exist and are `active`): delegation
`a-delegated-agent-cannot-delegate-again` (DS-R2; asserts the code only, so the new text keeps it green),
`the-assistant-hands-work-to-another-agent-and-reports-back`, `a-delegation-to-a-busy-space-waits-its-turn`,
`a-queued-delegation-whose-access-is-removed-reports-not-started`,
`waiting-reports-survive-a-stop-and-arrive-as-one-task` (person-key copies through the changed
`to_caller`); schedule and fire gate `scheduled-message-runs-at-its-time` (loop guard too),
`trigger-on-a-busy-workspace-runs-after-the-task` and `a-revoked-member-cannot-start-a-scheduled-run`
(the queued-fire gate W1 refactors); queue and keys `queued-message-runs-after-the-task`,
`an-app-run-is-refused-after-the-owners-access-is-revoked`.

**Benchmark delta:** none. DS1 changes an authorization rule, not model behaviour; no line in
`design/benchmark.md` §1 moves and no baseline run is spent.

#### Items

- [ ] **DS-1.0** (W0, scenarios; no requirement flips; sets up the proof of DS-R1, DS-R4, DS-R6):
  S1 and S2 as `status: pending` with `expectFail: { step: when.N, class: product }`; world piece
  `e2e/world/agent-that-schedules-and-delegates.yaml`. No runner, Rust or docs change.
  **Red for the right reason:** both fail at the first step that reads the fired run's `delegate_run`
  answer (`expect: { thread: { role: tool, contains: started } }` in S1, `contains: queued` in S2),
  observing `delegate_not_from_person:`: the source check (`delegation.rs:568-572`) refuses the
  schedule-started run. Wrong reasons: any failure at `given`, at the schedule's approval, at
  `wait-scheduled-run` (the fire), at the `delegate_run` approval card (the tool is offered whatever the
  run source, PA decision 3), or class `harness`/`scenario`. Checks: `scripts/e2e/run.sh --scenarios
  <S1>,<S2>` and `cargo run -p vam-e2e -- check`.
  `Decide: NOW — proof 3 (DS1 exit), cost 1 (two YAML scenarios, one world piece), line DS1 exit.`
- [ ] **DS-1.1** (W1; DS-R1, DS-R2, DS-R3 unchanged): in `check_with_limit` the run-source match lets
  through exactly `broker:vam.schedule` (one constant beside the other run-source words) and refuses every
  other non-NULL source; the shared App check stays after it, so a schedule-started shared App run is
  still refused; the refusal text becomes "only a run a person or their schedule started may hand a job
  to another agent" (same `delegate_not_from_person:` prefix). Every later check, the policy and the card
  are unchanged. `grants.rs` is not touched (DS-R3). Unit tests:
  `vam-orchestrator::delegation::a_schedule_started_run_may_delegate` (passes the source check and
  reaches the next check; the child copy's source is `Delegate`),
  `vam-orchestrator::delegation::refused_in_other_trigger_child_report_and_app_runs` (replaces
  `refused_in_schedule_and_report_runs`: `broker:vam.other`, a near miss of the schedule source,
  `delegate:`, `report:`, a person-started shared App run and a schedule-started shared App run);
  existing `vam-orchestrator::grants::loop_guard_refuses_delegate_and_report_runs` stays green.
  `Decide: NOW — proof 3 (DS1 exit, locked 1), cost 0, line DS1 exit.`
- [ ] **DS-1.2** (W1; DS-R4, DS-R5, DS-R7 unchanged): in `QueuedCaller::to_caller`, a copy whose
  source is `Delegate` or `Report` and whose stored credential is a trigger grant (open question 1:
  the copy's `key_id` names a grant row of that owner, holder `broker:<id>`) is re-checked with the
  queued-fire gate: factor the body of `recheck_queued_fire` into one function that takes the broker id
  (the `Trigger` path calls it with the source's broker, unchanged; the copy path with the holder's), so
  there is one gate, not two. A refusal returns `PermissionDenied` with the gate's reason; a pass gives
  `default_scopes_for_role(live role)`, never `effective_scopes` on the grant row. `Trigger` copies keep
  today's behaviour (stored scopes, gate at `api/queue.rs:232`); person keys, session tokens and App keys
  are unchanged. All four callers (`api/queue.rs:217`, `delegation.rs:1564`, `delegation/report.rs:310`
  and `:999`) inherit it, and their existing failure mapping gives DS-R5: a queued child `not_started`,
  a due report undelivered with `vam.v1.delegation.report_undelivered`. Unit tests:
  `vam-orchestrator::inbox::a_schedule_grant_copy_is_rechecked_as_a_grant_with_the_live_role`
  (a `Delegate` and a `Report` copy of a live grant get the live role's scopes; a role change shows),
  `vam-orchestrator::delegation::a_queued_child_of_a_deleted_schedule_is_not_started`,
  `vam-orchestrator::delegation::a_report_of_a_deleted_schedule_or_deactivated_person_is_undelivered`,
  `vam-orchestrator::delegation::a_disabled_schedule_broker_stops_queued_children_and_reports`; the
  revoked and expired grant cases sit in these tests (DS-R5 names them). Existing, stay green:
  `inbox::queued_grant_holder_keeps_stored_scopes`,
  `delegation::a_queued_child_is_not_started_when_access_is_removed_the_key_revoked_or_the_user_deactivated`,
  `delegation::undelivered_report_is_an_outbox_event`. Read this diff as security code (who a later start
  runs as). `Decide: NOW — proof 3 (security floor: a later start must never run with the grant's
  rights or wider), cost 1, line DS1 exit.`
- [ ] **DS-1.3** (W1; DS-R6 via S1 and S2, DS-R8): no code for DS-R6 (PA-R219, R220, R227, R231 apply
  once DS-1.1 and DS-1.2 land). Docs: `docs/src/content/docs/runtime/tools.md` (Delegating to another
  agent) says a run a schedule started may delegate and every other sourced run, and every shared App
  run, may not; add S1 and S2 to the page's `proves`. Spec: one row in the changes table of
  `spec/features/primary-agent/3-delegation.md` (PA-R204 amended, class B, Roshan, 2026-12-03, this
  PR). The same PR flips S1 and S2 to `active`, sets DS-R1 to DS-R8 `Status: met`, and adds any class A
  wording row from open question 1 to the DS1 spec's changes table.
  `Decide: NOW — proof 2, cost 0, line DS1 exit.`

#### Waves

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Lane | Local check | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | DS-1.0 | none (S1, S2 red, right reason) | none | vam | Sonnet 5.5 low | 45 min | approval | no | `scripts/e2e/run.sh --scenarios a-scheduled-assistant-hands-work-off-and-reports-back,a-scheduled-hand-off-to-a-busy-space-waits-and-reports` and `cargo run -p vam-e2e -- check` (YAML only; no `local.sh --fast`) | `CI: scenarios=a-scheduled-assistant-hands-work-off-and-reports-back,a-scheduled-hand-off-to-a-busy-space-waits-and-reports` | [x] | #299 |
| 1 | DS-1.1, DS-1.2, DS-1.3 | S1, S2 | DS-R1 to DS-R8 | vam | Opus 5.5 high (widens who may delegate and changes whose rights a later start runs with: authorization) | 90 min | 0 | no | once, before the push: `scripts/ci/local.sh --fast --base origin/feat/daily-start --scenarios <the CI list>` (named scenarios instead of smoke), then `cargo run -p vam-e2e -- check` for the docs page; no `--full` | `CI: scenarios=a-scheduled-assistant-hands-work-off-and-reports-back,a-scheduled-hand-off-to-a-busy-space-waits-and-reports,a-delegated-agent-cannot-delegate-again,the-assistant-hands-work-to-another-agent-and-reports-back,a-delegation-to-a-busy-space-waits-its-turn,a-queued-delegation-whose-access-is-removed-reports-not-started,waiting-reports-survive-a-stop-and-arrive-as-one-task,scheduled-message-runs-at-its-time,trigger-on-a-busy-workspace-runs-after-the-task,a-revoked-member-cannot-start-a-scheduled-run,queued-message-runs-after-the-task,an-app-run-is-refused-after-the-owners-access-is-revoked` | [x] | #300 |

DS-R1 and DS-R4 go in one wave: with only the source check changed, S1 would still fail at the child's
start (the grant copy is refused at `to_caller`), so a split buys a CI run and turns nothing green.
Cost: two wave PRs, each one fast-tier run plus its named scenarios (12 in W1, no smoke); each PR is
pushed once when ready (no draft pushes), fixes batched into one push, at most one re-run for an
infrastructure failure. W0's YAML change still makes the fast tier test the crates `e2e/` selects
(`affected-crates.sh:85`); that is the floor. Tracker and docs ride in W1, not their own PRs.

#### Open questions (each with a default)

1. **How a copy shows it holds a grant.** The spec's build note says to detect the grant "by its
   credential (`credential_id` set by the gateway)", but the child copy clears `credential_id`
   (`delegation.rs:717`) and the report copy is built from it. Keeping `credential_id` on the copy would
   put child runs under the one-queued-fire-per-credential index (`inbox_store.rs:56-62`,
   `api/inbox.rs:507`) and the revoke-time discard of queued fires. **Default:** leave `:717` as is and
   detect by the copy's `key_id` (the grant id the gateway stores as `key_id`, `gateway.rs:782`) naming a
   grant row of that owner with holder `broker:<id>`; the broker for the gate comes from the holder. This
   also covers copies recorded before DS1. W1 adds a class A wording row to the DS1 spec saying so.
2. **A store error during the grant re-check.** **Default:** return it as a storage error, not a
   refusal, so `report.rs` `transient` retries the report on the next sweep; a queued child still fails
   closed as today (PA3 W5 rule).
3. **S2's second agent.** The spec says "a plain second agent" and "as above"; a plain agent has no tool
   to hold its Space. **Default:** `agent-with-shell`, as `a-delegation-to-a-busy-space-waits-its-turn`.
4. **S2 timing.** `approve` acts on the latest run, so the Space cannot be made busy after the fire
   without approving the wrong run. **Default:** start the slow chat after the schedule's approval and
   before `wait-scheduled-run`, sleeping about 30 s; if W0 sees it flake, W0 reports before any runner
   change (a runner change is not in this plan).
5. **W1 model.** **Default:** Opus 5.5 high (PA3 used it for its authorization waves; one small wave, so
   the cost is bounded). Cheaper: Sonnet 5.5 high (playbook §2 security row) if the owner prefers.
6. **Folding W0 into W1** to save one CI run. **Default:** no; the procedure lands the scenarios pending
   and red first, and W0's run is the two scenarios plus the fast tier.

**Phase close:** S1, S2 `active` and green in CI; spec `status: verified`; team checklist written here
from S1 and S2 (DS3 is the pilot itself); release to `main` on the owner's word.

#### Team checklist (DS1)

- A schedule-started run may call `delegate_run`; the assistant's own policy decides ask or allow (Squrell PA keeps `ask` in pilot week 1).
- Children and the report turn re-check the schedule grant: deleted schedule, disabled schedule broker or deactivated person starts nothing.
- Only repeating schedules can hand off. A one-off schedule's grant is revoked at its fire, so its hand-off ends `not_started` (owner decision 3, follow-up).
- Deploy: new vamd only; no schema, route or guest change.
- Follow-up: `the-assistant-hands-work-to-another-agent-and-reports-back` `then.7` races the asking run's receipt against the child finishing (about 1 in 12 runs, also on the base before DS1).

## Explicitly later

- DS2 routines listing and skill (vam-marketplace), DS3 pilot rollout.
- A "brief ready" notification (design Q2).

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-03 | DS1 | Tracker opened; DS1 breakdown drafted (2 scenarios, W0 + 1 build wave), awaiting approval |
| 2026-12-03 | DS1 | W0 #299 (S1, S2 pending, red right reason after one mock fix), W1 #300 (DS-R1 to DS-R8 met). Scenarios: 2 new green, 10 regression green; 0 red. Fix cycles: W0 1, W1 1 (one-off grant revoked at fire: scenarios moved to daily cron + run now). One CI re-run for a pre-existing receipt race. Spec verified. |
