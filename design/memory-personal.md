# Memory layer, Part 3: personal and Space memory

Status: **approved 2026-12-07** (design approved on Roshan's behalf by the coordinator under
his fast-track instruction, P2 to P7 as recommended; P1 answered by Roshan on 2026-12-07: broker, with the org's own model; broker internals
Q1 to Q10 approved by Roshan 2026-12-07, see `design/memory-broker.md`, which amends sections 4, 5 and 12 here).
Read against VAM `feat/memory` at `9a75860` (release PR #320; `main` at `4c354c1`). Lane branch:
`feat/memory`. Specs: `spec/features/memory/<n>-<slug>.md`. Design page:
https://claude.ai/artifact/5AstHgHdWLUtj6jrsdKrRn. Scope page:
https://claude.ai/artifact/7FM6Xxnnaz8UEomYpm4p2P. Parts 1 and 2: `design/memory.md`.

## 1. What it solves

VAM forgets everything when a thread ends; the planned `vam.memory` broker (agent-runtime locked
decisions 6 and 17) was never built. After this, the assistant keeps what a person told it, per
person × agent and per Space, shows where each fact came from, and forgets it on request.

Rule: truth from the host, experience from memory. Facts about VAM stay live in vamd (lock 24).
Memory holds only what people said. Memory is a tool the model asks; the only thing pushed into
the prompt is a brief of pinned facts, at most 1 KB.

## 2. Already decided

| Step | Outcome for Part 3 |
|---|---|
| Brainstorm | Small map plus a tool the model asks, not a big memory file or automatic extraction |
| Research (`memory-layer/research/step4-learn.md`) | Save only what a person said or did; never learn from web or tool text (MINJA poisoning) |
| Scope (Roshan, 2026-12-07) | Q5 Space scope added to decision 6; Q8 no save with no person present, shared-App memory Space-only and off by default; Q10 rules as files; Q11 keyword search, no embeddings in VAM yet |
| Parts 1 and 2 (PR #320) | `memory` tool, map, receipt block; Part 3 adds two kinds and one write tool |

## 3. How it works

```mermaid
flowchart TD
  P["Person: 'always reply in German'"] --> M["Model"]
  M -->|"needs past facts"| MT["memory {kind: personal or space, query}"]
  M -->|"person stated or corrected"| RM["remember {text, category, scope, pin?}"]
  MT --> V["vamd stamps scope from the leased run: tenant, person, agent, Space, App"]
  RM --> V
  V --> G{"Allowed here?"}
  G -->|"no person present, or personal in a shared App"| REF["Refused, model told why"]
  G -->|"run saw flagged web or tool text"| ASK["Existing ask card before saving"]
  G -->|"yes"| B["vam.memory broker over HSP"]
  ASK -->|"Allow"| B
  B --> RU{"Memory rules: locked, then org file, then VAM defaults"}
  RU -->|"must not"| REF
  RU -->|"ok"| L[("Fact list in the broker: dated, with source")]
  L --> ANS["Short answer, fenced as data, with fact ids and dates"]
  ANS --> M
  L -.->|"pinned facts, at run start"| BR["Brief in the prompt, max 1 KB"]
```

```mermaid
sequenceDiagram
  participant P as Person
  participant M as Model (VM)
  participant V as vamd
  participant B as vam.memory
  P->>M: "No, drafts go in Drafts/2026"
  M->>V: remember {text, category: correction, scope: personal}
  V->>V: stamp caller (person x agent), check person present, check flagged text
  V->>B: Invoke remember + CallerContext
  B->>B: rules check, retire older fact on same topic if replaced
  B-->>V: saved f_12 (date, source: run)
  V-->>M: "Remembered f_12" (receipt write line)
  Note over P,B: next week, new thread
  V->>B: OnRequest at run start
  B-->>V: pinned facts (brief)
  P->>M: "Save this draft"
  M->>V: memory {kind: personal, query: "drafts folder"}
  V->>B: Invoke recall + CallerContext
  B-->>V: f_12 "drafts go in Drafts/2026" (7 Dec, you said)
  V-->>M: fenced result
```

```mermaid
stateDiagram-v2
  [*] --> Active: remember (person said it)
  Active --> Pinned: remember pin
  Pinned --> Active: unpin
  Active --> Retired: forget, or a newer fact replaces it
  Pinned --> Retired: forget or replaced
  Active --> Retired: unused 90 days (rules file)
  Retired --> [*]: purged after 30 days
```

Facts are never edited in place: a change retires the old fact with an end date and adds a new one.

## 4. Who owns the embedding and model part

First cut: nobody runs a model for memory; search is keyword search in the broker (scope Q11).

| Owner | How | Needs |
|---|---|---|
| A. vamd | vamd embeds and searches | Locked decision change (17, 22) |
| B. Broker with the org's embedding model | Org sets a provider in the broker config; key in the vault, domain on the egress list, as `vam.web` does | Nothing now; on only when the Part 7 benchmark shows keyword search falls short |
| C. Connector (org vector DB) | Qdrant or Pinecone embed with their own model; agents use connector tools | Part 6 pattern |
| D. Org chat model through vamd | Broker asks vamd to run a model | New protocol |

Decision P1 (Roshan, 2026-12-07): **B**, refined the same day (broker Q3): the broker owns
embeddings, storing and searching, with the embedding model the org picks (from model records,
lane `feat/model-registry`, at M9). An org's Qdrant or Pinecone is only storage for the broker's
vectors, never with its own embedding. vamd never runs memory models; no broker-to-model path.
The connector pattern stays for org data databases that agents search directly. Agent-runtime
locked decision 25.

Text-generating memory work (summaries, extraction, tidying) never runs inside the broker; if ever
needed it is an ordinary VAM run with its own budget and receipt.

## 5. Data

| What | Type | Who writes it |
|---|---|---|
| Broker event log + derived `facts` table (see `design/memory-broker.md` §4) | id `f_…`, tenant, scope (`personal` \| `space`), user id, agent URN (personal), Space id (space), text (max 300 chars), category, pinned, source (`said`), run id, thread id, created, last used, retired at, retired why | vam.memory only, on `remember`; SQLite in its state dir |
| Memory rules file | YAML at `/etc/vam/memory-rules.yaml`, replaces the defaults whole | Node operator for the org; defaults compiled into the broker |
| Receipt `memory` block | Additive: `reads.personal`, `reads.space`, `writes` (fact ids saved or forgotten, with scope), `brief` (fact ids) | vamd, from the thread log |
| Run input `memory_kinds` | Adds `personal`, `space` when the broker is registered | vamd |
| Per-run hook context row (`run_hook_context`, M6) | Run id, the fenced hook-context text of that run (at most 1 KB per broker), created at; host-only, never in an API or the stored run spec | vamd at run start when a brief exists; read on approval and crash resume; deleted at every terminal state, on run delete and Space erase, and by a sweep for abandoned runs |

```yaml
# VAM defaults (the org file replaces this whole)
version: 1
must:     ["Save only what the person said or corrected in this conversation."]
may:      [preference, correction, current_work, contact_style]
must_not: [health, money, other_people_private, government_id]
space_memory: true
shared_app_memory: false
retention_days_unused: 90
max_facts: { personal: 200, space: 200, pinned: 10 }
# Locked in code, the file cannot loosen these: no saving with no person present;
# nothing that looks like a secret, key or password; personal memory in a shared App.
```

## 6. Interfaces

No new API route, no proto change. Uses existing HSP `Invoke`, `OnRequest` and `CallerContext`.

| Piece | Shape | Side effect |
|---|---|---|
| `memory` kinds `personal`, `space` | Same input as today (`kind`, `query` 1-500 chars, `limit` 1-10). Output `{"facts":[{"id","text","category","date","pinned"}],"more"}`, fenced, max 4 KB. vamd forwards to the broker's `recall` | Read-only |
| `remember` (broker tool) | Save `{text, category, scope: personal\|space, pin?}`; or `{forget: id}`, `{pin: id}`, `{unpin: id}`. Returns `Remembered f_…`. Description built from the rules file | Local write; no card normally; existing ask card once the run has seen flagged vendor text (AR-0.9) |
| `recall` (broker export, host only) | Called only by vamd; manifest label `vam.host_only` keeps it out of the model's tools | Read-only |
| `OnRequest` hook | Broker returns pinned facts as one context block; vamd puts first-party hook blocks into the prompt, fenced, max 1 KB per broker; hook not required | Read-only |
| CLI | `vam node init --broker memory` | Operator |

Errors: `memory_refused:` (rule, named), `memory_scope_refused:` (no person, or personal in a
shared App), `memory_full:`, `memory_not_found:`, `memory_unavailable:`.

## 7. Permissions and safety

- vamd stamps person, agent, Space and App from the leased run, never from arguments.
- Personal = person × agent (decision 6). Space = readable by every run in that Space; any person
  whose run is in the Space may save. Shared App: Space memory only, and only if the rules allow.
- No person present (`run_source` not empty): read only, never `remember`.
- After flagged web or tool text, every save shows the ask card. Facts are fenced when read back.
- Every save says `Remembered f_…`; "forget that" retires; the model can list what it holds. The
  app's Undo button is Part 4.
- Limits: 300 chars a fact, caps from the rules file, 4 KB per read, 1 KB brief. All reads and
  writes on the receipt.

## 8. Failure paths

| Case | What happens |
|---|---|
| Broker not installed | Kinds not offered, `remember` absent, map lines left out |
| Broker down or slow | `memory_unavailable:`; no brief (hook not required); run goes on |
| Crash mid-save | Invoke idempotency key dedupes; one SQLite transaction per save |
| Agent removed, access revoked | Facts unread; retired after 90 days unused |
| Space deleted | Never stamped again; facts age out (delete hook on the later list) |
| Bad rules file | Broker refuses to start and logs the line; no silent fallback |
| Version skew | Kinds advertised only when both sides know them; deploy together |
| Run with a brief parks or crashes | The resumed task gets the same hook context from the per-run row, with no new `OnRequest` call; the row goes when the run ends, is deleted or is abandoned (sweep) |

## 9. Issues found

| Problem today | Fix |
|---|---|
| `OnRequest` output collected then dropped (`api/run_start.rs:788`) | First-party hook blocks reach the prompt, fenced, capped (M6) |
| `CallerContext.app_id` always empty (`caller_context.rs:81`) | Stamped from `run_shared_app_id` (M5) |
| Every broker export is offered to the model | `vam.host_only` label (M4) |
| Nothing stops a fact coming from a web page | Sticky flagged-vendor-text mark forces the ask card (M5) |

## 10. What it changes in existing designs

| Existing piece | Effect |
|---|---|
| Lock 17 (`vam.memory` broker) | Builds on; `on_request` now, `on_complete` unused in the first cut |
| Lock 6 (person × agent) | Extends, approved by Roshan (scope Q5): Space scope |
| Lock 22 (brokers in `brokers/`) | Builds on: `brokers/vam-memory` |
| Lock 24 (self-knowledge live) | Builds on |
| `memory` tool and map | Extends: two kinds, two map lines |
| HSP hooks | Extends: injected context reaches the prompt |
| AR-0.9 ask after flagged text | Builds on |
| Receipts | Extends: additive fields |
| Ask a colleague, daily start | No change |

## 11. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| M4 Memory broker and rules | `brokers/vam-memory`: fact list, rules file with defaults and locked rules, `remember`, host-only `recall`, `vam node init --broker memory` | M | Parts 1 and 2 |
| M5 Personal and Space kinds | vamd forwards the kinds with stamped scope, `app_id` stamped, ask card after flagged text, map and receipt lines | S | M4 |
| M6 Pinned brief | Hook context reaches the prompt; broker answers `OnRequest` with pinned facts | S | M4, M5 (needs M5's `app_id` stamping) |

Later phases M7 to M16: `design/memory-broker.md` §6. Later, tracked: app Undo button and routing preferences (Part 4); app pages for memory and rules;
per-org rules files on a shared node; a Space delete hook; embeddings (P1); a memory-source kind
for connectors; recipes and a review run.

## 12. Decisions

- P1 Embedding and model ownership: option B, **Roshan 2026-12-07** (locked decision 25, as refined by broker Q3).
- P2 `recall` as a host-only export via manifest label, no new HSP call: yes.
- P3 Pinned brief at run start, max 1 KB, pinned facts only: yes.
- P4 `remember` asks after flagged web or tool text: yes.
- P5 One rules file per node, replacing defaults whole: yes.
- P6 Defaults: replaced by strength score, tiers and per-lobe purge (broker Q4, Roshan 2026-12-07); M4 stores the fields, M10 uses them. Until M10: retire after 90 days unused.
- P7 Forget and list through the assistant now; app Undo in Part 4: yes.
