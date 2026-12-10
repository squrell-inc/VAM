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
| HB3 | Claude keeps its thinking | 2026-12-10, VAM #389 (4e1f019), spec verified; paid check HB-R40 pending (manual) |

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

Spec `spec/features/harness-basics/3-claude-keeps-its-thinking.md` (HB-R27..R42). Built as one folded PR
(plan approved by the coordinator 2026-12-10).

- [x] HB3-0 — mock on the Anthropic path (a `claude-*` model served as mock), reply `thinking`,
  `redactedThinking`, `inputTransformations`, rules `replayedThinking`, `effort`; six scenarios.
- [x] HB3-1 — SSE parser keeps block order; host reply store (32 x 64 KiB); note `reply_too_large`.
- [x] HB3-2 — resend verbatim, adaptive thinking, `block_binding drop_block`, beta header,
  `thinking_dropped:n` from `message_delta`, one retry on a 400 remembered per model.
- [x] HB3-3 — off gives `thinking_off_unsupported`; effort low/medium/high gives `output_config.effort`.
- [x] HB3-4 — docs `runtime/inference.md`, `harness.md` rows.
- [ ] HB3-5 — paid check HB-R40 (`claude-thinking-survives-a-real-tool-loop`, one Haiku 5.5 run by hand).

Tracked Later: honour `off` on Haiku and Sonnet 5.5 where a model allows it.
