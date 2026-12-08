# Workstream: Memory layer (Parts 1 to 3 and the broker)

```yaml
status: active
slug: memory
current_phase: M4
design_docs:
  - design/memory.md
  - design/memory-personal.md
  - design/memory-broker.md
```

## Goal

A small fixed memory map in every prompt, one read-only `memory` tool (run and agents kinds),
and agent discovery, so an agent released today can be found and handed work today.

## Out of scope

Everything on the design's "Later, tracked" list (`design/memory.md` §8): `remember`, the
`vam.memory` broker, personal, Space and org memory, routing preferences, `request_access`,
search indexes, embeddings. No change to Ask a colleague.

## Locked decisions

1. Agent-runtime locked decisions apply, including 24 (self-knowledge served live).
2. No new API route, proto change or card type in M1 to M3 (scope, 2026-12-07).
3. Hidden agents look exactly like agents that do not exist.
4. `delegate_run` accepts any usable agent (scope Q3, Roshan 2026-12-07). Hint count (D2):
   5, approved by Roshan 2026-12-07.
5. Agent-runtime decision 6 gains Space scope (scope Q5); decision 25 (broker owns embeddings,
   org picks the model) applies from M4 to M16. No proto change in M4 to M16: new calls are
   host-only broker exports (`recall`, `ingest`, `erase`).

## Phases

| Phase | Name | Depends on | Spec | Status |
|---|---|---|---|---|
| M1 | Context contract | none | `spec/features/memory/1-context-contract.md` | [x] |
| M2 | Agent discovery | M1 | `spec/features/memory/2-agent-discovery.md` | [x] |
| M3 | Squrell PA and descriptions | M2 | `spec/features/memory/3-pa-and-descriptions.md` | [x] |
| M4 | Memory broker and rules (event log) | M1 | `spec/features/memory/4-memory-broker.md` | [ ] |
| M5 | Personal and Space kinds | M4 | `spec/features/memory/5-personal-and-space.md` | [ ] |
| M6 | Pinned brief | M4 | `spec/features/memory/6-pinned-brief.md` | [ ] |
| M7 | Benchmark harness (LoCoMo, LongMemEval, mem0 OSS baseline) | M5 | tbd | [ ] |
| M8 | Episodic ingest | M7 | tbd | [ ] |
| M9 | Embeddings from model records + sqlite-vec, hybrid search | M8, model records | tbd | [ ] |
| M10 | Strength score, tiers, daily sweep | M9 | tbd | [ ] |
| M11 | Similar-fact check, `replaces` | M9 | tbd | [ ] |
| M12 | Erase hook, re-embed, rebuild | M9 | tbd | [ ] |
| M13 | Qdrant, then Pinecone, as vector storage | M12 | tbd | [ ] |
| M14 | Nightly review run | M10 | tbd | [ ] |
| M15, M16 | Reranker and entity links if needed; crypto-shredding, multi-node | later | tbd | [ ] |

### Phase M1 — Context contract

Spec `spec/features/memory/1-context-contract.md` (MC-R1..R15). Branch `feat/memory`. Code map: runtime
`context_window.rs:214-223` (placeholder), `agent.rs:115-128` (advertise filter, empty-list fallback),
`instruction.rs:561`/`:599` (prompt), `primitives.rs:633` (built-ins); vamd `notifications_tool.rs:44`
(host catalog entry shape), `manager.rs:1389` and `security.rs:5523` (catalog push), `receipt.rs:907`
(build), `run_facts.rs:69-83` (decision rows hold no kind).

#### Scenario delta (both phases; all new, layer `process`, `needs: process`, ids verbatim from the specs)

| # | Scenario | Phase | Proves | Given | Why |
|---|---|---|---|---|---|
| S1 | `a-cleared-tool-result-is-opened-with-memory` | M1 | MC-R1, R4, R6, R7, R13 | org-admin, new piece `agent-with-builtins-and-memory` (read/write_file + `builtin:memory` allow) | big tool results clear; mock (`anyContains: "Open it with memory"`) opens the call; tool result holds the original; receipt `memory.reads.run: 1` |
| S2 | `a-policy-that-denies-memory-leaves-the-tool-out` | M1 | MC-R2 (MC-R1, R12 as control) | org-admin, S1 piece, new `agent-that-may-not-use-memory` (`default: allow`, deny `builtin:memory`) | control agent first answers "memory offered" (tool + `## Memory`), denied agent answers "memory absent" |
| S3 | `a-result-summarized-by-compaction-is-not-found-in-memory` | M1 | MC-R9 | org-admin, S1 piece | one task clears, compacts mid-task (`agent.rs:7772` pattern), `open` on the pre-compaction call answers `memory_not_found:` |
| S4 | `the-assistant-finds-a-new-agent-with-memory-and-hands-it-work` | M2 | MD-R1, R3, R7, R11, R12, R14 | org-admin, org-member, new `assistant-that-finds-and-delegates` (`delegate_run: ask`, `memory` allow), 21 usable agents, target released last | spec text; card names target by display name; child starts; receipt `memory.agents` = [target] |
| S5 | `agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request` | M2 | MD-R5, R6 | as S4 plus restricted, `(org, approval)` and pending-request agents | `request`/`requested` rows, no hidden row; hidden-only query = `{"agents":[],"more":false}` |
| S6 | `a-delegated-agent-cannot-discover-agents` | M2 | MD-R1, R2 | as S4 | control: the parent's `kind: agents` call lists the child; the child's call answers `memory_kind_unavailable:` |

