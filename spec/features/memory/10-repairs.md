---
feature: memory
code: ME
lane: assistant
phase: ME1
title: Memory repairs
status: shipped
approved_by: Roshan, 2026-12-27 12:50Z, with the five points under "Beyond the design" that were the owner's choice
depends_on: [M4, M5, M6, M8, M9]
design: design/memory-every-agent.md (approved by Roshan 2026-12-27; sections 2, 3, 4, 6, 7 and row ME1 of section 8) and design/memory-broker.md (section 3.5, section 4 "Text is kept apart from the log" and "Erase", rows M11 and M12); memory-every-agent.md wins where they differ
tracker: .cursor/workstreams/memory.md (plan rows M11 and M12) and .cursor/workstreams/assistant.md (the lane)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 6, personal memory is person x agent; every scope id comes from the host stamp, never from arguments.
  - Agent-runtime 17 and 22, memory is the broker vam.memory, its own process; vamd reaches it only over HSP.
  - Agent-runtime 23 and 24, a chat lives in its workspace log and is not changed here; memory holds only what a person said.
  - Agent-runtime 25, the broker owns embeddings and search; vamd runs no memory model.
  - Memory tracker 5, no new API route or proto change; `erase` is a host-only broker export, as named there.
---

# ME1: Memory repairs

ME1 owns the ids ME-R100 to ME-R199. Code was read at `0b016cbc`, not run. In this file:

- **Fact**: a text saved with `remember`. **Message**: the person's own message kept by `ingest` (an episode).
- **Gone**: forgotten, replaced, expired (retired after 90 days unused, MB-R16) or erased with its Space.
- **Scope**: one person with one agent, or one Space. **Service**: `vam-memory-broker`.

## Intent

A correction replaces the old fact. Deleting a fact removes its words and the message it came from. A deleted Space takes
its facts with it. A fact that the person's schedules or report turns read counts as used. No screen, route or new scope.

## Out of scope

- Everything in ME2 to ME7. Re-embedding after a model change, fading, erasing the memory of a deactivated person.
- Which words of a message are the person's own: TM-R510.
- Chats and the records of runs (thread log, stored prompts, approval cards, journals). A waiting run keeps its pins (MPB-R20).
- Copies VAM does not hold: an operator's backup, a disk snapshot, blocks the file system has freed, and words that
  were already sent to the embedding provider.

## Requirements

### A correction replaces

**ME-R100** WHEN `remember` is called with `text` THE SYSTEM SHALL also accept `replaces: <id>` and `keep_both: true`,
and describe both in the tool's description and input schema. Either one without `text`, both together, or a wrong type
answers `memory_bad_request:`. (Amends MB-R12, MB-R14.)
Proves: Unit: vam-memory::remember::bad_arguments_are_refused, vam-memory::tools::the_description_names_replaces_and_keep_both
Status: met

**ME-R101** WHEN a save without `replaces` or `keep_both` is no exact duplicate and its scope holds similar facts THE
SYSTEM SHALL save nothing and answer `memory_similar:` with up to three of them, closest first, each with id and text,
and say how to go on. It runs after the secret and rules checks and before the caps, and records no key. (Amends MB-R9,
MB-R10, MEB-R8 and MEB-R15: the text is embedded before it is saved.)
Proves: a-correction-replaces-the-saved-fact, two-similar-facts-are-both-kept-when-the-agent-says-so; Unit: vam-memory::remember::{a_similar_fact_stops_the_save, a_full_list_still_names_the_similar_fact, a_similar_answer_records_no_key}
Status: met

**ME-R102** WHEN the service looks for similar facts THE SYSTEM SHALL read only live facts of the scope the save goes
to, pinned ones included, and never a message. A fact outside that scope never changes the answer.
Proves: the-similar-check-never-shows-another-members-fact; Unit: vam-memory::remember::{similar_facts_stay_in_the_scope, a_message_is_never_a_similar_fact}
Status: met

**ME-R103** WHEN the call has an embedding model and key THE SYSTEM SHALL judge by meaning (cosine 0.60 or more).
Without them, for a fact with no vector, or when the model fails, it SHALL judge by words: the two texts share at least
half of the shorter one's words, common words not counted. A failing model never stops a save.
Proves: a-similar-fact-is-found-by-meaning, a-correction-replaces-the-saved-fact; Unit: vam-memory::similar::{the_word_rule, the_meaning_rule, a_failed_embedding_falls_back_to_words}
Status: met

