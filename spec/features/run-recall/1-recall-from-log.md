---
feature: run recall
code: RC
lane: run-recall (branch feat/run-recall)
phase: RC1
title: Recall from the log
status: shipped
shipped_on: 2026-12-10 (release PR to main)
approved_by: coordinator for Roshan (harness drive), 2026-12-10; RC-R5 scope picked by Roshan on the design card, 2026-12-10
design: design/run-recall.md (sections 2 to 7, 8 row RC1, 9 answers 2 to 5)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Harness decision 9, ledger and memory rule (N0): run recall returns host truth about work, only when the model asks; nothing to the vam.memory broker.
  - Memory D5 changed by Roshan's N2 (2026-12-09): the run kind reads the host thread log after a compaction, park or crash.
  - Memory tracker 2: no new API route, proto change or card type. The existing `memory` host call accepts one more kind value.
  - Agent-runtime 23: the thread log holds the full conversation; originals stay before each clearing `rollback`.
  - App switches (design/app-switches.md:79): the `memory` run kind is kept for every run, also with `memory: off`.
---

# RC1: Recall from the log

Notes: line numbers are VAM `main` at `b38f34d`. Error codes are the `memory` tool's typed prefixes.

## Intent

When the model opens or searches a cleared tool result and the VM has no copy (after a
compaction, a park, a crash, or in an earlier task of the same thread), the guest asks vamd on the
existing `memory` host call, and vamd answers from the run's own thread log. Only original tool
results come back.

## Out of scope

- An FTS5 or other index, or any new table (RC2, only if RC1's measurement asks for it).
- Person turns, steers, assistant text or reasoning in answers; anything written to the memory broker.
- Other threads, child lanes, other Spaces; a thread, Space or run named by the model.
- Filtering out results that are still in view (design question 4).
- Changes to the memory switch (lane 5) or to when the `memory` tool is offered.

## Requirements

**RC-R1** WHEN the model calls `memory` with `kind: run` and `open` naming a call id that has no
copy in the VM, and the lever `context.recall_from_log` is on, THE SYSTEM SHALL forward the call
to vamd as a host call of the `memory` tool with `kind: run`, `open` and `offset`, and return
vamd's answer as the tool result.
Proves: a-result-summarized-by-compaction-is-reopened-from-the-log
Status: met

**RC-R2** WHEN vamd answers `kind: run` with `open` THE SYSTEM SHALL return the text of the newest
original `ToolResult` for that call id in the scope of RC-R5, from `offset`, at most 16 KB,
followed by `[more: offset N]` when cut, with the same paging as the VM (MC-R7).
Proves: a-result-summarized-by-compaction-is-reopened-from-the-log; Unproven (unit test: vam-orchestrator::memory_tool::run_open_pages_the_original_from_the_log)
Status: met

**RC-R3** WHEN a task resumes after a VM crash or park and the model opens a call cleared before
the resume THE SYSTEM SHALL answer it from the log under RC-R1 and RC-R2 instead of `memory_not_found:`.
Proves: Unproven (unit test: vam-runtime::memory::an_open_miss_is_forwarded_to_the_host)
Status: met

**RC-R4** WHEN the model calls `memory` with `kind: run` and `query`, the lever is on, and the VM's
copies give fewer than `limit` results THE SYSTEM SHALL ask vamd with the same `query` and
`limit`, and return the VM's results first, then vamd's, dropping any call id already listed, at
most `limit` items, in the MC-R8 shape `{"results": [{"call", "tool", "bytes", "snippet"}]}`.
Proves: a-cleared-result-is-found-by-query-after-compaction
Status: met

**RC-R5** WHEN vamd answers `kind: run` THE SYSTEM SHALL search the original tool results of every
task of the run's thread, main lane only (Roshan's pick, 2026-12-10: the whole thread).
Proves: a-result-from-an-earlier-task-is-reopened-from-the-log
Status: met

**RC-R6** WHEN vamd reads the log for `kind: run` THE SYSTEM SHALL take the thread from the
calling run's lease (live session tree first, then the workspace's committed head, as
`memory_tool::receipt_facts` does), read every record including rolled-back ones, and use only
`ToolResult` parts whose text does not start with `[Cleared `; it SHALL never read another thread
or lane, and SHALL never return text from a person turn, an assistant message or reasoning.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::run_recall_uses_only_original_tool_results)
Status: met