Controls in S2 and S6 keep them red until their phase (without them S2 passes today and S6 passes after
M1, because M1 answers `agents` with `memory_kind_unavailable:` everywhere). Unit-proven per spec Proves
lines: MC-R3, R5, R8, R10, R11, R12, R15; MD-R4, R8, R9, R10, R13, R15; docs: MC-R14, MD-R16, MP-R6.
**Must stay green:** `follow-up-after-compaction`, `compaction-keeps-an-early-correction`,
`agent-reads-what-waits-without-acting` (host catalog); M2 adds the delegation set in its CI line.
**Benchmark delta:** none.

#### Items

- [x] **MC-1.0** (W0, both phases; no requirement flips): S1-S6 `status: pending` with
  `expectFail: { step: when.N|then.N, class: product }`; world pieces above; harness: mock-script
  conditions `offersTool` and `systemContains` (`vam-inference/src/mock_script.rs`, OQ1) and agent-piece
  `copies: n` in `vam-e2e` (OQ2). Red for the right reason: S1 at the `memory` tool result, S2 at the
  control's "memory offered", S3 at `memory_not_found:`, S4/S5 at the agents answer, S6 at the control's
  agents answer. Wrong: any `given` failure, class `harness`/`scenario`. Checks:
  `scripts/e2e/run.sh --scenarios <S1..S6>`, `cargo run -p vam-e2e -- check`, the two crates' unit tests.
- [x] **MC-1.1** (W1, vam-runtime; MC-R1 guest side, R3, R4, R5, R6, R7, R8, R9, R10, R11, R12, R15):
  `memory` tool spec (input as MC-R1, `kind` enum from the advertised kinds, OQ3); offered only when
  advertised, also in the `agent.rs:122` fallback; new placeholder (`None` arm, `:219`), file arm kept;
  per-task in-memory copy map keyed by call id, cleared on compaction, resume and new task; `open` 16 KB
  pages with `[more: offset N]`; `query` word match, newest first, 200-char snippets; argument checks
  before any host call; `agents` → `memory_kind_unavailable:`; map section after the playbook offer,
  only when offered. Unit tests: the spec's named `vam-runtime::{agent,context_window,memory,instruction}` tests.
- [x] **MC-1.2** (W2, vam-orchestrator + docs; MC-R1 host side, R2, R13, R14): `memory_tool.rs` catalog
  entry (read-only, never asks, `notifications_tool.rs` shape but decided like any built-in, no
  explicit-allow rule), pushed where built-ins are; receipt `memory.reads` per kind from the thread log
  (OQ4), absent when zero answered calls; `runtime/tools.md` section + rollout note. Flip S1-S3 to
  `active`, MC-R* `Status: met`. Test: `vam-orchestrator::receipt::the_memory_block_counts_reads_per_kind`.

#### Waves

| Wave | Items | Turns green | Model | Budget | Depends on | Lane | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| M1 W0 | MC-1.0 | none (S1-S6 red, right reason) | Sonnet 5.5 medium (harness Rust in two crates + six scenarios) | 75 min | approval | yes (`e2e/`, `vam-e2e`) | `CI: scenarios=a-cleared-tool-result-is-opened-with-memory,a-policy-that-denies-memory-leaves-the-tool-out,a-result-summarized-by-compaction-is-not-found-in-memory,the-assistant-finds-a-new-agent-with-memory-and-hands-it-work,agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request,a-delegated-agent-cannot-discover-agents` | [x] | |
| M1 W1 | MC-1.1 | none alone (unit tests) | Sonnet 5.5 medium (new tool and state in the guest loop) | 120 min | W0 | yes (guest) | `CI: scenarios=a-cleared-tool-result-is-opened-with-memory,a-policy-that-denies-memory-leaves-the-tool-out,a-result-summarized-by-compaction-is-not-found-in-memory,follow-up-after-compaction,compaction-keeps-an-early-correction lane=yes` | [x] | |
| M1 W2 | MC-1.2 | S1, S2, S3 | Sonnet 5.5 medium (catalog + receipt schema) | 75 min | W0; merges after W1 | no | `CI: scenarios=a-cleared-tool-result-is-opened-with-memory,a-policy-that-denies-memory-leaves-the-tool-out,a-result-summarized-by-compaction-is-not-found-in-memory,follow-up-after-compaction,compaction-keeps-an-early-correction,agent-reads-what-waits-without-acting` | [x] | |

