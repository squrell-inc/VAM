---
feature: Task board
code: TB
lane: task-board (branch feat/task-board)
phase: TB6
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation; scope narrowed to the Haiku class (harness decision 3)
design: design/task-board.md (§12 row `context.reciteTodo`, §5 TB6; question 7)
depends_on: [TB1]
tracker: .cursor/workstreams/task-board.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - T4 (Roshan 2026-12-09): `context.reciteTodo` on by default, only after one benchmark run
  - Design question 7: the one paid run (Haiku 5.5, recitation on vs off on a planned task) needs Roshan's word by name when TB6 starts
  - Harness decision 2: changing a profile is a release with a benchmark delta (so `base` gets a new version)
  - Harness decision 3: a lever becomes a default only with a benchmark row
  - Benchmark decisions 3 (versioned task set, so a new task means a new version), 4 (no scores from the mock) and 5 (cost per success)
---

# TB6: Recitation on

Notes: read against the lane head `be679b77`. Recitation is `context.reciteTodo`
(`crates/vam-spec/src/harness.rs:190`, default off at `:201`; on in `open-strong` at `:449`). The
guest adds the todo file to each model request only when the file exists and is not empty
(`crates/vam-runtime/src/agent.rs:650-654`, `read_todo_plan` at `:2095`, capped at 4 KB). So
"on when a board exists" needs no new condition: without a plan, nothing is recited. `base` is
version `0.1.0` with evidence `baseline`, and its digest is pinned by test (`harness.rs:59, 436,
466, 1094`). The bench can name a profile but not a single switch, so the off/on pair is two
scenarios that set the switch on their chat steps (as `long-task-posts-progress` sets `harness`).
Measured cost today: Haiku 5.5 on `playbook-match` (9 turns, about 45k tokens) costs 1,940
micro-USD per trial (`bench/results/0.1.0-report.md`).

## Intent

Recitation becomes the default for every run on `base`, but only after one small paid run on
Roshan's Mac shows that it does not hurt Haiku 5.5 on a planned task. If the run shows harm, or
cannot be read, nothing changes and the result is recorded. With 5 trials per side this is a
no-harm check; it cannot prove a benefit.

## Out of scope

- Reciting the host board instead of the guest file (it would show host ticks, but needs a guest
  read of host state); a recitation format change; more models or a larger k; `machine off`
  (when it lands it keeps recitation off, harness decision 4).
- Any change to `open-strong` or `open-small` (already on).
- Dispatching the run on GitHub Actions (`bench.yml`) instead of the Mac, unless Roshan asks for it.

## Allowed routes

None.

## Requirements

**TB-R59.** THE SYSTEM SHALL have task set `0.5.0` (= `0.4.0` plus `tb6-plan-off` and `tb6-plan-on`) in `e2e/task-sets.yaml`, and two bench scenarios, `planned-task-finishes-every-step` (`tb6-plan-off`) and `planned-task-finishes-every-step-with-recitation` (`tb6-plan-on`). The two are identical except for `harness: { context: { reciteTodo: false | true } }` on every chat step. Each one uses `needs: firecracker` and world piece `agent-with-todo-list`, and sends one message asking the agent to plan and then do a six-part job: six input files, from a world piece the build adds, each turned into a stated output file. Pass rule: the run succeeded, each of the six output files `equals` its expected text, and `.vam/agent/todos.json` is present. Mock replies let the mock lane prove both for free.
Check: `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --firecracker --bench --mock --task-set-version 0.5.0 --scenarios planned-task-finishes-every-step,planned-task-finishes-every-step-with-recitation -k 1` passes 2/2
Status: approved

**TB-R60.** WHEN Roshan has given his explicit OK for this run in the lane thread (quoted in the tracker progress log with its date) THE SYSTEM SHALL be measured by exactly one run on the Mac's Lima microVM lane (`e2e/README.md` "Real-model benchmark runs", steps 1 to 6 done):
`vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model anthropic/claude-haiku-5.5 --task-set-version 0.5.0 --scenarios planned-task-finishes-every-step,planned-task-finishes-every-step-with-recitation -k 5 --max-usd 0.5 --state-dir /root/vam-bench-node --budget 30m --out /root/bench-tb6`
This is 10 trials. The estimate is about 0.05 USD (at most about 5,000 micro-USD per trial), with a hard cap of 0.50 USD. The results go into `bench/results/0.5.0.json` with `vam-e2e bench-merge`, and the key grep finds nothing. Without the OK nothing paid runs, and TB6 waits.
Measured, per side, from the row: successes/k, pass rate and stdErr, turns, tokens, cost per success, wall ms per success, invalid calls, repairs per success, loop detections and budget timeouts.
Check: the results file and the table on `bench/results/0.5.0-tb6-report.md`
Status: approved

**TB-R61.** WHEN the result is read THE SYSTEM SHALL turn recitation on only if all of these hold: the result is publishable (not stopped at `max-usd` or `cost-missing`); the off side has at least 3/5 successes (otherwise the result is inconclusive); the on side has at least as many successes as the off side; the on side's cost per success is at most 1.25 times the off side's; and the on side has no more budget timeouts, loop detections or invalid calls than the off side plus one. If any rule fails, TB6 stops: the default stays off, the row and report are still committed as evidence, Roshan is told the numbers, and there is no second paid run without a new OK.
Check: the report page states each rule with its numbers and the verdict
Status: approved

**TB-R62.** WHEN the gate passes THE SYSTEM SHALL make `base` version `0.2.0` recite the todo by default for runs on a Haiku-class model only (decision 3: a default needs a row for the model class it applies to; the class comes from the model record already resolved at run start, no new profile), with every other switch unchanged and every other model class keeping `reciteTodo` off, and with evidence naming the row (`bench/results/0.5.0.json`, tasks `tb6-plan-off` and `tb6-plan-on`). A run may still send `reciteTodo: false`. Receipts then print `base` `0.2.0` with its new digest. Scenario `todo-is-recited-each-turn-when-enabled` changes: its plain step sends `reciteTodo: false` and still sees no plan, and a new step with default switches sees the plan.
Scenario: `todo-is-recited-each-turn-when-enabled` (changed); unit tests `base_profile_recites_todo` (new), `digest_is_stable_and_follows_the_switches` (updated pin)
Status: approved

**TB-R63.** WHEN TB6 ships THE SYSTEM SHALL update `docs/src/content/docs/runtime/agent.md` (profile table: `base` 0.2.0 recites the todo; switch table default) and the harness profile notes in `harness.rs`.
Check: docs CI
Status: approved

## Scenarios

- `planned-task-finishes-every-step` (new, bench `tb6-plan-off`): plan then six outputs, recitation off.
- `planned-task-finishes-every-step-with-recitation` (new, bench `tb6-plan-on`): the same with recitation on.
- `todo-is-recited-each-turn-when-enabled` (changed, TB-R62): the default now recites; an explicit off does not.

Existing scenarios that must stay green: `harness-switches-print-on-the-receipt`,
`named-profile-prints-on-the-receipt-with-its-own-digest`, `a-planned-task-shows-its-board-on-the-thread`.

## Spec changes

None yet.

## Later, tracked

- Turn recitation on by default for other Claude classes (Sonnet, Opus), each only after its own benchmark row.
- Build note: confirm at /build how the model class is read at run start; if no such field exists, stop and raise it as a spec change rather than adding a new mechanism.