**ME-R104** WHEN `remember` names a live fact of the same scope in `replaces` THE SYSTEM SHALL in one transaction make
that fact gone and save the new one, whoever saved it (as forget, MB-R11), and answer `Remembered f_<new> (<scope>),
replaced f_<old> (<scope>)`. The new fact keeps the old one's pin unless the call says `pin: false`, and passes the same
checks as any save. A replace works when the list is full. A crash leaves the old fact or the new one.
Proves: a-correction-replaces-the-saved-fact; Unit: vam-memory::store::{replace_is_one_transaction, a_failure_mid_replace_keeps_the_old_fact}, vam-memory::remember::{a_replace_keeps_the_pin, a_replace_works_at_the_cap, anyone_in_the_space_may_replace_a_space_fact}
Status: met

**ME-R105** WHEN `replaces` names anything else THE SYSTEM SHALL save nothing and remove nothing. An id that is unknown,
gone or out of the caller's reach answers the one `memory_not_found:` text. A message, or a fact in the caller's other
scope, answers `memory_bad_request:` with the reason.
Proves: Unit: vam-memory::remember::{replacing_a_foreign_or_missing_id_is_not_found, replacing_a_message_or_across_scopes_is_refused}
Status: met

**ME-R106** WHEN the new text already exists as a live fact in that scope THE SYSTEM SHALL keep that fact with its id and
make only the named one gone, in one transaction with the call's key, and answer `Remembered f_<kept> (<scope>, already
saved), replaced f_<old> (<scope>)`; naming that same fact changes nothing. WHEN the same call comes again with its key
THE SYSTEM SHALL answer what it answered first (MB-R13), also when the named fact is gone by then.
Proves: Unit: vam-memory::remember::{a_replace_with_an_existing_text_keeps_one_fact, a_retried_replace_answers_the_same}
Status: met

### Deleting deletes

**ME-R107** WHEN a fact or message is gone THE SYSTEM SHALL remove its words before it answers. After that no file in the
service's state folder holds them: not the text and fact rows, the word index, the vectors, the journal, temporary
files, or free and unused space in the database. The event keeps its ids (fact, run, person, agent, Space), cause and
dates; the hash of the text and the category are cleared. (Amends MB-R4, MB-R20 and MB-R28: clearing these is the one change an event allows.) The service retires expired facts of all scopes at start and
once a day, not only when a scope is used.
Proves: forgetting-a-fact-removes-the-message-it-came-from; Unit: vam-memory::store::{no_file_holds_the_words_after_a_forget, no_file_holds_the_words_after_a_replace, no_file_holds_the_words_of_an_expired_fact, an_idle_scope_is_retired_daily, the_word_index_holds_no_word_of_a_gone_fact, a_gone_fact_leaves_ids_and_dates_only, events_change_in_no_other_way}
Status: met

**ME-R108** WHEN the words cannot all be removed (a full disk, a crash) THE SYSTEM SHALL answer `memory_unavailable:`,
keep the fact out of every answer, and finish at the next call for that tenant or the next start. The unfinished removal
is on record: a new call that forgets or replaces that id finishes it and answers `Forgot` or `Remembered` once the words
are off the disk, not `memory_not_found:`. vamd drops the saved machines (ME-R113) on the unfinished answer too.
Proves: Unit: vam-memory::store::{an_unfinished_removal_is_finished_at_the_next_call, an_unfinished_removal_is_finished_at_start, a_second_forget_finishes_the_first}, vam-orchestrator::suspend::an_unfinished_forget_drops_the_persons_snapshots
Status: met

**ME-R109** WHEN a person forgets or replaces a fact THE SYSTEM SHALL in the same transaction also remove the messages
that this person sent in the run that saved it (the run id on both is the link), and refuse any that arrive later,
by the stored mark of ME-R110. Other facts from that run stay. A fact with no run id, or a Space fact somebody else saved, removes no message. Forgetting a
message removes only that message. (Amends MB-R11, MEI-R14.)
Proves: forgetting-a-fact-removes-the-message-it-came-from; Unit: vam-memory::store::{forget_removes_the_runs_messages, the_other_facts_of_the_run_stay, a_message_that_arrives_after_the_forget_is_refused, another_persons_message_stays, forgetting_a_message_keeps_its_facts}
Status: met

**ME-R110** WHEN the service receives `remember {forget}` with a person present, whatever it answers, THE SYSTEM SHALL
keep none of that run's messages: those already kept go, and later ones answer `memory_refused:`, unsent to the embedding model.
The mark (run id, person, date) is stored in the same transaction, so a restart changes nothing. (Amends MEI-R11.)
Proves: a-message-that-asks-to-forget-is-not-kept; Unit: vam-memory::ingest::{a_run_that_forgot_keeps_no_message, the_mark_survives_a_restart, a_refused_message_is_not_embedded, a_forget_that_finds_nothing_still_counts}
Status: met

**ME-R111** WHEN `vam-memory-broker rebuild` runs THE SYSTEM SHALL give the same live facts and messages as before, bring
nothing back that is gone, and keep the marks of ME-R109 and ME-R110 (extends MB-R5, MEI-R17).
Proves: Unit: vam-memory::rebuild::{replay_equals_the_live_tables, a_rebuild_brings_nothing_back, a_rebuild_keeps_the_marks}
Status: met

**ME-R112** WHEN the service starts and a tenant's file is from an earlier version THE SYSTEM SHALL once apply ME-R107 to
everything in it that is already gone, and ME-R109 to personal facts whose cause is `forgotten`. The service listens at
once; a tenant's calls answer `memory_unavailable:` while its file is worked on. A crash or a failure is finished as in
ME-R108 and never stops another tenant. The log gives counts only. A file restored from a backup is treated the same way.
Proves: Unit: vam-memory::cleanup::{an_earlier_file_is_cleaned_once, a_crash_midway_is_finished_at_the_next_start, one_broken_file_does_not_stop_the_others, live_facts_are_unchanged}
Status: met

**ME-R113** WHEN `remember` answers that a fact was replaced THE SYSTEM SHALL drop the saved machines of that person's
waiting runs as after a forget (SU-R11), and list `{id: <old>, action: "replaced", scope}` in the receipt's `writes` beside
the new fact's `saved`. An answer that starts `memory_similar:` lists nothing, whatever the facts in it say. (Amends MS-R13.)
Proves: a-correction-replaces-the-saved-fact; Unit: vam-orchestrator::memory_tool::{a_replace_lists_both_ids, a_similar_answer_is_never_a_write}, vam-orchestrator::suspend::a_replace_drops_the_persons_snapshots
Status: met

### A deleted Space, use and logs

**ME-R114** WHEN vamd deletes a Space, or empties it and keeps only its apps, THE SYSTEM SHALL write `space_id` and
`created_at` to the new table `memory_erasures` in the transaction that removes the Space's rows. It then calls `erase`
at once, and again every minute and at start until the service answers `Erased`; only then the row leaves. The delete
itself never waits for this or fails because of it. With no approved memory service the row waits and nothing is dialed.
Proves: a-deleted-workspaces-facts-are-erased-when-memory-is-back; Unit: vam-orchestrator::memory_erase::{the_row_is_written_with_the_delete, a_rolled_back_delete_writes_no_row, a_failed_call_is_tried_again, a_row_survives_a_restart, an_unknown_tool_keeps_the_row, no_service_means_no_call}
Status: met

**ME-R115** WHEN the service receives `erase {before}` THE SYSTEM SHALL remove, as ME-R107 does, every fact of the
stamped Space saved up to that time, with cause `erased`, and answer `Erased <n>`; again, it answers `Erased 0`. Messages
people sent there stay in their own memory. The Space comes from vamd's stamp only. `erase` is the fourth tool in the
manifest and in `vam.host_only`, so no model is offered it or can call it. (Amends MB-R1, MEI-R1.)
Proves: a-deleted-workspaces-facts-are-erased-when-memory-is-back, erase-is-never-offered-to-the-model; Unit: vam-memory::erase::{only_the_stamped_space_is_erased, a_later_fact_stays, twice_is_the_same_as_once}, vam-memory::manifest::{equals_the_e2e_piece_manifest, erase_is_host_only}
Status: met

**ME-R116** WHEN `recall` returns facts in a run outside an App whose source is exactly `broker:vam.schedule`, or starts
with `report:`, THE SYSTEM SHALL set their `last_used` to now, as for a person's run. Every other source changes nothing:
webhooks and other triggers, hand-offs, background jobs, card refreshes and a colleague's request. (Amends MB-R24.)
Proves: Unit: vam-memory::recall::{a_schedule_and_a_report_turn_count_as_use, no_other_source_counts_as_use, a_fact_a_schedule_reads_does_not_expire}
Status: met

**ME-R117** WHEN either process logs or records an event about a similar, replaced, removed or erased fact THE SYSTEM SHALL
write ids, counts and causes only, never its words (extends MB-R21, MEI-R18).
Proves: Unit: vam-memory::store::fact_text_is_never_logged, vam-orchestrator::memory_erase::the_log_names_ids_only
Status: met

## Scenarios

All new ones are `needs: process` and start `pending`. The harness gets one step, `broker-files-lack: { broker, text }`: like
`node-files-lack`, for a service's state folder. "Finds" means a new thread's `memory` call.

| New scenario | Given | When | Then |
|---|---|---|---|
| `a-correction-replaces-the-saved-fact` | "Reports go to Arun" is saved | The agent saves "Reports go to Meera", gets `memory_similar:`, and calls again with `replaces` | Memory finds Meera and not Arun; the receipt has one `saved` and one `replaced` |
| `two-similar-facts-are-both-kept-when-the-agent-says-so` | "Sales reports go to Arun" is saved | "Tax reports go to Arun" is stopped, then saved with `keep_both` | Memory finds both |
| `a-similar-fact-is-found-by-meaning` | The mock embedding model; "I drive a car" is saved | The agent saves "My vehicle, an automobile" | It answers `memory_similar:` with the first fact |
| `the-similar-check-never-shows-another-members-fact` | One member saved a fact with an agent | Another member saves nearly the same with that agent | It is saved at once and no answer holds the first member's words |
| `forgetting-a-fact-removes-the-message-it-came-from` | A message with a marker word gave a fact and was kept | A later run forgets the fact | Memory finds neither, and no file of the service holds the marker |
| `a-message-that-asks-to-forget-is-not-kept` | A saved fact | A run forgets it and goes on; the service restarts before the run ends | The run's ingest event says `refused` and memory finds none of its words |
| `a-deleted-workspaces-facts-are-erased-when-memory-is-back` | A Space fact with a marker word; the service is stopped | The Space is deleted (it succeeds), then the service starts | Within two minutes no file of the service holds the marker |
| `erase-is-never-offered-to-the-model` | An agent with every tool | The model calls `erase` | The tool is not offered and the call is an error |

A new world piece, `memory-broker-embedding-similar`, gives one scenario a model record of its own.
Changed: the world pieces `memory-broker`, `memory-broker-shared-app-memory` and `memory-broker-embedding` get the new
manifest. No existing scenario changes its steps. `remember-asks-after-the-run-reads-flagged-text` covers a replace too.
Unit only: use by schedules (e2e has no clock for the service), files of an earlier version, a full disk, crashes.

## Release notes

- **Order.** vamd first, or both together as `vam upgrade` does. With a service that has no `erase` yet, vamd keeps its
  `memory_erasures` rows and tries again.
- **One approval.** The new tool `erase` changes the manifest, so the operator registers it once (`vam upgrade` runs
  `node init`, or `PUT /v1/hosted/brokers`). Until then everything but `erase` works, with the older tool text; the
  `memory_similar:` answer itself names the two new fields.
- **First start** may rewrite each tenant's file once, which needs free disk space of about the largest file.
- **Going back** to an earlier version needs a copy of the service's state folder from before the upgrade.

## Docs and trackers to change (in the build, not here)

- `docs/src/content/docs/hosted/memory.md`: how a correction works, what a delete and a deleted Space remove and leave, what
  counts as use, the upgrade. Also `runtime/tools.md`, `security/run-receipt.md` and `storage/deleting-app-data.md`.
- `memory.md` tracker: M11 done here; M12 done here except re-embedding, the person erase and the stored prompts. Spec change rows in
  `4-`, `5-`, `8-` and `9-*.md` for the amended ids above, and SU-R11 in `runtime-suspend/1-suspend-parked-runs.md`.

## Beyond the design

| # | What | Kind |
|---|---|---|
| 1 | When a run had several messages, all of them go with a fact from that run: the service cannot tell which one it came from (ME-R109). | Owner's choice |
| 2 | A Space fact takes a message with it only when the person who forgets it also wrote that message (ME-R109). | Owner's choice |
| 3 | The one-off clean-up also removes the messages of personal facts forgotten earlier, with no way back (ME-R112). | Owner's choice |
| 4 | A workspace deleted with "keep the apps", or an idle one that is emptied, also loses its Space facts. Messages people sent there stay in their own memory (ME-R114, ME-R115). | Owner's choice |
| 5 | An agent that may save but not look up can see up to three similar facts of its own scope (ME-R101). | Owner's choice |
| 6 | An expired fact loses its words, but its message stays: nobody asked to remove it. The service looks for expired facts at start and once a day too, so a list nobody opens is cleaned as well. The hash and category are cleared because a hash of a short text can be guessed. | Detail |
| 7 | Tunable constants, set by test: three facts, cosine 0.60, half of the words, a short English list of common words that includes "likes" and "always". | Detail |
| 8 | `memory_similar:` is a normal answer, not an error, so vamd's journal does not keep its text. | Detail |
| 9 | How words leave the file: `secure_delete`, FTS5 `secure-delete`, temporary data in memory, and a rewrite of the file or rows on pages of their own, because SQLite can leave stale copies of moved rows (`data-sets/1-history-file.md`). A mark in the same transaction says a removal is due. Goal: 2 s for a forget at 20,000 messages with vectors, measured in the build. | Detail |
| 10 | `erase` has no person or agent, but the manifest asks for both, so vamd stamps fixed host values that the service ignores. `before` is the row's `created_at` in milliseconds; it spares facts saved after an emptying. | Detail |
| 11 | Moving a fact between scopes with `replaces` waits for ME3. Reads in Apps keep the rule of MB-R24. | Detail |
| 12 | Every report turn counts as use, whatever started the hand-off: the stamp says only that it is a report (ME-R116). | Detail |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-27 | ME-R106 | A | the build | wave 2 | The fact that already has the new text takes over the old one's pin, as ME-R104 says of a new one. |
| 2026-12-27 | ME-R103 | A | the build | wave 2 | Facts found by meaning come before facts found by words: the two scores have no common scale. |
| 2026-12-27 | Scenarios | A | the build | wave 2 | A world piece with a model record of its own, so counts another scenario reads stay right. |
| 2026-12-27 | ME-R108 | A | the build | wave 3 | vamd drops the saved machines also when the answer to a forget or replace is lost: the removal may have begun. |
| 2026-12-27 | ME-R114, ME-R115 | A | the build | wave 3 | For a Space that is gone, `before` is the time of the call, so a save that was still on its way goes too. An emptied Space keeps `created_at`. |
| 2026-12-27 | ME-R101, ME-R102 | B | Roshan (ME3 spec) | ME3 | A save to `personal` or `about_you` is compared with both lists, each fact named with its scope (ME-R303). |
| 2026-12-27 | ME-R104, ME-R105, ME-R106 | B | Roshan (ME3 spec) | ME3 | `replaces` also works across `personal` and `about_you`, each id with its own scope (ME-R305). |
| 2026-12-29 | ME-R113 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | A removed fact's line also leaves the memory notes of that person's running and waiting runs (ME-R414). |
| 2026-12-29 | ME-R115 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | The label is `recall,ingest,erase,suggest` (ME-R403). |
| 2026-12-29 | ME-R116 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | `suggest` is not use: it sets no `last_used` (ME-R404). |
| 2026-12-29 | ME-R110, ME-R111 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | A deleted agent list keeps a mark with its time, which a rebuild leaves alone; `ingest` refuses messages sent up to it (ME-R516, `spec/features/memory/13-memory-routes.md`). |
| 2026-12-29 | ME-R115 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | `erase` gets two more forms, `{id}` and `{all}`; `{before}` stays the form for a Space (ME-R519). |
| 2026-12-29 | ME-R116 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | Changing or pinning a fact through a route counts as use; looking at the list does not (ME-R507, ME-R510). |
| 2026-12-29 | ME-R117 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | Logs and traces of a memory route hold ids, counts, times and causes only (ME-R521). |
| 2026-12-29 | ME-R113 | A | - | - | Implementation, ME5: a forget in a chat whose answer is lost keeps its record for a minute, and a restart within it drops the person's saved machines and cleans the notes again. |