**Parallel:** W1 (vam-runtime only) and W2 (vam-orchestrator + docs) share no file and may run at the
same time after W0; W2 rebases on the lane after W1 merges, then flips S1-S3 and pushes once. The
tool-name string is duplicated per crate (as `notifications_list`), so no shared constant file.

#### Open questions (each with a default)

1. **How S2 sees "no tool and no section".** The mock cannot match offered tools or the system prompt.
   **Default:** W0 adds mock conditions `offersTool: <name>` and `systemContains: <text>` (mock only).
2. **S4 needs 21 usable agents.** **Default:** W0 adds `copies: n` to agent pieces in the e2e runner
   (names `{{name}}-1..n`); fallback: 21 aliased `given` lines if the runner already allows reuse.
3. **How the guest learns the offered kinds** (no proto change; `ToolCatalogEntry` has no schema).
   **Default:** vamd sets the catalog entry's `entrypoint` to `memory:run` (M1) or `memory:run,agents`
   (M2); the guest builds the `kind` enum and map from it; an empty or unknown value means `run`.
4. **Receipt per-kind source (MC-R13 build note).** **Default:** at receipt build, read the run's
   `memory` tool calls and results from the thread log; a result with a `memory_*:` error prefix is
   refused and not counted. No new column.
5. **`limit` on `kind: agents`.** MC-R1 caps it at 10; MD-R7 says default 5. **Default:** 1-10, default 5, both kinds.

### Phase M2 — Agent discovery

Spec `spec/features/memory/2-agent-discovery.md` (MD-R1..R16) plus M3's MP-R6. Scenarios S4-S6 and
their W0 are in Phase M1 above. Code map: `delegation.rs:41` (`MAX_AGENTS`), `:355-386` (`agent_list`),
`:446` (`approval_message`), `:568` (source check, PA-R204/DS-R1); `catalog.rs:979-1000`
(`get_agent_record_visible`, Usable only); `agent_access.rs:125` (`LiveState::Pending`); runtime
`skills.rs:600-615` (`delegate_run` enum and hint text), `agent.rs:2827` (MCP fence, AR-0.6),
`agent.rs:1138` (`execute_host_tool_call`).

#### Items

- [x] **MD-2.1** (W1, vam-orchestrator; MD-R1 host side, R2, R3, R4, R5, R6, R7, R8, R11, R14):
  advertise `memory:run,agents` only where `delegate_run` is offered and the run may hand off (reuse the
  `:568` source rule, one function); host-tool handler for `kind: agents`: person and admin flag from the
  leased run, refuse with `memory_kind_unavailable:` otherwise; live catalog read (released + own, caller
  left out); `agent_access` per agent, Hidden dropped before ranking/counting/`more`; word scoring 2/1,
  tie by `agent_list` order; 300-char descriptions, `limit`, 4 KB whole-agent cut; receipt
  `memory.agents` (URNs once, first-returned order); card label from an access-checked read, display name
  only when Usable. Read as security code (hidden agents must equal missing ones). Tests: the spec's
  `vam-orchestrator::{memory_tool,receipt,delegation}` names.
- [x] **MD-2.2** (W2, vam-runtime + docs; MD-R1 guest side, R9, R10, R12, R13, R15, R16; MP-R6):
  `agents` kind forwarded to the host tool, answer fenced as data, any host failure or timeout →
  `memory_unavailable:` with the run kind unaffected; map gets the agents lines when offered; drop the
  `agentUrn` enum, keep the hint list (`MAX_AGENTS`, 20) and add "find others with memory". Docs:
  `runtime/tools.md` agents kind and "Delegating to another agent" (any URN); PA-R201 row in
  `spec/features/primary-agent/3-delegation.md`; MP-R6 in `authoring/agent-spec.md` (description is
  what the assistant reads; plain, at least 12 words; marketplace CI warns below). Flip S4-S6 to
  `active`, MD-R* and MP-R6 `Status: met`. Tests: the spec's `vam-runtime::{agent,memory,skills,instruction}` names.

