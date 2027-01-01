---
feature: memory
code: ME
lane: assistant
phase: ME3
title: About you
status: shipped
approved_by: Roshan, 2026-12-27 20:24Z, with the six owner's choices under "Beyond the design" as recommended
depends_on: [ME1]
design: design/memory-every-agent.md (approved by Roshan 2026-12-27; sections 2 to 7 and row ME3 of section 8)
tracker: .cursor/workstreams/assistant.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 6, personal memory is person x agent. ME3 extends it with "About you", one list per person, approved in the scope and the design. Every scope id still comes from the host stamp, never from arguments.
  - Agent-runtime 17 and 22, memory is the broker vam.memory, its own process; vamd reaches it only over HSP.
  - Agent-runtime 24 and 25, memory holds only what a person said; the broker owns embeddings and search.
  - Memory tracker 5, no new API route or proto change. The share card is the existing custom approval card.
---

# ME3: About you

ME3 owns the ids ME-R300 to ME-R399. Code was read at `7e86dedf`, not run. The words of `10-repairs.md` hold here, and:

- **About you**: the one list of facts that a person shares with all their agents; `about_you` in calls and answers.
- **Both lists**: the caller's personal facts and their About you facts. **Share**: save a fact to About you.

## Intent

A person can share a fact with all their agents, after a card that shows the exact words. Every agent of theirs that may use
memory then finds it. Pinned facts reach only agents that may use memory.

## Out of scope

ME4 to ME7. Any new memory kind, card type, route or proto field.

## Requirements

### The list

**ME-R300** WHEN a call reaches scope `about_you` THE SYSTEM SHALL use a scope key made of the stamped tenant and person,
with no agent in it. The fact still stores `agent_urn`: the agent that was told. The scope needs a stamped person and agent
and an empty `app_id`, and a write also needs an empty `run_source`; otherwise the answer is `memory_scope_refused:`. No
other person and no shared App ever reaches the list. (Amends MB-R6, MB-R9 and MB-R20.)
Proves: an-about-you-fact-never-reaches-another-member; Unit: vam-memory::gate::{about_you_has_no_agent_in_its_key, about_you_is_refused_in_a_shared_app, about_you_needs_a_person_present, about_you_needs_the_stamped_ids}
Status: met

**ME-R301** WHEN a fact is saved to About you THE SYSTEM SHALL apply the checks of any save: secrets, categories, 300
characters, caps. Its own cap is the optional rules key `max_facts.about_you`, 0 to 10000, or 100 without the key.
`max_facts.pinned` (10) counts in each list apart. WHEN the key is 0 THE SYSTEM SHALL not offer the scope, answer a save to it with
`memory_refused:` naming the key, and leave its facts out of every search, comparison and brief. They stay stored until they
expire or are forgotten by id; `pin`, `unpin` and `replaces` answer `memory_not_found:` for them. (Amends MB-R3, MB-R8, MB-R10, MB-R19.)
Proves: Unit: vam-memory::rules::{about_you_defaults_to_100, about_you_takes_zero_and_the_others_do_not}, vam-memory::remember::{about_you_passes_the_same_checks, about_you_has_its_own_caps, about_you_off_refuses_a_save, about_you_off_still_forgets_and_nothing_else, about_you_off_is_not_compared}, vam-memory::recall::about_you_off_is_not_read, vam-memory::brief::about_you_off_has_no_pins
Status: met

**ME-R302** WHEN About you is on THE SYSTEM SHALL list `about_you` in the `scope` of the `remember` tool and say: use it
for a fact that helps all the person's agents, such as how they like to be answered; they are asked first; look in memory
first; a correction keeps the scope of the fact it corrects, unless the person wants otherwise. (Amends MB-R14.)
Proves: Unit: vam-memory::tools::{about_you_is_offered_and_explained, about_you_off_is_not_named}
Status: met

### Saving, sharing and removing

**ME-R303** WHEN ME-R101 looks for facts similar to a save to `personal` or `about_you` THE SYSTEM SHALL compare it with
both lists of the caller, and name up to three in all, closest first, each as `- f_<id> (<scope>) "<text>"`. A save to
`space` is compared with that Space only, as before. (Amends ME-R101, ME-R102.)
Proves: one-card-covers-the-retry-after-a-similar-fact, an-about-you-fact-never-reaches-another-member; Unit: vam-memory::remember::{both_lists_are_compared, three_facts_are_named_in_all, a_space_save_compares_the_space_only, another_agents_personal_facts_are_never_compared}
Status: met

