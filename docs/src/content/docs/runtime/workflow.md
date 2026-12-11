---
title: Playbooks, gates and approvals
description: How a playbook starts, how a gate and a tool approval pause a run, what a decision can be, and how a paused run survives a restart.
status: shipped
proves:
  - matching-request-starts-the-playbook
  - greeting-starts-no-playbook
  - injected-text-cannot-start-a-playbook
  - gate-decided-finishes-the-run
  - a-discarded-background-job-changes-nothing
  - a-background-job-comes-back-for-review-and-applies
  - gate-offers-its-options-and-stop-ends-the-run
  - approval-suspends-and-resumes
  - always-allow-and-always-deny-are-remembered
  - released-agent-approvals-are-once-only
  - parked-approval-survives-a-restart
  - question-waits-for-an-answer-and-resumes
  - crates/vam-cli/tests/playbook_test_cli.rs
  - crates/vam-orchestrator/src/daemon.rs::tool_hitl_timeout_parser_uses_one_hour_default
---

The host owns the playbook and every pause. The guest runs one bounded task at a time under a lease
([Guest runtime](/runtime/overview/)); it cannot advance a playbook or decide an approval itself.
The spec fields are in the developer docs, [Playbook spec](/authoring/playbook-spec/).

## Starting a playbook

An agent can have playbooks attached. `playbook_activation.rs` (`build_attached` line 43, `plan_start_playbook`
line 183) decides whether one starts. A playbook whose activation mode is not `auto` is not started by the model
alone; it asks first (`playbook_activation.rs:310-312`). The model offers `start_playbook` only while no playbook
is bound (`crates/vam-runtime/src/agent.rs:96`).

| Request | Result | Proof |
|---|---|---|
| matches the playbook's `when` | the playbook starts | `matching-request-starts-the-playbook` |
| a greeting | no playbook starts | `greeting-starts-no-playbook` |
| instruction-like text inside a note | no playbook starts without approval | `injected-text-cannot-start-a-playbook` |

## Gates

A gate step stops the run and waits for a person. The gate offers its options, and the response is checked
against the schema captured when the gate opened (`crates/vam-orchestrator/src/hitl.rs:400`). A gate with no
`timeout` waits 72 hours; publish refuses a timeout above 30 days (`workflow.rs:49-51`). A decided gate finishes
the run (`gate-decided-finishes-the-run`); stopping the run ends it (`gate-offers-its-options-and-stop-ends-the-run`).

A human wait parks the run, not the VM. After a keep-warm window (5 minutes unless the gate sets `keepWarm`) the
VM is shut down and a fresh one resumes the run when the decision arrives. Parked time does not count toward the
run's duration limit, and the parked run keeps its workspace reserved.

## Background reviews

