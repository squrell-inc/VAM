# Baseline benchmark, Part 1: the BFCL slice (design)

*APPROVED by Roshan, 18 Dec 2026 (18:16Z); bench feature on the microVM node chosen 18:12Z; question 3 (bfcl-eval) yes.*

*18 Dec 2026. Lane `feat/bench-baseline` (VAM repo). Read against VAM main `06309a1` (rc.9 prepared). Approved scope: [scope page](https://claude.ai/artifact/L8wUxiWnahfjrBRXA5ajd1). Costs are estimates until the probe measures them.*

## 1. What it solves

We want to see how well models pick and call tools **inside VAM**, with public test cases instead of only our own. Part 1 runs about 200 cases from BFCL (the Berkeley Function Calling Leaderboard) through VAM's real agent loop, scores them with BFCL's own checker, and writes a dated card plus a **findings note** that says what broke, where, and what to tweak next.

First paid round (Check 1): Squrell Lite (Haiku 5.5) on all ~200 cases, Squrell Beast (Opus 5.5) on 100, after a free mock run and a tiny probe. Kimi, OpenAI and GLM-5 come later.

## 2. How it works

```mermaid
flowchart TD
  O["Owner thread starts bench.yml: slices=bfcl, model, cases, cap"] --> J["GitHub job on a KVM runner"]
  J --> B["Bench bridge starts on the runner (Python, loopback): BFCL tools + BFCL checker"]
  J --> N["Bench node starts: real vamd with the test-only bench feature, guests in microVMs"]
  N -->|"bench connection https://bench-bridge.invalid/mcp is mapped to the loopback bridge"| B
  J --> L{"For each case in the pinned slice"}
  L --> C1["Runner tells the bridge: load case X (its tools, and its start state for multi-turn)"]
  C1 --> C2["Runner refreshes the bench connection, so the agent sees this case's tools"]
  C2 --> C3["Runner sends the case's question as a chat message (real VAM prompt and loop)"]
  C3 --> C4["Model calls bench tools over MCP; the bridge records every call and answers"]
  C4 --> MT{"More user turns? (multi-turn cases)"}
  MT -->|"yes"| C3
  MT -->|"no"| G["Bridge grades the case with BFCL's own checker"]
  G --> FC{"Failure class"}
  FC -->|"bridge or grader error"| BF["bench fault: not counted against the model"]
  FC -->|"node, gateway, timeout before any reply"| IF["infra fault: not counted"]
  FC -->|"anything else"| AG["agent result: pass or fail, with tool-choice facts"]
  BF --> R
  IF --> R
  AG --> R["Rows + per-case lines printed in the job log between markers"]
  L -->|"cap reached"| STOP["No new cases start; partial rows kept"]
  R --> OW["Owner thread reads the log, writes the card and the findings note"]
```

**One case, step by step:**

```mermaid
sequenceDiagram
  participant R as Runner (vam-e2e)
  participant Br as Bench bridge (runner)
  participant V as vamd (bench build)
  participant A as Agent in microVM
  participant M as Model (Vercel gateway)
  R->>Br: POST /control/case {id}
  Br-->>R: ok (tool count, turns)
  R->>V: POST /v1/mcp/connections/bench/refresh {approveDrift: true}
  V->>Br: MCP tools/list
  R->>V: chat (the case's question)
  V->>A: run
  A->>M: prompt with VAM tools + bench tools
  M-->>A: tool call bench__get_weather(...)
  A->>V: call connector tool
  V->>Br: MCP tools/call
  Br-->>V: result (BFCL's own class for multi-turn, a plain ok for single-turn)
  A-->>V: run ends with a reply
  R->>Br: POST /control/grade
  Br-->>R: pass/fail, BFCL error type, calls made
```

**Why the node is not on the process lane.** The scope planned the bridge on the process lane. Reading main showed the process lane can't do this: it runs guests as plain host processes with no isolation, so it is locked to the mock model and refuses every real model (`process_mode.rs:51`, `:499`). The bench therefore runs on the normal microVM node, which already serves real models in `bench.yml`. That node only reaches https MCP servers at pinned public addresses (`mcp_client.rs:304`), so it needs **one new test-only mapping** for the bridge. That is a new seam, so it is your choice (question 1).

**Terms**

| Term | Meaning |
|---|---|
| BFCL | Berkeley Function Calling Leaderboard, v4 data, Apache 2.0, from the `bfcl-eval` package (pinned `2026.3.23`) |
| Slice | A fixed list of BFCL case ids, chosen once with a fixed seed and saved in the repo |
| Bench bridge | A small MCP server on the runner that serves one case's tools, records calls and grades with BFCL's checker |
| Bench feature | A build option of vamd, off in every release build, that maps one fake URL to the bridge |
| Detour | The agent used a VAM built-in tool (for example `run` or `write_file`) where a bench tool was expected |
| Findings note | The short, dated note after each round: top failure patterns, one real example each, where they live, ranked tweaks |

## 3. Issues found while designing

| # | Issue on main | How this design resolves it |
|---|---|---|
| 1 | The process lane only serves the mock model, so it can't host a real-model bench | Run on the microVM node (real isolation) with a test-only `bench` build feature that maps `https://bench-bridge.invalid/mcp` to the loopback bridge. Release builds don't contain it; the build check fails if they do |
| 2 | `bench.yml` uploads results as artifacts, which threads can't download | Print rows and per-case lines in the job log between markers, as the HH10 fixes already do for rows |
| 3 | The HH10 `bench.yml` fixes are still on branch `claude/project-thread-tdmb8a`, not main | First wave of the first phase brings them into the lane |
| 4 | BFCL's package pulls heavy extras (torch via sentence-transformers, vLLM) | Install `bfcl-eval` with no dependencies plus a short pinned list the checker needs, hashed |
| 5 | BFCL function names have dots (`math.factorial`); VAM tool names don't | The bridge renames dots to underscores and maps back before grading, as BFCL's own OpenAI handler does |
| 6 | Some multi-turn cases add a missing tool mid-conversation; VAM holds tool changes until approved | Between turns the runner calls the existing refresh route with `approveDrift: true` (already used by the forty-tools task). No new route |
| 7 | BFCL's memory category needs warm-up conversations and an embedding model download | Left out of the first cut (question 2) |

```mermaid
flowchart LR
  P["Process lane: no isolation, mock model only"] -.->|"can't serve real models"| X["Not used"]
  VM["microVM node: isolated, real models"] --> F["+ test-only bench feature: one fake URL to loopback"]
  F --> BR["Bench bridge on runner"]
  REL["Release vamd"] -->|"no bench feature compiled in; build check enforces it"| SAFE["Normal nodes unchanged"]
```

## 4. The slice (about 200 cases)

Picked once with a fixed seed, ids saved in `e2e/public/bfcl-slice.yaml`. Beast's 100 cases are the first cases of each category in that fixed order (about half of each), so both models share 100 identical cases.

| BFCL category | What it tests | Lite | Beast |
|---|---|---|---|
| simple_python | one function, one call | 25 | 12 |
| multiple | pick 1 of 2-4 functions | 20 | 10 |
| parallel | several calls of one function | 15 | 8 |
| parallel_multiple | several calls, several functions | 15 | 8 |
| live_simple / live_multiple | real user-written requests | 15 / 20 | 8 / 10 |
| live_parallel / live_parallel_multiple | real requests, several calls | 5 / 5 | 2 / 3 |
| irrelevance / live_irrelevance | no tool fits: must not call one | 15 / 15 | 8 / 7 |
| live_relevance | some tool fits: must call one | 5 | 2 |
| multi_turn_base | 2-5 user turns on a stateful app (files, trading, travel) | 20 | 10 |
| multi_turn_miss_func / miss_param | a tool or a detail is missing at first | 10 / 10 | 5 / 5 |
| multi_turn_long_context | big tool outputs | 5 | 2 |
| **Total** | | **200** | **100** |

**Left out:** Java and JavaScript (language-typed arguments mean nothing in VAM), web search (needs a live search key), format sensitivity (VAM owns its prompt), memory (question 2).

**What the agent sees:** the bench connection's tools plus VAM's own tools, VAM's real system prompt, the base harness profile, and the case's question as a plain chat message. Nothing is added to the prompt. That is the point: we measure VAM as people use it.

## 5. Data: result fields

Each case is one trial. New fields on the trial and on the per-case line (existing row fields stay):

| Field | Type | Meaning |
|---|---|---|
| `slice` | string | `bfcl` |
| `case` | string | BFCL case id, e.g. `multiple_17` |
| `category` | string | BFCL category |
| `bfclError` | string or null | BFCL checker's error type, e.g. `simple_function_checker:wrong_func_name`, `value_error` |
| `expected` | list | the possible answer, short form (max 500 chars) |
| `calls` | list | bench calls made, in order (name + args, max 2,000 chars) |
| `firstCallRight` | bool | the first bench call was a right function |
| `wrongTool` / `noCall` / `extraCalls` / `irrelevantCall` | bool / bool / int / bool | tool-choice facts |
| `detours` | list of tool names | VAM built-ins called instead of or before a bench tool |
| `replyHead` | string | first 300 chars of the final reply (for findings) |
| `failureClass` | `bench` / `infra` / `agent` / null | bench and infra faults are never counted against the model |
| `tokensIn` / `tokensCached` / `tokensOut` / `usd` | numbers | from the run's receipt, as today |

**Rows** group cases by (slice, category, model): pass rate over agent-class cases, counts of each tool-choice fact, bench and infra fault counts, tokens and USD per case. A total row per model sits on top.

**Card** (written by the owner thread, committed to the lane, never edited): `bench/baselines/2026-12-DD-rc9-check1.md` + `.json` (rows) + `-cases.jsonl` (per-case lines). Part 3 widens the card; Part 1 only adds what BFCL needs.

**Findings note**: `bench/findings/2026-12-DD-check1.md`, also never edited. Format in section 9.

## 6. Interfaces

**No new VAM API route, no proto field, no new built-in tool.** The routes used already exist: `/v1/mcp/connections` (connect), `/v1/mcp/connections/{id}/refresh` (tool drift), chat and run routes.

**New test-only build feature (your choice, question 1)**

| Item | Detail |
|---|---|
| Cargo feature | `vam-orchestrator/bench-bridge`, built only by `scripts/e2e/run.sh --firecracker --bench-bridge` into `target/e2e-bin-bench/` |
| Setting | `VAMD_BENCH_MCP_URL=http://127.0.0.1:PORT/mcp` (loopback only, refused otherwise) |
| What it maps | Exactly one URL, `https://bench-bridge.invalid/mcp` (`.invalid` can never resolve on a real network) |
| Refusals | A vamd built without the feature refuses to start with the setting. With the feature, a non-loopback value refuses to start. Every other MCP URL keeps the https + pinned rules |
| Build check | `check-vamd-build.sh` fails if a release vamd contains the `VAMD_BENCH_MCP_URL` marker |

**Bench bridge (runner only, loopback)**

| Endpoint | Request | Response | Errors |
|---|---|---|---|
| `POST /mcp` | MCP over HTTP: `initialize`, `tools/list`, `tools/call` | the loaded case's tools; call results | MCP error if no case is loaded |
| `POST /control/case` | `{id}` | `{tools, turns}` | 404 unknown id |
| `POST /control/grade` | `{reply}` | `{pass, bfclError, calls, expected, firstCallRight, ...}` | 409 no case loaded; 500 = bench fault |
| `GET /control/health` | | `{ok, bfclVersion}` | |

The control endpoints need a bearer the runner makes per job, like the existing mock servers. Tool calls: single-turn cases answer a plain "ok" JSON (BFCL grades the call, not the result); multi-turn cases run BFCL's own Python classes and return their real output.

**bench.yml inputs (added)**

| Input | Default | Meaning |
|---|---|---|
| `slices` | `` (none: today's behaviour) | `bfcl` in Part 1; Part 2 adds `tau2`, Part 3 `vam` |
| `cases` | `all` | `all` or a number: the first N of the stratified order (Beast: `100`) |

## 7. Permissions and safety

- **Spend**: paid runs only within the cap Roshan set (15 USD for Check 1 + Baseline 1). Per-job `max_usd_per_job`: probe 0.10, Lite 1.00, Beast 5.00. The runner starts no new case past the cap (existing behaviour, exit code 3).
- **Key**: unchanged. The gateway key lives only in the throwaway node vault; the key grep still runs on all output, including the new log lines.
- **Isolation**: the agent runs in a microVM as on real nodes. The bridge is loopback-only on a throwaway runner, holds only BFCL's fake data, and has no network access of its own.
- **Normal nodes**: no change. The bench feature is not compiled into release builds.
- **Receipt**: each case's run has its normal receipt; the bench connection's calls show as connector calls.

## 8. Failure paths

| What happens | Result |
|---|---|
| Bridge crashes or the checker throws | Case marked `bench`; the job restarts the bridge once; 3 bench faults in a row stop the job |
| Gateway error (402, 429, 5xx) before any model reply | Case marked `infra`; 3 in a row stop the job (catches an empty gateway balance early, as in HH10) |
| Run times out | Existing step budget; marked `agent` with `timedOut` if the model had replied, else `infra` |
| Model never calls a bench tool | `agent`, `noCall` (a pass on irrelevance cases) |
| Tool refresh fails between turns | `bench` |
| Spend cap reached | No new case starts; card says partial |
| Job hits the 5-hour limit | Rows printed so far are kept; owner reruns the rest with `cases` |

## 9. Who owns the runs: the standing owner role

One standing thread, **"Run and review the VAM baseline benchmark"**, owns every run and what we learn from it. Design, spec and build threads only build the bench.

```mermaid
stateDiagram-v2
  [*] --> Ready: phase built and merged in lane
  Ready --> Mock: free mock run
  Mock --> Probe: mock green
  Mock --> FixBench: mock red
  Probe --> Paid: probe cost within plan
  Probe --> AskRoshan: probe says the plan won't fit the cap
  Paid --> Read: job done (or stopped at cap)
  Read --> FixBench: bench faults over 5%
  Read --> Findings: faults under 5%
  FixBench --> Mock
  Findings --> HandOff: card + findings committed, page published
  HandOff --> [*]: tweaks handed to the tools/harness lane
```

**What it does each round**

1. Runs the free mock run, then the probe (3 Lite cases, cap 0.10 USD), and checks the probe against the cost plan.
2. Starts the paid jobs in order: Lite first, then Beast. Keeps a spend ledger against the cap.
3. Reads the job logs: rows, then every failing case line.
4. Puts each failure in one place: **bench** (our bridge or slice), **tool** (how VAM shows a tool), **prompt** (VAM's instructions), **harness** (loop, retries, cut-offs, detours), or **model** (the model just got it wrong).
5. Writes the findings note and the card, commits both to the lane, and publishes one findings page per round (a new page each round, not one page that keeps changing).
6. Hands the ranked tweaks to the tools and harness work through the coordinator. It never changes prompts or tools itself.

**Findings note format**

| Section | Content |
|---|---|
| Headline | pass rate per model, with bench/infra faults excluded and counted |
| Top patterns (max 5) | name, how many cases, one real example (question, expected call, what VAM did), where it lives |
| Ranked tweaks | what to change, where, how many failing cases it should fix, confidence |
| Bench fixes | faults found in our own bench, and whether they were fixed before counting |
| Spend | USD per model, ledger total vs cap |

## 10. Where to run: GitHub Actions or the Mac

You asked whether running on your Mac would be better. **Recommendation: GitHub Actions.**

| | GitHub Actions (`bench.yml`) | Your Mac (Lima VM) |
|---|---|---|
| Who runs it | The owner thread, on its own, any time | You, at the Mac |
| Key | Already a repo secret | Your own key on the Mac |
| Machine | Fresh KVM runner each job; same every time | Your setup; may drift |
| Results | Thread reads logs directly | Thread waits for you to paste or push files |
| Cost of runner | Free (VAM is a public repo) | Free |
| Limits | 5 hours per job; artifacts not readable by threads (we print to logs) | Your time and attention |
| Fits best | Every BFCL and τ² round | A later check on a real deployed node (HH8 live check) |

The Mac only wins when we must test a real node's own settings. The baseline tests the release's code with default settings, so Actions fits and needs nothing from you.

## 11. Cost plan for Check 1 (estimates)

| Step | Cap | Expected |
|---|---|---|
| Mock run | 0 | 0 |
| Probe: 3 Lite cases | 0.10 | ~0.01 |
| Lite, 200 cases | 1.00 | ~0.40 |
| Beast, 100 cases | 5.00 | ~3.50 with caching (~7.50 without, capped at 5) |
| **Check 1 total** | **6.10** | **~4 USD**, leaving ~9 USD of the 15 USD cap for the rest of Baseline 1 |

If the probe shows a case costs more than twice the estimate, the owner thread stops and asks you before the paid jobs.

## 12. What it changes in existing designs

| Item | Effect |
|---|---|
| Scope: "bridge on the process lane" | **Deviates**: process lane is mock-only (locked). Runs on the microVM node with a new test-only bench feature. **Your choice** (question 1) |
| Scope: BFCL slice includes memory | **Deviates**: memory left for later (question 2) |
| `bench.yml` | Extends: `slices`, `cases` inputs; Python + bridge step; per-case log lines (`slices` moves from Part 3 to Part 1) |
| `vam-e2e --bench` rows | Extends: new fields above |
| Connector refresh route with `approveDrift` | Builds on (no change) |
| HH10 `bench.yml` fixes | Builds on (merged into the lane first) |
| Release vamd, normal MCP rules, prompts, tools, profiles | No change |

## 13. Phases

1. **BB1 Bench seam** (S): `bench-bridge` build feature, `VAMD_BENCH_MCP_URL`, refusals, build check; brings in the HH10 `bench.yml` fixes. Depends on: lane cut from main.
2. **BB2 BFCL bridge and runner** (M): pinned slice file, Python bridge with BFCL checker, `vam-e2e` public-slice driver (cases, multi-turn follow-ups, refresh between turns), failure classes, new fields, log lines; free mock run green in CI. Depends on: BB1.
3. **BB3 Run inputs and card** (S): `bench.yml` `slices` and `cases`, Python install step (pinned, hashed), card and cases files, findings note template. Ends with the owner thread's Check 1 (probe, Lite, Beast). Depends on: BB2.

## 14. Outcomes

**Will be true after Part 1 and Check 1**

- One dispatch of `bench.yml` with `slices=bfcl` runs the slice on any gateway model and prints rows and per-case lines a thread can read.
- A first dated card for Squrell Lite (200 cases) and Squrell Beast (100 cases), on rc.9 code, before any tool fix.
- A findings note that names the top failure patterns, where each lives, and ranked tweaks.
- Bench and infra faults are counted apart and never blamed on the model.
- Normal nodes and release builds are unchanged.

**Not yet:** τ² (Part 2), the VAM-only slice and full card (Part 3), Kimi, OpenAI and GLM-5 rows, BFCL memory.

## 15. Questions

1. **By name: add the test-only `bench-bridge` build feature for the microVM bench node?** Recommended: yes. The process lane can't serve real models, release builds won't contain it, and it maps one `.invalid` URL to loopback only. The other route (letting the process lane serve real models) would undo a safety rule and isn't recommended.
2. **Leave BFCL's memory category out of the first cut?** Recommended: yes. It needs warm-up conversations (about 10x the cost per case) and an embedding download; we add it later if Check 1 looks sane.
3. **By name: use `bfcl-eval` 2026.3.23 (Apache 2.0) in the bench job only, installed with no extras and hashed?** Recommended: yes. This was marked your choice in the scope.
4. **Run in GitHub Actions, not on the Mac?** Recommended: yes (section 10).
5. **Start the owner thread now, so it can prepare the findings template and run the mock as soon as BB2 lands?** Recommended: yes.
6. **Check 1 caps: probe 0.10, Lite 1.00, Beast 5.00 USD (inside your 15 USD)?** Recommended: yes.

## 16. Please confirm

Please confirm this design for Part 1, and answer questions 1 and 3 by name.
