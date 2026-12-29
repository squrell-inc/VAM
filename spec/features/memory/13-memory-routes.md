---
feature: memory
code: ME
lane: assistant
phase: ME5
title: Memory routes
status: verified
approved_by: Roshan, 2026-12-29 10:50Z, with the owner's choices under "Beyond the design" as recommended
depends_on: [ME1, ME3, ME4]
design: design/memory-every-agent.md (approved by Roshan 2026-12-27; sections 3 to 7, above all section 4 "Routes for the Memory screen", and row ME5 of section 8)
tracker: .cursor/workstreams/assistant.md
new_routes:
  - GET /v1/me/memories (design section 4, approved by Roshan 2026-12-27)
  - PATCH /v1/me/memories/{id} (design section 4, approved by Roshan 2026-12-27)
  - DELETE /v1/me/memories/{id} (design section 4, approved by Roshan 2026-12-27)
  - DELETE /v1/me/memories (design section 4, approved by Roshan 2026-12-27)
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 6 and ME-R300, a person's facts are read by scope keys made from vamd's stamp only.
  - Agent-runtime 17, 22 and 25, memory is the broker vam.memory, its own process over HSP; it owns embeddings and search.
  - Agent-runtime 24, memory holds only what a person said. A text that the person types on the screen is that too.
  - Memory tracker 5, host-only broker exports. The four routes are the first that memory has, approved by name; no proto change.
---

# ME5: Memory routes

ME5 owns the ids ME-R500 to ME-R599. Code was read at `47f0c2b2`, not run. The words of `10-repairs.md` and `11-about-you.md`
hold here, and:

- **The person**: the user that the session or key of the request belongs to. **Agent list**: what one agent keeps about them.
- **The service**: `vam.memory`. **Usable**: its approval is enabled, names `list` and `change`, and has an address.

## Intent

A signed-in person sees every fact and message that memory keeps about them, corrects, pins, shares or deletes one, and
deletes a whole list. Nobody else can. What is deleted is as gone as after a "forget" in the chat.

## Out of scope

- ME6 and ME7: the screen, "Undo" in the chat, the paid test.
- Space facts, adding a fact, changing a category, moving a fact to another agent, deleting all lists in one call.
- Chats and the records of runs. Erasing the memory of a deactivated person.

## Requirements

### Who may call

**ME-R500** WHEN one of the four routes is called THE SYSTEM SHALL need the scope `runs:write` and act on the person's own
memories only. A session and a personal API key are the same here. An App key gets the 403 that every route off its list gives,
before anything is read. No role or scope opens another person's list, `users:admin` and `keys:admin` included, and no parameter
names a person. A Space fact is on none of these routes: its id is a 404, like any id that isn't the person's.
Contract: openapi, the four routes (401, 403)
Proves: nobody-else-reaches-a-persons-memories; Unit: vam-orchestrator::api::auth::an_app_key_cannot_reach_memories, vam-orchestrator::api::memories::{the_scope_is_needed, a_space_fact_is_not_found}
Status: met

