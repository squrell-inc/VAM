# Workstream: Read earlier threads

```yaml
status: active
slug: read-threads
current_phase: ET1 verified, not released; ET2 next (spec approved, needs a breakdown)
branch: feat/read-threads
design_docs:
  - design/read-threads.md                          # approved 2026-12-24
specs:
  - spec/features/read-threads/1-honest-instructions.md  # ET1, approved 2026-12-24 (ET-R1 to ET-R6)
  - spec/features/read-threads/2-read-earlier-threads.md  # ET2, approved 2026-12-24 (ET-R7 to ET-R23)
```

## Goal

An agent asked to continue an earlier thread either reads it (ET2) or says at once that it can't and asks for
a short recap (ET1). Done means both phases are released to `main` with their scenarios active and green.

## Out of scope

- A search index, a separate summary step, scheduled runs that read other threads (design section 9).
- In ET1: the `read_threads` tool, what `memory` can reach, vamd's own answer, a workspace `.vam/SYSTEM.md` with
  no guidance slot, and proof that a real model obeys the text (the spec has the full list).

## Locked decisions

1. Every agent gets the tool in ET2; it is not a permission in some agents (design 9.1).
2. Reading only, no summary step (design 9.2). A thread opens at its newest page (design 9.3).
3. Run recall never reaches another thread (RC-R6). ET1 only tells the model so.
4. Same tool list, same bytes in the static system message (HB-R15). The new text is fixed and lives there.
5. The guest's protected paths do not change. The texts in ET-R1 and ET-R5 are exact; a wave never rewords them.

## Phases

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| ET1 | The agent says at once that it can't read other threads | S | none | merged into the lane (PR 502, f162eb5) |
| ET2 | Every agent has `read_threads`: list, search and open | M | ET1 | spec approved, not planned yet |

### Phase ET1: Honest instructions

**Spec:** `spec/features/read-threads/1-honest-instructions.md`.
**Exit:** both scenarios `active` and green; the named unit tests green; ET-R1 to ET-R6 `Status: met`.
Decide: NOW. Proof 2 (a confirmed defect), cost 1 (one PR, no new surface).

#### Code map (lane at `ac3cb76`)

- `crates/vam-runtime/src/instruction.rs`
  - `environment_guidance_with:231`: every tool list passes here, into the first system message. Add the ET-R1
    text here, last. Not in `environment_guidance_base:262`, which returns early for web-only and empty lists.
  - `environment_section:335`: drop "or `.vam/threads/` (host timeline metadata)", keep the skills half.
  - `DURABLE_VS_EPHEMERAL:529`: drop the last paragraph ("Conversation history for a thread ...").
- `crates/vam-runtime/src/memory.rs`
  - `recall_answer:478`: the only place to add the note. `unwrap_or_default` (496) hides an unreadable answer.
  - `wants_host_with:462`: lever on and no VM hit always asks vamd. So an empty answer from `memory::run` means
    the lever is off, and `run` and `query_results` stay as they are.
  - Callers `agent.rs:1568` and `:3706` both go through `recall_answer`. No change in `agent.rs`.
- `crates/vam-runtime/src/primitives.rs`: `is_protected_write_path:139`, test `:1163`. ET-R4, no change.

#### Scenario delta

Both new, `needs: process`, mock model, `pending` first. Today's format can express both; no runner change.

| Scenario | Requirements | Given | `expectFail` |
|---|---|---|---|
| `a-new-thread-is-told-it-cannot-read-other-threads` | ET-R1, ET-R3 | `org-admin`, `agent-with-builtins` | `then.0`, product |
| `an-empty-memory-search-says-it-covers-this-conversation-only` | ET-R5 | `org-admin`, `agent-with-builtins-and-memory` | `then.0`, product |

- **New thread, same Space:** a `chat` with no `thread:` key is `thread: new` in the same Space. Write
  `thread: new` so it reads clearly (neighbour: `each-thread-starts-with-its-own-todo-list`).
- **First system message holds one text and lacks another:** one rule, `systemAt: { index: 0, contains: "<the
  ET-R1 text on one line>", lacks: ".vam/threads" }`, above a fallback rule for the same step. The matcher is
  described in `crates/vam-inference/src/mock_script.rs:41`.
- **First scenario:** the fallback replies "Looking for the old thread on disk." `then.0` expects the assistant
  text "ask for a recap". Red today because the first message lacks the ET-R1 text and names `.vam/threads`. The
  agent must have a file tool, or the old text is not there to remove.
- **Second scenario:** thread one writes and reads a note with a rare word. Then, as a control, a
  `thread: continue` chat queries `memory` for the word and `when` expects a tool result with `"call":` (without
  it, a broken recall would pass too). Thread two (`thread: new`) sends the same query. `when` expects
  `"results":[]`; `then.0` expects `{"results":[],"note":"Covers this conversation only, not other threads."}`,
  the only red step today. JSON keys keep the order they are written in (`results` first).
- **Wrong red:** a failure at any `when` step, or a mock error (`not offered`, `no rule matched`).

#### Items

