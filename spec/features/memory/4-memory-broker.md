---
feature: memory
code: MB
lane: memory
phase: M4
title: Memory broker and rules (event log)
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_on: 2026-12-07 (VAM #328, a7ba726)
approved_by: coordinator on Roshan's behalf (standing fast-track rules, 2026-12-07), open questions 2, 4, 7, 8, 9 as recommended
approved_on: 2026-12-07
design: design/memory-personal.md (sections 3 to 8, 11, 12) and design/memory-broker.md (sections 3.1, 3.2, 4, 6, 7, Decisions); memory-broker.md wins where they differ
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 6, personal memory is person x agent, extended by Space scope (scope Q5); keyed from host-stamped CallerContext only.
  - Agent-runtime 17, memory is the first-party broker vam.memory; M4 declares no hook (OnRequest is M6).
  - Agent-runtime 22, brokers/vam-memory is its own process over HSP; depends on vam-spec and shared libraries, never on vam-orchestrator.
  - Agent-runtime 24, memory holds only what a person said; facts about VAM stay live in vamd.
  - Agent-runtime 25, the broker will own embeddings; M4 has none (keyword search only, no egress, no secret).
  - Memory tracker 5, no new API route or proto change; recall is a host-only export marked by a manifest label (P2).
---

# M4: Memory broker and rules (event log)

Notes: paths are `feat/memory` at `ff009bf`. Builds on M1 (`1-context-contract.md`). Error codes are
typed tool-error prefixes, as in M1. "Scope key" is (tenant, user, agent) for personal and (tenant,
Space) for space. "Chars" means Unicode characters (`chars().count()`), not bytes.

## Intent

A new first-party broker `vam.memory` keeps facts a person told an agent, per person x agent and per
Space, as an append-only event log in its own SQLite, one file per tenant. The model saves, forgets
and pins facts with the broker tool `remember`, checked by locked rules in code and the node's rules
file. `recall` is a keyword search vamd alone may call; vamd hides it from the model and refuses a
model call to it. `vam node init --broker memory` installs it.

## Out of scope

- vamd forwarding `memory` kinds `personal` and `space`, `app_id` stamping, the ask card after
  flagged text, map lines and receipt lines (M5). Nothing in M4 calls `recall` except tests.
- The pinned brief through `OnRequest` (M6); benchmark (M7); episodic `ingest` (M8).
- Embeddings, egress config, vectors (M9); strength scoring, tiers, daily sweep, purge (M10);
  similar-fact check and `replaces` (M11); erase hook, re-embed (M12); external vector stores (M13);
  review run (M14); app pages or Undo.
- New routes, proto messages or fields, card types; any change to the `memory` tool.

## Requirements

**MB-R1** WHEN `vam-memory-broker manifest` runs THE SYSTEM SHALL print the manifest: `brokerId
vam.memory`, first-party, no secret bindings, no egress domains, no hooks, `identityRequirement
{tenantId, userId, agent}`, tools `remember` (`SIDE_EFFECT_CLASS_MUTABLE_LOCAL`, effect
`EFFECT_CLASS_IDEMPOTENT`) and `recall` (`SIDE_EFFECT_CLASS_READ_ONLY`), and label
`"vam.host_only": "recall"`; the crate is `brokers/vam-memory` and serves HSP on a Unix socket.
Proves: node-init-installs-and-registers-the-memory-broker; Unit: vam-memory::manifest::{equals_the_e2e_piece_manifest, list_tools_side_effects_equal_the_manifest}
Status: met

**MB-R2** WHEN `vam node init --broker memory` runs THE SYSTEM SHALL install and register the broker
as it does web, schedule and notify: argument file `/etc/vam/broker-memory.env` (paths and flags
only: `--socket`, `--state-dir /var/lib/vam/brokers/memory`, `--rules /etc/vam/memory-rules.yaml`),
state dir `0700`, no gateway, `PUT /v1/hosted/brokers` with the printed manifest, unchanged on a
re-run; it writes no rules file.
Proves: node-init-installs-and-registers-the-memory-broker
Status: met

**MB-R3** WHEN the broker starts THE SYSTEM SHALL use the compiled VAM defaults (design-personal §5:
`retention_days_unused: 90`, `max_facts {personal: 200, space: 200, pinned: 10}`) if the rules file
is absent, and otherwise the file alone, replacing the defaults whole.
Proves: Unit: vam-memory::rules::{absent_file_uses_the_defaults, a_file_replaces_the_defaults_whole}
Status: met

**MB-R19** WHEN the rules file does not parse, misses a key, has an unknown key, has a `version` other
than 1, a `max_facts` value outside 1 to 10000 or a `retention_days_unused` outside 1 to 3650 THE
SYSTEM SHALL stop the broker before it listens, exit non-zero and log the file and line, with no
fallback to the defaults.
Proves: Unit: vam-memory::rules::bad_files_are_refused_with_the_line, vam-memory::serve::a_bad_rules_file_stops_the_broker_before_it_listens
Status: met

**MB-R4** WHEN the broker writes memory THE SYSTEM SHALL append events (`added`, `retired`, `pinned`,
`unpinned`) to the tenant's own database `<state-dir>/tenants/<tenant_id>.db` (dir `0700`, file
`0600`), each with a ULID, tenant, scope key, valid-from (equal to the recorded time in M4) and
recorded time, and never update or delete an event.
Proves: Unit: vam-memory::store::{events_are_never_updated_or_deleted, tenants_get_separate_files}
Status: met

