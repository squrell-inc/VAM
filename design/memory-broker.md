# Memory layer: inside the vam.memory broker

Status: **approved 2026-12-07** by Roshan (all recommendations, Q1 to Q10 of the design page, by
name). Amends `design/memory-personal.md` (Part 3) where they differ. Design page:
https://claude.ai/artifact/B1x5kCmoADGZdxLnLzTprH. Lane `feat/memory`. Benchmark numbers below come
from search summaries and are checked before any spec cites them.

## Decisions (Roshan, 2026-12-07)

- Q1 Episodic ingest of the person's own messages (M8), host-only `ingest`: yes. Off in shared
  Apps and triggered runs; never tool or web text.
- Q2 Embeddings in VAM as planned work (M9), after the M7 benchmark: yes (changes scope Q11).
- Q3 Org Qdrant or Pinecone are storage for the broker's vectors (decision 25): yes.
- Q4 Strength score, tiers and per-lobe purge replace "90 days unused, 200 facts": yes.
- Q5 Nightly review run as a first-party playbook with a standing grant per person (M14): yes.
- Q6 Erase hook on person or Space delete: yes. Q7 Hot tier stays out of the prompt; brief
  pinned-only: yes. Q8 No text in an org vector DB: yes. Q9 OpenAI-compatible `/embeddings` and
  `sqlite-vec` first: yes. Q10 Broker egress domains from install config: yes.
- Model records (coordinator, 2026-12-07): at M9 the embedding model is picked from model records
  (`feat/model-registry`) and embedding usage is reported to its usage view; keyword search until
  then, so the lanes have no build dependency.

## Research and target design
Design research only. No code. Written 7 Dec 2026, read against VAM `origin/feat/memory`
(locked decisions 6, 17, 22 to 25), the approved scope page, Part 3 design
(`design/memory-personal.md`) and the step 4 research (project files). Vendor claims are marked
"(vendor)". Several sites (arxiv.org, mem0.ai) could not be fetched from this session; numbers
below come from search results and should be checked against the papers before they go into a spec.

## 1. Verdict

- **Keep the draft's skeleton.** Broker process over HSP, host-stamped scope, `remember` plus
  host-only `recall`, rules file with locked rules, retire-never-overwrite with dates, fenced
  results, everything on the receipt. These are the right safety bones and every strong system
  (Zep, mem0 2026) converged on "retire, do not overwrite".
- **The draft alone will not beat mem0 on LoCoMo or LongMemEval.** Those benchmarks ask about
  details people said in passing ("what did Caroline paint last May?"). A model-chosen
  `remember` saves maybe a handful of facts per conversation. Every system that scores well
  ingests the whole conversation automatically (raw episodes, extracted facts, or both) and
  searches it with hybrid keyword + vector search plus dates. So VAM needs **automatic episodic
  ingest of the person's own messages** and **embeddings**. Both still obey "learn only from what
  the person said": the person's turns are level-1 input, tool and web text never enters.
- **Take from the owner's proposal:** the broker owns embeddings with the org's chosen model;
  Qdrant or Pinecone are only *where vectors are stored*. This is a good correction. It gives one
  place for scope filters, erase and re-embedding, and stops each org DB doing its own thing.
  Also take: per-kind "lobes", a strength score that rises on use and decays daily, tiers.
- **Where the owner's proposal is weaker.** (a) Pure hit-count reinforcement is rich-get-richer:
  whatever is retrieved gets stronger, so it gets retrieved more. A wrong or planted fact that
  matches common queries climbs to the top (MINJA-style poisoning gets amplified, not damped).
  (b) Decay helps cost and ordering, not benchmark accuracy: LongMemEval asks about old facts, so
  anything decayed must stay searchable until purge. (c) "Hot lane" cannot mean "goes into the
  prompt": scope says memory is a tool, not prefill. The hot lane is a ranking prior and a cache
  inside the broker. Only pinned facts go into the 1 KB brief.
