---
feature: memory
code: MEI
lane: memory
phase: M8
title: Episodic ingest
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_on: 2026-12-08 (VAM #336, 574eec9); MEI-R20 unproven until Roshan approves the paid runs
approved_by: coordinator for Roshan (standing rules, 2026-12-07 22:41Z); no paid benchmark runs until Roshan says so
depends_on: [M4, M5, M6, M7]
design: design/memory-broker.md (Decisions Q1; §3.1 Ingest API, Normalizer, Index; §3.2 lobe `episode`; §3.5; §4 "Text is kept apart from the log", Erase; §6 M8 row, item 3; §7 Q1, Q7) and design/memory-personal.md (sections 5 to 8); memory-broker.md wins where they differ
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 6, personal memory is person x agent; an episode is keyed by the host-stamped CallerContext only (tenant, user, agent), never by arguments.
  - Agent-runtime 17, memory is the first-party broker vam.memory; M8 adds one host-only export and no hook.
  - Agent-runtime 22, the broker stays its own process; vamd reaches it only over HSP Invoke.
  - Agent-runtime 23, the thread's conversation stays in its workspace log; the broker keeps its own copy of the person's words only as erasable episode rows, outside the event log.
  - Agent-runtime 24, memory holds only what a person said; an episode is the person's own message, never tool, web or model text.
  - Agent-runtime 25, the broker owns search; M8 is keyword (FTS5) only, no embeddings, no model call.
  - Memory tracker 5, no new API route or proto change; `ingest` is a host-only broker export marked by the manifest label (MB-R17, MB-R26).
  - Memory-broker Q1 (Roshan 2026-12-07), episodic ingest of the person's own messages via host-only `ingest`; off in shared Apps and triggered runs; never tool or web text.
---

# M8: Episodic ingest

Notes: paths are `claude/memory-specs-789` at `6067130` (M6 built). Builds on M4, M5 and M6
(`4-memory-broker.md`, `5-personal-and-space.md`, `6-pinned-brief.md`); M7 (benchmark) runs first so
this phase has a keyword-only number before and after. "Chars" are Unicode characters, as in M4.
"Episode" is a row of lobe `episode`: one person's message, verbatim, with the time they sent it.

## Intent

When a person's run ends, vamd sends the message that person typed to start it (the run's `prompt`
input) and, since TB2, the person's delivered steers (see Spec changes) to the broker's new host-only
export `ingest`, with the stamp of the run.
The broker keeps it as an episode in the personal scope (person x agent): an `added` event with no
text, the words in `fact_texts`, an FTS5 row. The model finds episodes through the existing
`memory {kind: personal}` call; they come back beside facts, marked `category: "episode"`. Nothing
is ingested in shared Apps, triggered or delegated runs, or from any tool, web or model text. A
retry of the same run stores nothing new. The person can forget an episode by its id, as a fact.

## Out of scope

- Embeddings, hybrid search, vectors (M9); strength, tiers, decay, sweep, purge, episode rollover
  at the cap (M10); near-duplicate checks (M11); the erase hook (M12); review-run distillation of
  episodes into facts (M14).
- Space episodes (design-broker §7 Q7): Space memory stays explicit facts only.
- The model's answers, tool results, files, images, hook context and any thread log text; follow-up
  text inside one run (question answers, approval notes).
- A new route, proto field, hook, card type, app page or locked-decision change; a receipt field
  (Open question 2); any change to the `memory` tool's input or the map lines.

### Later, tracked

