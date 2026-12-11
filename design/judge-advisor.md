# Judge, advisor and model roles

Status: **shipped 2026-12-11** (release PR into main; JA1-JA4). Approved 2026-12-10 by the coordinator under the harness drive (all recommended answers; closing the broker model gap in JA1 approved). Question 5 (two wire lanes, RA-R26, `documentReaderModel`) approved by Roshan 2026-12-10 18:07Z. Read against VAM `main` at `0117f33`.
Lane branch: `feat/judge-advisor`. Specs: `spec/features/judge-advisor/<n>-<slug>.md`.
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw), lane 10 ·
plan: [Better VAM harness](https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q) (M1, H4 approved as
recommended) · research: `resourceful-harness/research/3-reasoning-harnesses.md` C.3, C.4, G.

## 1. What it solves

Every call of a run goes to one model, nothing checks the work before "done", and a stuck model
just loops until the detector stops the task. This lane lets an agent name a cheap **helper** and a
strong **advisor** from the allowed model list (the person's pick stays the **main** model), adds a
fresh-context **judge** before finish, and lets text-only models read page images through a
**document reader** (H4).

## 2. How it works

```mermaid
flowchart TD
  A["Agent version names modelRoles: helper, advisor"] --> RS["Run starts: vamd resolves each role against the allowlist and model records"]
  RS -->|"role not allowed or disabled"| DROP["Role dropped, note on the receipt; run goes on with one model"]
  RS --> IN["Host writes inputs.model_roles (caller cannot set it)"]
  IN --> LOOP["Guest loop on the main model"]
  LOOP -->|"compaction summary (LANE_SUMMARY)"| H["Broker sends it to the helper"]
  LOOP -->|"loop warning, or one invalid call before the repair budget ends"| ADV["Advisor call (LANE_ADVISOR): no tools, capped reply"]
  ADV -->|"advice as one harness message"| LOOP
  LOOP -->|"wants to finish"| D{"Deliverable made, or plan of 2+ steps, and verifyBeforeFinish on?"}
  D -->|"no"| OUT["Finish"]
  D -->|"yes"| J["Judge call (LANE_JUDGE): fresh context, no tools"]
  J -->|"pass"| OUT
  J -->|"fail, first time"| FB["Reasons go back to the loop; advisor asked once if set"]
  FB --> LOOP
  J -->|"fail again"| OUT2["Finish anyway, verdict 'fail' on the receipt"]
  OUT --> R["Receipt: one row per model and role, judge verdict, advisor triggers"]
  OUT2 --> R
  V["view_page on a text-only main model"] -->|"reader set by operator"| RD["Broker turns the image into text with the reader model, cached by sha256"]
  RD --> LOOP
```

The guest asks for a **role**, never a model. It labels each request with the lane it already
sends (`ContextHint.Lane`), and the broker picks the model for that lane from the run's resolved
roles. A request on the main lane that names any model other than the run's model (or its
fallback) is refused.

```mermaid
sequenceDiagram
  participant G as Guest loop
  participant B as Inference broker (vamd)
  participant P as Provider
  G->>B: request, lane ADVISOR, no tools
  B->>B: look up run roles, check advisor set and per-run cap
  B->>P: advisor model, tools stripped, reply capped at 1,024 tokens
  P-->>B: advice
  B->>B: run_models row for advisor, with cost
  B-->>G: advice
  G->>G: add advice as one harness message and carry on
  G->>B: request, lane JUDGE, no tools
  B->>P: judge model (advisor if set, else main)
  P-->>B: verdict fail, with reasons
  B->>B: parse verdict, record on the receipt (host-side, not the guest's word)
  B-->>G: verdict
```

Judge per task:

```mermaid
stateDiagram-v2
  [*] --> Working
  Working --> Judging: finish wanted, judged kind of work
  Working --> Done: finish wanted, not judged
  Judging --> Done: pass
  Judging --> Retry: fail (first)
  Retry --> Judging2: finish wanted again
  Judging2 --> Done: pass (fail_then_pass)
  Judging2 --> Done: fail (finish anyway)
  Judging --> Done: judge error or no budget (verdict error)
```