**MB-R28** WHEN the broker saves a fact THE SYSTEM SHALL keep its text out of every event (events
carry the fact id and a SHA-256 of the text) and store the text in one `fact_texts` row per fact in
the same transaction, so a later purge or erase can delete every copy of the words while the event
log stays append-only; a rebuild treats a fact whose `fact_texts` row is gone as purged.
Proves: Unit: vam-memory::store::{events_never_hold_fact_text, rebuild_skips_a_fact_whose_text_row_is_gone}
Status: met

**MB-R20** WHEN the broker appends events THE SYSTEM SHALL update, in the same transaction, the
derived `facts` table (id `f_<ULID>`, scope, user id, agent URN for personal, Space id for space,
text, category, lobe, pinned, source `said`, run id, thread id, valid-from, recorded, last_used,
strength, retired at, retired why) and its FTS5 index, so a failure leaves all of a write or none.
Proves: Unit: vam-memory::store::{one_transaction_per_write, a_failure_mid_save_leaves_no_event_and_no_fact}
Status: met

**MB-R21** WHEN the broker logs THE SYSTEM SHALL never write fact text or recall query text to its log.
Proves: Unit: vam-memory::store::fact_text_is_never_logged
Status: met

**MB-R5** WHEN `vam-memory-broker rebuild --state-dir <dir>` runs THE SYSTEM SHALL refuse while the
broker holds the state lock, and otherwise drop and replay each tenant's derived `facts` table and
FTS5 index from the log, giving the same rows and search answers as before except `last_used`, which
becomes the later of the rebuild time and the fact's newest event time, so no fact retires because of
a rebuild.
Proves: Unit: vam-memory::rebuild::{replay_equals_the_live_tables, refused_while_the_broker_runs, rebuild_does_not_retire_a_recently_used_fact}
Status: met

**MB-R6** WHEN `remember` is called for any action THE SYSTEM SHALL first apply the locked gate, which
no rules file can loosen, answering `memory_scope_refused:` with the reason when `run_source` is not
empty (no person present), when `app_id` is not empty and the action is `scope: personal` or on a
personal fact, when `app_id` is not empty and `shared_app_memory` is false, or when the tenant,
user, agent (personal) or Space (space) the scope needs is empty. For forget, pin and unpin the scope
is that of the found fact (MB-R11).
Proves: Unit: vam-memory::gate::{no_save_with_no_person_present, personal_is_refused_in_a_shared_app, space_in_a_shared_app_follows_the_rules_file, missing_scope_ids_are_refused}
Status: met