- Receipt `memory.ingested` count (design-broker §6 item 8), once receipt timing is settled.
- Ingest of question answers and other person text that arrives inside a run.
- Splitting a long message into several episodes instead of refusing it (MEI-R10), after M7 numbers.
- A neighbour turn (the model's reply) in recall snippets (design-broker §3.6).
- Re-sending episodes lost to a vamd crash between the run's end and `ingest` (a sweep).
- Scanning recalled episodes for injection text (M5 Open question 6).
- A map line telling the model that personal memory includes past messages.

## Requirements

**MEI-R1** WHEN `vam-memory-broker manifest` runs THE SYSTEM SHALL list a third tool `ingest`
(`SIDE_EFFECT_CLASS_MUTABLE_LOCAL`, effect `EFFECT_CLASS_IDEMPOTENT`) and label `"vam.host_only":
"recall,ingest"`, everything else as MPB-R1 (amends MB-R1); the e2e piece manifests equal it, and
ListTools lists `remember`, `recall`, `ingest` in that order.
Proves: Unit: vam-memory::manifest::{equals_the_e2e_piece_manifest, list_tools_side_effects_equal_the_manifest, ingest_is_host_only}
Status: met

**MEI-R2** WHEN the model is offered tools or calls `ingest` THE SYSTEM SHALL leave `ingest` out of
every model tool list and refuse a model call to it without dialing the broker, by MB-R17 and MB-R26
with no new code path.
Proves: ingest-is-never-offered-to-the-model; Unit: vam-orchestrator::host_tools::a_model_call_to_ingest_is_refused
Status: met

**MEI-R3** WHEN a run reaches a terminal state and `dispatch_on_complete_for_terminal`
(`api/mod.rs:5214`) has dispatched its OnComplete hooks THE SYSTEM SHALL call `ingest` once for that
run only when all hold: broker `vam.memory` is registered with an enabled approval; the run's
`runs.source` is empty (a person started it, so no trigger, `delegate:` or `report:` run); the
stamped `app_id` is empty; and the run's stored RunSpec inputs carry a `prompt` string that is not
empty after trimming. Otherwise vamd calls nothing; a stamp that fails under MS-R6 calls nothing.
Proves: the-assistant-recalls-what-the-person-said-in-an-earlier-thread, a-shared-app-run-keeps-no-episode; Unit: vam-orchestrator::memory_ingest::{a_person_run_is_ingested_once, triggered_delegated_and_report_runs_are_not_ingested, a_shared_app_run_is_not_ingested, no_prompt_means_no_ingest, no_approved_broker_means_no_ingest, a_failed_stamp_means_no_ingest}
Status: met

**MEI-R4** WHEN vamd calls `ingest` THE SYSTEM SHALL invoke it through `hsp_registry::invoke_admitted`
with arguments `{text, said_at}` only, `text` being the `prompt` input exactly as the stored RunSpec
holds it and `said_at` the run's `created_at` as RFC 3339 UTC, the CallerContext from
`stamp_caller_context`, the run id and thread id of the run, and `idempotency_key`
`ingest:<run_id>`; no tool result, model text, file, hook context or thread log record is read.
Proves: the-assistant-recalls-what-the-person-said-in-an-earlier-thread; Unit: vam-orchestrator::memory_ingest::{ingest_gets_only_the_prompt_and_its_time, the_key_is_the_run_id}
Status: met

**MEI-R5** WHEN the `ingest` call fails, is refused or passes 5 s THE SYSTEM SHALL leave the run's
state, result and receipt unchanged and log no message text; a second call of
`dispatch_on_complete_for_terminal` for the same run sends the same key (MEI-R12).
Proves: Unit: vam-orchestrator::memory_ingest::{a_broker_failure_changes_nothing_in_the_run, a_slow_broker_is_cut_at_5_s}
Status: met

**MEI-R6** WHEN vamd has called `ingest` THE SYSTEM SHALL append outbox event
`vam.v1.memory.ingested` `{broker_id, outcome}` to the run, `outcome` being `ingested` (answer
starts `Ingested f_`), `refused` (a typed `memory_` error) or `unavailable` (anything else), with no
text and no fact id; the receipt gains no field (Open question 2).
Proves: the-assistant-recalls-what-the-person-said-in-an-earlier-thread, a-message-with-a-secret-is-not-kept; Unit: vam-orchestrator::memory_ingest::{the_event_names_the_outcome_only, the_receipt_is_unchanged_by_ingest}
Status: met

**MEI-R7** WHEN the broker receives `ingest` THE SYSTEM SHALL apply its locked gate first, which no
rules file can loosen: `memory_scope_refused:` with the reason when `run_source` is not empty, when
`app_id` is not empty, or when tenant, user or agent is empty; the scope is always personal and every
id comes from CallerContext (there is no scope argument).
Proves: Unit: vam-memory::ingest::{no_ingest_with_no_person_present, no_ingest_in_a_shared_app, missing_ids_are_refused, ids_come_from_the_caller_only}
Status: met

**MEI-R8** WHEN the rules file sets `episode_memory: false` THE SYSTEM SHALL answer `ingest` with
`memory_refused: episode memory is off (rules file)` and store nothing. The key is optional and
defaults to `true` when absent, in the compiled defaults and in a file that omits it; a value that is
not a boolean stops the broker as MB-R19 (amends MB-R3, MB-R19).
Proves: Unit: vam-memory::rules::{episode_memory_defaults_to_on, an_older_file_without_the_key_still_loads, episode_memory_must_be_a_boolean}, vam-memory::ingest::episode_memory_off_refuses
Status: met

**MEI-R9** WHEN the text to ingest fails the secret check of MB-R7 (whole text, and each word as
MB-R7 splits it) THE SYSTEM SHALL answer `memory_refused: no secrets (locked rule)` and store
nothing, not a redacted copy.
Proves: a-message-with-a-secret-is-not-kept; Unit: vam-memory::ingest::secret_shaped_text_is_refused_whole
Status: met

**MEI-R10** WHEN `ingest` has a missing, non-string or empty trimmed `text`, or a `said_at` that is
missing, not RFC 3339, or later than the broker's clock plus 5 minutes THE SYSTEM SHALL answer
`memory_bad_request:`; WHEN the trimmed text is over 4000 chars THE SYSTEM SHALL answer
`memory_refused: episode over 4000 chars (locked)`. Either way nothing is stored; unknown argument
keys are ignored.
Proves: Unit: vam-memory::ingest::{bad_arguments_are_refused, text_over_4000_chars_is_refused, a_future_said_at_is_refused}
Status: met

**MEI-R11** WHEN `ingest` passes both gates THE SYSTEM SHALL in one transaction append an `added`
event (no text; fact id and text SHA-256, as MB-R28; detail lobe `episode`), write the trimmed text to
`fact_texts`, add a `facts` row (id `f_<ULID>`, scope `personal`, category `episode`, lobe `episode`,
source `said`, pinned false, run id and thread id from the request, valid-from = `said_at`, recorded
= now) and its FTS5 row, and answer `Ingested f_<ULID>`.
Proves: the-assistant-recalls-what-the-person-said-in-an-earlier-thread; Unit: vam-memory::ingest::{an_episode_is_one_event_one_text_row_one_fact, the_event_holds_no_text, valid_from_is_said_at}
Status: met

**MEI-R12** WHEN `ingest` carries an `idempotency_key` already recorded for the same scope key THE
SYSTEM SHALL answer the stored result and store nothing (MB-R13's table); the same text from another
run is a new episode (no text dedupe), and a refused call records no key.
Proves: Unit: vam-memory::ingest::{a_retry_of_the_same_run_stores_nothing, the_same_words_in_two_runs_are_two_episodes, a_refused_ingest_records_no_key}
Status: met

**MEI-R13** WHEN an `ingest` would pass 20000 live episodes in its scope key THE SYSTEM SHALL answer
`memory_full: 20000 episodes (locked until M10)` and store nothing. Episodes never count toward
`max_facts.personal` or `max_facts.pinned` (MB-R10), and MB-R16's unused retire never retires an
episode. These rules hold for every row of lobe `episode`, including rows M7's bench importer wrote
(source `import`); the importer's cap check (MBM-R4) uses this 20000 limit from M8 on.
Proves: Unit: vam-memory::ingest::{the_episode_cap_answers_memory_full, episodes_do_not_count_toward_the_fact_caps}, vam-memory::store::{episodes_never_retire_as_unused, imported_episodes_follow_the_episode_rules}, vam-memory::import::the_import_cap_is_the_episode_cap
Status: met

**MEI-R14** WHEN `remember` meets an episode THE SYSTEM SHALL: ignore episodes in MB-R9's exact-text
duplicate check (a save with an episode's words is a new fact); forget it under MB-R11 (`Forgot
f_<id> (personal)`, and MS-R13 lists it as a write); and answer `pin` or `unpin` on it with
`memory_refused: an episode cannot be pinned`, appending nothing. An episode therefore never reaches
the brief (MPB-R2).
Proves: Unit: vam-memory::remember::{a_save_with_an_episodes_words_is_a_new_fact, an_episode_can_be_forgotten_by_id, an_episode_cannot_be_pinned}, vam-memory::brief::episodes_never_reach_the_brief
Status: met

**MEI-R15** WHEN `recall {scope: personal}` searches THE SYSTEM SHALL match live episodes together with
live facts under MB-R22 (same quoting, bm25 then newest, lobe does not change the order) and give
each episode the existing entry shape with `category: "episode"`, `pinned: false` and `date` the
`said_at` date; `scope: space` never returns an episode. The answer keeps MB-R23's shape and 4 KB
limit, so vamd passes it unchanged (MS-R4).
Proves: the-assistant-recalls-what-the-person-said-in-an-earlier-thread; Unit: vam-memory::recall::{episodes_and_facts_share_one_ranked_list, an_episode_is_marked_by_its_category, space_recall_never_returns_episodes}
Status: met

**MEI-R16** WHEN an episode's text is over 300 chars in a `recall` answer THE SYSTEM SHALL return the
FTS5 `snippet` of its matched words, at most 300 chars with `…` where text was cut, instead of the
whole text; shorter episodes are returned whole.
Proves: Unit: vam-memory::recall::{a_long_episode_returns_a_snippet_of_at_most_300_chars, a_short_episode_returns_whole}
Status: met

**MEI-R17** WHEN `vam-memory-broker rebuild` replays a tenant THE SYSTEM SHALL restore episodes with
their lobe, category, source (`said` or `import`), valid-from and FTS rows equal to the live tables, and treat an episode whose
`fact_texts` row is gone as purged (MB-R5, MB-R28).
Proves: Unit: vam-memory::rebuild::{replay_restores_episodes, replay_restores_imported_episodes, an_episode_without_its_text_row_is_purged}
Status: met

**MEI-R18** WHEN the broker or vamd logs anything about `ingest` THE SYSTEM SHALL write no message
text (MB-R21 extended to episodes).
Proves: Unit: vam-memory::ingest::episode_text_is_never_logged, vam-orchestrator::memory_ingest::no_message_text_in_the_log
Status: met

**MEI-R19** (docs only, no behaviour) WHEN M8 ships THE SYSTEM SHALL describe episodes in
`docs/src/content/docs/hosted/memory.md`: what is kept (the person's own message that started a run,
verbatim, per person x agent), what never is (tool, web and model text; shared Apps; triggered and
delegated runs), the 4000-char and secret refusals, the `episode_memory` switch, that `must_not`
categories cannot apply to verbatim messages, forget by id, and that forgotten words stay in the
tenant file until purge or erase arrive (M10, M12).
Proves: Unproven (docs only; the docs build checks the page)
Status: met

**MEI-R20** WHEN M8 is verified THE SYSTEM SHALL have M7's harness rerun on the M8 build for the same
answer model, judge and data, the new row `vam-keyword` (episodes now ranked with the 300-char
snippet, MEI-R15 and MEI-R16) beside the M7 baseline, written in the tracker's M8 "Benchmark delta".
Imported turns and live episodes share one storage shape, so no new importer is needed; the
person-only ingest row of M7 open question 3 is a separate import file with only the person's turns.
Paid runs need the owner's word.
Proves: Unproven (benchmark report in the tracker; not CI)
Status: pending

## Scenarios to add (pending)

All new, layer `process`, `needs: process`.

- `the-assistant-recalls-what-the-person-said-in-an-earlier-thread`: `agent-that-remembers`,
  `memory-broker`. Thread 1: the person's prompt is "My sister Mia paints watercolours"; the mock
  answers text only (no `remember`). The harness waits for run 1's `vam.v1.memory.ingested` event
  with `outcome: ingested`. Thread 2 (new thread): the mock calls `memory {kind: personal, query:
  "Mia paints"}`; the tool result holds `watercolours`, `"category":"episode"` and `f_`. Run 1's
  receipt has no `memory.ingested` field.
- `ingest-is-never-offered-to-the-model`: as `recall-is-never-offered-to-the-model`; the control
  step answers "ingest absent" only when `offersTool: remember` holds and `offersTool: ingest` does
  not; then the mock calls `ingest` (`unoffered: true`) and the tool result is an error.
- `a-shared-app-run-keeps-no-episode`: a shared App over `agent-that-remembers`; the App run's
  prompt is "Project codename Heron". The App run has no `vam.v1.memory.ingested` event. The owner,
  in a run outside the App, calls `memory {kind: personal, query: "Heron"}` and finds no fact.
- `a-message-with-a-secret-is-not-kept`: the person's prompt holds an `sk-` key of at least 20
  chars; run 1's event has `outcome: refused`; a new thread's `memory {kind: personal}` for a word of
  that prompt finds nothing.

Unit-only cases (the harness fires no trigger with a memory broker, as in M5): triggered, delegated
and report runs (MEI-R3), the retry of one run (MEI-R12), forget of an episode (MEI-R14).

Must stay green: S7 to S9 of M4, every M5 and M6 scenario, M7's benchmark replay (the importer is
unchanged).

## Build notes (no behaviour change)

- Broker: new `ingest.rs` beside `remember.rs`, dispatched from `broker.rs:53` on the one-call mutex;
  `tools.rs` gains the `ingest` spec (description "host only"); `gate.rs` gains the ingest gate;
  `rules.rs` gains optional `episode_memory`. Store: no new table and no change to the `events`
  CHECK (episodes are `added` events). `count_live` (`store.rs:648`), `retire_unused` (`:532`) and
  `find_live_by_text` (`:627`) add `lobe != 'episode'`; a new `count_live_episodes`; `search`
  (`:662`) selects `snippet(facts_fts, 0, '', '', '…', 40)` for episodes and cuts to 300 chars.
  Migration 3 adds index `facts (scope_key, lobe, retired_at)` for the episode count.
- vamd: new `memory_ingest.rs` next to `memory_tool.rs`, called at the end of
  `dispatch_on_complete_for_terminal` after `dispatch_on_complete` returns, awaited with a 5 s
  timeout, errors logged without text. It reads the prompt with `run_spec_inputs_from_store` and
  `string_from_struct_field(.., "prompt")`, falling back to the nested `fields.prompt` as
  `api/mod.rs::extract_prompt_from_inputs` does, and never `run_context::extract_prompt_from_inputs`
  (whose default text "Execute the assigned run task." must not be stored).
  Reusing the OnComplete hook itself is not possible: `OnCompleteRequest` carries no message text,
  and adding it is a proto change (Open question 1).
- Release: the manifest gains a tool and a label value, so a node that approved the M6 manifest must
  re-approve and re-register `vam.memory` (`manifest_is_subset`, `hsp_registry.rs:615`), as in M6.
  vamd and the broker ship together; an older broker answers `ingest` as an unknown tool, which is
  `unavailable` and changes nothing in the run.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | MB-R1, MPB-R1 | A | pending | spec | Manifest gains tool `ingest` and label `vam.host_only: "recall,ingest"` (MEI-R1). |
| 2026-12-07 | MB-R3, MB-R19 | A | pending | spec | Optional rules key `episode_memory` (default `true`); a file without it still loads, so "misses a key" excludes it (MEI-R8). |
| 2026-12-07 | MB-R4 | A | pending | spec | Valid-from equals recorded time for facts; for episodes it is the host's `said_at` (MEI-R11). |
| 2026-12-07 | MB-R9, MB-R10, MB-R11, MB-R16 | A | pending | spec | Episodes are left out of exact-text dedupe, fact caps and the unused retire; pin and unpin refuse an episode (MEI-R13, MEI-R14). |
| 2026-12-07 | MB-R22, MB-R23 | A | pending | spec | Personal recall returns episodes in the same ranked list, `category: "episode"`, long ones as a 300-char snippet (MEI-R15, MEI-R16). |
| 2026-12-07 | design memory-personal.md §2, §6 | A (FYI) | Roshan 2026-12-07 (broker Q1) | spec | "Not automatic extraction" and "memory learns only from `remember`" are amended by broker Q1: the person's own messages are kept as episodes. No route, proto or locked-decision change. |
| 2026-12-08 | MEI-R6 (scenario `the-assistant-recalls-what-the-person-said-in-an-earlier-thread`) | A | orchestrator (fast-track) | M8 W0 | The scenario leaves out the check that run 1's receipt has no `memory.ingested` field: the harness has no way to assert a missing receipt field. The point is proven by the unit test `memory_ingest::the_receipt_is_unchanged_by_ingest`. |
| 2026-12-29 | MEI-R10 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | `ingest` refuses a message for an agent's list that was sent up to the time that list was deleted (ME-R516, `spec/features/memory/13-memory-routes.md`). |

## Open questions (each with a recommended answer)

1. **OnComplete hook or a host-only Invoke?** `OnCompleteRequest` carries no message text; giving it
   one is a proto change (design-broker §6 item 9, "not recommended"). Recommended: vamd invokes the
   host-only `ingest` export right after the OnComplete dispatch, in the same function (tracker lock
   5 already names `ingest`). No route, proto or hook change.
2. **Receipt.** Ingest runs after the run's state is published and several receipt paths race it.
   Recommended: no receipt field in M8, only the outbox event of MEI-R6 (no text); add a
   `memory.ingested` count later, once it can be read reliably.
3. **Long messages.** Recommended: refuse whole over 4000 chars (MEI-R10), measured in M7/M9; split
   into several episodes later if LongMemEval loses answers there. Rejected for now: truncating
   (keeps part of a message the person may have pasted for one task only).
4. **Org switch.** Recommended: optional `episode_memory` key, default on (Q1 says yes), so an org
   can turn ingest off without touching other rules; an older rules file still loads.
5. **`must_not` categories.** With no model in the broker, a verbatim message about health or money
   cannot be filtered by category. Recommended: accept, say so in the docs, rely on the org switch;
   the review run (M14) never distils `must_not` categories into facts.
6. **Agent whose policy denies `memory`.** Recommended: ingest anyway when MEI-R3 holds; the key is
   person x agent, the policy can change, and the review run may read episodes later. Alternative:
   ingest only when the run was offered the `memory` tool (one more check, less stored).
7. **Ranking.** Recommended: one bm25 list for facts and episodes (MB-R22 unchanged); facts-first
   ordering would let common words in up to 200 facts hide every episode. Measure in M7 and revisit
   with hybrid fusion in M9.
8. **Episode cap.** Recommended: 20000 live per person x agent (design-broker §6 item 4), refusing at
   the cap until M10's purge rolls old episodes out; at one message a run this is years of use.
9. **Crash between the run's end and `ingest`.** Recommended: accept the lost episode in M8 (the
   thread log still holds the message); a re-send sweep is on the Later list.

No requirement needs a new route, proto change or locked-decision change.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | Intent ("the run's prompt and nothing else") | B | Roshan, locked decision N4 (2026-12-09); `spec/features/task-board/2-steer-ingest.md` | TB2 W2 | The intent now reads "the run's prompt and the person's delivered steers". A steer is ingested when the guest has applied it, under the MEI-R3 gates and the steer's owner being the stamped person, with key `ingest:<run_id>:steer:<seq>` (TB-R17 to TB-R22). MEI-R3 to MEI-R6 and MEI-R12 are unchanged for the prompt. |
| 2026-12-10 | MEI-R6 | A | TB-R21 | TB2 W2 | `vam.v1.memory.ingested` gains `source` (`prompt` or `steer`); additive. |
| 2026-12-27 | MEI-R1, MEI-R14, MEI-R18 | B | Roshan (ME1 spec) | ME1 | The label is `recall,ingest,erase`; forgetting removes the words; a run that asked to forget keeps no message (ME-R107 to ME-R110, ME-R115, ME-R117, `spec/features/memory/10-repairs.md`). |
| 2026-12-29 | MEI-R1 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | The manifest gains `suggest`; the label is `recall,ingest,erase,suggest` (ME-R403). |
| 2026-12-29 | MEI-R3 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | `ingest` gets only the words the person typed: no lines for tagged people, app line or attached files, also for messages sent while a run works (ME-R402). |
| 2026-12-29 | MEI-R10 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | A message with a password in plain words is refused too (ME-R405). |
| 2026-12-29 | MEI-R18 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | Logs about a search or a note hold ids, counts, times and causes only (ME-R416). |
| 2026-12-29 | MEI-R4 | B | Roshan, 2026-12-29, with the build plan | - | For a turn made of joined messages `said_at` is the time the first of them was received, not the run's `created_at` (ME-R516, `spec/features/memory/13-memory-routes.md`). |