## 3. Data

| Item | Type | Written by | Meaning |
|---|---|---|---|
| `AgentSpec.model_roles` (field 25), author JSON `modelRoles: {helper, advisor}` | message `ModelRoles { string helper = 1; string advisor = 2; }` | Agent author | Model name or record id. Both optional. An extending agent inherits its parent's unless it sets its own. Release checks only the shape. |
| `inputs.model_roles` | `{helper, advisor}` model names | vamd at run start | The resolved roles. Caller-supplied values are overwritten. Absent = one model, as today. |
| `run_models.role` | `TEXT NOT NULL DEFAULT 'main'` | Broker callback | `main`, `helper`, `advisor`, `judge`, `reader`. Rows are per (run, model, role). |
| `ReceiptModel.role` (field 5) | string | vamd | Same values. |
| `Receipt.review` (new message `ReceiptReview`) | `judge_verdict` (`""`, `pass`, `fail_then_pass`, `fail`, `error`), `judge_calls`, `advisor_calls`, `advisor_triggers` (list of `loop_warning`, `repair`, `judge_fail`), `role_notes` (list of fixed lines for dropped roles) | vamd | Host facts only. No model text. |
| Node setting `document_reader_model` (JA4) | TEXT, nullable, column on `node_operator_settings` | Operator | Must be on a published allowlist and read images. |

No new tables.

## 4. Interfaces

**Agent JSON.** `"modelRoles": {"helper": "anthropic/claude-haiku-5.5", "advisor": "anthropic/claude-opus-5.5"}`.
Shape errors at release (400): not a string, over 256 bytes, empty. Whether a model is allowed is a
node question, so it is checked at run start and never blocks a run.

**Wire (guest and host).** `ContextHint.Lane` gains `LANE_ADVISOR = 4` and `LANE_JUDGE = 5`.
`LANE_SUMMARY` (exists) goes to the helper when one is set. The host strips tools from advisor and
judge requests, caps their reply (advisor 1,024 tokens, judge 512), and refuses past the per-run cap
(`RESOURCE_EXHAUSTED`); the guest then goes on without.

**Harness switches** (exist, become built). `loop.escalate` (bool): on by default when the run has an
advisor, off otherwise. `loop.verifyBeforeFinish` (bool): off by default (see question 2).
`loop.helper` stays not built.

**Judge reply** (structured output where the model supports it): `{"verdict": "pass" | "fail",
"reasons": [string, at most 5, each at most 200 characters]}`. Anything else counts as `error`.

**Judge input**, built by the guest: the person's request and steers, the frozen brief
(read-only), the final answer, the plan items and their states, the pages published (title and the
first 4 KB), and the evidence (tool names and capped results, 12 KB in all). **Advisor input**: the
same request, brief and plan, the last 3 rounds, and the trigger.

**Receipt.** `GET` of a run's receipt (exists) carries the new fields. No new routes.

**Operator (JA4).** `PUT /v1/node/allowed-models` gains optional `documentReaderModel` (`""` clears,
omitted leaves it); `GET` returns it. 400 when it is off the list or its record does not read images.

No new built-in tools.

## 5. Permissions and safety

- Roles never add power. Advisor and judge have no tools; the helper only writes compaction
  summaries. Cedar, egress and secrets are unchanged.
- The guest cannot pick a model. The broker chooses by lane; a main-lane request naming another
  model is refused (`PERMISSION_DENIED`). Today the broker serves any catalog model the guest names
  (`vam-inference/src/broker.rs:649`): this closes that gap.
- Memory rule 2b: judge and advisor get the frozen brief read-only and never call `remember`.
- Advice and judge reasons are model text that may echo untrusted tool results. They are marked as
  harness text, never stored as memory, never written into gap notes or the receipt.
- Limits per task (guest): advisor 3, judge 2. Per run (host backstop): advisor 10, judge 6. All
  role calls count against the run's spend budget; a failed pre-flight skips the call.
- The judge is a quality check, not a security control: a broken guest could skip it, and the
  receipt then shows no verdict.
