# Workstream: Run recall

```yaml
status: active
slug: run-recall
current_phase: RC1 verified, release next
branch: feat/run-recall
design_docs:
  - design/run-recall.md                         # approved 2026-12-10 (coordinator, harness delegation)
specs:
  - spec/features/run-recall/1-recall-from-log.md  # RC1, approved 2026-12-10 (RC-R1 to RC-R16)
```

## Goal

The `memory` run kind reopens and searches cleared tool results from the host thread log when the
VM has no copy (after a compaction, park, crash, or an earlier task of the same thread). Done means RC1 is
released to `main` with its scenarios active and green. RC2 (FTS5) only if RC1 measures a scan
over 1 s on a 64 MB thread.

## Out of scope

- An index or new table (RC2); person text, steers, assistant text or reasoning in answers;
  other threads or lanes; filtering results still in view; the memory switch.

## Locked decisions

1. Ledger and memory rule (harness decision 9, N0): tool results only, pulled by the model, nothing to the broker.
2. D5 changed by Roshan's N2 (2026-12-09). No new route, proto, tool or card.
3. Thread comes from the lease, never from arguments.
4. No paid benchmark row for RC1 (lever `context.recall_from_log` lets a benchmark turn it off).

## Phases

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| RC1 | Recall from the log (open miss + query top-up), lever, text, MC-R9/R11 amended | S | nothing | verified, merged into lane (PR 417, 8e2acb3) |
| RC2 | FTS5 ranking, erased with the Space and on redact | S | RC1 measurement, memory M12 | not planned |

### Phase RC1 — Recall from the log

**Spec:** `spec/features/run-recall/1-recall-from-log.md` (RC-R1 to RC-R16).
**Exit:** the three scenarios `active` and green; the named unit tests green; every RC-R `Status: met`;
the 64 MB timing noted in the PR.

#### Code map (VAM `main` b38f34d)

- Guest: `crates/vam-runtime/src/memory.rs` — `check_args:349` (run `open`/`query` stay
  `Request::Open`/`Query`), `run:430`, `open:439` (miss → forward), `query_results:483` (short →
  top-up), `unavailable_text:277` (add a run text), `host_answer:291` (fence source `vam:memory:run`),
  `description_for:167` (RC-R13 text).
- Guest loop: `crates/vam-runtime/src/agent.rs:1206-1260` — the host-forward branch to reuse for a
  run miss (same `pep::execute_host_tool` with the authorized `args_struct`; the capability token
  binds the arguments' digest, so forward the original call's arguments unchanged). Second path at
  `agent.rs:2904-2940` (restored or single-call path) gets the same rule.
- Map section: `crates/vam-runtime/src/instruction.rs:590-594` (+ test at `:774`).
- Lever: `crates/vam-spec/src/harness.rs:186` `Context` → `recall_from_log: bool` default true
  (serde default, so old profiles read true).
- Host: `crates/vam-orchestrator/src/host_tools.rs:938-1000` — before `answer_agents`, route
  `kind: run` to a new `memory_tool::answer_run`. `memory_tool.rs`: reuse the thread lookup of
  `receipt_facts:335-380` (live session tree, then committed head), `read_all_records`; new
  `answer_run(store, session_id, run_id, args)` with arg checks (RC-R15), 64 MB newest cap, scope
  (RC-R5), originals only (skip `[Cleared `, redacted `body: None`), images → `[image left out]`,
  16 KB paging, keyword scoring like the guest.
- Receipt: `memory_facts:186` already counts run calls from the log; check host answers count and
  refusals do not (`is_refusal`).

#### Scenario delta

All `needs: process`, mock model.

| Scenario | Requirements | Change |
|---|---|---|
| `a-result-summarized-by-compaction-is-reopened-from-the-log` | RC-R1, R2, R16 | new; replaces `a-result-summarized-by-compaction-is-not-found-in-memory` (removed) |
| `a-cleared-result-is-found-by-query-after-compaction` | RC-R4, R7 | new |
| `a-result-from-an-earlier-task-is-reopened-from-the-log` | RC-R5 | new |

Check that other memory scenarios (`a-cleared-tool-result-is-opened-with-memory` etc.) stay green.

#### Waves (one PR, to save CI runs)

| Wave | Builds | Requirements | Model | CI line |
|---|---|---|---|---|
| W0 (first commit) | Three scenarios as `pending`, old compaction scenario removed | — | Sonnet medium | in the W1 PR |
| W1 (same PR) | Guest forward + top-up + texts + lever; host `answer_run`; unit tests; scenarios `active`; spec `Status: met`; 64 MB timing | RC-R1..R16 | Sonnet high | `CI: scenarios=<the three> tests=workspace` |

Review: read-only spec reviewer on Sonnet medium (safety focus: RC-R6 scope, never person text).
Budget: one PR, at most two fix cycles. Deploy: roll out vamd before the rebuilt guest image.

#### Open questions (defaults)

1. Query top-up when the VM already has `limit` hits: **no host call**.
2. Same call id in several tasks: **newest original wins**.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-10 | Design and RC1 spec approved (coordinator); design committed 81d2b81; Roshan picked whole-thread scope (RC-R5) | — |
| 2026-12-10 | RC1 built in one PR (W0 scenarios, then code), built in this thread on Opus | 3/3 new scenarios + 2 existing memory scenarios green locally; 13 new unit tests; 64 MB timing (debug build): log read 4.8 s, open 0.15 s, query 0.41 s |
| 2026-12-10 | PR 417 merged into the lane on green CI; spec review 16/16 met after one fix (vamd 20 s limit, RC-R10 class A); RC1 verified | 1 fix cycle |