**MB-R7** WHEN `vam_spec::vamfile_lite::looks_like_secret` accepts the whole text to save (for PEM
blocks) or any whitespace-split word of it with surrounding punctuation trimmed THE SYSTEM SHALL
answer `memory_refused: no secrets (locked rule)` and store nothing.
Proves: the-assistant-remembers-a-preference-and-forgets-it-on-request; Unit: vam-memory::gate::secret_shaped_text_is_refused
Status: met

**MB-R8** WHEN a save passes the locked gate THE SYSTEM SHALL answer `memory_refused:` naming the rule
when the trimmed text is over 300 chars (locked), the category is in `must_not` (named `must_not:
<category>`) or not in `may` (named `may`), or `scope` is `space` and `space_memory` is false.
Proves: Unit: vam-memory::rules::{text_over_300_chars_is_refused, categories_follow_may_and_must_not, space_scope_follows_space_memory}
Status: met

**MB-R9** WHEN a save `{text, category, scope: personal | space, pin?}` passes both gates THE SYSTEM
SHALL append `added` (and `pinned` when `pin` is true), set lobe `correction` or `current_work` when
the category has that name and `profile` otherwise, take run id and thread id from the request and
scope ids from CallerContext only, and answer `Remembered f_<ULID>`; a live fact with the same trimmed
text in the same scope key answers its own id and appends nothing, except that `pin: true` on an
unpinned one appends `pinned` (subject to MB-R10's pinned cap).
Proves: the-assistant-remembers-a-preference-and-forgets-it-on-request; Unit: vam-memory::remember::{lobe_comes_from_the_category, exact_duplicate_returns_the_live_id, a_duplicate_with_pin_pins_the_live_fact}
Status: met

**MB-R10** WHEN a save that is not an exact duplicate (MB-R9 runs first) would pass
`max_facts.personal` or `max_facts.space` live facts in its scope key, or a pin would pass
`max_facts.pinned`, THE SYSTEM SHALL answer `memory_full:` naming the cap and append nothing.
Proves: Unit: vam-memory::remember::{caps_answer_memory_full, a_duplicate_at_the_cap_answers_its_id}
Status: met

**MB-R11** WHEN `remember` is called with `{forget: id}`, `{pin: id}` or `{unpin: id}` THE SYSTEM SHALL
act only on a live fact in the caller's scope key (personal: same tenant, user and agent; space: same
tenant and Space, whichever person's run it is), append `retired` (why `forgotten`), `pinned` or
`unpinned` (none when already in that state) and answer `Forgot`, `Pinned` or `Unpinned f_<id>`; any
other id (unknown, retired, another person's, agent's or Space's) answers the same `memory_not_found:`.
Proves: the-assistant-remembers-a-preference-and-forgets-it-on-request; Unit: vam-memory::remember::{another_scopes_fact_answers_like_a_missing_one, anyone_in_the_space_may_forget_a_space_fact}
Status: met

**MB-R12** WHEN `remember` has none or more than one of `text`, `forget`, `pin`, `unpin`, an empty
trimmed `text`, a `text` without `category` or `scope`, an unknown `scope`, or a value of the wrong
type THE SYSTEM SHALL answer `memory_bad_request:` and append nothing.
Proves: Unit: vam-memory::remember::bad_arguments_are_refused
Status: met

**MB-R13** WHEN a `remember` Invoke carries an `idempotency_key` already recorded for the same
(tenant, scope key, key) THE SYSTEM SHALL answer the result string stored with that call's event and
append nothing; the same key in another scope key is a new call, and a refused call records no key.
Proves: Unit: vam-memory::remember::{a_retry_with_the_same_key_appends_nothing, the_same_key_in_another_scope_does_not_replay}
Status: met

**MB-R14** WHEN the broker answers ListTools THE SYSTEM SHALL build the `remember` description and
input schema from the rules in force: the `must` lines, `may` as the `category` enum, the `must_not`
categories, the 300-char limit, `scope` `personal` (and `space` only when `space_memory` is true),
and the forget, pin and unpin forms.
Proves: Unit: vam-memory::tools::remember_description_follows_the_rules_file
Status: met

**MB-R15** WHEN vamd invokes `recall {scope, query, limit}` THE SYSTEM SHALL take the tenant file and
every id of the scope key from CallerContext only, the `scope` argument choosing only `personal` or
`space`, and apply the locked gate of MB-R6 except the `run_source` rule (reading needs no person).
Proves: Unit: vam-memory::recall::scope_comes_from_the_caller_only
Status: met

**MB-R22** WHEN `recall` searches THE SYSTEM SHALL match live facts of the scope key with FTS5 on any
query word, each word quoted so no FTS syntax passes, ordered by bm25 then newest; lobe, last_used
and strength do not change the order.
Proves: Unit: vam-memory::recall::{retired_facts_are_never_returned, query_words_cannot_inject_fts_syntax}
Status: met

**MB-R23** WHEN `recall` answers THE SYSTEM SHALL return
`{"facts":[{"id","text","category","date","pinned"}],"more"}`, `date` being the valid-from as an
ISO 8601 date, at most `limit` facts and within 4 KB by dropping whole facts and setting `more`.
Proves: Unit: vam-memory::recall::answers_fit_4_kb
Status: met

**MB-R24** WHEN `recall` returns facts and the call's `run_source` is empty THE SYSTEM SHALL set
`last_used` on those facts to now; a call with a `run_source` changes nothing.
Proves: Unit: vam-memory::recall::only_a_person_run_refreshes_last_used
Status: met

**MB-R25** WHEN `recall` has a missing or unknown `scope`, a `query` empty or over 500 chars, a `limit`
outside 1 to 10 (default 5), or a value of the wrong type THE SYSTEM SHALL answer `memory_bad_request:`.
Proves: Unit: vam-memory::recall::bad_arguments_are_refused
Status: met

**MB-R16** WHEN a remember or recall call reaches a scope key THE SYSTEM SHALL first retire (why
`unused`) that key's unpinned live facts whose `last_used`, or recorded time when never used, is older
than `retention_days_unused` days; pinned facts never retire this way (design-broker §7 Q5, §3.3
floors).
Proves: Unit: vam-memory::store::{unused_facts_retire_after_the_retention_days, pinned_facts_never_retire_as_unused}
Status: met

**MB-R17** WHEN an approved manifest carries label `vam.host_only` (comma-separated export names) THE
SYSTEM SHALL leave those exports out of the session tool catalog, the seeded hosted skill, the
permissions view and every model tool list.
Proves: recall-is-never-offered-to-the-model; Unit: vam-orchestrator::hsp_store::host_only_exports_stay_out_of_the_catalog
Status: met

**MB-R26** WHEN the model calls an export its broker's approved manifest names in `vam.host_only` THE
SYSTEM SHALL refuse it in `host_tools.rs::invoke_hosted_tool` as not in the catalog, without dialing
the broker; vamd's own call through `hsp_registry::invoke_admitted` still works.
Proves: recall-is-never-offered-to-the-model; Unit: vam-orchestrator::host_tools::a_model_call_to_a_host_only_export_is_refused
Status: met

**MB-R27** WHEN a broker registers with a `vam.host_only` label naming a tool the manifest does not
export THE SYSTEM SHALL refuse the registration.
Proves: Unit: vam-orchestrator::hsp_registry::host_only_label_must_name_declared_tools
Status: met

**MB-R18** WHEN M4 ships THE SYSTEM SHALL describe the broker in `docs/src/content/docs/hosted/memory.md`:
install, rules file and defaults, locked rules, `remember`, errors, `rebuild`, and that a forgotten
fact's text stays in the tenant file until purge arrives (M10, M12).
Proves: Unproven (docs only; the docs build checks the page)
Status: met

## Scenarios to add (pending)

- `the-assistant-remembers-a-preference-and-forgets-it-on-request`: an agent with
  `builtin:remember: allow` and the `memory-broker` piece; the mock calls `remember {text: "Reply in
  German", category: preference, scope: personal}` (result `Remembered f_`), then `remember` with an
  `sk-` key of at least 20 chars in the text (`memory_refused: no secrets`), then `{forget:
  "{{last:f_}}"}` (`Forgot f_`), then the same forget again (`memory_not_found:`).
- `recall-is-never-offered-to-the-model`: an agent with tools `default: allow` and the
  `memory-broker` piece; the control step answers "recall absent" only when `offersTool: remember`
  holds and `offersTool: recall` does not; then the mock calls `recall` and the tool result is an
  error, not facts.
- `node-init-installs-and-registers-the-memory-broker`: as
  `node-init-installs-and-registers-the-brokers-asked-for` with `--broker memory`,
  `copyBins: [vam-memory-broker]`, `cleanupBrokers: [vam.memory]`; `etc/vam/broker-memory.env`
  exists, `done broker vam.memory: registered`, a re-run is unchanged.

## Build notes (no behaviour change)

- Mirror `brokers/vam-schedule`: `manifest.rs` const and its e2e-piece test, `serve.rs`, `state.rs`
  lock and private modes, `store.rs` migrations by `user_version`, and a `clock.rs` seam like
  `brokers/vam-schedule/src/clock.rs` (`Clock`, `SystemClock`, `TestClock`) so the 90-day retire
  (MB-R16), the rebuild rule (MB-R5) and `last_used` (MB-R24) are unit-testable without sleeping.
- New files: `brokers/vam-memory/` (binary `vam-memory-broker`), `e2e/world/memory-broker.yaml`,
  `docs/src/content/docs/hosted/memory.md` (plus its sidebar entry in `docs/astro.config.mjs`).
- New dependencies: the `ulid` crate is new to the workspace (add to root `Cargo.toml`); `chrono` as
  `vam-schedule` uses it; workspace `rusqlite` (`bundled`, which compiles FTS5 in). Tenant id check:
  `vam_telemetry::TenantId::new` (1 to 64 ASCII alphanumerics, `-`, `_`), or a local copy of that
  rule if the dependency pulls too much into the broker.
- MB-R17 filters in `list_hsp_catalog_entries`, `seed_hsp_skills` (`hsp_store.rs:426`, `:481`) and
  `permissions_view.rs:739` by the approved label, as `manifest_is_web` (`hsp_registry.rs:29`) reads
  `vam.capability`. MB-R26 checks the same label in `invoke_hosted_tool` (`host_tools.rs:3659`)
  right after the approval lookup. MB-R27 checks in `register_admitted` (`hsp_registry.rs:162`).
  M5's Invoke of `recall` goes through `invoke_admitted` (`hsp_registry.rs:280`), which needs only
  the manifest export.
- `crates/vam-cli/src/cmd/node_broker.rs`: add `Broker::Memory` (name `memory`, id `vam.memory`,
  binary `vam-memory-broker`). `has_state()` is `!matches!(self, Broker::Web)`, so Memory already
  gets its state dir created `0700` (`:591`). `broker_args` matches per broker, so Memory needs its
  own arm: `--state-dir` and `--rules`, never `--gateway-socket`. vamd returns a gateway socket only
  when `needs_gateway` holds (`:388`), which the memory manifest does not, so the gateway rewrite at
  `:669` never fires for it.
- `IdentityRequirement` has no Space field, so the broker checks `space_id` itself (MB-R6).
- Release: M4 must not release without M5 (shared-App `app_id` stamping lands in M5); the lane ships
  in one combined release.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | MB-R1, MB-R17 | A | coordinator 2026-12-07 | spec | Manifest labels are one map per broker, so `vam.host_only` names its exports as a comma-separated value; no proto change. |
| 2026-12-07 | MB-R11, MB-R12 | A | coordinator 2026-12-07 | spec | Settled details the design left open: `Forgot`/`Pinned`/`Unpinned` answers; `memory_bad_request:` reused from M1 for malformed calls. |
| 2026-12-07 | MB-R5, MB-R16 | A | coordinator 2026-12-07 | spec | No sweep until M10: unused facts retire lazily when their scope is touched; `last_used` is not in the M4 log, so a rebuild sets it to the later of rebuild time and newest event time; pinned facts are exempt. |
| 2026-12-07 | MB-R19 | A | coordinator 2026-12-07 | spec | Validation ranges chosen by spec author, approved by coordinator 2026-12-07: `version` 1, `max_facts` values 1 to 10000, `retention_days_unused` 1 to 3650; caps default to the design's rules file (200, 200, 10, 90 days). |
| 2026-12-07 | MB-R1, MB-R24 | A | coordinator 2026-12-07 | spec | `recall` is declared `READ_ONLY` though it updates `last_used` bookkeeping (no fact or event changes). |
| 2026-12-07 | all | A | coordinator 2026-12-07 | spec | M4 must not release without M5 (shared-App `app_id` stamping lands in M5); releases are one combined release anyway. |
| 2026-12-07 | MB-R28 (new), MB-R4, MB-R20 | B | coordinator 2026-12-07 (relaying #320 review; Roshan's standing rules) | n/a | Fact text kept out of events in a `fact_texts` table so purge and erase can remove the words (CodeRabbit on #320). |
| 2026-12-07 | MB-R2 | A | orchestrator 2026-12-07 | n/a | The node bundle (release build and package scripts and their tests) carries `vam-memory-broker`, so `vam node init --broker memory` works from a bundle. |
| 2026-12-07 | MB-R7 | A | orchestrator 2026-12-07 | n/a | The secret check also tries each untrimmed word and pieces split on `= : , ; " ' ( ) [ ] { } < >`, so `key=sk-...` is caught. |
| 2026-12-07 | MB-R12 | A | orchestrator 2026-12-07 | n/a | Unknown argument keys on `remember` are ignored (ids in arguments are never read); only wrong types of known keys are `memory_bad_request:`. |
| 2026-12-07 | MB-R13, MB-R20 | A | orchestrator 2026-12-07 | n/a | Idempotency results live in an `idempotency(scope_key, key, result, event_id, recorded)` table written in the event's transaction; not derived, untouched by rebuild; pruned with M10. |
| 2026-12-07 | build note | A | orchestrator 2026-12-07 | n/a | The broker runs one call at a time (one mutex) so a check and its write cannot interleave. The e2e mock gains `unoffered: true` (test only) so S8 can send a call the model was never offered. |
| 2026-12-27 | MB-R1, MB-R4, MB-R9 to MB-R12, MB-R14, MB-R20, MB-R21, MB-R24, MB-R28 | B | Roshan (ME1 spec) | ME1 | `replaces`, `keep_both` and `memory_similar:`; a gone fact's words are removed and its event loses hash and category; schedule and report reads count as use; a fourth tool, `erase` (ME-R100 to ME-R117, `spec/features/memory/10-repairs.md`). |
| 2026-12-27 | MB-R6, MB-R9, MB-R20 | B | Roshan (ME3 spec) | ME3 | About you is a third scope, one list per person with no agent in its key; it is never reached from a shared App, and a write needs a person present (ME-R300, ME-R304). |
| 2026-12-27 | MB-R3, MB-R8, MB-R10, MB-R19 | B | Roshan (ME3 spec) | ME3 | Optional rules key `max_facts.about_you` (0 to 10000, default 100); 0 turns the list off (ME-R301). |
| 2026-12-27 | MB-R14 | B | Roshan (ME3 spec) | ME3 | `remember` offers and explains the scope `about_you` while it is on (ME-R302). |
| 2026-12-27 | MB-R11 | B | Roshan (ME3 spec) | ME3 | Any agent of the person may forget, pin or unpin an About you fact (ME-R306). |
| 2026-12-27 | MB-R15, MB-R22, MB-R23 | B | Roshan (ME3 spec) | ME3 | A `personal` recall ranks the About you facts with the agent's own, and each fact carries its `scope` (ME-R310). |
| 2026-12-29 | MB-R1 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | A fifth tool, `suggest`, read only and in `vam.host_only` (ME-R403, `spec/features/memory/12-memories-with-the-message.md`). |
| 2026-12-29 | MB-R24 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | `suggest` writes nothing, and being shown is not use (ME-R404). |
| 2026-12-29 | MB-R21 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | Logs about a search or a note hold ids, counts, times and causes only (ME-R416). |
| 2026-12-29 | MB-R1 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | Two more tools, `list` (read only) and `change`, both in `vam.host_only`, and `erase` gets forms for a person's own memories (ME-R519, `spec/features/memory/13-memory-routes.md`). |
| 2026-12-29 | MB-R13 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | `change` and `erase` by id or list keep the key too, also for a call that changed nothing, and the digest of a change goes with the fact it made (ME-R517). |
| 2026-12-29 | MB-R21 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | Logs and traces of a memory route hold ids, counts, times and causes only, and the request address without its query (ME-R521). |

## Open questions (each with a recommended answer)

1. **Which tenant file a call uses.** Decided (coordinator for Roshan, 2026-12-07):
   `CallerContext.tenant_id` (vamd's node tenant, `local` by default), checked by the `TenantId`
   character rule, else `memory_scope_refused:`.
2. **How `remember` is offered.** Recommended: like every broker tool, by the agent's tool policy
   (`builtin:remember`); being `MUTABLE_LOCAL` it asks under `default: ask`. The Squrell PA gains an
   allow rule with M5 (marketplace), not in M4.
3. **Shared-App runs before M5.** Decided (coordinator for Roshan, 2026-12-07): M4 must not release
   without M5; one combined release, so no build keys a shared-App save as personal to the App.
4. **Forget keeps text until purge.** Recommended: accept for M4 (retired facts are never returned)
   and say so in the docs (MB-R18); tombstone purge comes with M10/M12 before any "erased" claim.
5. **`last_used` after a rebuild.** Decided (coordinator for Roshan, 2026-12-07): the later of
   rebuild time and newest event time, so nothing retires because of a rebuild; the design's
   `hits_daily` event arrives in M10.
6. **Caps.** Decided (coordinator for Roshan, 2026-12-07): the design's rules-file defaults only
   (personal 200, space 200, pinned 10, 90 days unused); no extra ceilings beyond the MB-R19
   validation ranges.
7. **`must_not` by content.** No model runs in the broker, so it is enforced by category only and
   told to the model in the description. Recommended: accept.
8. **Strength in M4.** Recommended: stored as NULL until M10 sets S0.
9. **Binary name.** Recommended: `vam-memory-broker` (`vam-memory-broker rebuild` is the tracker's
   `vam-memory rebuild`), like the other brokers.
10. **Who may forget, pin or unpin a Space fact.** Decided (coordinator for Roshan, 2026-12-07):
    allowed for any person whose run is in that Space (MB-R11).
11. **Secret check.** Decided (coordinator for Roshan, 2026-12-07): `looks_like_secret` on each
    trimmed word and on the whole text only; no keyword-followed-by-value heuristic in M4.

No requirement needs a new route, proto change or locked-decision change.