**ME-R304** WHEN the exact text of a save without `replaces` is already live in the caller's other list THE SYSTEM SHALL
keep one copy, before it looks at `keep_both` or at similar facts. A `personal` save of an About you text answers `Remembered
f_<id> (about_you, already saved)`, saves no new fact, and with `pin: true` pins the shared one, within its cap (as MB-R9).
An `about_you` save of a personal text moves that fact, as if `replaces` named it; if the text is in both lists, the About
you fact stays and the personal one goes. (Amends MB-R9.)
Proves: Unit: vam-memory::remember::{a_personal_save_of_a_shared_text_adds_nothing, a_personal_save_with_a_pin_pins_the_shared_text, sharing_the_exact_text_moves_the_fact, a_text_in_both_lists_ends_in_about_you, an_exact_text_comes_before_keep_both}
Status: met

**ME-R305** WHEN `replaces` names a live fact of the caller's other list THE SYSTEM SHALL do what ME-R104 to ME-R109 say, in
one transaction, in both directions: this is how a fact is shared and how sharing stops. The answer gives each id its own
scope: `Remembered f_<new> (about_you), replaced f_<old> (personal)`. The pin carries over as in ME-R104. The cap of the list
that grows applies. From a Space, or to one, stays `memory_bad_request:`. WHEN the new text is live already in either list:
- naming that same fact with the other scope moves it;
- a `personal` call that names another fact keeps the live one where it is, as ME-R106;
- an `about_you` call ends with one copy in About you. If a personal copy goes as well as the named fact, the answer has a
  second `, replaced f_<id> (personal)`.

(Amends ME-R104, ME-R105, ME-R106.)
Proves: sharing-a-saved-fact-leaves-one-copy; Unit: vam-memory::remember::{a_replace_shares_a_personal_fact, a_replace_stops_sharing, the_same_text_moves_when_the_scope_changes, correcting_to_a_shared_text_keeps_it_shared, a_share_that_removes_two_names_both, a_move_into_a_full_list_is_refused, a_space_fact_is_never_moved}, vam-memory::store::{a_replace_across_lists_is_one_transaction, a_shared_fact_takes_its_source_messages_along, an_unfinished_removal_across_lists_is_finished}
Status: met

**ME-R306** WHEN About you is on and `forget`, `pin` or `unpin` names an About you fact THE SYSTEM SHALL act on it from any agent of that person
that has `remember`, with no share card. After flagged text the card of MS-R8 still comes. A forget removes the words and
that person's messages of the run that saved the fact, whichever agent it ran on (ME-R109). Expiry after 90 days unused and
what counts as use are as for personal facts (MB-R16, ME-R116). (Amends MB-R11.)
Proves: Unit: vam-orchestrator::security::forgetting_a_shared_fact_after_flagged_text_asks, vam-memory::remember::{another_agent_of_the_person_may_forget_a_shared_fact, another_agent_may_pin_and_unpin_it}, vam-memory::store::{a_forget_removes_the_messages_of_another_agents_run, shared_facts_expire_like_personal_ones}
Status: met

### The share card

**ME-R307** WHEN the policy lets a `remember` call through or asks for it, the call has `text` and a `scope` that the
service reads as `about_you` (trimmed the same way), a person is present and the run is in no shared App THE SYSTEM SHALL
park the call on the existing custom approval card. Its message:
- shows the exact words, quoted, with line breaks as `\n`, so that they can't pass for words of the card;
- says that all the person's agents that may use memory will see them;
- says so if `pin` is true (in view at the start of every chat) or `replaces` is given (it takes the place of a saved fact);
  without `pin`, it says that a pin on an earlier copy stays.

It offers only Allow and Deny, and no field can be edited; the locked reason is "a fact for all your agents is confirmed each
time". Deny saves nothing. A call that the policy denies gets no card.
Proves: a-shared-fact-is-found-by-another-agent, a-denied-share-saves-nothing; Unit: vam-orchestrator::security::{sharing_a_fact_always_asks, a_padded_scope_still_asks, the_card_names_the_pin_and_the_replaced_fact, words_with_line_breaks_stay_in_their_quotes, the_share_card_has_no_field_to_edit, a_denied_policy_shows_no_card, another_scope_shows_no_share_card}
Status: met

**ME-R317** WHEN a share is about to run THE SYSTEM SHALL let it through only on an Allow of a share card for exactly these
arguments, and use that Allow up. The same call later in the run asks again. No other approval counts: not one of another
card, also when the person edited that card into a share, not "Always allow" or another saved choice, not "Allow for this
run". A retry of the same call by VAM itself, after a restart, still runs once.
Proves: always-allow-does-not-skip-the-share-card; Unit: vam-orchestrator::security::{a_card_edited_into_a_share_asks_again, the_same_share_later_asks_again, a_saved_choice_never_skips_the_share_card, a_this_run_choice_never_skips_the_share_card, an_allowed_share_runs_once_after_a_restart}
Status: met

