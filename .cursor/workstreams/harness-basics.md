# Workstream: Harness basics

```yaml
status: active
slug: harness-basics
current_phase: 3
design_docs:
  - design/harness-basics.md
  - spec/features/harness-basics/
```

## Goal

Lane 1 of the harness programme (branch `fix/harness-basics`): the receipt shows how much of a
run's prompt came from the cache, replies get the model's real output room, the prompt cache stays
warm across runs and calls, and Claude keeps its thinking between tool calls. Phases HB1-HB3.

## Out of scope

- Everything the design lists as later lanes (read-anything, task board, app switches, ...).
- A default effort without a benchmark row (design §9 answer 2).

## Locked decisions

1. Harness decisions 1, 3 and 7 and the model-records rule on harness-only fields (see the specs'
   `locked_decisions_relied_on`). No new route or protocol in this lane.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

| Phase | Name | Done |
|---|---|---|
| HB1 | Measure and room | 2026-12-09, VAM #386 (fb2e5c4), spec verified |
| HB2 | Cache stays warm | 2026-12-09, VAM #387 (846ccf8), spec verified; paid check HB-R25 pending (manual) |

### Phase HB1 — Measure and room

**Goal:** cache read/write and hit ratio on the receipt; code-only per-model output cap.  
**Depends on:** none  
**Plan:** approved 2026-12-09 (coordinator for Roshan); waves folded into one PR to save CI  
**Spec:** `spec/features/harness-basics/1-measure-and-room.md` (HB-R1..R14)

**Scenario delta**

| Scenario | Change | Layer | Given | Proves |
|---|---|---|---|---|
| `a-run-receipt-shows-cache-read-write-and-hit-ratio` | new | process | `agent-plain` | HB-R2, R3, R4, R6, R7 |
| `a-run-without-cache-fields-has-no-hit-ratio` | new | process | `agent-plain` | HB-R3, R5, R7 |

**Items**

- [x] HB1-0 — mock reply `usage` option (`promptTokens`, `cacheReadTokens`, `cacheWriteTokens`,
  `cacheFields: false`); the two scenarios. (wave 0)
- [x] HB1-1 — `run_models` cache columns, upsert, receipt fields, hit ratio, CLI cache line.
  HB-R1..R7.
- [x] HB1-2 — `ModelCatalogEntry.max_output_tokens`, `from_records`, guest sends 0, provider cap
  rule, harness sampling default 0, profile versions 0.1.1. HB-R8..R13.
- [x] HB1-3 — docs `security/run-receipt.md`, `runtime/inference.md`. HB-R14.

| Wave | Model | Items | CI |
|---|---|---|---|
| 0-3 (one PR) | Opus 5.5 | HB1-0..3 | `CI: scenarios=a-run-receipt-shows-cache-read-write-and-hit-ratio,a-run-without-cache-fields-has-no-hit-ratio,receipt-verifies-offline-and-fails-on-tamper,old-receipt-still-verifies,harness-switches-print-on-the-receipt,an-operator-adds-a-model-and-members-see-it-in-the-list tests=workspace` |

Open questions (answered by the coordinator 2026-12-09): the CLI line uses the Metering field
style (`- **Cache:** 75% (read 15,120 / written 1,230)`); HB-R11's 4,096 on OpenAI-compatible
bodies touches only guest requests (no host-side caller builds an inference request).

### Phase HB2 — Cache stays warm

**Goal:** two system blocks (static, per run) with their own cache marks; the moving mark before
the recitation note; `load_skill` appends instead of rewriting the system prompt.  
**Plan:** approved 2026-12-09 (coordinator for Roshan); waves folded into one PR  
**Spec:** `spec/features/harness-basics/2-cache-stays-warm.md` (HB-R15..R26)

**Scenario delta**

| Scenario | Change | Layer | Given | Proves |
|---|---|---|---|---|
| `the-pinned-brief-rides-in-the-second-system-message` | new | process | `agent-that-remembers`, `org-member` | HB-R15 |
| `a-loaded-skill-comes-back-in-the-tool-result-not-the-system-prompt` | new | process | `agent-with-host-fixtures` | HB-R20, R21 |
| `two-people-share-the-static-block-on-haiku` | new, manual, real model | bench | two identities | HB-R25 (paid check after merge) |