- **Fix the score, then keep it.** Use a saturating, capped strength with a per-kind half-life,
  count a hit once per run and weight it by trust (person-confirmed counts most, a hit in a run
  that saw flagged text counts zero), and let relevance gate first so activation never lifts an
  irrelevant item. Pinned facts, corrections and rule-mandated facts have a floor and never decay
  out.
- **Take from state of the art:** bi-temporal fields (Zep), hybrid BM25 + vector + entity fusion
  (mem0 2026, Hindsight), raw episodes plus distilled facts (EverMemOS MemCells, LongMemEval
  paper's "fact-augmented keys"), background consolidation as a separate job (Letta sleep-time,
  Mastra reflector). Do consolidation as an ordinary VAM review run, never a model call inside the
  broker.
- **Replication:** truth is an append-only event log in the broker's own SQLite, one file per
  tenant. FTS, vectors and scores are derived and rebuildable. Do not put memory in the Drive9
  workspace: personal memory spans Spaces, and a workspace rollback would un-forget an erased fact.
  External vector DBs get vectors, ids and filter keys only, never text.
- **Benchmark honesty:** mem0's 2025 paper reported ~66.9% (J, LoCoMo); its 2026 managed platform
  reports 92.5% LoCoMo and 94.4% LongMemEval (vendor, "proprietary optimizations not in the open
  SDK"). The only fair claim is "beats mem0 OSS run by us, same answer model, same judge".

## 2. Comparison

| | Current draft (Part 3) | Owner's proposal | State of the art |
|---|---|---|---|
| Save path | Model calls `remember`; rules gate; one SQLite row | Not specified; broker maintains memory with RAG over sources | Auto extraction per turn with LLM (mem0, single-pass ADD-only in 2026 (vendor)); episodes + facts (EverMemOS, Hindsight); background observer (Mastra) |
| Structure / tiers | Flat fact list, pinned flag | Lobes by kind; hot lane vs long-term vs archive | Letta core / recall / archival; MemoryOS short / mid / long; Hindsight four networks (world, experience, entity, belief); Zep episode / entity / community graph |
| Scoring, forgetting | Retire after 90 days unused, purge 30 days later | Synapse score: +hit, daily % decay per kind, threshold to archive, then purge | Generative Agents: recency x importance x relevance; ACT-R base-level activation; MemoryBank Ebbinghaus strength; most benchmark leaders do *no* decay |
| Retrieval quality | Keyword only; poor on paraphrase and multi-hop | RAG with org embeddings | Hybrid BM25 + vector + entity + temporal; rerank; agentic multi-step search |
| Embeddings owner | None (Q11); org vector DB as connector | Broker, org-chosen model; vector DB is storage | Memory layer owns embeddings in all of mem0, Zep, Letta, Hindsight |
| Poisoning resistance | Strong: person-said only, ask card after flagged text | Not addressed; reinforcement can amplify bad facts | Weak in most products (MINJA 98.2% injection success); provenance-aware designs emerging |
| Cost per turn | ~0 | 1 embedding per query and per save | mem0: 1+ LLM call per add plus embeddings; Mastra: background LLM; graph systems: several LLM calls |
| Complexity | S to M | M to L | L (graph, consolidation agents) |
| Evidence vs mem0 | None; likely well below on LoCoMo | None by itself; decay is not what wins benchmarks | Zep 75.1% LoCoMo after correction (vendor), Letta filesystem 74.0% (vendor), Mastra 84.2% LongMemEval with gpt-4o and 94.9% with gpt-5-mini (vendor), Hindsight 91.4% LongMemEval (paper), EverMemOS +9.2% rel. LoCoMo over best baseline (ACL 2026) |

What actually wins on these benchmarks, read across the results: keep everything the user said
with its date, search it well (hybrid, top-k large enough), give the answer model dates and
neighbours, and use a strong answer model. Decay and tiers are about cost, freshness and safety.

## 3. Recommended broker internals (target)

### 3.1 Components

| Component | Job | First cut? |
|---|---|---|
| Ingest API | Host-only exports `ingest` (person's turn text), `erase`; model tool `remember`; `recall` | `remember`, `recall` yes |
| Locked gate | Secrets, keys, passwords, no person present, personal in shared App. In code | yes |
| Rules gate | Org YAML: must, may, must_not, per-kind half-lives, caps | yes |
| Normalizer | Trim, language tag, split episodes per message, max sizes, content hash | yes (simple) |
| Dedupe and conflict | Exact hash; near-duplicate by vector; `replaces` from the model; retire with end time | hash only first |
| Embedder adapter | Calls the org's model (OpenAI-compatible, Voyage, Cohere, Bedrock, local Ollama) with key from vault, domain on egress list, as `vam.web` does | later |
| Index | SQLite FTS5 always; vector store adapter: `sqlite-vec` built in, or org Qdrant / Pinecone as storage | FTS5 only first |
| Activation | Strength per memory, hit write-back, daily sweep, tiers | later (store fields now) |
| Retriever | Scope filter, hybrid search, fusion, rank, pack 4 KB | keyword first |
| Event log | Append-only truth; everything above is derived | yes, from day one |

No LLM runs inside the broker, ever. Extraction and consolidation are an ordinary VAM review run
(step4 approach C) that writes back through `remember` with `source: review`.

### 3.2 Memory kinds ("lobes")

| Kind | What | Written by | Half-life h | Floor |
|---|---|---|---|---|
| `profile` (semantic) | Stable preferences and facts the person stated | `remember`, review run | 180 d | none |
| `correction` | "No, drafts go in Drafts/2026" | `remember` | 365 d | warm |
| `episode` | The person's own messages, verbatim, with session time | `ingest` (vamd) | 30 d | none, but archive stays searchable |
| `current_work` | "Working on the Q1 close" | `remember`, review run | 14 d | none |
| `routing` | Hand-off that worked (Part 4) | vamd, host facts | 60 d; a failure retires | none |
| `recipe` (procedural) | Tool sequence, owner-approved (decision 6) | review run, then approval | 90 d, reinforced on successful use | none |
| any, pinned | Person pinned it | `remember pin` | no decay | hot |

Space memory uses the same kinds minus `episode` (no verbatim Space transcript in the first cut).

### 3.3 Strength score (concrete)

Each memory has strength `S` in [0, 1], last-update time, trust `w_src`, importance `i`.

- **Start:** `S0 = 0.3 + 0.4 * i`. `i` comes from the kind and category default in the rules file
  (correction 1.0, profile 0.7, current_work 0.5, episode 0.2). Not from a model.
- **Decay, applied lazily at read and in the daily sweep:** `S(t) = S * 2^(-Δdays / h_kind)`.
  Equivalent to the owner's "decay a set percent per day": daily rate `r = 1 - 2^(-1/h)`
  (h = 30 d is about 2.3% a day; h = 180 d is about 0.4% a day).
- **Reinforce on a hit, saturating:** `S <- S + η * w_hit * (1 - S)`, at most once per run and
  once per day per memory. `η = 0.15`.
  - `w_hit = 1.0` the person confirms or restates it; `0.3` it was returned and the run went on
    with no correction; `0.0` a triggered run, or a run that saw flagged web or tool text;
    a correction against it retires it (S to 0, end time set).
  - Multiply by source trust `w_src`: said 1.0, host fact 1.0, review run 0.5.
- **Cap and floor:** non-person sources cap at `S_max = 0.6` (never hot on their own). Pinned:
  S = 1, no decay. Corrections and rule-mandated kinds: floor 0.35 (stay warm).
- **Rank at recall:** relevance gates first, activation only reorders.
  `rank = rel * (0.6 + 0.4 * S) * valid`, where `rel` is the fused hybrid score (3.5), `valid`
  is 0 for retired facts unless the query asks for history. An item with `rel` below the cut-off
  is never returned however strong it is. This kills the rich-get-richer loop.

This is a simplified ACT-R base-level activation (Anderson; `B = ln Σ t_j^-d`) with the
Ebbinghaus / MemoryBank exponential, plus Generative Agents' recency x importance x relevance
product. ACT-R's sum over all past hit times can replace the single `S` later if the benchmark
shows spacing matters; it needs a hit history table.

### 3.4 Tiers and daily sweep

| Tier | Rule | Searched by default? | Vectors |
|---|---|---|---|
| Hot | `S >= 0.6` or pinned; cap 50 per scope (lowest S drops to warm) | yes, cached in memory, small boost | kept |
| Warm (long-term) | `0.15 <= S < 0.6` | yes | kept |
| Archive | `S < 0.15` for 30 days | only on a deep search (`recall` falls back when hot+warm return too little) | may be dropped from external DB; FTS kept |
| Purged | in archive `purge_after_days` (rules file, default 365 for episodes, 180 others) | no; row and vectors hard-deleted, event log keeps a tombstone without text | deleted |
| Retired | forgotten, replaced or failed (any tier) | only for "what did I say before" | deleted after 30 days |

The sweep runs once a day per tenant, in the broker, no model. It decays, moves tiers, purges, and
writes one summary event. The hot tier never goes into the prompt; the brief stays pinned-only.

### 3.5 Save (ingest) flow

```mermaid
flowchart TD
  A1["remember {text, kind, pin?, replaces?}"] --> S["vamd stamps CallerContext"]
  A2["Person turn ends, or a steer is delivered: vamd calls host-only ingest {person text, time}"] --> S
  A3["Hand-off finished: vamd routing event"] --> S
  S --> LG{"Locked gate: person present, not secret, scope allowed"}
  LG -->|no| R["Refused, reason named"]
  LG -->|yes| RG{"Rules file: must / may / must_not"}
  RG -->|no| R
  RG -->|yes| N["Normalize, hash, split episodes"]
  N --> D{"Exact or near duplicate?"}
  D -->|"same text"| RE["Reinforce existing, no new row"]
  D -->|"similar, replaces given"| RT["Retire old (end time), add new"]
  D -->|new| EV["Append event to tenant log"]
  RT --> EV
  EV --> IX["Update FTS5 in same transaction"]
  EV --> Q["Queue: embed with org model (async)"]
  Q --> VS[("Vector store: sqlite-vec or org Qdrant / Pinecone")]
  EV --> OK["Remembered f_... (episodes: silent, counted on receipt)"]
```

Conflict handling without a broker model: `remember` first returns similar live facts
("f_7 says X, 3 Nov; replace?") and the run model, which already understands the conversation,
passes `replaces: f_7`. This puts mem0's UPDATE/DELETE judgement in the run model, visibly, with
no extra model call. mem0 itself moved to ADD-only in 2026 (vendor), which supports "add and
date, decide at read time".

```mermaid
sequenceDiagram
  participant P as Person
  participant M as Model (VM)
  participant V as vamd
  participant B as vam.memory
  participant E as Org embedding API
  P->>M: "Use Drafts/2026 from now on"
  M->>V: remember {text, kind: correction}
  V->>V: stamp tenant, person, agent, Space, App; person present; flagged text?
  V->>B: Invoke remember + CallerContext + idempotency key
  B->>B: locked gate, rules gate, find similar (FTS + vector)
  B-->>V: similar f_7 "drafts in Drafts/2025"
  V-->>M: "Similar f_7. Replace?"
  M->>V: remember {text, kind: correction, replaces: f_7}
  V->>B: Invoke remember
  B->>B: one transaction: retire f_7, append f_12, FTS row
  B-->>V: Remembered f_12
  V-->>M: receipt write line
  B->>E: embed f_12 (async, egress allowlist)
  E-->>B: vector
  B->>B: store vector (model id, dims)
  Note over V,B: at turn end
  V->>B: Invoke ingest {person turn text, time} (host-only)
  B->>B: gates, episode row, FTS, embed queue
```

### 3.6 Retrieve flow

```mermaid
flowchart TD
  Q["memory {kind: personal or space, query}"] --> V["vamd stamps scope, calls recall"]
  V --> F["Filter by tenant + scope first"]
  F --> K["FTS5 BM25 top 50"]
  F --> E["Vector top 50 (query embedded once)"]
  F --> T["Date words parsed: time window filter"]
  K --> RRF["Reciprocal rank fusion = rel"]
  E --> RRF
  T --> RRF
  RRF --> G{"rel above cut-off?"}
  G -->|no| X["Dropped"]
  G -->|yes| RK["rank = rel x (0.6 + 0.4 S) x valid"]
  RK --> TOP{"Enough from hot + warm?"}
  TOP -->|no| AR["Search archive too"]
  TOP -->|yes| PK["Pack 4 KB: facts with id + date + source, episode snippets with neighbour turn"]
  AR --> PK
  PK --> OUT["Fenced result to model"]
  PK --> WB["Async hit write-back, once per run"]
```

Later, behind a benchmark: an org reranker model (cross-encoder) over the top 30, and entity
links (names extracted by a deterministic tagger, not an LLM) as a third fusion list for
multi-hop questions.

### 3.7 A memory's life

```mermaid
stateDiagram-v2
  [*] --> Warm: saved (S0 from kind)
  Warm --> Hot: hits push S >= 0.6
  Hot --> Warm: decay or pushed out of top 50
  Warm --> Archive: S < 0.15 for 30 days
  Archive --> Warm: deep search hit and person confirms
  Archive --> Purged: purge_after_days
  Warm --> Pinned: person pins
  Pinned --> Warm: unpin
  Hot --> Retired: forget, replaced, or failed route
  Warm --> Retired: forget or replaced
  Archive --> Retired: forget
  Pinned --> Retired: forget
  Retired --> Purged: after 30 days
  Purged --> [*]: tombstone only, no text
```

## 4. Replication and durability

**Source of truth.** An append-only event log in broker SQLite, one database file per tenant in
the broker state dir (as `vam-schedule` keeps its state). Events: `added`, `retired`, `pinned`,
`unpinned`, `hits_daily` (aggregated per memory per day, not per hit), `swept`, `erased`. Each
event has a ULID, tenant, scope key, valid-from time (when it was true or said) and recorded time
(when the broker learned it). That is Zep's bi-temporal idea, and it lets the benchmark replay
old conversations with their real dates.

**Derived state.** Current-facts table, FTS5, vectors and strength are rebuilt by replaying the
log (`vam-memory rebuild`). Vectors need the embedder; FTS and scores do not.

**Why not the Drive9 workspace (decision 23).** The thread log fits a workspace because a thread
lives in one Space. Personal memory is person x agent across Spaces. Brokers cannot reach Drive9
except through HSP. And a workspace rollback or fork would bring back a fact the person erased.
Keep decision 23 as is. Space memory could later mirror an export into its workspace for
portability, read-only.

**Backup and restore.** SQLite online backup of each tenant file on a schedule set by the
operator, with retention no longer than the erase promise (default 30 days). Restore = copy file,
then rebuild derived state. Later: encrypt text in the log with a per-person data key, so erasing
the key also erases the person from old backups (crypto-shredding).

**Multi-node.** Today vamd uses SQLite and each node runs its own brokers. Options:

| Option | How | Verdict |
|---|---|---|
| A. Home node per tenant | All memory calls for a tenant go to one node's broker | Simple; follows whatever vamd does for tenancy |
| B. Shared store | Broker points at shared Postgres + pgvector (Hindsight's stack) or the org's vector DB plus SQL | Good for big orgs; new ops burden |
| C. Log replication | Brokers ship events to each other; ops commute (add, retire, pin are idempotent by ULID; hits are sums) | Most flexible; needs node-to-node channel |

Recommendation: single node now. Design the log so C is cheap later (immutable events, global
ids, commutative ops). When vamd itself goes multi-node, memory follows vamd's tenancy choice,
most likely A first. Do not invent memory-only clustering.

**Re-embedding on model change.** Every vector row stores model id and dimension. On change: build
a shadow index in the background (rate-limited, cost shown to the operator), keep answering from
FTS plus the old index, switch atomically when done, then drop the old one. Mixed models never
share one index.

**Text is kept apart from the log (settled 2026-12-07, review of #320).** Events never carry fact
text. Each event holds the memory id and a SHA-256 of the text; the text itself sits in one
`fact_texts` row per memory, written in the same transaction as the `added` event. So the log
stays append-only and replayable while purge and erase can still remove every copy of the words:
they hard-delete the `fact_texts` row (and FTS row, vectors), and a rebuild treats a memory whose
text row is gone as purged. M4 builds this shape (MB-R28); purge arrives with M10, erase with M12.

**Erase.** Person deleted, Space deleted, or "forget everything": vamd calls host-only `erase` with
the stamped scope (new host behaviour, no proto change). Broker writes an `erased` tombstone,
hard-deletes the `fact_texts` rows, facts rows, FTS and local vectors, deletes external vectors by
filter, and reports counts on the receipt. The event log keeps ids, hashes and times only, never
words. Backups age out within retention (or key is shredded).

**What goes to an external vector DB.** Vectors, memory id, tenant id, a hashed scope key, kind,
tier. Never text. Trade-off: every search needs a local lookup for text (cheap, same process) and
the org cannot browse memory in its DB console. Benefit: the external DB is not a second copy of
personal data to secure and erase. Vectors can still leak meaning (embedding inversion), so the
external DB is still personal data and still gets erased.

## 5. How to measure "outperforms mem0"

- **LoCoMo** (10 long conversations, ~1,986 questions; single-hop, multi-hop, temporal,
  open-domain, adversarial). Replay each session's person turns through `ingest` with the original
  session dates, both speakers as separate "persons" or as the person plus quoted other speaker
  (decide once, document). Ask each question in a fresh thread; the answer model uses the `memory`
  tool. Score with an LLM judge (J) as in the mem0 paper, plus F1. Report categories 1 to 4 and
  all 5 separately: the category 5 scoring is disputed and the answer key has known errors
  (community audit).
- **LongMemEval-S** (500 questions; information extraction, multi-session, temporal, knowledge
  update, abstention; ~115K tokens of history each). Same replay. Report per type. Include a
  full-context baseline: modern models fit LongMemEval-S in the window, and Mastra reports
  full-context gpt-4o at 60.2%.
- **Fair comparison.** Run mem0 OSS (latest) ourselves on the same harness, same answer model
  (one of decision 8's benchmarked models), same judge, three runs, mean and spread, same token
  budget per answer. Do not compare to vendor numbers.
- **VAM tasks (scope Part 7, step4 section 7):** teach once (U7), repeat route, changed fact,
  poisoning (memory writes from web or tool text must be 0, and a planted fact must not reach hot),
  stale route, App isolation, save recall and precision. Plus tokens and latency per recall.
- **Target.** Beat mem0 OSS by at least 3 points J on LoCoMo (cats 1 to 4) and 3 points on
  LongMemEval-S with the same answer model, at no more than mem0's tokens per answer, with zero
  poisoning writes. Stretch: within 5 points of the vendor-reported mem0 platform scores.
- **Replay path (settled 2026-12-07, review of #320).** M7 needs backdated history before live
  ingest (M8) exists. M7 adds an offline, operator-only `vam-memory-broker import` command that
  reads a benchmark file and appends events with the file's own valid-from times into a separate
  bench tenant on a test node. It never runs through vamd or the model, refuses a tenant that
  already holds memory, and ships off by default (bench builds only). M8's host-only `ingest`
  replaces it for live use; the importer stays as the bench tool.
- Decay is switched off (or h set very long) for benchmark replays only if it measurably hurts;
  report both. The benchmark is a harness lever (`design/harness.md`), memory on and off.

## 6. Phases, simple first

| Phase | Outcome | Size |
|---|---|---|
| M4 | Draft broker as designed, but stored as event log + derived table; kind, valid-from, last_used, hit fields present, unused | M |
| M5 | Personal and Space kinds, stamping, ask card (as draft) | S |
| M6 | Pinned brief (as draft) | S |
| M7 | Benchmark harness: LoCoMo + LongMemEval adapters, backdated replay, mem0 OSS baseline. Measures keyword-only | M |
| M8 | Episodic ingest of the person's turns via host-only `ingest`; keyword search over episodes | M |
| M9 | Embedder adapter (org model) + `sqlite-vec`; hybrid fusion retrieval | M |
| M10 | Strength score, tiers, daily sweep; replaces "90 days unused" | S |
| M11 | `remember` returns similar facts; `replaces`; near-duplicate reinforce | S |
| M12 | Erase hook (person, Space), re-embed migration, rebuild command | S |
| M13 | External vector stores as storage: Qdrant, then Pinecone | S each |
| M14 | Sleep-time review run: distil profile facts from episodes, merge, recipes for owner approval | L |

**Review-run writes (settled 2026-12-07, review of #320).** A review run is triggered, so the
locked "no person present" rule would refuse its `remember`. It does not get a general exception.
vamd marks a run as a memory review only when it was started by the first-party review playbook's
own grant, owned by that person, in that person's assistant Space; vamd stamps that mark, never the
model. In such a run `remember` may only add `profile` or `current_work` facts with
`source: review` for that same person and agent (no pins, no corrections, no forget, no Space
scope), strength capped at 0.6, at most 20 adds per run, each shown with Undo in the person's next
thread. Recipes stay proposals the connection owner approves (decision 6). Everything else in a
triggered run stays refused.
| M15 | Entity fusion list and optional org reranker, only if multi-hop lags | M |
| M16 | Crypto-shredding, multi-node log replication when vamd goes multi-node | L |

Run M7 straight after M6, so every later phase has a number before and after.

**Items that change an approved decision or add something new (owner must choose):**

1. **Embeddings inside VAM (scope Q11).** Turned on in M9 as the plan, not "only if the benchmark
   says so". Q11 said embeddings wait for evidence; M7 will give that evidence first.
2. **Decision 25 wording / Part 6 scope.** Org vector DBs become storage for the broker's own
   embeddings, not connectors with their own embedding. The connector pattern stays for org
   *data* databases the agent searches directly.
3. **Automatic episodic ingest (M8).** New host behaviour: vamd sends the person's message text
   to the broker after each turn. Scope said memory learns only from `remember`, routing and picks.
   Steers sent to a running task are ingested the same way when the guest has applied them (task
   board TB2, locked decision N4): same gates, key `ingest:<run_id>:steer:<seq>`, event `source: steer`.
   No proto change (host-only Invoke export, as P2). Not in triggered runs; never tool or web text;
   personal episodes never in shared Apps.
4. **P6 retention.** "90 days unused, 200 facts per scope" replaced by strength tiers and per-kind
   purge; episodes need a much larger cap (for example 20,000 per person x agent).
5. **Erase hook (M12).** New host behaviour: vamd calls host-only `erase` on person or Space
   delete. No proto change.
6. **Review run (M14).** New first-party playbook plus a standing grant per person; Phase 6 plan
   change (recipes from review run, not from `on_complete` summaries), as step4 already listed.
7. **Manifest egress set from config.** The org picks the embedding host, so the broker's egress
   list must come from install config, not a fixed `manifest.json` list as in `vam-web`. May be a
   small manifest or install-time change.
8. **Receipt fields.** Additive: `ingested` count, hit write-backs, tier moves in the sweep summary.
9. **Not recommended, listed for choice:** a broker-to-model path for LLM extraction (mem0 style);
   an `OnCompleteRequest` digest field (proto change); putting hot-tier facts into the prompt (breaks
   the no-prefill rule; Mastra's in-context observations score well, so it could be tested later
   as a harness lever).

## 7. Open questions, with recommended answers

1. **Store the person's every message as episodes?** Yes, per person x agent, visible and
   erasable (decision 6). It is the single biggest benchmark lever. Off in shared Apps.
2. **Which embedding interface first?** OpenAI-compatible `/embeddings` (covers OpenAI, Azure,
   many hosted and local servers including Ollama), then Voyage and Cohere. Model id stored per vector.
3. **Built-in vector store?** `sqlite-vec` in the same tenant file, so backup is one file. Org
   Qdrant / Pinecone as optional storage.
4. **What counts as a hit?** Returned and not contradicted in that run: small weight. Restated or
   confirmed by the person: full weight. Triggered or flagged runs: zero.
5. **Does decay ever delete pinned, correction or rule facts?** Never. Pinned has no decay;
   corrections have a floor; only the person or a newer fact retires them.
6. **Hot lane in the prompt?** No. Brief stays pinned-only, 1 KB. Test a "hot brief" later as a
   lever, owner's choice.
7. **Space episodes?** Not in the first cut. Space memory is explicit facts only.
8. **Where does truth live?** Broker SQLite event log per tenant, not Drive9.
9. **Text in external vector DBs?** No. Ids, vectors and filter keys only.
10. **Benchmark answer model?** Claude Sonnet 5.5 and one open model (decision 8), judge fixed
    and named, three runs.
11. **Who pays for embeddings?** The org, through its own key; the receipt shows embedding calls
    per run.

## Sources

- mem0 paper (vendor): https://arxiv.org/abs/2504.19413 ; 2026 algorithm and platform scores
  (vendor): https://pypi.org/project/mem0ai/2.0.17/ , https://mem0.ai/research-3
- Zep / Graphiti (vendor): https://arxiv.org/abs/2501.13956 ; Zep's LoCoMo rebuttal (vendor):
  https://blog.getzep.com/lies-damn-lies-statistics-is-mem0-really-sota-in-agent-memory/
- Letta filesystem benchmark (vendor): https://www.letta.com/blog/benchmarking-ai-agent-memory ;
  sleep-time compute (vendor): https://arxiv.org/abs/2504.13171
- Mastra observational memory (vendor): https://mastra.ai/research/observational-memory
- Hindsight: https://arxiv.org/abs/2512.12818
- EverMemOS (ACL 2026): https://arxiv.org/abs/2601.02163
- HippoRAG 2 (ICML 2025): https://arxiv.org/abs/2502.14802
- MemoryOS: https://arxiv.org/abs/2506.06326 ; MemoryBank (Ebbinghaus): https://arxiv.org/abs/2305.10250
- Generative Agents (recency x importance x relevance): https://arxiv.org/abs/2304.03442 ;
  A-MEM: https://arxiv.org/abs/2502.12110 ; LangMem: https://langchain-ai.github.io/langmem/
- MINJA memory injection: https://arxiv.org/abs/2503.03704
- Benchmark critiques: LoCoMo answer-key audit (community)
  https://dev.to/penfieldlabs/we-audited-locomo-64-of-the-answer-key-is-wrong-and-the-judge-accepts-up-to-63-of-intentionally-33lg ;
  judge variance audit https://arxiv.org/abs/2609.38021
- Agent Zero Memory (claims 93.6% LoCoMo, 95.6% LongMemEval, unverified): https://arxiv.org/abs/2608.29606
