---
title: Memory Broker
description: The first-party memory broker (vam.memory) keeps the facts a person told an agent, per person and agent and per Space, in an append-only log on the node, checked by locked rules and the operator's rules file.
status: shipped
proves:
  - the-assistant-remembers-a-preference-and-forgets-it-on-request
  - the-assistant-recalls-a-personal-preference-in-a-new-thread
  - space-memory-is-shared-within-its-space-only
  - a-shared-app-run-cannot-reach-personal-memory
  - brokers/vam-memory/src/remember.rs::answers_name_the_scope
  - brokers/vam-memory/src/remember.rs::an_exact_duplicate_names_its_scope_and_says_already_saved
  - brokers/vam-memory/src/gate.rs::no_save_with_no_person_present
  - brokers/vam-memory/src/gate.rs::personal_is_refused_in_a_shared_app
  - brokers/vam-memory/src/gate.rs::secret_shaped_text_is_refused
  - brokers/vam-memory/src/remember.rs::another_scopes_fact_answers_like_a_missing_one
  - brokers/vam-memory/src/remember.rs::a_retry_with_the_same_key_appends_nothing
  - brokers/vam-memory/src/recall.rs::scope_comes_from_the_caller_only
  - brokers/vam-memory/src/recall.rs::answers_fit_4_kb
  - brokers/vam-memory/src/recall.rs::only_a_person_run_refreshes_last_used
  - brokers/vam-memory/src/rules.rs::categories_follow_may_and_must_not
  - brokers/vam-memory/src/store.rs::unused_facts_retire_after_the_retention_days
  - brokers/vam-memory/src/store.rs::events_never_hold_fact_text
  - brokers/vam-memory/src/rebuild.rs::replay_equals_the_live_tables
---

`vam.memory` is a first-party HSP broker (package `vam-memory`, binary `vam-memory-broker`, source in `brokers/vam-memory`). It keeps facts a person told an agent, so a later conversation can use them. It holds only what a person said: nothing about how VAM works, and nothing an agent worked out alone.

## Tools