- Receipt: every role call is a model row with its role and cost; the verdict and triggers are on
  `review`.

## 6. Failure paths

| Case | What happens |
|---|---|
| Role model off the allowlist, disabled or removed | Dropped at run start with a `role_notes` line; the run uses one model. A running session keeps its snapshot (as model records). |
| Advisor or helper provider error | Advisor: skipped, the loop warning still goes in as today. Helper summary: retried once on the main model. |
| Judge error, timeout or bad JSON | Finish goes ahead, `judge_verdict = error`. |
| Budget used up | Role calls skipped; normal budget stop rules apply. |
| Guest crash or park mid-judge | No new state to recover; the next finish is judged again. |
| Agent revoked, Space deleted | Nothing new: role rows go with the run's rows. |
| Reader model fails (JA4) | `view_page` returns "could not read this page" text; nothing is guessed. |

## 7. What it changes in existing designs

| Design | Effect |
|---|---|
| `design/harness.md` L5: `loop.escalate`, `loop.verifyBeforeFinish` | Extends: both built. Answers its open question 4 (what escalates, who sets the stronger model). |
| `design/harness.md` "no second agent loop" | Builds on: advisor and judge are single calls, not loops. |
| `design/model-registry.md`, allowed models, `reliability.fallback` | Builds on: roles resolve through the same records and allowlist. Fallback stays main-only in this cut. |
| Inference broker model choice | Extends: model picked by lane; main lane locked to the run's model (tightening). |
| Wire `ContextHint.Lane` | Extends: two new values. **Your choice** (protocol change). |
| Memory rule 2b (N0) | Builds on. |
| `design/read-anything.md` RA-R26 ("text-only model never offered `view_page`") | Deviates in JA4 when a reader is set. **Your choice** (approved requirement). |
| `PUT /v1/node/allowed-models` | Extends with `documentReaderModel`. **Your choice** (new API field). |
| Gap notes (lane 9) | Extends: `judge_fail` kind added in JA3 if lane 9 is on main by then; otherwise tracked. |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| JA1 Model roles | `modelRoles` on agents, resolved at run start; broker picks model by lane; main lane locked; helper writes compaction summaries; role rows and notes on the receipt | M | main |
| JA2 Advisor | `loop.escalate`: advisor on loop warning and before the repair budget ends; advice as one harness message; caps | S | JA1 |
| JA3 Judge | `loop.verifyBeforeFinish`: fresh-context judge on deliverables and plans of 2+ steps; one retry; host-read verdict on the receipt; failed judge asks the advisor | M | JA1, JA2 |
| JA4 Document reader | Operator's `documentReaderModel`; text-only models get `view_page`; broker turns images into text, cached per session by sha256 | S–M | JA1, read-anything on main |

## Later, tracked

Org-level default roles; Squrell App picker for roles and role labels on the receipt view;
advisor on the first plan and an `ask_advisor` tool for "hard step"; judge with read-only tools;
helper for the status sentence (lane 3 second cut) and triage (lane 11); fallback for role models;
self-hosted document broker (`brokers/vam-docs`, VLM or Tesseract backends) and OCR for vision models;
an App switch to turn roles off; judge on by default after a benchmark row.

## 9. Questions

1. **Which model judges?** Recommended: the advisor when the agent names one, else the main model
   in a fresh context. The fresh context is what catches mistakes; a strong model helps.
2. **Judge on by default?** Recommended: off until one benchmark row shows it pays (a paid run,
   needs Roshan); turned on per run by `inputs.harness` or App switches meanwhile.
3. **Advisor triggers in the first cut?** Recommended: loop warning, one invalid call before the
   repair budget ends, failed judge. First plan and "hard step" later.
4. **Org defaults for roles?** Recommended: later; per agent only now.
5. **By name (Roshan):** approve the two new wire lane values, the RA-R26 change and the
   `documentReaderModel` field. Recommended: yes to all three.

## 10. Please confirm

Confirm this design and its four phases, JA1 to JA4, so `/spec judge-advisor JA1` can start.