**RC-R7** WHEN vamd answers `kind: run` with `query` THE SYSTEM SHALL return results whose tool name
or text contains every query word (case ignored), newest first, at most `limit`, each snippet at
most 200 chars, and `{"results": []}` when none match.
Proves: a-cleared-result-is-found-by-query-after-compaction; Unproven (unit test: vam-orchestrator::memory_tool::run_query_scores_log_results)
Status: met

**RC-R8** WHEN no original exists for the call id in scope (never run, body redacted, Space erased,
or older than the scan cap) THE SYSTEM SHALL answer `memory_not_found:` with text that says to
re-run the tool.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::a_redacted_result_is_not_found)
Status: met

**RC-R9** WHEN an original result has image parts THE SYSTEM SHALL return its text parts with
`[image left out]` in place of each image, and never image bytes.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::run_recall_leaves_images_out)
Status: met

**RC-R10** WHEN vamd answers `kind: run` THE SYSTEM SHALL search at most the newest 64 MB of the
thread's tool results (the log itself is read as receipts read it) and answer within 20 s, the read
running off vamd's async workers; on a timeout, a read error or a host-call failure the guest
SHALL answer `memory_unavailable:` with text that says to re-run the tool.
Proves: Unproven (unit test: vam-runtime::memory::a_failed_run_recall_is_unavailable_and_says_rerun)
Status: met

**RC-R11** WHEN the guest forwards `kind: run` and vamd answers a `memory_` code other than
`memory_not_found:` or `memory_bad_request:` (an older vamd answers `memory_unavailable:` with
agent-search text, `memory_tool.rs:485`), or the call fails, THE SYSTEM SHALL show the model the
run kind's own `memory_unavailable:` text that says to re-run the tool, never the agents text;
an older guest never forwards and keeps today's behaviour.
Proves: Unproven (unit test: vam-runtime::memory::an_old_host_refusing_run_says_rerun)
Status: met

**RC-R12** WHEN the harness lever `context.recall_from_log` is false THE SYSTEM SHALL never forward
`kind: run` to vamd, and the model text SHALL be today's (MC-R7 to MC-R9 as before). The lever
defaults to true.
Proves: Unproven (unit test: vam-runtime::memory::the_recall_lever_off_keeps_todays_behaviour)
Status: met

**RC-R13** WHEN the lever is on THE SYSTEM SHALL describe the run kind, in the map section and the
tool description, as "tool results of this conversation that were cleared from view, also from
before a summary or a restart".
Proves: Unproven (unit test: vam-runtime::instruction::the_map_says_run_recall_reaches_before_a_summary)
Status: met

**RC-R14** WHEN vamd answers `kind: run` with text that is not a `memory_` code THE SYSTEM SHALL fence
it as data with source `vam:memory:run`, as other host kinds are (`memory.rs:291`).
Proves: Unproven (unit test: vam-runtime::memory::a_run_recall_answer_is_fenced)
Status: met

**RC-R15** WHEN vamd receives `kind: run` THE SYSTEM SHALL check the arguments as MC-R10 does and
answer `memory_bad_request:` without reading the log; the guest's own check still runs first.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::run_recall_refuses_bad_arguments)
Status: met

**RC-R16** WHEN the receipt is built THE SYSTEM SHALL count a host-answered run call in
`memory.reads.run` like a VM-answered one, and not count a refusal (MC-R13 unchanged); it SHALL
never record a query or a text.
Proves: a-result-summarized-by-compaction-is-reopened-from-the-log
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model:

| Scenario | Proves |
|---|---|
| `a-result-summarized-by-compaction-is-reopened-from-the-log` | RC-R1, R2, R16. Replaces `a-result-summarized-by-compaction-is-not-found-in-memory`, which this phase removes |
| `a-cleared-result-is-found-by-query-after-compaction` | RC-R4, R7 |
| `a-result-from-an-earlier-task-is-reopened-from-the-log` | RC-R5 |

Other requirements are proven by the unit tests named on them. Measure and note in the wave PR:
time to answer `open` on a 64 MB thread log (RC2 is built only if it is over 1 s).

## Changes to approved requirements

| Requirement | Change | Approval |
|---|---|---|
| MC-R9 | A call cleared before a compaction or resume and in an earlier task of the same thread is answered from the log; `memory_not_found:` only under RC-R8 | N2, Roshan 2026-12-09; earlier tasks by his card pick |
| MC-R11 | VM copies still start empty after a resume; the answer then comes from vamd (RC-R3) | N2 |
| Memory design D5 | Superseded by N2 and this phase | N2 |
| RC-R10 (class A, PR 417 review) | "read at most the newest 64 MB" became "search at most": the thread log reader reads whole segments, as receipts do; bounding the read itself is RC2's index | coordinator |