**ME-R308** WHEN the policy's own ask or MS-R8 also applies THE SYSTEM SHALL show one card, the share card, which then also
gives the reason of MS-R8. WHEN an allowed share with neither `replaces` nor `keep_both` answered `memory_similar:` THE
SYSTEM SHALL let one more call of that run through without a card, if text, category, scope and pin are the same and it adds
`keep_both` or a `replaces` with an id from that answer. If the run has read flagged text by then, or under an `askEveryTime`
rule, that call shows its own share card. (Amends MS-R8, MS-R19.)
Proves: one-card-covers-the-retry-after-a-similar-fact, always-allow-does-not-skip-the-share-card; Unit: vam-orchestrator::security::{a_share_the_policy_asks_for_asks_once, a_share_after_flagged_text_asks_once, an_approved_share_covers_one_retry, a_second_retry_asks_again, a_share_that_was_saved_covers_nothing, an_id_the_answer_did_not_name_asks_again, other_words_category_or_pin_ask_again, a_retry_after_flagged_text_asks_again, a_retry_under_ask_every_time_asks_again, an_approved_share_covers_no_other_run}
Status: met

**ME-R309** WHEN no person is present, or the run is in a shared App, THE SYSTEM SHALL show no share card; the service
refuses the call (ME-R300). WHEN vamd can't read what it needs for the card, or can't write it, THE SYSTEM SHALL not run the
call.
Proves: Unit: vam-orchestrator::security::{a_share_in_a_schedule_or_app_shows_no_card, a_share_card_that_cannot_be_written_stops_the_call, an_unreadable_run_never_shares}
Status: met

### Reading and records

**ME-R310** WHEN `memory` is called with kind `personal` THE SYSTEM SHALL answer with one ranked list of the agent's own
facts, its own messages and the About you facts, by words and by meaning, read from the caller's two scope keys only. Each
fact carries `scope`: `personal` or `about_you` (`space` in a Space answer). The limits and 4 KB stay, and so do the offer
rule of the kind (MS-R1) and the arguments vamd sends (MS-R15): `recall` itself takes no scope `about_you`. (Amends MB-R15,
MB-R22, MB-R23.)
Proves: a-shared-fact-is-found-by-another-agent, an-about-you-fact-never-reaches-another-member; Unit: vam-memory::recall::{personal_reads_both_lists_in_one_ranking, meaning_works_when_one_list_has_no_vectors, each_fact_names_its_scope, another_agents_facts_and_messages_stay_out, answers_with_scopes_fit_4_kb, about_you_is_no_recall_scope}, vam-orchestrator::memory_tool::an_answer_with_scopes_passes_unchanged
Status: met

**ME-R311** WHEN `personal` is offered THE SYSTEM SHALL say so in the map with the first text below, and in the kind's
description in the same sense. WHEN the offered `remember` lists `about_you` THE SYSTEM SHALL add the second to the remember
lines. (Amends MS-R9, MS-R10.)
```text
- personal: what this person told you before, and what they shared with all
  their agents. Look here before you ask them again for a preference or a detail.
Use scope about_you for what helps all their agents. They are asked first.
```
Proves: Unit: vam-runtime::instruction::{the_personal_line_names_shared_facts, the_share_line_follows_the_offered_scope}, vam-runtime::memory::the_personal_description_names_shared_facts
Status: met

**ME-R312** WHEN the service answers `OnRequest` outside an App THE SYSTEM SHALL gather the pinned About you facts too. They
join the personal and Space pins in one list, newest first, within the same 1024 bytes; their line says `about_you`. (Amends
MPB-R2, MPB-R3.)
Proves: a-shared-pin-is-only-in-the-prompt-of-agents-that-may-use-memory; Unit: vam-memory::brief::{about_you_pins_join_the_list, an_app_never_gets_about_you_pins}
Status: met

**ME-R313** WHEN a run starts THE SYSTEM SHALL first work out whether the run could call `memory` without a card, from the
rules that would decide such a call (attached and older policies included) and a shared App's memory switch. If not (a deny, a default deny with no allow rule, an ask rule, a switch that is off), vamd doesn't call the hook of
`vam.memory`: no `## Pinned context` from it, no `memory.brief` event, no `brief` in the receipt. This holds for every pin,
Space pins included. If the rules can't be read, there are no pins and the run goes on. A run that resumes keeps the row it
has (MPB-R11). Hooks of other brokers are called as before. (Amends MPB-R2, MPB-R8.)
Proves: a-shared-pin-is-only-in-the-prompt-of-agents-that-may-use-memory; Unit: vam-orchestrator::hook_context::{pins_follow_the_memory_rule, an_ask_rule_means_no_pins, an_attached_policy_can_take_the_pins_away, an_app_with_memory_off_gets_no_pins, an_agent_with_no_rules_of_its_own_gets_what_its_policy_says, unreadable_rules_mean_no_pins_and_the_run_starts, a_resumed_run_keeps_its_pins}, vam-orchestrator::hsp_hooks::other_brokers_are_still_asked
Status: met

