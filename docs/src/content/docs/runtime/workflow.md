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
  - always-allow-on-a-released-agent-stops-the-asking
  - allow-for-this-run-holds-until-the-run-ends
  - an-ask-every-time-tool-asks-for-each-call
  - parked-approval-survives-a-restart
  - a-parked-run-resumes-on-its-own-machine
  - a-parked-run-falls-back-when-its-snapshot-is-gone
  - stopping-a-suspended-run-drops-its-snapshot
  - crates/vam-orchestrator/tests/hermetic_tests.rs::suspend_resume_loads_snapshot
  - crates/vam-orchestrator/tests/hermetic_tests.rs::resume_falls_back_on_each_reason
  - a-follow-up-runs-on-the-machine-the-last-run-left
  - a-follow-up-after-the-workspace-moved-starts-fresh
  - crates/vam-orchestrator/tests/hermetic_tests.rs::follow_up_boots_from_the_threads_snapshot
  - crates/vam-orchestrator/tests/hermetic_tests.rs::between_runs_falls_back_on_each_reason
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
copy is rebuilt from the main Space's latest saved files, outside `.vam/`, `workspace/.vam/` and the connection skill folders
`skills/mcp-<id>/`, with every file the job changed put back on top (or removed where it deleted it); the copy keeps its own
`.vam/`, `workspace/.vam/` and `skills/mcp-<id>/`, so its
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
or a question) (`api/mod.rs:1922-1927`). The decide request can also carry `remember`: `REMEMBER_THIS_RUN` or
`REMEMBER_ALWAYS_ALLOW` record an approval, `REMEMBER_ALWAYS_DENY` a rejection; a decision that disagrees is refused.
`REMEMBER_THIS_RUN` holds until the run ends and is never written into a draft. On a draft run "Always"
writes a rule into the draft. On a released run it saves a choice for that agent in that workspace,
until the owner resets it; the choice pauses when the words driving the run may not be the owner's. What
it covers, when it pauses, and how to list and reset it are on
[Permissions](/security/permissions/#saved-choices-on-released-agents). A tool marked `askEveryTime` asks
for every call. The commands and the two-pass model are on [Approvals](/security/hitl-lifecycle/).

| Behaviour | Proof |
|---|---|
| The call waits, then runs once approved | `approval-suspends-and-resumes` |
| Always allow and always deny are remembered | `always-allow-and-always-deny-are-remembered` |
| On a released agent, always allow holds for the workspace | `always-allow-on-a-released-agent-stops-the-asking` |
| Allow for this run holds until the run ends | `allow-for-this-run-holds-until-the-run-ends` |
| An ask every time tool asks for each call | `an-ask-every-time-tool-asks-for-each-call` |
| A question waits for an answer and refuses one that breaks its schema | `question-waits-for-an-answer-and-resumes` |

## Timeout

A tool approval that nobody decides times out. The limit is `VAMD_TOOL_HITL_TIMEOUT_SECS` (or `--tool-hitl-timeout-secs`), one hour by default (`crates/vam-orchestrator/src/daemon.rs:192-196`; 0 gives the default). Proved by the unit test `tool_hitl_timeout_parser_uses_one_hour_default`.

## Pause, checkpoint and resume

On a pause the guest saves a continuation checkpoint and the host keeps it in SQLite. The checkpoint is at most
4 MiB, uploaded in chunks of at most 32 KiB on one port-52 connection (`crates/vam-runtime/src/pep.rs:15-22`);
the host checks a SHA-256 digest before it stores the bytes, and the guest checks it again on resume
(`hitl_checkpoint.rs`). A decision for an earlier generation is refused. A parked approval survives a restart of
`vamd` (`parked-approval-survives-a-restart`).

## Suspend at park

With `VAMD_SUSPEND=1` on a microVM node, a run that parks keeps its machine instead of losing it. When
the keep-warm window ends, vamd pauses the VM, writes a snapshot (VM state and memory; a full one, or a diff
for a session restored from a golden snapshot, see [Diff snapshots](#diff-snapshots)) under the node's
drive9 root in `suspend/<run hash>/`, keeps the session's own disk image there unchanged, and ends the VMM.
The memory, state and disk files are each encrypted at rest (`vm_mem.bin.enc`, `vm_state.bin.enc`,
`disk.ext4.enc`) with a key derived from the node's master key, the run and the file's role, so a file
cannot be swapped for another role's or another run's. The workspace is settled
and reserved exactly as for a park without suspend. The run keeps its place (`PAUSED`); a snapshot is never
written for a process-mode node, an App session, a run with a background process or worker, a storage profile
other than `default`, or when the node's snapshots would pass the cap.

When the decision arrives, the run first tries its own snapshot, before the golden snapshot. The node
checks that the golden key, the workspace HEAD and the three files are as at the park, that the snapshot has
not expired and that all three files still decrypt (a file that does not falls back). It then restores the VM on a new session's vsock path with the kept
disk as its data drive, reseeds the guest as for a golden restore, emits `session.booted` with
`data.bootPath: suspended`, and sends the same resume task as today. The snapshot and its decrypted
files are deleted as soon as the restored machine is up. A decision that arrives while the snapshot is still
being written waits for the write to end, up to two minutes, and never resumes into the paused VM. The same
holds while a park that could not be suspended (a skipped or failed write) takes the VM down the old way: the
decision waits for that teardown, then resumes on a fresh VM. If the wait or the teardown times out, or the
old session is still warm (or not yet terminated) afterwards, the run fails and no replacement VM is booted
beside the old one. The snapshot is kept only once the VMM is confirmed gone after its shutdown; when it is
not, every later teardown of that session (the old park's, a decision's, a run end's) also waits for a
confirmed exit before it releases the guest CID or settles the workspace.

On a jailed node, writing the snapshot ends the VMM even when the write then fails, so there is no paused VM
to resume after a failed write: the fallback (the old park, or the old run end) is the only recovery there.

Any failure, whatever the reason, deletes the snapshot and resumes the old way: a fresh VM from the golden
snapshot (or a cold boot) and the host checkpoint. That includes a run whose pinned image the node no longer
holds (`suspend fell back: the run's image is no longer on the node`): it resumes on the image a resume
without suspend picks. The run's receipt says which happened, in its `suspend`
section (`receipt.suspend.lines`): `resumed from suspend (snapshot age N s)`,
`suspend fell back: <reason>` or `suspend skipped: <reason>` (the run could not be suspended and parked the
old way). A snapshot goes when its run ends in any way, when the run or its Space is deleted, when a memory
forget is answered for the person who owns the run, and when it expires. After a restore from the run's own
snapshot, the guest keeps its drive and processes; a task that was in flight when the machine was parked is
dropped by the guest and resumed from the host checkpoint. This needs the guest image of the same build as
the node: rebuild the guest image after updating. A `vamd` whose database does not open runs on an empty
in-memory store; it then deletes no snapshot folder for having no row (only decrypted leftovers go), so the
snapshots are still there once the database opens again.

| Setting | Effect |
|---|---|
| `VAMD_SUSPEND` | `1` turns suspend at park on. Off by default; off writes no snapshot and changes nothing. |
| `VAMD_SUSPEND_TTL_SECS` | How long a snapshot is kept, default 86400 (24 hours), never past the workspace reservation. |
| `VAMD_SUSPEND_MAX_BYTES` | The most all snapshots on the node may use, default 20 GiB. Past it, a run parks the old way. |
| `VAMD_SUSPEND_BETWEEN_RUNS` | `1` (with `VAMD_SUSPEND` on) keeps a run's machine when it ends cleanly, for the thread's next run. Off by default; off writes no snapshot and changes nothing. |

Proved by the microVM scenarios `a-parked-run-resumes-on-its-own-machine`,
`a-parked-run-falls-back-when-its-snapshot-is-gone` and `stopping-a-suspended-run-drops-its-snapshot`, and by
the hermetic tests `suspend_resume_loads_snapshot` and `resume_falls_back_on_each_reason`.

### Suspend between runs

With `VAMD_SUSPEND=1` and `VAMD_SUSPEND_BETWEEN_RUNS=1`, a run that ends `succeeded` on a microVM keeps its
machine as well. The snapshot is written only when the files on the paused disk are exactly the run's newest
turn commit; otherwise the run ends as before. A follow-up run in the same thread, for the same agent and
workspace, can then start on the last run's machine: what the agent loaded or started is still there. The
node claims the snapshot (one run at a time), restores it as for a parked run (`data.bootPath: suspended`),
reseeds the guest with the new session's identity and sends the new run's task. The snapshot is deleted once
the machine is up, and the follow-up's receipt says `resumed from suspend (snapshot age N s)`. If the snapshot
cannot be used (any of the reasons above, another agent, or the workspace moved because another run or an App
call changed it) it is deleted, the run boots as today, and the receipt says `suspend fell back: <reason>`.
A snapshot goes when its thread, its agent or the person's access to it is deleted or revoked, when its Space is
erased, when a memory forget is answered for the person, and when it expires.

A run whose rules for apps differ from the kept machine's boots its own machine. A run that wakes on its own parked machine keeps the guide it had.

The default stays off until the memory erase hook (M12) lands.

If the kill of the paused VM cannot confirm that the VMM is gone, no machine is kept (`suspend skipped: the
VM's exit was not confirmed`) and the run end takes the VM down the old way once more. That teardown also
releases the guest CID and settles the workspace only once the exit is confirmed; when it still is not, the
end stops there, as for any failed teardown.

**Known limitation: writes the guest has not flushed.** The check before the snapshot compares the run's
newest turn commit with the files on the paused disk image as the host reads it. Nothing syncs or freezes the
guest's filesystem before the pause, so a write still in the guest's page cache (for example from a background
process a `run` command started after the last commit, or from a final round whose commit the guest skipped
because `syncfs` failed) is not on the image yet. The check then passes, and the kept machine carries files
that no turn commit records; the thread's next run resumes them. Closing this needs the guest to sync and
freeze its filesystem until the VM is paused and snapshotted, a guest path that does not exist yet. Until it
does, treat `VAMD_SUSPEND_BETWEEN_RUNS` as unsafe for workspaces where that matters, and keep it off.

Proved by the microVM scenarios `a-follow-up-runs-on-the-machine-the-last-run-left` and
`a-follow-up-after-the-workspace-moved-starts-fresh`, and by the hermetic tests
`follow_up_boots_from_the_threads_snapshot` and `between_runs_falls_back_on_each_reason`.

### Diff snapshots

A suspended VM that was restored from a golden snapshot is saved as a diff against it: only the memory pages
the session changed since the restore are written and encrypted (the memory file is sparse, and only its data
is sealed), and the row records which golden snapshot it is a diff of. Dirty-page tracking runs only while
`VAMD_SUSPEND` is on; with it off, a golden restore loads exactly as before. A session that did not boot from
a golden snapshot (a cold boot, or a resume of a suspended snapshot) is saved in full. At resume the node
copies the golden memory file (a reflink where the filesystem allows, else a sparse copy), writes the decrypted
diff over it at the pages' offsets, and loads that file as for any suspended snapshot; the built file is deleted
once the machine is up. A diff is sealed only when the filesystem reports the memory file's holes: on one that
cannot (no `SEEK_HOLE`, or a file that reports none), a clean page would be sealed as zeros and written over the
golden copy at resume, so the diff is refused and the run parks or ends the old way. A re-bake of the golden
snapshot makes older diffs fall back: if the golden snapshot is
gone, or has been baked again (a new memory file under the same key, told apart by its size, modification
time, device and inode), the run's receipt says
`suspend fell back: the golden base is gone` and the run boots as today.

Proved by the microVM scenarios `a-parked-run-resumes-on-its-own-machine` and
`a-follow-up-runs-on-the-machine-the-last-run-left` (on a jailed microVM node they take the diff path) and the
hermetic tests `a_golden_session_parks_as_a_diff` and `diff_resume_falls_back_when_the_golden_base_is_gone`.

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