| Item | Scope | Requirements | Tests |
|---|---|---|---|
| ET-1.1 | The two scenarios, `pending`, each proved red at `then.0` | ET-R1, R3, R5 | `scripts/e2e/run.sh --scenarios <both>` |
| ET-1.2 | New text for every tool list; two wrong texts removed | ET-R1, R2, R3 | new `every_tool_list_gets_the_other_threads_line` (file, shell only, todo only, web only, playbook only, none, with `post_message` and `choose_route`: once in `fixed`, never in `per_run`); new `the_guidance_names_no_thread_folder` (also checks the skills line stays); `prompt_is_unchanged_without_choose_route` (line 1137) becomes "base plus this text" and still finds no `choose_route` |
| ET-1.3 | The note in `recall_answer`, only when vamd's list was read and empty and the VM had no hit; an unreadable answer keeps today's bytes | ET-R5, R6 | new `only_an_empty_search_gets_the_note` (empty: exact bytes, unfenced; VM hit, vamd hit, `open`, refusal, failure, bad JSON, no `results` list, lever off: no note) |
| ET-1.4 | No code: run the existing write-refusal test | ET-R4 | `test_path_jail_rejects_thread_writes` |
| ET-1.5 | Docs: note in `runtime/tools.md` (Run recall, line 408), line in `runtime/agent.md` (Instructions, line 37), scenario ids in their `proves:`; scenarios `active`; spec `Status: met` | all | `cargo run -p vam-e2e -- check` |

- Already checked, nothing else to edit. The removed text is asserted by no test, scenario, docs page or bench
  fixture. Three docs pages still name `.vam/threads/.../timeline.jsonl` as the host's store; the model never
  sees them, so leave them.
- `"results":[]` is asserted at `memory.rs:695` (lever-off path) and in vamd at `memory_tool.rs:3446` (vamd's own
  answer): both stay. The test at `memory.rs:1044` has a VM hit, so it gets no note and stays green.
- No test asserts the prompt's size. The text gets about 30 bytes shorter with file tools, about 180 longer
  without. The token scenarios set their own `usage`. A thread open during the upgrade loses its prompt cache once.

#### Waves (one PR, two commits, to save CI runs)

| Wave | Items | Turns green | Model | Budget | Depends on | CI | Lane | Status |
|---|---|---|---|---|---|---|---|---|
| W0 (first commit) | ET-1.1 | none (red, right reason; paste the local run in the PR) | Sonnet low | 30 min | approval | in the W1 PR | no | [x] |
| W1 (same PR) | ET-1.2 to ET-1.5 | both scenarios | Sonnet low | 60 min | W0 | `CI: scenarios=a-new-thread-is-told-it-cannot-read-other-threads,an-empty-memory-search-says-it-covers-this-conversation-only,a-cleared-result-is-found-by-query-after-compaction` | no | [x] |

One PR, because a separate scenario PR pays for a CI run that proves nothing more. The third scenario guards a
query that does find something. No `lane=yes`: no VM code changes, the process guest runs the same code, and the
release PR runs the lane anyway. At most two fix cycles; one read-only spec reviewer, Sonnet low. The text reaches
agents only with a rebuilt guest image; vamd needs no change.

#### Open questions (answered: Roshan approved the plan with the heading, 2026-12-24; 2 and 3 take their defaults)

1. Heading: a bare paragraph would read as part of the section above it. Default: **put `## Other threads`
   above the ET-R1 text**, which itself stays exact. The alternative is no heading.
2. An answer from vamd that has entries, but none usable (no call id). Default: **no note**, as today.
3. `systemAt` is missing from `e2e/README.md`. Default: **add one line in W1**; it is a docs gap, not a runner gap.

#### Phase close

**Open for the release:** GitHub Actions was locked by a billing problem, so no CI job ran on PR 502. It merged on
local runs, on Roshan's word. Not run anywhere yet: the `vam-orchestrator` tests, the bun tests and the smoke
scenarios. The release PR must be green in CI.

**Team checklist** (after the release)

- Setup: rebuild the guest image and roll out the nodes. No env var, no vamd change.
1. Chat with any agent about a topic, for example a trip plan. It answers.
2. Start a new thread in the same Space and write "Continue what we planned in my last chat". The agent says that it
   can't read other threads and asks for a short recap. It does not search files first.
3. In that new thread, ask it to save a note to a file and read it back. Files work as before.
- Report: pass, or the step number with a screenshot.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-24 | Design and ET1 spec approved (Roshan); ET1 breakdown drafted | 0/2 scenarios |
| 2026-12-24 | Breakdown approved by Roshan (decision card, with the `## Other threads` heading) | 0/2 scenarios |
| 2026-12-24 | W0 and W1 built: ET-R1 to ET-R6 met; vam-runtime tests and clippy green, control scenario green | 2/2 scenarios |
| 2026-12-24 | Spec review 6/6 met. PR 502 merged into the lane on Roshan's word with CI not run (billing lock); ET1 verified on local runs | 2/2 scenarios (local), 0 fix cycles |
