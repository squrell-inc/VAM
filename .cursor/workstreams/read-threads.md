# Workstream: Read earlier threads

```yaml
status: shipped
slug: read-threads
current_phase: ET1 and ET2 verified, not released; next is the lane's release with the other VAM lanes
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
| ET2 | Every agent has `read_threads`: list, search and open | M | ET1 | merged into the lane, verified on local runs |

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

### Phase ET2: Read earlier threads

**Spec:** `spec/features/read-threads/2-read-earlier-threads.md` (ET-R7 to ET-R23).
**Exit:** the five new scenarios and the moved ET1 scenario `active` and green in a local run; every unit test the
spec names is green; ET-R7 to ET-R23 `Status: met`. No CI runs before the release PR (owner, 2026-12-24).
Decide: NOW. Proof 2 (a confirmed defect), cost 2 (one new tool, two crates, no route, table or event).
**Plan approved** (Roshan, 2026-12-24, decision card). Question 1: keep the fingerprint, ET-R15 reworded in the spec. The
other questions take their defaults.

#### Code map (lane at `d4c6b69`)

vamd, `crates/vam-orchestrator/src/`:

- **Offer it.** Catalog seed `manager.rs:2449-2475`, and `outside_action_confirm.rs:643` (a run with no thread: never
  offered). New `gate_read_threads` beside `gate_triage` (`session.rs:1185`). A clash with a skill already fails in
  `merge_tool_catalog:1207`. Do not add the name to `builtin_tool_catalog:1072`.
- **Allow it.** `session_targets.rs`: add the name to `PLAYBOOK_CONTROL_TOOLS:33` (else it gets no target) and to the
  keep condition `:298-307` (`keep_outbox_tool:392` lets a naming rule win). Old format: a permit in
  `OUTBOX_OVERLAY` (`security.rs:174`, also used by `policy_legacy.rs:366`).
- **Lists.** `OWN_TOOLS` (`app_surface.rs:387`), `is_internal_adapter` (`effect_path.rs:61`, so it is not journaled).
- **Answer it.** A branch in `execute_host_tool_inner` next to memory's run recall (`host_tools.rs:966-1000`).
  `scan_and_flag:2692` becomes `pub(crate)`; the `remember` gate reads the flag through `run_untrusted_seen:3021`.
- **Reuse** from `memory_tool.rs` (make `pub(crate)`): `run_thread_location`, `whole_number`, `floor_boundary`,
  `ceil_boundary`, `run_snippet`, `RUN_PAGE_BYTES`, the `spawn_blocking` plus timeout shape of `answer_run`, and the
  test helpers `msg_record`, `call`, `result`, `log`. Not `read_thread_records`: it hides a broken log (ET-R17).
- **Which threads.** `spaces.rs` `get_thread:456`, `list_thread_rows:906`; `grants.rs` `run_source:199`;
  `delegation.rs` `SCHEDULE_RUN_SOURCE:36`; `catalog.rs` `run_shared_app_id:2675`. `origin_kind()` is not enough: it
  says "schedule" for a webhook thread too, so check the exact source of the thread's first run.
- **Reading logs.** `vam-storage` `thread_log/read.rs`: `read_all_records:292` (gives the integrity result),
  `SegmentSource::segments` with `ThreadLogReader::read(thread, after, limit)` for newest part first. No storage
  change. `HeadThreadReader` reads the manifest again on each call: load it once per call, not once per thread.
- **Who wrote what.** `delegation/report.rs` `agent_authors:1236`, `requests::reply_author:1256`,
  `mentions::host_line_ids:162`, `inbox::steers_in_log:410`. First message: `task_start.prompt` without mention lines
  (the guest may add playbook text after it in the log).
- **Copies.** `thread_recorder.rs:1230-1375`. A rebase puts its first message in the `summary` of the `compaction`
  record, so matching must count it. A `resample` rollback names a discarded retry in `discarded_seq`: never shown.
- **Old timelines.** `legacy_records` in `api/threads.rs`.

Guest, `crates/vam-runtime/src/`:

- `skills.rs`: spec next to `note_gap_tool_spec:609`, pushed in `boot_candidate_tools:1023`.
- `agent.rs`: argument check beside memory's `:1234-1255`; the call beside `:1521-1589`; the path after an approval
  `:3670-3718`. Both must come **before** `is_host_exec_tool` (`:1645`, `:3720`), which cuts at 16 KB.
- `memory.rs`: reuse `host_answer:323` for the fence shape, `fence_nonce:344`, `AGENTS_TIMEOUT_SECS:304` (20 s).
- `instruction.rs`: `environment_guidance_with:231` picks one of the two texts with `tool_present:214`.
- `job_mode.rs:262`: drop the tool in plan-job steps, as `memory` is. The spec's file table misses this file, but its
  "Out of scope" needs it. New `read_threads.rs`, named in `lib.rs`.

#### Scenario delta

All `needs: process`, mock model, `pending` first. Every step can be written in today's format; no runner change.

| Scenario | Requirements | Given | Red for the right reason |
|---|---|---|---|
| `a-new-thread-continues-an-earlier-one` | ET-R7, R10, R13, R15, R21, R22 | `org-admin`, `agent-with-builtins` | the tool result of the list call is missing |
| `a-long-earlier-thread-opens-at-its-newest-page` | ET-R14 | same | the end marker is missing from the first open |
| `only-your-own-threads-in-this-space-are-found` | ET-R12 | `org-admin`, `org-member` (as `member`), two agents with aliases | no result with `threads_not_found:` |
| `a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read` | ET-R8, R10, R12 | `org-admin`, `agent-with-schedule-tools`, `schedule-broker` | the open in the person's new thread (the scheduled half passes today) |
| `an-agent-that-may-not-read-threads-is-not-offered-the-tool` | ET-R9 | `agent-with-builtins`, `agent-that-may-not-read-threads` | the control agent isn't offered the tool |

- **Changed:** `a-new-thread-is-told-it-cannot-read-other-threads` takes the new piece instead of
  `agent-with-builtins`. Steps and checks stay, it stays `active`, and it must be green in W0. That also proves that
  a deny rule on a name vamd doesn't know yet is accepted. If it is refused, move this change to W2.
- **New piece:** `e2e/world/agent-that-may-not-read-threads.yaml`: `agent-with-builtins` plus
  `{ target: "builtin:read_threads", decision: deny }`.
- **Never call a tool that isn't offered:** each mock rule that calls it has `offersTool: read_threads`, above a
  fallback that replies "No tool to read threads." There is no "not offered" matcher, so the order does that job.
- **Thread ids:** the mock takes `{{last:th_}}` from the list result. For an id named by the person:
  `identity-request` on `/v1/runs?pageSize=1` with `remember: { field: statuses.0.threadId, as: tha }`, then `{{tha}}`
  in the chat text (neighbour: `each-thread-starts-with-its-own-todo-list`).
- **"The page lacks X":** a check can't say "this message lacks X". Use `thread: { role: tool, contains: X, absent:
  true }` before any later step adds X. In the long-thread scenario, `offset: 0` is a second chat, `thread: continue`.
- **"No card is shown":** no approval step, and the run still reaches `succeeded`.
- **Long answer:** `fillerBytes: 20000`.
- **Wrong red:** a failure in the first thread or at the schedule, `not offered`, or `no rule matched`.

#### Items

| Item | Scope | Requirements | Tests (names as in the spec) |
|---|---|---|---|
| ET-2.1 | Five scenarios `pending`, the new piece, the ET1 scenario moved | all with a scenario | the scenario runs |
| ET-2.2 | What a thread shows: who wrote each record, tools line, copies, set-aside turns, old and broken logs, pages | ET-R14 to R17 | `a_thread_shows_only_what_people_and_agents_wrote`, `a_turn_saved_again_is_shown_once_at_its_first_place`, `an_old_timeline_and_a_broken_log_show_what_can_be_read`, `the_pages_join_to_the_whole_thread` |
| ET-2.3 | Offered or not, the naming rule, old policies, name clash, not journaled, checked again on each call | ET-R7 to R9, R11, R22, R23 | `read_threads_is_kept_by_default_and_a_naming_rule_wins`, `an_old_format_policy_permits_read_threads`, `only_a_persons_run_in_a_plain_thread_is_offered_the_tool`, `a_run_that_may_not_read_is_refused_on_each_call`, `read_threads_is_never_journaled`, `a_skill_named_read_threads_is_refused` |
| ET-2.4 | Which threads can be read; one text for every refusal | ET-R12 | `every_unreadable_thread_gets_the_same_words` |
| ET-2.5 | List, search, open; limits, arguments, scan | ET-R13, R18, R19, R21 | `the_list_is_newest_first_and_keeps_to_the_limit`, `a_search_needs_every_word_in_shown_text`, `a_call_stops_at_its_limits_and_says_more`, `wrong_fields_and_an_offset_past_the_end_are_refused`, `a_trap_in_an_old_thread_flags_the_run` |
| ET-2.6 | Guest tool: spec, check, 20 s wait, whole answer in the fence, both call paths, dropped in job steps | ET-R19 to R21 | `wrong_fields_are_refused_before_the_host_call`, `a_failed_or_late_host_call_reads_as_unavailable`, `a_full_page_stays_whole_inside_its_fence`, new `a_job_step_is_not_given_read_threads` |
| ET-2.7 | One of the two texts, by the tool list | ET-R10 | `the_other_threads_line_follows_the_tool_list`; `every_tool_list_gets_the_other_threads_line` stays green |
| ET-2.8 | The three docs pages, `e2e/docs-features.yaml`, `proves:` ids, scenarios `active`, spec `Status: met` | all | `cargo run -p vam-e2e -- check` |

#### Waves

| Wave | Items | Files | Turns green | Model | Budget | Depends on | Local checks | Status |
|---|---|---|---|---|---|---|---|---|
| W0 | ET-2.1 | `e2e/scenarios/*`, `e2e/world/*` | none (5 red); ET1 scenario stays green | Sonnet low | 45 min | none | A, D | [x] |
| W1 | ET-2.2 | vamd: new `read_threads/view.rs`, `read_threads.rs` (module only), `lib.rs`, `inbox_store.rs` (question 1), `api/threads.rs` and `memory_tool.rs` (visibility only) | none (unit tests) | Sonnet high | 90 min | W0 | A, B `read_threads` and `inbox` | [x] |
| W2 | ET-2.3 to 2.5 | vamd: `read_threads.rs` and the other vamd files in the code map | none (guest lacks the tool) | Sonnet high | 90 min | W1 | A, B all filters, ET1 scenario with D | [x] |
| W3 | ET-2.6 to 2.8 | `crates/vam-runtime/src/*`, docs, `e2e/docs-features.yaml`, statuses in `e2e/scenarios/*` and the spec | all five | Sonnet medium | 75 min | W0, W2 | A, C, D | [x] |

Why Sonnet high twice: W1 decides whose words are shown as "You", W2 is the ownership check, and a miss in either
leaks or misquotes a thread. W1 is pure code over records, so it is tested without a session (make its entry points
`pub`, or clippy calls them unused until W2). One session at a time, because the waves share one build folder; only
W1 and W2 share a file (`read_threads.rs`), and W0 and W3 share the scenario files. After W3, one read-only spec
reviewer (Sonnet medium), who reads ET-R12, R15 and R16 in the code. At most two fix cycles in all. W2 alone is safe:
a guest without the tool drops the name.

**Local checks** (no CI, no `CI:` line in the PR). First, in each shell: `export CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_TARGET_DIR=<repo>/target`.

- **A:** `cargo fmt --all --check`; `cargo run -p vam-e2e -- check`; from W1 on also `cargo clippy -p <crate> --lib -- -D
  warnings` for the crate the wave changes (the toolchain is `CLIPPY_TOOLCHAIN` in `scripts/ci/local.sh`).
- **B:** `cargo test -p vam-orchestrator --lib <filter>`, one filter at a time: `read_threads`, `inbox`,
  `session_targets`, `security::`, `session::`, `effect_path`, `memory_tool`, `app_surface`.
- **C:** `cargo test -p vam-runtime --lib`.
- **D:** `scripts/e2e/run.sh --scenarios <the five>,a-new-thread-is-told-it-cannot-read-other-threads`. W3 adds
  `an-empty-memory-search-says-it-covers-this-conversation-only`.
- **Never** `cargo test --tests` for `vam-orchestrator`, and not `scripts/ci/local.sh --fast` either: it runs that
  crate's integration tests, which fill the disk.
- **Not run until the release PR:** `vam-orchestrator` integration tests, workspace tests, clippy for all crates and
  for `process-guest`, the smoke set, the microVM lane, the bun tests. The reviewer lists these as not run.

**Conflicts to expect in the shared release** (lanes read on 2026-12-24):

| Lane | Overlap |
|---|---|
| always-allow | No code yet. Likely `session_targets.rs`, `security.rs`, `host_tools.rs` |
| live-stream | No code yet. Likely `agent.rs`, `thread_recorder.rs` (ET2 only reads what that file writes) |
| run-names (`origin` on log records) | No branch found. A record with `origin` is a copy (ET-R16), so test it once merged |
| models-screen | None, if ET2 leaves `e2e/README.md` alone |
| chat-order printing | None |
| All | Lists that grow at the end: `e2e/docs-features.yaml`, `runtime/tools.md`, `lib.rs` |

#### Open questions

1. **CHANGES AN APPROVED REQUIREMENT (ET-R15). Needs the owner.** The spec finds a message sent during a run by matching
   it with `run_inbox`. That can't work: vamd clears the text there on delivery (`inbox_store.rs:691`, `:924`), and
   nothing else marks the message. Built as written, everything a person types while the agent works is missing.
   Default: **on delivery, keep the length and sha256 of the text in `run_inbox.log_record_id`**, a column that exists
   and is never written, and match on that. No schema change. Messages sent during a run before the release stay
   hidden. The other choice: leave all such messages out in this version. Either needs a "Spec changes" row.
2. **ET-R23, a known limit.** The clash is refused only when the run is offered the built-in. In a scheduled run a
   skill's own `read_threads` would work, and the instruction line would name it. No marketplace agent has such a
   skill. Default: **build the spec as written**; refusing the name in every run would add behaviour.
3. **READING OF ET-R7, R8 and R12.** A thread started by a webhook or another trigger is stored like a scheduled one.
   Default: **only the exact source `broker:vam.schedule` counts**, so a webhook's thread neither gets the tool nor can
   be read.
4. A web address in an opened thread joins the addresses the run may fetch, as for every host tool answer. The spec
   doesn't mention it. Default: **leave it as it is for run recall**, and say so in the docs.
5. A thread that is only in the log, with no `threads` row, has no owner to check. Default: **never listed, and
   `threads_not_found:` when opened**.

#### Phase close

**Checked here, no CI:** all 3,559 `vam-orchestrator` lib tests on 039cfc71, then the filters of the touched modules on
the review fixes; 506 `vam-runtime` lib tests; clippy 1.97.0 for both crates, all targets; 241 of the 613 smoke
scenarios (the 90 that fitted in the time limit, and 151 picked for tools, memory, steers, jobs and receipts).
**Not run:** `vam-orchestrator` integration tests, clippy for the other crates and for `process-guest`, the rest of the
smoke set, the microVM lane, the bun tests. The release PR must be green in CI.

**Follow-ups, not built**

- A playbook `run_step` that gets a `threads_` refusal is recorded as done; `host_tools.rs` special-cases only `memory_`.
- The effect journal and a shared App's own-tool list go by name, so a connector tool that is itself called
  `read_threads`, in a run without the built-in, counts as VAM's own.
- A message applied by the agent but not yet acknowledged when the person stops the run is left out of the thread.
- A look-alike letter in a fake "You:" line is not quoted. It stays inside the data fence.

**Team checklist** (after the release)

- Setup: roll out vamd and rebuild the guest image. No env var. Use an agent with normal permissions.
1. Chat with an agent about a trip plan and let it write a file. While it works, send one more message.
2. Start a new thread in the same Space: "Continue the trip plan from my last chat". The agent finds it, says which
   thread it used, and goes on. No approval card appears.
3. Ask "What exactly did I write there?" Your messages are right, also the one from step 1 sent while it worked (if
   question 1 takes its default).
4. In a third thread, ask about something that fits both threads. The agent asks which one you mean.
5. Ask a colleague to open your thread by its id, with their own agent. The agent says it can't find it.
6. Block `read_threads` for the agent, start a new thread and repeat step 2. It asks for a short recap at once.
- Report: pass, or the step number with a screenshot.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-24 | Design and ET1 spec approved (Roshan); ET1 breakdown drafted | 0/2 scenarios |
| 2026-12-24 | Breakdown approved by Roshan (decision card, with the `## Other threads` heading) | 0/2 scenarios |
| 2026-12-24 | W0 and W1 built: ET-R1 to ET-R6 met; vam-runtime tests and clippy green, control scenario green | 2/2 scenarios |
| 2026-12-24 | Spec review 6/6 met. PR 502 merged into the lane on Roshan's word with CI not run (billing lock); ET1 verified on local runs | 2/2 scenarios (local), 0 fix cycles |
| 2026-12-24 | ET2 breakdown drafted (ET-2.1 to ET-2.8, four waves, no CI before the release PR); question 1 needs the owner | 0/5 scenarios |
| 2026-12-24 | ET2 breakdown approved by Roshan (decision card); ET-R15 reworded for the fingerprint | 0/5 scenarios |
| 2026-12-24 | ET2 built (W0 to W3) and reviewed: 17/17 requirements met after one fix round (a forged "You:" line, VAM's words in reports, answer kept in telemetry, one shared deadline). Merged into the lane with no CI | 5/5 scenarios, 1 fix cycle |