A background job's review is a gate that a playbook never wrote. When the job's run ends, vamd inserts an approval of
kind `gate` with step id `background_review` on that run (already finished), for the job's owner, with `expires_at`
7 days ahead, and a notification for the owner. Deciding it never claims or resumes the run, and it needs no playbook:
`POST /v1/approvals/{id}/decide` hands it to the job before the playbook path. Only the owner may decide it.
REJECTED (Discard) ends the job and settles the gate. APPROVED (Apply) settles the gate, sets the job `applying` and is
answered at once; vamd then writes the files as a host step when the main Space is free (see
[Tools](/runtime/tools/#background-jobs)). If the apply finds a conflict it writes nothing and opens a new gate on the
same job with the new lists and the first expiry. A failed job, and a job whose owner may no longer use its agent,
refuse APPROVED with the gate left open. SUBMITTED with `response` `{choice: "changes", message}` is Ask for changes
(next section). AMENDED, any other SUBMITTED and a standing rule (`remember`) are refused as an invalid decision
(400) with the gate left open. After 7 days
the gate timeout (not the playbook `on_timeout` lookup, and not the parked-run approval sweep) settles the gate as EXPIRED and ends the job: `expired` for a job in `review`, `discarded` for a failed one; a run that has ended is left as it was. See [Tools](/runtime/tools/#background-jobs).

### Ask for changes

Instead of Apply or Discard, the owner can send a job in `review` back with a message: `POST /v1/approvals/{id}/decide`
with decision `SUBMITTED` and `response` `{choice: "changes", message}`, where `message` is 1 byte to 8 KiB, not white
space only, and is passed on as sent. Any other `response` is refused as an invalid decision. Only the owner may do it,
only for a job in `review`: a failed job answers 409 ("the background job failed, so only Discard is taken"), a job
already decided, applying or sent back answers 409 as already decided, and an owner who may no longer use the agent gets
403 with the reason on the card (`applyRefused`), so only Discard is offered.

When it is taken, vamd settles the gate as SUBMITTED and answers at once. The job goes back to `running` and its hidden
copy is rebuilt from the main Space's latest saved files, outside `.vam/` and `workspace/.vam/`, with every file the job
changed put back on top (or removed where it deleted it); the copy keeps its own `.vam/` and `workspace/.vam/`, so its
conversation carries on. Where the main Space changed the same file differently, or put a file where the job needs a
folder (or the reverse), the job's version is kept and the path is an overlap. A new run starts on the same background
thread, as the same person, agent, version and model, with the owner's message followed by a host note that the files
now start from the main Space's latest saved files and, when there are overlaps (at most 200 paths), names them as also
changed in the main Space with the job's version kept. When it gives its final reply, a new review opens against the
refreshed base with a fresh `review_at` and a fresh 7 days, and `vam.v1.background.review_ready` is written again. The
linked board step moves from `blocked` to `in_progress` ("Step {n} in progress: changes asked") and back to `blocked`
at the next review. There is no limit on rounds and no new cap check: each round needs the owner's own decision.

## Guards

A playbook `guards[]` entry is a deny-only rule the host checks on every tool call, next to the permission policy.
It matches by tool name or side-effect class, applies only when the run's step state does not satisfy `allowedWhen`,
and can bound arguments with `argsWithin`. A guard never grants a permission. The fields are in
[Playbook spec](/authoring/playbook-spec/).

## Tool approvals

When the policy answers "ask", the call becomes an approval and the run is `PAUSED`. The routes are
`GET /v1/approvals`, `GET /v1/approvals/:id` and `POST /v1/approvals/:id/decide` (`api/mod.rs:190-192`). A
decision is `APPROVED`, `REJECTED`, `AMENDED` (approve with changed arguments) or `SUBMITTED` (an answer to a gate
or a question) (`api/mod.rs:1922-1927`). The decide request can also carry `remember`: `ALWAYS_ALLOW` records an
approval and a standing rule, `ALWAYS_DENY` a rejection and a deny rule (`api/mod.rs:1910-1912`); a decision that
disagrees with `remember` is refused. The commands and the two-pass model are on
[Approvals](/security/hitl-lifecycle/).

| Behaviour | Proof |
|---|---|
| The call waits, then runs once approved | `approval-suspends-and-resumes` |
| Always allow and always deny are remembered | `always-allow-and-always-deny-are-remembered` |
| A released agent's approvals are once-only | `released-agent-approvals-are-once-only` |
| A question waits for an answer and refuses one that breaks its schema | `question-waits-for-an-answer-and-resumes` |

## Timeout

A tool approval that nobody decides times out. The limit is `VAMD_TOOL_HITL_TIMEOUT_SECS` (or `--tool-hitl-timeout-secs`), one hour by default (`crates/vam-orchestrator/src/daemon.rs:192-196`; 0 gives the default). Proved by the unit test `tool_hitl_timeout_parser_uses_one_hour_default`.

## Pause, checkpoint and resume

On a pause the guest saves a continuation checkpoint and the host keeps it in SQLite. The checkpoint is at most
4 MiB, uploaded in chunks of at most 32 KiB on one port-52 connection (`crates/vam-runtime/src/pep.rs:15-22`);
the host checks a SHA-256 digest before it stores the bytes, and the guest checks it again on resume
(`hitl_checkpoint.rs`). A decision for an earlier generation is refused. A parked approval survives a restart of
`vamd` (`parked-approval-survives-a-restart`).

## Approval tokens

`vam-security` signs approval claims with Ed25519 under a domain name for each message type, so bytes signed for
one kind cannot be replayed as another (`crates/vam-security/src/lib.rs:122`). A reviewer token is single use:
the host stores the consumed token id in the approval row, which is unique (`workflow.rs:468`), so a restart does
not make a used token valid again. The signer and the replay rule have no test under `tests/`, so they are not proved.

## Playbook tests

`POST /v1/playbook-tests` (`api/mod.rs:159`, `playbook_test.rs:122`) runs a playbook against a scenario and
aggregates trials. The CLI front end is `vam playbook test` (`crates/vam-cli/src/cmd/catalog.rs:413`), covered by `crates/vam-cli/tests/playbook_test_cli.rs`.
It reports `passed`, `repeat` and `passK`, which is `(passed / repeat)^repeat`: 1 only when every trial passes.
`vam playbook test` can also run locally against a scenario file (`crates/vam-cli/src/cmd/playbook_local.rs`).

## Design notes

- Effects are strict, reasoning is free, waiting is free. The host enforces the order of side effects and human
  decisions; it does not dictate the order of the agent's reasoning.
- A host-walked graph, one guest task per node, was rejected. A node that keeps the full tool set can still call
  the tool meant for a later node, so walking the path does not enforce effects. Guards on tool calls do.
- Guided execution is the default: one agent session sees the whole procedure and may work available steps in any
  order, while the host validates each `step_complete`, gate and exit condition.
- Human waits can last days, so a live VM is not held for them. The run parks and resumes on a fresh VM.
- Prose-only playbooks were removed. A procedure with no host tracking is guidance, and guidance belongs in a skill.
