# Workstream: Original run names, and never lose a thread's past

```yaml
status: active
slug: run-names
current_phase: RN3 verified on local runs, not released; RN1 is next (spec approved, not built)
branch: fix/run-names
design_docs:
  - design/run-names.md                                         # approved 2026-12-24
specs:
  - spec/features/run-names/1-keep-the-origin.md                # RN1, approved 2026-12-24 (RN-R1 to RN-R20)
  - spec/features/run-names/3-stop-when-the-past-cannot-load.md # RN3, approved 2026-12-24 (RN-R51 to RN-R60)
```

## Goal

A saved-again turn keeps the name of the run it came from (RN1, RN2), and no run ever goes on silently without its
thread's past (RN3). Done means the phases are released to `main` with their scenarios active and green.

## Locked decisions

1. The thread log is append-only. Nothing is rewritten or deleted.
2. When a thread's past can't be loaded, the run stops before it starts and asks to retry (design section 10).
3. The texts in RN-R52 and RN-R55 are exact.
4. No route, table, proto field or event type is added by RN3.
5. Build waves run no CI. The session's own test runs are the gate; CI runs at the release to `main` (owner, 2026-12-24).
6. All open VAM lanes ship in one release (owner, 2026-12-24).

## Phases

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| RN1 | Saved-again turns keep their first run | S | none | spec approved, not planned |
| RN2 | Squrell App uses it | S | RN1 | not planned |
| RN3 | A run stops when its past can't load; a gate decision keeps the past | S | none | merged into the lane, verified on local runs |

### Phase RN3: Stop when the thread's past can't be loaded

**Spec:** `spec/features/run-names/3-stop-when-the-past-cannot-load.md`.
**Exit:** three scenarios `active` and green, the named unit tests green, RN-R51 to RN-R60 `Status: met`.
Decide: NOW. Proof 2 (a confirmed defect), cost 1 (one PR, no new surface).

**The gate finding is confirmed** (2026-12-24, lane at `076582c`, process mode, mock model). A trial of
`a-gate-decision-keeps-the-earlier-conversation` went red at its first `then`. The thread log shows it: records 3 to 8
are the work before the gate, record 9 is the resumed `task_start`, record 10 is
`rollback {reason: prefix_mismatch, dropped: 6, to: 2}`. So every gate decision hides all earlier turns.

#### Code map (lane at `076582c`; `crates/vam-orchestrator/src/`)

- `api/mod.rs`
  - `run_lifecycle:3190`: the prepare failure already ends the run, with the raw error. `apply_thread_start:3214` can't fail yet.
  - `prepare_thread_context:3776`: turns every error into `OrchestratorError::Core(text)`, so `ContextError::TooLarge`
    is lost. It must return a typed error for RN-R55.
  - `stage_context:3854`: same, returns `String`. The test-only failure goes here.
  - `attach_log_resume_context:3891`: returns early without `hitl_denied` or `approved_tool` (the gate case), and logs
    and goes on for each failure.
  - `resume_run_after_hitl_decision:4875`: calls it at 5041, after the lease, the active segment and `RunTracking`, and
    before `record_task_start`. A failure must close what was opened: move the call above the lease, or undo both.
  - `fail_parked_resume:4793`: takes only a message; it needs the `reason` too. Its other callers stay byte-identical.
- `api/resume_run.rs:393`: the `NothingDecided` branch. The other failures in this file keep `resume_unavailable`.
- `thread_context.rs`: `latest_suspend:264` drops the log's `Integrity`. RN-R56 and RN-R57 need it.
- Guest: **no change**. A gate resume sets neither `hitl_denied` nor `approved_tool`, so `agent.rs:556` already puts the
  context's history before the task text and the decision. The guest image is not rebuilt for this phase.

#### Scenario delta

| Scenario | Change | Requirements | Given | `expectFail` |
|---|---|---|---|---|
| `a-run-stops-when-its-past-cannot-be-loaded` | new | RN-R51 to R54 | `org-admin`, `agent-plain` | the failing chat's `run: failed` step, product |
| `an-approved-action-does-not-run-when-the-past-cannot-be-loaded` | new | RN-R52, R54, R56 | `org-admin`, `agent-with-guarded-write` | the approval's `run: failed` step, product |
| `a-gate-decision-keeps-the-earlier-conversation` | new | RN-R60 | `org-admin`, `agent-plain`, `playbook-with-gate` | `then.0`, product |

Guards to run beside them: `gate-decided-finishes-the-run`, `decision-on-a-warm-session-resumes-once`,
`gate-offers-its-options-and-stop-ends-the-run`, `gate-left-open-shows-until-it-times-out`,
`receipt-names-who-decided-and-from-where`, and one follow-up chat and one denial scenario.