**ME-R314** WHEN `remember` answers a write to About you THE SYSTEM SHALL list it in the receipt's `writes` with scope
`about_you`. A share of a personal fact gives `saved` with `about_you` and `replaced` with `personal`. A forget or replace
drops the saved machines of that person's waiting runs, as in ME-R113. A search still counts as `personal` in `reads`.
(Amends MS-R11, MS-R13.)
Proves: sharing-a-saved-fact-leaves-one-copy; Unit: vam-orchestrator::memory_tool::{writes_name_about_you, a_share_lists_both_scopes, forgetting_a_shared_fact_drops_the_persons_snapshots}
Status: met

**ME-R315** WHEN the service opens a tenant's file from an earlier version THE SYSTEM SHALL change it once so that it can
hold the new scope. Live facts, pins, vectors and search answers stay the same, and no word of a gone fact comes back. A
crash leaves the old file or the new one. `rebuild` gives the same About you facts as before (ME-R111).
Proves: Unit: vam-memory::store::{an_earlier_file_takes_the_new_scope, the_change_keeps_facts_pins_vectors_and_order, a_crash_during_the_change_leaves_the_old_file, no_file_holds_the_words_after_a_shared_fact_is_forgotten}, vam-memory::rebuild::about_you_facts_replay_the_same
Status: met

**ME-R316** WHEN either process logs or records an event about a shared fact, a share card or pins that were left out THE
SYSTEM SHALL write ids, counts and causes only, never the words. The card itself holds them, as any card does. (Extends
MB-R21, ME-R117.)
Proves: Unit: vam-memory::store::shared_words_are_never_logged, vam-orchestrator::security::the_share_card_logs_ids_only, vam-orchestrator::hook_context::pins_left_out_are_logged_without_words
Status: met

## Scenarios

All are new, `needs: process`, and start `pending`. "Finds" means a new thread's `memory` call with kind `personal`.

| New scenario | Given | When | Then |
|---|---|---|---|
| `a-shared-fact-is-found-by-another-agent` | Two agents of one person with memory | The first saves "Reply in German" as `about_you` | A card shows the words with `alwaysOffered: false`. While it waits, no file of the service holds them (`broker-files-lack`). After Allow the second agent finds the fact with scope `about_you` |
| `a-denied-share-saves-nothing` | As above | The person denies the card | The run goes on, and neither agent finds the words |
| `sharing-a-saved-fact-leaves-one-copy` | A personal fact | The agent saves it in other words as `about_you` with `replaces`; Allow | The answer and the receipt name `about_you` saved and `personal` replaced; memory finds the new words and not the old |
| `one-card-covers-the-retry-after-a-similar-fact` | A personal fact | A share is allowed, answers `memory_similar:`, and comes again with `replaces` | The receipt counts one approval, and memory finds the new words only |
| `an-about-you-fact-never-reaches-another-member` | One member shared and pinned a fact | Another member uses the same agent, searches, and saves nearly the same words | No prompt or answer holds the first member's words, and the save isn't stopped |
| `a-shared-pin-is-only-in-the-prompt-of-agents-that-may-use-memory` | A shared, pinned fact; two more agents, one with a deny rule on `memory` | Each starts a chat | The first has the words under `## Pinned context`. The other has no such section and no `memory.brief` event |
| `always-allow-does-not-skip-the-share-card` | A released agent (`draft: false`) whose rule for `remember` is `ask` | It saves a personal fact and "Always allow" is pressed; it saves another; it shares one | The second save has no card. The share has one card, with `alwaysOffered: false` |

World: one new piece, `agent-that-asks-before-it-remembers` (`remember`: ask, `memory`: allow). `agent-that-remembers`,
`agent-with-every-tool-and-memory` (the second agent) and `agent-that-may-not-use-memory` exist. The broker pieces stay.
No existing scenario changes. All that use the memory service stay green, above all those of ME1,
`a-pinned-fact-is-in-the-next-threads-prompt`, `the-pinned-brief-rides-in-the-second-system-message`,
`a-shared-app-brief-holds-only-space-facts` (its App has memory on), `a-shared-app-run-cannot-reach-personal-memory`,
`app-memory-is-off-by-default-and-read-only-when-on` and `remember-asks-after-the-run-reads-flagged-text`. Unit only:
schedules and shared Apps, flagged text with a share, files of an earlier version, crashes.