**Items**

- [x] HB2-0 — mock rule `systemAt: { index, contains, lacks }` (one or a list); the two scenarios.
- [x] HB2-1 — guest: `SystemPrompt { fixed, per_run }`, two leading system messages; compaction,
  checkpoint, resume and playbook start handle one or two; host recorder joins them. HB-R15, R23, R24.
- [x] HB2-2 — Anthropic: one block per system message, marks on first and last, moving mark on the
  last markable block of the last stored message (before a note). HB-R16..R19.
- [x] HB2-3 — `load_skill` keeps the system messages, appends new tools after offered ones. HB-R20..R22.
- [x] HB2-4 — docs `runtime/inference.md`, `runtime/agent.md`. HB-R26.
- [ ] HB2-5 — paid check HB-R25 (one Haiku 5.5 run, two people).

### Phase HB3 — Claude keeps its thinking

**Goal:** the host keeps each Claude reply's blocks and sends them back unchanged on the next
request, with the binding beta and `drop_block`; effort on Claude.  
**Plan:** approved 2026-12-09 (coordinator for Roshan); waves W0-W4 folded into one PR  
**Spec:** `spec/features/harness-basics/3-claude-keeps-its-thinking.md` (HB-R27..R42)

**Scenario delta**

| Scenario | Change | Layer | Given | Proves |
|---|---|---|---|---|
| `claude-thinking-is-replayed-on-the-next-request` | new | process, `mockWire: anthropic` | `agent-with-builtins` | HB-R30, R35 |
| `claude-thinking-never-reaches-the-guest` | new | process, `mockWire: anthropic` | `agent-with-builtins` | HB-R27, R37 |
| `a-claude-reply-too-large-to-keep-is-noted-and-the-run-goes-on` | new | process, `mockWire: anthropic` | `agent-with-builtins` | HB-R29, R31 |
| `dropped-claude-thinking-is-counted-on-the-event` | new | process, `mockWire: anthropic` | `agent-plain` | HB-R33 |
| `claude-effort-is-sent-only-when-the-run-sets-it` | new | process, `mockWire: anthropic` | `agent-plain` | HB-R36 |
| `claude-thinking-off-is-noted-and-still-replayed` | new | process, `mockWire: anthropic` | `agent-with-builtins` | HB-R35 |
| `claude-thinking-survives-a-real-tool-loop` | new, `model:` block (task `claude-thinking-replay`, `0.0.0-lane`) | mock form in CI, real form by hand | `agent-with-builtins` | HB-R40 (paid check after merge) |

**Items**

- [x] HB3-0 — test-only Anthropic path for the mock (`mockWire` / script `wire`), reply `thinking`,
  `redactedThinking`, `inputTransformations`, rules `replayedThinking`, `effort`; seven scenarios.
- [x] HB3-1 — stream parser keeps every block in order (host only); per-session `ReplyStore`
  (32 x 64 KiB) in `claude_wire.rs`. HB-R27..R29, R41.
- [x] HB3-2 — replay stored blocks verbatim; binding field and beta header together; one retry on a
  binding 400, remembered per (provider, model); `input_transformations` count (message_start, final
  message_delta). HB-R30..R34, R42.
- [x] HB3-3 — `off` noted, `reasoningMode` keep, effort mapping; nothing reaches guest, thread,
  receipt or logs. HB-R35..R38.
- [x] HB3-4 — docs `runtime/inference.md` (Claude thinking), `design/harness.md` L1 rows. HB-R39.
- [ ] HB3-5 — paid check HB-R40 (one Haiku 5.5 run).

**Later, tracked**

- Honour `adapter.thinking: off` where the model allows it: Claude Haiku 5.5 accepts
  `thinking: {type: disabled}` at effort `high` or below, Claude Sonnet 5.5 accepts
  `{type: between_tools}` (docs checked 2026-12-09). HB3 notes `thinking_off_unsupported` on every
  Claude model (coordinator, 2026-12-09).