#### Items

| Item | Scope | Requirements | Tests |
|---|---|---|---|
| RN-3.1 [x] | Runner: step `thread-context: { fail: true \| false }` (a marker file in the node's state) and `absent: true` on `thread-records`. vamd: `stage_context` fails while the marker is there, only under the `process-guest` feature | none (test seam) | `vam-e2e` unit tests; a default build has no marker check |
| RN-3.2 [x] | The three scenarios, `pending`, each red at the step above | R51 to R54, R56, R60 | the three scenarios |
| RN-3.3 [x] | One typed load error (`too large` or `other`, with its cause) and one helper that writes the event once, logs the cause and gives the result JSON | R52, R53, R55 | `a_failed_load_is_one_event_and_keeps_the_cause_out_of_the_result`, `a_past_over_the_size_guard_asks_for_a_new_thread` |
| RN-3.4 [x] | New run and restart from the beginning end with it, before `task_start` | R51, R58, R59 | `a_failed_prepare_ends_the_run_with_the_load_result`, `a_restart_from_the_beginning_stops_when_the_past_cannot_load`, the two R59 tests unchanged |
| RN-3.5 [x] | Every resume ends with it; damaged log with no suspend and no older checkpoint ends; intact log goes on | R56, R57 | `a_failed_resume_load_ends_the_run_for_every_decision`, `a_resume_without_a_suspend_record_goes_on_as_today`, the legacy checkpoint test |
| RN-3.6 [x] | A gate resume with no older checkpoint gets the log's context | R60 | the gate scenario; a gate beside an undecided tool call (its open call is closed, nothing is hidden). The last lines of the legacy checkpoint test ("a gate decision is left alone", on a run that has a log) change on purpose |
| RN-3.7 [x] | `event-catalog.md` row; scenarios `active`; spec `Status: met` | all | `cargo run -p vam-e2e -- check` |

#### Waves (one PR into the lane, one commit per wave)

| Wave | Items | Turns green | Model | Budget | Depends on | Status |
|---|---|---|---|---|---|---|
| W0 | RN-3.1, RN-3.2 | none (red, right reason) | Sonnet low | 40 min | the owner's OK | [x] |
| W1 | RN-3.3 to RN-3.7 | all three | Sonnet medium: changes how runs end and resume | 90 min | W0 | [x] |

Then a read-only spec review, Sonnet medium. At most two fix cycles. No CI (locked decision 5): the session runs
`cargo fmt`, clippy for both feature sets, the `vam-orchestrator` and `vam-e2e` unit tests, and the scenarios above.
RN1 works on the same branch in other functions; whoever merges second takes in the lane and re-runs its tests.

**Plan approved** (Roshan, 2026-12-24, decision card). Both open questions take their defaults.

#### Open questions (each with its default)

1. After a gate decision the task text stands twice in the conversation: once where it was first sent, and once with the
   decision. Default: **leave it**, as today's resume message is built that way and removing it needs a guest change.
2. One PR for both waves? Default: **yes**.

#### Phase close

**Spec review** (read-only, Sonnet medium): RN-R51 to R60 met. Its finding that a failed resume kept the session's recorder
in memory is fixed.

**Not run anywhere yet:** CI, microVM mode, the smoke set, the `vam-runtime` tests. The release PR must be green in CI.

**Known limits, not fixed:**

- A run parked at a gate that still holds an old `run_checkpoints` row (parked by an old guest) resumes as before (RN-R60's wording).
- A gate resume on a damaged log that still shows an earlier `suspend` of that run goes on from the part before the damage,
  without a `log_warning` event.
- A gate that times out uses the same resume code; no test covers it with the past.

**Team checklist** (after the release)

- Setup: roll out vamd. No env var. RN3 itself needs no new guest image.
1. In a new chat, start a playbook that has a gate, and let it reach the gate. The gate card shows.
2. Decide the gate. The run goes on and finishes.
3. In the same chat ask "What did you do before the gate?". The agent describes the step it did before your decision.
- Report: pass, or the step number with a screenshot.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-24 | RN3 | Tracker opened, breakdown drafted, gate finding confirmed by a trial run |
| 2026-12-24 | RN3 | W0 (`3855369`) and W1: a run stops when its past cannot be loaded, and a gate decision keeps it; three scenarios `active`, RN-R51 to R60 `met` |
| 2026-12-24 | RN3 | Spec review 10/10 met, recorder clean-up, lane taken in. Scenarios: 14 green, 0 red; fix cycles: 0 |