## Build notes

- **ME-R313.** The hook runs before the session and its tool rows exist (`api/run_start.rs`), and `resolve_session_policy`
  reads the session. So work from the agent version and `memory_tool::catalog_entry()`, or ask the hook after the session is
  made. `targets_for_agent` gives the row, but not what an attached (`permissions.advanced`) or older policy decides.
- **ME-R307, ME-R317.** The gate takes the call before the policy's own suspend. `ask_person` does this by tool name; here
  match the catalog entry and the scope, in `choice_use::ask_kind` too, so that no "Always" is offered or read. Use up the
  grant as `ask_person` does, and move it, not copy it, when a run resumes in another session (`copy_session_hitl_grants`).
- **ME-R315.** `facts` has a `CHECK` on `scope`, so migration 6 builds it anew: in `rowid` order, with its three indexes.

## Release notes

- **Order.** vamd first, or both together as `vam upgrade` does: the card is vamd's part. This version of the
  service must never run with an earlier vamd, so going back means both.
- **Approval.** The manifest doesn't change. The tool text is stored when the service is registered, so the registration
  that ME1 needs covers this too if both reach the node together; otherwise register again. After a change of `max_facts.about_you` to or from 0, register again.
- **Guest image.** It changes, for the texts of ME-R311 only. **Rules file.** The new key is optional.
- **Pins.** Agents that may not use `memory`, or must ask first, start with no pinned facts. That includes an agent
  with no rules of its own, whose built-in policy doesn't name `memory`: allow `builtin:memory` to give it pins.
- **Going back** to an earlier version needs a copy of the service's state folder from before, and a rules file without the key.

## Docs and trackers to change (in the build, not here)

- `docs/src/content/docs/hosted/memory.md`: the list, the card, sharing and stopping, the key, whose pins a run gets. Also
  `hosted/overview.md`, `runtime/tools.md`, `security/run-receipt.md`, `security/permissions.md` and `integrations/apps.md`.
- `assistant.md`: the ME3 row and its team checklist. Spec change rows in `4-`, `5-`, `6-` and `10-*.md` for the ids.

## Beyond the design

| # | What | Kind |
|---|---|---|
| 1 | A save to either list is compared with both. So an agent that may save but not search can see up to three similar About you facts (ME-R303). | Owner's choice |
| 2 | One approved card also covers one retry with `replaces` or `keep_both`, right after `memory_similar:`. The card can't name the fact that then goes (ME-R308). | Owner's choice |
| 3 | Forgetting, pinning, unpinning and stopping to share need no card. So any agent of the person with `remember` can do it when asked (ME-R306). | Owner's choice |
| 4 | A shared App whose memory switch is off gets no pins, Space pins included (ME-R313). | Owner's choice |
| 5 | An agent whose rule for `memory` is "ask" gets no pins, also when the person saved "Always allow" for it (ME-R313). | Owner's choice |
| 6 | Sharing a fact removes the message it came from from memory, as every replace does. The chat keeps it (ME-R305). | Owner's choice |
| 7 | Moving a fact adds one to the other list, so `memory_full:` is possible there, for the cap and for the ten pins. A fact that is no longer shared belongs to the agent that made the call (ME-R305). | Detail |
| 8 | One copy means one in the caller's two lists. Another agent's personal list can hold the same words; the caller can't see that list (ME-R304). | Detail |
| 9 | vamd knows neither the service's checks nor a replaced fact's pin. So a share that the service then refuses, or knows already, has shown its card (ME-R307). | Detail |
| 10 | With `about_you: 0` only forget works on a stored fact. `pin`, `unpin` and `replaces` answer `memory_not_found:` (ME-R301). | Detail |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-28 | ME-R307 | A | the build |  | The card also escapes characters that don't show or that turn a line. |
| 2026-12-28 | ME-R313 | A | the build |  | The hooks run after the session is made, and a start that fails there or is dropped marks run and session failed. |
| 2026-12-29 | ME-R300 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | A person's own calls carry the stamped person and, for all agents, the value `urn:vam:host:me`, which never makes a list of its own (ME-R519, `spec/features/memory/13-memory-routes.md`). |
| 2026-12-29 | ME-R301 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | While `max_facts.about_you` is 0 the person's own list still shows About you facts and can delete them, but takes no change (ME-R507, ME-R512). |