| Tool | Side effect | Who calls it |
|---|---|---|
| `remember` | Local write, idempotent | The model, when its agent's policy allows `builtin:remember`. |
| `recall` | Read only | `vamd` alone, from M5 (the `memory` tool's personal and Space kinds). The manifest names it in the label `vam.host_only`, so `vamd` never offers it to a model and refuses a model call to it. |

The manifest is first party tier, needs no secrets, names no egress domains, declares one hook (`OnRequest`, not required; see [The pinned brief](#the-pinned-brief)), and requires the tenant, user and agent identity. `vam-memory-broker manifest` prints it.

## Install

```bash
sudo ./vam node init --broker memory
```

This writes `/etc/vam/broker-memory.env` with paths and flags only (`--socket`, `--state-dir /var/lib/vam/brokers/memory`, `--rules /etc/vam/memory-rules.yaml`), creates the state directory with mode `0700`, and registers the manifest. A re-run changes nothing. It does not write a rules file. See [Overview](/hosted/overview/) for how `node init` installs a broker.

The broker takes `--socket`, `--state-dir` and `--rules`. `RUST_LOG` sets the log filter. One process may use a state directory: it holds an exclusive lock, and a second broker on the same directory exits.

## Where facts live

Each tenant has its own SQLite file, `<state-dir>/tenants/<tenant>.db`, mode `0600`. The file holds:

* **An event log**, append-only (the database refuses an update or a delete): `added`, `retired`, `pinned` and `unpinned`, each with a ULID and the time. An event holds the fact's id and a SHA-256 of its text, never the text.
* **The text**, one row per fact in its own table, so the words can be removed on their own.
* **The facts** and a keyword index, derived from the log in the same transaction as each event.

`vam-memory-broker rebuild --state-dir <dir>` drops the derived tables and replays them from the log. It is refused while the broker runs. It gives the same facts and the same search answers, except `last_used`, which becomes the later of the rebuild time and the fact's newest event time, so no fact retires because of a rebuild.

A fact is scoped to a person and an agent (`personal`) or to a Space (`space`). The tenant, user, agent and Space always come from the context `vamd` stamps on the call. A model cannot name them, and an id in the arguments is ignored.

**Forgotten text stays in the tenant file.** `forget` retires the fact: it leaves every answer, but the text row stays in the file until purge and erase arrive. Do not say a forgotten fact is erased.

## The rules file

With no file, the broker uses these defaults. A file at `--rules` replaces them whole: every key is required and none may be unknown. A file that does not parse, misses a key, has an unknown key, or has a value out of range stops the broker at start and names the file and line. It never falls back to the defaults.

```yaml
version: 1
must:
  - Save only what the person said or corrected in this conversation.
may: [preference, correction, current_work, contact_style]
must_not: [health, money, other_people_private, government_id]
space_memory: true          # may facts be saved for a Space
shared_app_memory: false    # may a shared app use Space memory
retention_days_unused: 90   # 1 to 3650
max_facts:                  # each 1 to 10000
  personal: 200
  space: 200
  pinned: 10
```

The `remember` tool's description and input schema are built from these rules when the broker lists its tools: the `must` lines, `may` as the `category` choices, the `must_not` categories, the 300-character limit, `space` as a scope only when `space_memory` is true, and the forget, pin and unpin forms.

## Locked rules

No rules file can loosen these. A call that breaks one answers `memory_scope_refused:` (the gate) or `memory_refused:` (the text).

* **A person must be present to write.** `remember` is refused when the call carries a `run_source`, which means a triggered run with no person in the chat. `recall` does not need a person.
* **Personal memory is never used from a shared app.** A call with an `app_id` may not save a personal fact, nor forget, pin or unpin one.
* **A shared app uses Space memory only when `shared_app_memory` is true.**
* **The scope's ids must be stamped.** Tenant, user and agent for personal, the Space for space.
* **No secrets.** Text is refused as `memory_refused: no secrets (locked rule)` when it, as a whole or any word of it with punctuation trimmed, looks like a credential (an `sk-` or `ghp_` style key, an AWS key id, a Slack token, a PEM private key). Nothing is stored. A word joined to a label, as in `key=sk-...`, is checked on its own too.
* **At most 300 characters** per fact, counted as characters, not bytes.

## `remember`

One call does exactly one of these.

| Form | Arguments | Answer |
|---|---|---|
| Save | `text`, `category`, `scope` (`personal` or `space`), optional `pin: true` | `Remembered f_<id> (personal)` or `(space)` |
| Forget | `forget: id` | `Forgot f_<id> (<scope>)` |
| Pin | `pin: id` | `Pinned f_<id> (<scope>)` |
| Unpin | `unpin: id` | `Unpinned f_<id> (<scope>)` |

Every answer ends with the scope of the fact, so the model and the person can see where it went. A retry with the same idempotency key answers the stored text.

Order of checks for a save: the locked gate, the arguments, the secret check, then the rules (`must_not` category, a category outside `may`, `space` while `space_memory` is false), then the caps. The text is stored trimmed. The lobe is `correction` or `current_work` when the category has that name, `profile` otherwise.

* **Duplicates.** Saving a live fact's exact text, in the same scope, answers that fact's id and appends nothing, as `Remembered f_<id> (<scope>, already saved)`. With `pin: true` on an unpinned one it pins it, within the pinned cap, and answers the same text.
* **Caps.** A save that would pass `max_facts.personal` or `max_facts.space`, or a pin that would pass `max_facts.pinned`, answers `memory_full:` and appends nothing. A duplicate is checked before the caps.
* **Ids.** Forget, pin and unpin act only on a live fact of the caller: the same tenant, user and agent for a personal fact, or the same tenant and Space for a Space fact, whichever person's run it is. Any other id (unknown, already retired, another person's, another agent's or another Space's) answers the same `memory_not_found:`, so an answer never tells whether someone else's fact exists. Pinning a pinned fact or unpinning an unpinned one answers normally and appends nothing.
* **Retries.** A call that carries an idempotency key already recorded for the same tenant and scope answers what it answered the first time and appends nothing. The same key in another scope is a new call. A refused call records no key.

### Errors

| Prefix | Meaning |
|---|---|
| `memory_scope_refused:` | A locked gate rule: no person, a shared app, or missing ids. |
| `memory_refused:` | The text broke a rule: a secret, over 300 characters, a `must_not` or unlisted category, `space` while it is off. |
| `memory_full:` | A cap in `max_facts` is used up. |
| `memory_not_found:` | The id is not a live fact of the caller. The same text for every cause. |
| `memory_bad_request:` | None or more than one of `text`, `forget`, `pin` and `unpin`; empty text; text without `category` or `scope`; an unknown scope; a value of the wrong type. |
| `memory_unavailable:` | The store failed. The cause is in the broker's log. |

## `recall`

`vamd` calls `recall {scope, query, limit}` when the model uses the `memory` tool with `kind: personal` or `kind: space` (see [Tools](/runtime/tools/#memory)). `vamd` sends only those three arguments and the stamped context, and it passes the broker's answer on unchanged. The tenant file and every id of the scope come from the stamped context. The `scope` argument only chooses `personal` or `space`. The locked gate applies except the person rule.

* The search matches live facts of the scope on any word of `query`. Each word is quoted, so no search syntax gets through. Results are ordered by match quality, then newest first.
* The answer is `{"facts":[{"id","text","category","date","pinned"}],"more":bool}`, with `date` the day the fact was recorded. It holds at most `limit` facts (1 to 10, default 5) and fits in 4 KB: whole facts are dropped, never cut, and `more` is set.
* When the call has no `run_source`, the returned facts get `last_used` set to now. A call with a `run_source` changes nothing.
* A missing or unknown `scope`, an empty `query` or one over 500 characters, a `limit` outside 1 to 10, or a value of the wrong type answers `memory_bad_request:`.

## In a run

* **`personal`** is offered to a run only when it is not a shared App run. **`space`** is offered when the run has a Space. A shared App run is Space-only: its context carries the App id, so the broker refuses `scope: personal` for `remember` and `recall`, and Space memory only answers when `shared_app_memory` is true. `vamd` checks the same conditions again from the leased run when the call arrives.
* **A flagged run asks before it changes memory.** Once a run has read web or tool text that the security scan flagged, each `remember` call (save, forget, pin or unpin) stops on the usual approval card with the locked reason "a memory change after flagged web or tool text is confirmed each time", unless the person already allowed those exact arguments. A run that read nothing flagged saves with no card.
* **The receipt** lists the reads per kind and each saved or forgotten fact (id, action, scope), never the text or the query.

## The pinned brief

At run start `vamd` calls the broker's `OnRequest` hook, and the broker answers with the caller's pinned facts. The brief is not a search: it lists pinned facts only, newest first (by valid-from date, ties by id), one line each, `- f_<id> (<date>, personal|space): <text>`, under the line `Pinned facts (newest first):`. It is capped at 1 KB: whole facts only, and when some are left out a last line `+<n> older pinned facts not shown.` says how many.

* **Whose facts.** A run outside an App gets the person's personal facts for this agent, plus the Space facts when the run has a Space and `space_memory` is on. A shared App run gets Space facts only, and only when `shared_app_memory` is on. Every id comes from the stamped context. A scheduled or triggered run gets its owner's pins.
* **Read only.** The brief writes nothing: no event, no `last_used` change and no unused-fact retire pass.
* **Not required.** If the broker is stopped, slow or fails, `vamd` records `vam.v1.hsp.hook.degraded` and the run starts with no brief. With nothing pinned there is no block and no error.
* **In the prompt.** `vamd` fences the block as data and puts it in the system prompt under `## Pinned context`, before the memory map. What the person says in the task wins over it.
* **Kept for a parked run.** The fenced text is kept in one host-only row until the run ends, so a run resumed after an approval or a crash gets the same brief without calling the broker again. The row is deleted at every end state and when a Space is erased. Unpinning or forgetting a fact removes it from later briefs only. The brief text also reaches the host prompt store, which keeps the rendered system prompt.
* **The receipt** lists the fact ids of the brief, in order, in its `memory` block as `brief`.

## Unused facts

A fact nobody reads goes away. Every `remember` and `recall` call first retires, with the reason `unused`, the unpinned live facts of its scope whose `last_used` (or recorded time, when never used) is older than `retention_days_unused`. Pinned facts never retire this way. There is no background sweep: a scope is tidied when it is next used.

## Logs

The broker logs fact ids, tenant ids and outcomes. It never writes fact text or a recall query to its log.

## Not built yet

* Embedding search. Search is by keyword only; the broker makes no network calls and holds no secret.
* Strength scoring, tiers and a daily sweep. Purge and erase of retired text.
* Finding similar facts, `replaces`, and the review of what a run learned.
* The pinned brief in the model's context, and episodic memory.