**ME-R501** WHEN the service isn't usable on this node THE SYSTEM SHALL answer `GET` with 200 and `{"available": false,
"memories": [], "nextPageToken": ""}`, and the other three with 503 `memory_unavailable`, `retryable: false`. WHEN it is usable
but doesn't answer, is too slow, cleans the file (ME-R112) or answers in a wrong shape THE SYSTEM SHALL answer all four with 503
`memory_unavailable`, `retryable: true`. An approval that can't be read is the usual storage 503, not "no service".
Contract: openapi `ListMyMemoriesResponse.available`, the four routes (503)
Proves: without-a-memory-service-the-list-says-so, a-stopped-memory-service-is-said-on-the-list; Unit: vam-orchestrator::api::memories::{an_older_approval_is_no_service, a_wrong_answer_is_unavailable, an_unreadable_approval_is_not_no_service}
Status: met

**ME-R502** WHEN a memory route refuses THE SYSTEM SHALL answer `{code, message, retryable}` with the word of the design in
`code`, as the pin routes do: 400 `memory_bad_request`, 400 `memory_refused`, 404 `memory_not_found`, 409 `memory_full`, 503
`memory_unavailable`. A message names the rule, never a stored text. The 404 is the same for an unknown, gone or foreign id.
401, 403, 429, a missing `Idempotency-Key`, a node that drains and vamd's own storage keep today's bodies. vamd checks a request
before it calls. So the only `memory_bad_request:` of the service that becomes a 400 is the one for a message (ME-R508); any
other is a 503.
Contract: openapi `ApiError` (400, 404, 409, 503)
Proves: memory-routes-refuse-what-they-do-not-take; Unit: vam-orchestrator::api::memories::{each_refusal_has_its_code, every_missing_id_answers_the_same}
Status: met

### The list

**ME-R503** WHEN `GET /v1/me/memories` is called THE SYSTEM SHALL take these filters, all optional and joined by "and":
- `scope`: `agent` or `about_you`; without it both. `kind`: `fact` (default) or `message`. A message is never in About you.
- `agentUrn`: that agent's list only. It starts with `urn:vam:agent:`; with `scope=about_you` it is a 400. An unknown agent
  gives an empty list, so the answer says nothing about other people's agents.
- `q`: ME-R506. `pageSize`, `pageToken`: ME-R505.

An unknown name or value is a 400 `memory_bad_request`.
Contract: openapi `GET /v1/me/memories` (200, 400)
Proves: a-person-sees-what-every-agent-keeps, memory-routes-refuse-what-they-do-not-take; Unit: vam-memory::list::{filters_are_joined, another_persons_rows_are_never_read, a_person_id_that_starts_alike_is_another_person}, vam-orchestrator::api::memories::wrong_filters_are_refused
Status: met

**ME-R504** WHEN a memory is answered THE SYSTEM SHALL give `id`, `kind`, `text`, `category`, `scope`, `agentUrn`, `agentName`,
`pinned`, `savedAt` and `lastUsedAt`:
- `text` is whole, a message's too (up to 4,000 characters). `category` is left out for a message, which is never `pinned`.
- `agentUrn` is the agent that was told, also for an About you fact. `agentName` is its display name now, if the person may
  see the agent. Otherwise, as when it is hidden, gone or has no name, it is the last part of the URN, never empty.
- `savedAt` is when it was saved, for a message when it was sent. `lastUsedAt` is left out when it was never used. Both are
  RFC 3339 in UTC.

Contract: openapi `Memory`
Proves: a-person-sees-what-every-agent-keeps; Unit: vam-orchestrator::api::memories::{the_shape_of_a_fact_and_a_message, a_hidden_or_missing_agent_has_the_end_of_its_urn}, vam-memory::list::a_message_is_whole
Status: met

**ME-R505** WHEN there are more memories than `pageSize` (50 by default, 1 to 100, more counts as 100) THE SYSTEM SHALL give the
newest first by `savedAt`, then by id, and a `nextPageToken`, which is empty on the last page. The token is the usual one
(`api/paging.rs`) of a kind of its own, and holds the time and id of the last row, no words and no person. It isn't a right: the
person comes from the request each time, so another person's token only moves the starting point in the caller's own list. Rows
that are saved or deleted between two pages move no other row. A token of another list, or a changed one that can't be read, is
a 400 `memory_bad_request`.
Contract: openapi `GET /v1/me/memories` (`pageSize`, `pageToken`, `nextPageToken`)
Proves: a-person-sees-what-every-agent-keeps; Unit: vam-memory::list::{pages_have_no_gap_and_no_repeat, a_row_deleted_between_pages_moves_none, a_rewrite_of_the_file_moves_none}, vam-orchestrator::api::memories::{a_foreign_token_shows_own_rows_only, a_page_is_at_most_100}
Status: met

**ME-R506** WHEN `q` is given (at most 500 characters, trimmed; empty is the same as none) THE SYSTEM SHALL keep the memories
whose text has every word of `q`, each at the start of a word, letter case not counted. Accents of Latin letters with one
mark aren't counted; other accented letters are matched as typed. It reads the word index,
never a model, so `q` goes to no provider. It searches the text only, not the agent's name or the category. The order stays
newest first. A `q` without a letter or digit finds nothing.
Contract: openapi `GET /v1/me/memories` (`q`)
Proves: a-person-sees-what-every-agent-keeps, a-person-corrects-a-memory; Unit: vam-memory::list::{every_word_must_be_there, the_start_of_a_word_is_enough, search_signs_are_only_text}
Status: met

**ME-R507** WHEN the list is read THE SYSTEM SHALL write nothing: no `last_used`, no event, no removal. So looking at a fact
doesn't keep it alive. A fact past its 90 days is left out, as in ME-R404. WHILE `max_facts.about_you` is 0 the list still shows
the About you facts, because they are still kept. (Amends ME-R301: "left out of every search" doesn't mean this list.)
Proves: Unit: vam-memory::list::{reading_writes_nothing, an_expired_fact_is_left_out, about_you_off_is_still_listed}
Status: met

### Changing a fact

**ME-R508** WHEN `PATCH /v1/me/memories/{id}` is called THE SYSTEM SHALL take a JSON object with at least one of `text` (a
string, not empty after trimming), `pinned` (true or false) and `scope` (`agent` or `about_you`), and answer 200 with the
`Memory` as it is now. An empty change, another field, a wrong type or an id that names a message is a 400 `memory_bad_request`.
An id of another shape is a 404, without a call to the service. A fact past its 90 days that is still stored is a 404 too, for a
change and a delete: it is on no list, and the service removes it (ME-R107).
Contract: openapi `PATCH /v1/me/memories/{id}` (`ChangeMyMemoryRequest`, `Memory`, 400, 404)
Proves: a-person-corrects-a-memory, memory-routes-refuse-what-they-do-not-take; Unit: vam-memory::change::{a_message_cannot_be_changed, an_expired_fact_is_not_found}, vam-orchestrator::api::memories::a_change_names_something_to_change
Status: met

**ME-R509** WHEN `text` or `scope` differs from what is saved THE SYSTEM SHALL replace the fact as ME-R104 to ME-R109 and
ME-R305 say, all named changes in one transaction: a new fact with a new id, and the old one gone with its words and the
messages of the run that saved it. The two lists of that rule are About you and the list of the fact's own agent, whichever
agent it is. The new fact keeps the category, the agent and, without `pinned`, the pin; it has no run id. Moving to `agent` puts
the fact back with the agent stored on it, the one that was told, also when that agent is hidden or gone: then no agent reads
it, and it stays on the list until it is deleted or expires. There is no card (ME-R307 is about an agent that shares), and the
rule after flagged text (MS-R8) doesn't apply: there is no run.
Contract: openapi `PATCH /v1/me/memories/{id}` (200)
Proves: a-person-corrects-a-memory, a-person-shares-a-memory-and-takes-it-back; Unit: vam-memory::change::{text_scope_and_pin_change_in_one_step, a_change_keeps_category_agent_and_pin, a_moved_fact_goes_back_to_its_own_agent, the_messages_of_its_run_go_too}
Status: met

**ME-R510** WHEN only `pinned` changes THE SYSTEM SHALL keep the id and append `pinned` or `unpinned`; a value that is the same
appends nothing. A pin beyond the ten of its list is a 409 `memory_full`. Every call that changes something sets `last_used` to
now: without that, a fact that was pinned for longer than 90 days would be gone right after the person unpins it. A call that
changes nothing writes no event and no `last_used`. (Extends ME-R116.)
Proves: a-person-shares-a-memory-and-takes-it-back; Unit: vam-memory::change::{a_pin_keeps_the_id, an_eleventh_pin_is_refused, a_fact_that_was_just_unpinned_stays}
Status: met

**ME-R511** WHEN the new text is already saved in either of the two lists (About you only while it is on) THE SYSTEM SHALL keep
one copy by the rules of ME-R305: the answer is the fact that stays, with its own id and scope, and `pinned` as the call says,
or pinned if one of the two was. The same text and scope as before change nothing. A fact that is only similar never stops a
change (no `memory_similar:`): the person sees both on the list and decides.
Proves: Unit: vam-memory::change::{an_existing_text_leaves_one_copy, the_same_text_changes_nothing, a_similar_fact_does_not_stop_a_change}
Status: met

**ME-R512** WHEN a fact gets a new text or scope THE SYSTEM SHALL apply the checks of any save: 300 characters, categories, the
caps of the list that grows and the ten pins. A new text also passes the wider secret check of ME-R405, because a person typed
it. A rule that says no is a 400 `memory_refused`, a full list or full pins a 409 `memory_full`, and nothing changes. WHILE
`max_facts.about_you` is 0 every change of an About you fact and every move to About you is a 400 `memory_refused`; it can only
be deleted. (Amends ME-R301, extends ME-R405.)
Contract: openapi `PATCH /v1/me/memories/{id}` (400, 409)
Proves: memory-routes-refuse-what-they-do-not-take; Unit: vam-memory::change::{the_checks_of_a_save_hold, a_password_in_plain_words_is_refused, a_full_list_and_full_pins_say_so, a_correction_works_in_a_full_list, about_you_off_takes_no_change}
Status: met

**ME-R513** WHEN a route changes a fact THE SYSTEM SHALL send no embedding key and call no model: there is no run that the use
could be recorded for (MEB-R17). The new fact has no vector and is found and compared by its words, until a later call of a run
embeds it with its own text (MEB-R9). (Amends MEB-R8.)
Proves: Unit: vam-memory::change::a_changed_fact_waits_for_its_vector, vam-orchestrator::api::memories::no_key_goes_with_a_route
Status: met

### Deleting

**ME-R514** WHEN `DELETE /v1/me/memories/{id}` is called THE SYSTEM SHALL do what a forget does (ME-R107, ME-R109): the fact and
the person's messages of the run that saved it go, and messages of that run that arrive later are refused. It answers
`{"deleted": n}`, the fact and those messages counted. A message takes nothing with it: the facts from its run stay. It works
for an About you fact also while the list is off.
Contract: openapi `DELETE /v1/me/memories/{id}` (`DeleteMyMemoriesResponse`, 404)
Proves: a-person-deletes-a-memory-and-its-message; Unit: vam-memory::erase::{an_id_takes_its_messages_along, a_message_leaves_the_facts, about_you_off_still_deletes}
Status: met

**ME-R515** WHEN `DELETE /v1/me/memories` is called THE SYSTEM SHALL take exactly one of `agentUrn` and `scope=about_you`, and
nothing else; none, both, `scope=agent`, or a filter such as `kind` or `q` is a 400 `memory_bad_request` that deletes nothing.
- `agentUrn`: every fact, pinned ones too, and every message in that agent's list. What the person told that agent and then
  shared is in About you and stays.
- `scope=about_you`: every About you fact, and the person's messages of the runs that saved them (ME-R109).

It is one transaction, and the words are off the disk before the answer `{"deleted": n}` (ME-R107). An empty list, or an agent
nobody knows, answers `{"deleted": 0}`.
Contract: openapi `DELETE /v1/me/memories` (200, 400)
Proves: a-person-deletes-everything-one-agent-keeps, memory-routes-refuse-what-they-do-not-take; Unit: vam-memory::erase::{one_agents_list_goes_and_no_other, about_you_goes_with_its_messages, all_agents_at_once_is_refused, no_file_holds_the_words_after_a_list_is_deleted}
Status: met

**ME-R516** WHEN an agent's list is deleted THE SYSTEM SHALL keep a mark for that list with the time, in the same transaction.
`ingest` answers `memory_refused:` to a message for that list that was sent up to that time (by its `said_at`, to the second),
before it embeds anything. So a message whose run still goes on, or that is just being kept, doesn't come back. A message sent
later is kept, and a fact that an agent saves later too. The mark survives a restart and a rebuild, and holds ids and a time
only. A message that waited in the queue counts as sent when it was queued. (Amends MEI-R10, ME-R110, ME-R111.)
Proves: a-message-on-its-way-is-not-kept-after-its-list-is-deleted; Unit: vam-memory::ingest::{a_message_from_before_the_delete_is_refused, a_message_from_after_it_is_kept, the_list_mark_survives_a_restart_and_a_rebuild}
Status: met

### Asking again

**ME-R517** WHEN `PATCH` or one of the `DELETE`s is called THE SYSTEM SHALL need an `Idempotency-Key`, as most writes under
`/v1/me` do. vamd sends the service a digest of the key, the route, the id or filter and the body, and the service keeps it in
the same transaction, under the person's About you key, with ids and the count only. The same call again changes nothing and
gives the same result: `PATCH` the fact it made, as it is now, or 404 if that is gone since; `DELETE` the first count. The same
key with another request is a new call. A call that changed nothing is kept too, so a repeated `DELETE` that first gave 0 never
deletes what was saved since; a refused call keeps nothing. The digest of a `PATCH` goes with the fact it made (ME-R107),
because a digest of a short text can be guessed; the same call then gives the 404. Without the first key, a `DELETE` of an id
that is gone is a 404, which a client may read as done, unless its removal is unfinished: then ME-R108 holds. vamd stores no
answer, because it holds the person's words. (Extends MB-R13.)
Contract: openapi `Idempotency-Key` on the three routes
Proves: a-person-corrects-a-memory, a-person-deletes-a-memory-and-its-message; Unit: vam-memory::change::{a_repeated_change_answers_the_same_fact, the_digest_goes_with_the_fact}, vam-memory::erase::{a_repeated_delete_answers_the_first_count, a_repeated_empty_delete_deletes_nothing_new}, vam-orchestrator::api::memories::{the_key_is_needed, another_request_is_another_key}
Status: met

**ME-R518** WHEN the words can't all be removed, or no answer comes, THE SYSTEM SHALL answer 503 `memory_unavailable` and say
that the change may have been made. ME-R108 holds: the fact is in no answer any more, the service finishes the removal later,
and the same request again finishes it and gives the result. vamd waits at most 10 seconds for a list and 30 for a change or
delete, dialing included. A change that a route gave up on is never undone.
Proves: Unit: vam-memory::erase::an_unfinished_delete_is_finished_when_asked_again, vam-orchestrator::api::memories::{an_unfinished_removal_is_unavailable, a_slow_service_is_unavailable}
Status: met

### Between vamd and the service

**ME-R519** WHEN vamd calls the service for a route THE SYSTEM SHALL use three exports in `vam.host_only`, so no model is
offered them or can call them:
- `list` (new, read only) and `change` (new, local write, idempotent), the sixth and seventh tool of the manifest. Neither
  lists the embedding key.
- `erase`, which exists, with two more forms: `{id}`, and `{all: "agent"}` or `{all: "about_you"}`. `{before}` stays the
  form for a Space (ME-R115). A call has exactly one form. The new ones need an empty Space in the stamp, `{before}` needs one,
  so neither can do the other's work.

The stamp holds the tenant, the person and an agent, with no Space, thread, `run_source` or App. The manifest asks for an agent,
so the stamp holds the `agentUrn` of the request, or without one the fixed value `urn:vam:host:me`, which vamd never takes from
a request. The service reads it as "all agents of this person" for `list` and "the agent stored on the fact" for an id, and
refuses it for `{all: "agent"}`. The person never comes from the arguments. (Amends MB-R1, ME-R115, ME-R300, ME-R403.)
The arguments of `list` and `change` of `vam.memory` are text, not destinations: vamd doesn't scan them for web addresses.
It knows the two calls by that id, the tool's name and the approved manifest naming the tool in `vam.host_only`, and every other check of a call holds for them.
Proves: nobody-else-reaches-a-persons-memories, a-person-corrects-a-memory; Unit: vam-memory::manifest::{equals_the_e2e_piece_manifest, list_and_change_are_host_only}, vam-memory::erase::{a_space_call_reaches_no_person, a_persons_call_reaches_no_space}, vam-memory::list::{the_person_comes_from_the_stamp, no_person_or_an_app_is_refused}, vam-orchestrator::api::memories::{the_stamp_holds_the_person_and_one_agent, an_address_in_a_text_or_a_search_is_only_text}, vam-orchestrator::hsp_registry::{an_address_in_list_and_change_of_memory_is_text, an_address_is_scanned_unless_the_manifest_keeps_the_call_from_models, every_other_call_still_has_its_addresses_scanned, list_and_change_of_memory_keep_every_other_check}
Status: met

**ME-R520** WHEN a route changed, replaced or deleted facts, or may have (ME-R518), THE SYSTEM SHALL do for that person what
follows a forget in a run: take the facts out of the notes of their runs and out of searches under way (ME-R414), and drop the
saved machines of their waiting runs (ME-R108, ME-R113). When a whole list goes, vamd doesn't know the ids: it empties all notes
of that person's runs and drops the searches under way. After a lost answer to that, no search of theirs shows a fact for one
minute, twice the time a delete may take. A request that never left does none of this. A restart finishes what was cut off. A
pin-only change does none of this. A run that goes on or waits keeps its pins until it ends (MPB-R20) and what it has read; a
new run gets the pins as they are now.
Proves: a-memory-deleted-on-the-list-leaves-a-waiting-run; Unit: vam-orchestrator::suggested_memories::{a_fact_deleted_by_a_route_leaves_the_notes, a_deleted_list_empties_the_persons_notes, a_lost_list_delete_keeps_searches_quiet_for_a_minute, a_request_that_never_left_changes_no_note, another_persons_notes_stay_after_a_route}, vam-orchestrator::suspend::a_route_that_removes_drops_the_persons_snapshots
Status: met

**ME-R521** WHEN either process logs or traces a memory route THE SYSTEM SHALL write ids, counts, times and causes only: no
text, no `q`, and the address of the request without its query, at every log level. The answers carry `Cache-Control: private,
no-store`. The service's own log of events has the change, with cause `replaced` or `forgotten`. There is no receipt, run event
or audit event. (Extends MB-R21, ME-R117.)
Proves: Unit: vam-memory::list::no_words_are_logged, vam-memory::change::no_words_are_logged, vam-orchestrator::api::memories::{neither_text_nor_q_is_logged, answers_are_not_cached}
Status: met

**ME-R522** WHEN this phase ships THE SYSTEM SHALL have the four routes and the schemas `Memory`, `ListMyMemoriesResponse`,
`ChangeMyMemoryRequest` and `DeleteMyMemoriesResponse` in `docs/api/openapi.yaml`, with every status above, and the types of the
TypeScript SDK made from it.
Contract: openapi, the four routes
Proves: Unit: vam-spec::openapi_yaml::openapi_has_the_memory_routes; the SDK's `check:gen`
Status: met

## Scenarios

All are new, `needs: process`, and start `pending`. Each person is an `org-member` of the scenario's own, so its lists start empty. "Finds" means a new thread's `memory` call with kind `personal`.

| New scenario | Given | When | Then |
|---|---|---|---|
| `a-person-sees-what-every-agent-keeps` | Two agents of one person; each saved a fact, one fact is shared and pinned | `GET` with a session and with a key: plain, by `agentUrn`, `scope`, `kind=message` and `q`, and with `pageSize=1` | Each gives the right rows, with agent name and pin; two pages show two different facts |
| `a-person-corrects-a-memory` | "Reports go to" a marker name is saved | `PATCH` with a new text, twice with one key | Both answers have the same new id. No file of the service holds the marker. The agent finds the new text |
| `a-person-shares-a-memory-and-takes-it-back` | A personal fact, two agents | `PATCH` with `about_you` and `pinned`; later with `agent` | At once and without a card; the second agent finds it, and after the second change it doesn't |
| `a-person-deletes-a-memory-and-its-message` | A message with a marker gave a fact and was kept | `DELETE`, twice with one key, then with a new key | `deleted: 2` twice, then 404. No file holds the marker |
| `a-person-deletes-everything-one-agent-keeps` | Two agents with a fact each, one shared fact | `DELETE` by `agentUrn`, then by `scope=about_you` | After the first, the other agent's fact and the shared one are listed; after the second, only the other agent's |
| `a-message-on-its-way-is-not-kept-after-its-list-is-deleted` | A run waits on a card | `DELETE` by `agentUrn`; Allow; the run ends | Its ingest event says `refused`, and `kind=message` is empty |
| `a-memory-deleted-on-the-list-leaves-a-waiting-run` | A run with the switch of ME-R400 on has a fact in its note and waits on a card | `DELETE` of that fact; Allow | The next model request doesn't hold the fact |
| `nobody-else-reaches-a-persons-memories` | One member's fact; another member, an org admin, an App key | Each lists, changes and deletes | Empty lists, 404 for the id, `deleted: 0`; 403 for the App key on all four. The member still sees the fact |
| `memory-routes-refuse-what-they-do-not-take` | A fact and a message | A wrong filter, an empty change, a changed message, a password, 301 characters, no key, `DELETE` with no filter and with `kind` | The codes of ME-R502; the fact is unchanged |
| `without-a-memory-service-the-list-says-so` | A node without the service | `GET`, then `DELETE` by `agentUrn` | `available: false` and an empty list; 503 |
| `a-stopped-memory-service-is-said-on-the-list` | A saved fact; the service is stopped, later started | `GET` and `PATCH`; `GET` after the start | 503 `memory_unavailable` twice, then the fact, unchanged |

World: no new piece; the four pieces `memory-broker*` get the new manifest. These exist: `agent-that-remembers`,
`agent-with-every-tool-and-memory`, `agent-that-remembers-with-shell-and-guarded-edit`, `org-member`, `org-member-email`,
`org-administrator`, `org-publisher`, `shared-app-that-remembers`. Runner: no new step. `identity-request` sends any method as a
member or App key, with a fixed `Idempotency-Key` or none, and keeps an id (`a-saved-choice-is-only-the-owners`,
`a-pin-takes-columns-and-rows`); `login` gives the session; `stop-broker`, `start-broker` and `broker-files-lack` are in
`a-deleted-workspaces-facts-are-erased-when-memory-is-back`. All scenarios that use the memory service stay green. Unit only: an
older approval, a slow service, expiry, `about_you: 0`, full lists, crashes, Space facts, logs.

## Safety and failure check

| Case | What holds |
|---|---|
| Another member, an admin, an App | Keys come from the stamped person; an App key is refused before the route (ME-R500, R519) |
| A guessed id or a foreign page token | The same 404; own rows only (ME-R502, R505) |
| A wrong bulk delete | Exactly one filter, nothing else accepted (ME-R515) |
| A message still on its way | Refused by the mark (ME-R516) |
| A lost answer, a double press | The same key gives the first result (ME-R517) |
| A full disk or a crash in a delete | 503; in no answer any more, finished later (ME-R518) |
| Service missing, old, stopped or slow | `available: false`, or 503 (ME-R501) |
| A run that goes on | Notes and saved machines go; its pins and what it has read stay until it ends (ME-R520) |

## Build notes

- **Service.** Two new modules, `list.rs` and `change.rs`. `change` can build a `Caller` with the fact's stored agent and use
  `replace` in `remember.rs`; it needs a way to give the category, no run id and `pinned: false` for the fact that stays.
- **All lists of one person.** `facts.user_id` is filled for personal and About you rows and empty for a Space. The key
  `personal:<length>:<user>:` is a safe prefix too, and `facts_scope` serves it as a range. No new index is needed.
- **Paging.** Never use `rowid` in a token: the rewrite after a removal may change it. Use `valid_from` and `id`.
- **ME-R516.** Migration 7, one table (list key, time). `ingest` checks it beside `keeps_no_message`.
- **ME-R519.** `manifest_json` gives the embedding key to every tool; leave out `list` and `change`.
- **ME-R520.** `removal_starts` reads the arguments of a `remember` call and its answer text. Let `change` and `erase` answer the
  same words (`Remembered ..., replaced ...`, `Forgot ...`) beside their data, or give it ids. A whole list needs its own record
  in `memory_note_removals`.
- **ME-R517.** `idempotency.event_id` is `NOT NULL`, and a pin records its key only with an event. Calls that change nothing need a row
  as well.
- **ME-R517, R518.** `invoke_admitted` hides whether a request left the host. Use the preflight and `invoke_with_retry`; the
  key makes a second send safe.
- **ME-R521.** Give the request span of `TraceLayer` the path alone for these routes.
- **Names.** `your_agent_author` in `delegation/report.rs` has the rule for who sees an agent's name; the fallback here is
  `agent_label_of`. Read each agent once for a page.

## Release notes

- **Order.** vamd and the service together, as `vam upgrade` does. With an older service or approval, `GET` says `available:
  false` and nothing else changes.
- **One approval.** `list` and `change` change the manifest, so the operator registers the service once. The
  registration that ME4 needs covers it if both reach the node together. ME1 and ME3 are in rc.11.
- **The first start** adds a table to each tenant's file. **Going back** to an earlier version needs a copy of the service's
  state folder from before.
- **Guest image and rules file** don't change.

## Docs and trackers to change (in the build, not here)

- `docs/api/openapi.yaml`, `crates/vam-spec/tests/openapi_yaml.rs` and `sdk/typescript/src/generated/openapi.d.ts` (ME-R522).
- `docs/src/content/docs/hosted/memory.md`: the routes, what a change and a delete do, the mark, what the list shows while About
  you is off, the new forms of `erase`, the upgrade. Also `orchestrator/api.md` (page size, key, error codes),
  `orchestrator/user-isolation.md` and `hosted/overview.md`.
- `assistant.md`: the ME5 row and its team checklist; for ME6, that the page must say what sharing does, because no card does.
- Spec change rows for the amended ids in `4-`, `8-`, `9-`, `10-`, `11-` and `12-*.md` here.

## Beyond the design

| # | What | Kind |
|---|---|---|
| 1 | The three writes need an `Idempotency-Key`; the design names no header (ME-R517). Recommended: yes. A changed fact has a new id, so without the key a client that lost the answer gets a 404 and can't tell what happened. | Owner's choice |
| 2 | `q` finds words, not meaning: every word, the start of a word is enough, newest first (ME-R506). Recommended: yes. A search by meaning would send each key press to the provider, with no run to record it for. | Owner's choice |
| 3 | While About you is off (`about_you: 0`), its facts are still listed and can be deleted, not changed (ME-R507, R512). Recommended: yes. People should see what is kept. | Owner's choice |
| 4 | Looking at the list is not use; changing or pinning a fact is (ME-R507, R510). Recommended: yes. Otherwise a fact that was pinned for long would be gone right after it is unpinned. | Owner's choice |
| 5 | After an agent's list is deleted, a message that was sent before and is still on its way isn't kept (ME-R516). It costs one small table. Recommended: yes. Without it "everything there" comes back a minute later. | Owner's choice |
| 6 | A fact that is no longer shared goes back to the agent that was told, also when that agent is gone (ME-R509). Recommended: yes. The other way is a field that picks an agent. | Owner's choice |
| 7 | A service whose approval lacks the new calls counts as "no service": `available: false`, and 503 for the writes (ME-R501). The design speaks only of a node without one. Recommended: yes. The upgrade registers it. | Owner's choice |
| 8 | A new text gets the secret check that typed messages get, ME-R405, passwords in plain words included (ME-R512). Recommended: yes, the person typed it. A move or a pin has no new text and doesn't get it. | Owner's choice |
| 9 | A changed or moved fact has no vector until an agent's next call embeds it, so it is found by words only for a while (ME-R513). Recommended: yes. The other way is a model call that belongs to no run and shows up in no usage. | Owner's choice |
| 10 | **The design's four "new calls" don't fit the code.** `suggest` came with ME4. `erase` exists since ME1 for a deleted Space, needs a time and a Space, and answers a text. It gets two more forms; its name and Space form stay (ME-R519). | Detail |
| 11 | **"The person and agent come from vamd's own stamp, never from the request"** can't hold for the agent: `agentUrn` is in the request, and a call by id or for all agents has none, while the manifest asks for one. vamd puts the filter or a fixed value into the stamp. It only narrows the person's own lists (ME-R519). | Detail |
| 12 | Sharing through the route shows no card (ME-R509). The design says "always a card" in section 5 and "card or screen" in section 2. Recommended: no card. The person shares it themself, and no agent can call the route in their name without their key. | Owner's choice |
| 13 | `deleted` can be more than 2: all of the person's messages of the run go, not only "the message it came from" (ME-R109, an owner's choice of ME1). Sharing and correcting remove them too, as in ME3. | Detail |
| 14 | "New text or scope gives it a new id", except when the text is saved already: then the answer is the fact that stays (ME-R511). | Detail |
| 15 | Messages never expire (MEI-R13), so those of a removed agent stay until they are deleted. The design says "until you delete them or they expire" of facts. | Detail |
| 16 | At most 100 rows a page, where other lists give 1,000: a message can have 4,000 characters, and an answer of the service has a size limit (ME-R505). `nextPageToken` stands at the top level, as the design has it, not in `pagination` as elsewhere. | Detail |
| 17 | No audit event: the person acts on their own data, and the service's events say what went, when and why (ME-R521). | Detail |
| 18 | `agentName` is the display name only if the person may see the agent, otherwise the last part of its URN (ME-R504). `q` has at most 500 characters (ME-R506). Answers carry `Cache-Control: private, no-store` (ME-R521). | Detail |
| 19 | vamd waits 10 seconds for a list and 30 for a change or delete (ME-R518). After a lost answer to a whole-list delete, messages come without memories for a minute (ME-R520). | Detail |
| 20 | One `Idempotency-Key` with another request is a new call, not a conflict (ME-R517): most routes under `/v1/me` only ask that the header is there. | Detail |
| 21 | No limit beyond that of the key. The service does one call at a time and rewrites the tenant's file for each delete, so many single deletes in a row make others wait. ME6 should use "delete all", not a loop. | Detail |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | ME-R506 | A | - | - | Coordinator's pick, open to the owner: only the accents of Latin letters with one mark aren't counted, as the word index does it. A rebuild of the index for all accents is a follow-up in the tracker. |
| 2026-12-29 | ME-R516 | B | Roshan, 2026-12-29, with the build plan | - | Messages that missed their task and became one run count as sent when the first of them was received, not when they were joined. `savedAt` and `recall` show that time. Test: `vam-orchestrator::memory_ingest::a_steer_that_became_a_run_counts_from_its_first_message`. |
| 2026-12-29 | ME-R515 | A | - | - | Implementation note, not a change of behaviour the owner chose: a forget in a chat that could not answer and was never asked again is counted by a later delete of the list it was in (question 3's default, ME-R518). |
| 2026-12-29 | ME-R519 | B | Roshan, 2026-12-29 | - | The arguments of `list` and `change` of the memory service aren't scanned for web addresses: a `text` and a `q` are the person's words, not destinations. Tests: in ME-R519's `Proves` line. |