#### Waves

| Wave | Items | Turns green | Model | Budget | Depends on | Lane | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| M2 W1 | MD-2.1 | none alone (unit tests) | Sonnet 5.5 high (access filtering and run identity: hidden agents must not leak) | 120 min | M1 closed | no | `CI: scenarios=the-assistant-finds-a-new-agent-with-memory-and-hands-it-work,agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request,a-delegated-agent-cannot-discover-agents,a-cleared-tool-result-is-opened-with-memory,a-delegation-to-an-agent-the-member-may-not-use-is-refused,the-assistant-hands-work-to-another-agent-and-reports-back,an-assistant-cannot-delegate-to-itself,a-delegated-agent-cannot-delegate-again,a-denied-delegation-starts-nothing,a-scheduled-assistant-hands-work-off-and-reports-back` | [ ] | |
| M2 W2 | MD-2.2 | S4, S5, S6 | Sonnet 5.5 medium (guest tool + schema change) | 90 min | M1 closed; merges after W1 | yes (guest) | same scenarios as M2 W1, plus `lane=yes` | [x] | |

**Parallel:** W1 (vam-orchestrator) and W2 (vam-runtime, docs, specs) share no file; run both after M1
closes, W2 rebases after W1 merges, flips S4-S6 and pushes once. Not in parallel with M1: M2 W1 edits
M1 W2's `memory_tool.rs`/`receipt.rs`, M2 W2 edits M1 W1's `memory.rs`/`instruction.rs`.

#### Open questions (each with a default)

1. **Hint count (D2, tracker locked 4).** **Default:** `MAX_AGENTS` stays 20; a yes from Roshan changes the constant and its test only.
2. **"Pending live request" for S5.** **Default:** created through the existing access-request route as the member; no new route.
3. **Admin flag use (MD-R3).** The spec takes it from the leased run but names no effect. **Default:** passed to `agent_access` as today (admins see what `agent_access` lets them); no new rule.
4. **S4 delegates to a URN outside today's enum.** **Default:** W1's host checks already decide any URN; S4 stays red until W2 drops the enum.

## Progress log

| Date | Change |
|---|---|
| 2026-12-07 | Design approved; lane cut from `main` 4c354c1. |
| 2026-12-07 | Specs M1 (MC, 15), M2 (MD, 16), M3 (MP, 8) approved under the fast-track instruction; independent spec review passed with no blocking findings. |
| 2026-12-07 | M1 integration fix: S1, S2, S3 green and `active` (no `then` edited); `follow-up-after-compaction`, `compaction-keeps-an-early-correction`, `agent-reads-what-waits-without-acting` green. 2 fix cycles on S1 (cycle 1: guest presented no script digest for `memory`, now `host_tool_digest`, and the guest records a `tool.exec` span so `tool.completed` is emitted; cycle 2: receipt read the session tree that is gone after the run, now reads the committed head). All MC-R1..R15 `Status: met`. |
| 2026-12-07 | M2 integration: S4, S5, S6 green and `active` (no `then` edited); the delegation set and M1 must-stay-green scenarios pass. All MD-R1..R16 `Status: met`. 1 fix cycle: the guest rebuilt the `ExecuteHostTool` arguments, so the capability token's argument digest did not verify (every `kind: agents` call answered `memory_unavailable:`); it now sends the exact arguments the PEP authorized. Review follow-ups: a skill or MCP tool named `memory` is refused (guest-handled name list); the receipt read count skips a policy or security denial text (`Error: Tool 'memory' was denied ...`), with a unit test. |
| 2026-12-07 | Phases closed: M1 (VAM #310, #312), M2 (VAM #314), M3 (vam-marketplace #31, docs in #314). All 39 requirements met, S1-S6 active and green in CI. Specs verified. Review follow-ups done: vamd re-validates agents args; `memory` reserved for skill/MCP names; denied calls not counted. Lane ready for release on Roshan's word; D2 still open. Deploy: new vamd + rebuilt guest image together; marketplace release after nodes run it. |
| 2026-12-07 | D2 = yes (Roshan 16:39Z): `MAX_AGENTS` 20 -> 5, PA-R201 and MD-R13 rows recorded. |
| 2026-12-07 | Part 3 design (`design/memory-personal.md`) approved: coordinator for Roshan, P1 by Roshan. Broker internals (`design/memory-broker.md`) approved by Roshan, Q1-Q10 as recommended. Decision 25 added. Phases M4-M16 listed; release is one combined release planned by the coordinator. |
