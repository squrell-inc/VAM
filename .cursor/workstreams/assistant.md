# Workstream: Assistant (memory, own sources, Teams)

```yaml
status: active
slug: assistant
current_phase: ME1
design: design/memory-every-agent.md, design/own-assistant.md, design/teams-connector.md
spec: spec/features/memory/, spec/features/assistant/ (and the same folders in vam-marketplace)
```

## Goal

Every agent remembers what a person tells it, the personal assistant fits its person, and agents work with Teams.
One lane, `feat/assistant`, in VAM, Squrell-App and vam-marketplace, with one release.

## Out of scope

As in the three designs and each spec.

## Locked decisions

As in the designs. Phases and their order are in the designs too.

## Phases

| Phase | What | Repo | Status |
|---|---|---|---|
| ME2 | All eight marketplace agents may search and save memory | vam-marketplace | verified 2026-12-27 (#51), not tagged |
| ME1 | Memory repairs: a correction replaces, a delete removes the words, a deleted Space takes its facts along | VAM | verified 2026-12-27 (#585, #586, #588), not released |
| TM1 | Teams permissions, open slots in an allowed address, and the pause for other people's words | VAM | verified 2026-12-27 (#587, #589, #593), not released |
| ME3 | About you: a list that a person shares with all their agents, after a card, and pins only for agents that may use memory | VAM | building, plan approved 2026-12-28 |

### Phase ME2: All eight listings may search and save memory

**Spec:** vam-marketplace `spec/features/memory/2-all-listings-may-remember.md` (ME-R200 to ME-R206)
**Plan:** one wave, one pull request; approved by the coordinator 2026-12-27, inside the owner's approved spec

| Check | Result |
|---|---|
| `bun test tests` | 165 pass alone (`09dba2e`, before Chores), 179 pass on the lane (`b4a0e2e`) |
| ME-R201, the eight `agent.json` compared with `main` `a3a172d` | 15 new rules and the settled text, nothing else |
| ME-R204, released rc.10 `vam`: `catalog validate .`, `connector validate .` | the same output before and after: 34 artifacts ok, 0 errors, 20 older warnings |
| ME-R205, real listings, node built from `v0.1.0-rc.10`, process guests, mock model | pass, see below |

ME-R205 in detail:

- Each of the eight: both tools offered, a preference saved with no card, found in a new chat with the same agent.
- The same search with another of the eight finds nothing.
- A schedule and a report turn of Squrell PA, and a hand-off to the Executive assistant: the save is refused with
  `memory_scope_refused:`, the search finds the earlier fact.
- Without the memory service: `remember` isn't offered, `memory` has no kind `personal`, all eight runs end well.

Not run: a real model (ME7), a microVM.

**At the release**

- [ ] Settle each listing's version. Squrell PA is 1.10.0 on the lane (1.9.0 is Chores); a release of 1.7.1 first is possible.
- [ ] Squrell PA waits for nodes with Chores. The other seven run on rc.10 nodes.
- [ ] Tag the eight listings one by one, each with a second owner's yes.

**Team checklist: ME2**

Setup: a node with the memory service (`vam node init --broker memory`), the listings updated, a new workspace.

1. Tell the Notion assistant "I like short answers". **See:** it says that it saved this, and shows no card.
2. Start a new chat with it and ask what it knows about how you like answers. **See:** it names the preference.
3. Ask the Box assistant the same. **See:** it doesn't know.

### Phase ME1: Memory repairs

**Spec:** `spec/features/memory/10-repairs.md` (ME-R100 to ME-R117), approved by the owner 2026-12-27
**Plan:** four waves, approved by the owner 2026-12-27

| Check | Result |
|---|---|
| The eight new scenarios and the 27 others that use the memory service, process guests, mock model | pass |
| `cargo test -p vam-memory --lib` | 212 pass |
| `cargo test -p vam-orchestrator --lib` for memory, host tools, suspend, app retention, broker store | pass |
| `cargo test -p vam-e2e`, `vam-e2e check`, clippy, `cargo fmt` | pass |
| A forget at 20,000 messages with 1536-number vectors (180 MB), release build | 1.3 s, goal 2 s |

Not run: a real model or embedding provider (ME7), a microVM, the other crates' tests, the smoke scenarios.

**At the release**

- [ ] The manifest has a fourth tool, so each node approves the memory service once more (`vam upgrade` does it).
- [ ] The first start cleans each tenant's file once and needs free disk space of about the largest file.
- [ ] Going back needs a copy of the service's state folder from before.

**Left for later (M12)**

- A delete rewrites the tenant's whole file while other calls wait, so it takes longer as the file grows.
- Spaces deleted before the upgrade keep their facts: vamd has no list of them.
- A save that is on its way at the very moment its deleted Space is erased can stay until it expires.
- The pinned brief hook does not finish an unfinished removal; every other call does.

**Team checklist: ME1**

Setup: a node with the memory service (`vam node init --broker memory`), an agent that may use `remember` and `memory`.

1. Say "Remember that my reports go to Arun". Then: "They go to Meera now". **See:** it says it replaced the first.
2. In a new chat ask who gets your reports. **See:** Meera only.
3. Say "Remember that sales reports go to Arun", then "Remember that tax reports go to Arun". **See:** both are kept.
4. Say "Forget where my reports go". In a new chat ask again. **See:** it doesn't know, and doesn't find your old message.
5. On the node: `sudo grep -r Meera /var/lib/vam/brokers/memory`. **See:** nothing.
6. With `shared_app_memory: true` in the rules file, save a fact in a workspace of a shared App, delete that workspace, wait a minute and search for its words as in 5. **See:** nothing.

### Phase TM1: Teams permissions, open slots and the pause

**Spec (the authority):** `spec/features/assistant/1-teams-connector-and-rules.md`, TM-R1 to TM-R40, 18 requirements.
**Breakdown:** 2026-12-27, read against `69733cbc`. Nothing was run. Paths are in `crates/vam-orchestrator/src/` unless
they say otherwise. **Status:** verified 2026-12-27, not released. Approved by the owner 2026-12-27, with the default answers to all open questions.

#### Scenario delta

Six, all layer `process`, `needs: process`. Every one also has `org-member` and `org-administrator` (S5, S6: `org-admin`).

| # | Scenario | Change | Proves | Given | Why |
|---|---|---|---|---|---|
| S1 | `an-older-microsoft-sign-in-is-renewed-with-its-own-permissions` | new | TM-R3 | `mock-microsoft-login`, `mock-microsoft-graph`, `agent-with-m365-probe` | A node update must not end anyone's mail |
| S2 | `expired-microsoft-token-is-refreshed-before-the-call` | changed: the one renewal asks for all 16 (`has: scope=<the 16, in the file's order>`) | TM-R3 (with TM-R1's list) | as today | A new sign-in gets the new list |
| S3 | `a-teams-request-without-permission-is-answered-and-mail-goes-on` | new | TM-R5 | both mocks, new `agent-with-m365-teams-probe` | A 403 reaches the tool, nothing parks |
| S4 | `a-write-with-open-slots-reaches-one-chat-only` | new | TM-R11 | as S3 | The security case of a slot |
| S5 | `a-tool-that-brings-outside-words-pauses-saved-choices` | new | TM-R21, R30 (the text) | new `agent-that-reads-outside-words-and-asks-before-writing` | The pause, the next message, a new chat |
| S6 | `a-report-leaves-the-outside-words-pause-behind` | new | TM-R32 | new `agent-that-delegates-and-asks-before-writing`, and S5's agent as the child | The pause stops at a report |

Nothing is retired. These stay green, unchanged: `tool-declared-as-a-read-cannot-send-mail`,
`revoked-microsoft-connection-parks-the-call-and-tells-the-member`, `microsoft-365-waits-for-the-admin-consent`,
`executive-assistant-triages-sends-and-books-with-approval`, `a-saved-choice-pauses-after-the-chat-reads-flagged-text`,
`a-delegated-agent-asks-the-member-in-its-own-thread`.

#### Wave 0: the scenarios, red for the right reason

All six land as `status: pending`. S2 is active today, so its old check is off until wave 1 merges: start wave 1 right after.

| # | Fails today at | Because |
|---|---|---|
| S1 | the `mock-requests` step on the renewal, `has: scope=<stored list>` | VAM asks for the file's list. **Store a list that differs from the file's eight of today**, for example the eight without `Calendars.ReadWrite`. With the eight themselves the scenario passes before any code |
| S2 | the same step, `has: scope=<16>` | The file has eight |
| S3, S4 | the `publish-skill` step (class `product`) | `{id}` is refused with `egress_path` |
| S5, S6 | the `publish-skill` step (class `product`) | `bringsOutsideWords` is an unknown field |

**Additions to the runner** (`crates/vam-e2e/src/`):

- [x] `connector-connect` takes `storedScopes: [..]` (`connectors.rs:420` `ConnectorConnect`, `connect_rest` :3410). After the
  accepted `PUT` it writes `scopes_json` of that connection in the node's `vamd.db`. Pattern: `cleanup.rs:55` (`add_days`,
  busy timeout) and `state_of_node` (`cleanup.rs:137`, private today). No stop of vamd: it reads the row at each call.
  Exactly one row must change, else class `env`. Refused in `check.rs` for any id but `microsoft-365`.
- [x] `graph` (`connectors.rs:1043`): `/v1.0/chats`, `/v1.0/chats/{id}/messages` (GET and POST),
  `/v1.0/teams/{id}/channels/{id}/messages` and `…/messages/{id}/replies` (POST). `/v1.0/chats/{id}/members` is accepted
  too, so a refusal comes from the envelope and not from a missing route.
- [x] `mock-provider: { piece, refuseTeams: true }` (`MockProviderStep` :518, `State` :594, `mock_provider` :2642): the Teams
  addresses answer 403 with a body like Graph's, mail answers as before. Graph pieces only, alone in its step, as `mailbox`.
  The state is reset by the piece (`start_mock_provider_piece` :2456).
- [x] Unit tests for the three, and the lines in `e2e/README.md` ("Graph mock", `connector-connect`).

**Pieces** (`e2e/world/`; no plan numbers in names; a skill that today's node refuses is `deferred: true`, and so is its agent):

- [x] `skill-m365-teams-probe`, `agent-with-m365-teams-probe`: the fixture `m365-probe/probe.py` as it is. Three tools: a mail
  read, `GET /v1.0/chats/{id}/messages`, and a POST tool with the three slot addresses of the design.
- [x] `skill-that-brings-outside-words` (a small Python script that prints a fixed harmless text, `bringsOutsideWords: true`, no
  connector) and `agent-that-reads-outside-words-and-asks-before-writing` (`write_file` ask, the skill and `load_skill` allow).
- [x] `agent-that-delegates-and-asks-before-writing` (`delegate_run` allow, `write_file` ask), released.

S3 also expects connector state `connected`, a run that succeeds, and one mail read with `bearer=current`. S4: Graph saw exactly
one POST (`path: "*"`). S6: the report run **itself** writes with no card, then the next message does too, while the child's own
card gives the `others` reason.

#### Items

Commands: `cargo test -p <crate> --lib -- <names>`, with the settings of `scripts/ci/local.sh` (one shared `target`). Then
`scripts/ci/local.sh --fast --base origin/feat/assistant --scenarios <the wave's>`.

**TM-1.1 The file (TM-R1, R2).** `spec/connectors/microsoft-365.json:3,13`: version 1.1.0 and 16 scopes, in the spec's order. The
description stays (it changes with TM2). No Rust change: `crates/vam-spec/build.rs` embeds the file.
- Accept: `GET /v1/connectors` has the new values once enabled; an existing node row and connection row are byte-equal after.
- `cargo test -p vam-spec --lib -- microsoft_365_asks_for_these_sixteen_permissions` (in `connector.rs` tests, :1068)
- `cargo test -p vam-orchestrator --lib -- an_update_of_the_built_in_file_keeps_consent_and_connections`

**TM-1.2 The renewal (TM-R3, R4, R5).** `connectors.rs`: `refresh_connection` :1971, only the Entra branch at :2099 (the `oauth`
branch :2053 stays). Scope = the row's list (`row_to_connection` :2545) without entries the file dropped; empty means the file's.
Sign-in already stores the file's list (`plan_connection` :1504, :1551), so R4 is a test. R5 needs no change by reading.
- The filtered list is only sent, never written. **A renewal must not write `scopes_json`**: today every renewal and every failed
  check writes the whole row back (:2008, :2571, :2934), which would turn an unreadable list into `[]`.
- Accept: S1, S2, S3 green.
- `cargo test -p vam-orchestrator --lib -- a_renewal_asks_for_the_rows_list a_renewal_keeps_the_rows_list
  an_oauth_connector_still_asks_for_the_files_list signing_in_again_stores_the_new_list`

**TM-1.3 The slot (TM-R10, R11, R12).** `crates/vam-spec/src/`: `skill_egress.rs` `valid_exact_path` :34 and the error text :127;
`connection_envelope.rs` `exact_admits` :636, called by `screen` :353. One helper says "is this a good address with slots", and
`exact_admits` asks it too, so a bad stored address admits nothing. The slot is judged on the once-decoded part of
`normalize_path` :563. `vam connector test` already screens with the same `Envelope` (`vam-cli/src/cmd/connector_kit/runner.rs:11,544`).
- Accept: S4 green. Every row of the spec's table, for each slot. An address without a slot goes the old way unchanged.
- `cargo test -p vam-spec --lib -- slot_rules addresses_without_a_slot_are_judged_as_before a_slot_takes_exactly_one_part a_bad_stored_slot_admits_nothing`
- `cargo test -p vam-orchestrator --lib -- a_session_keeps_its_slots` (`connection_egress.rs:272,369`)
- `cargo test -p vam-cli --lib -- connector_test_uses_the_same_slots` (`connector_kit/runner/tests.rs`)

**TM-1.4 What the admin reads (TM-R13).** `crates/vam-spec/src/package.rs`: `describe_reach` :752, used by `egress_summary` :771.
`outside_text` (`connection_envelope.rs:396`) needs a test only.
- Accept: only a slot address gets "where {id} is any one part"; the digest of `m365-mail` is the same before and after.
- `cargo test -p vam-spec --lib -- a_slot_is_explained_in_the_reach a_summary_without_slots_keeps_its_digest`

**TM-1.5 The cause and its rank (TM-R30, R31). Before TM-1.8.** `whose_words.rs`: `Cause` :65, `card_reason` :137, `Mark::text`
:165, `stronger` :175, `Findings::mark` :293 and `pause` :306, `write_mark` :646, the last match of `check_session` :860.
`chores.rs:618` `words_note`. `others` is below `unchecked` everywhere, not only below the four.
- Accept: every pair, both orders, saved and read again. `a_pause_is_never_lifted_or_renamed` (:1953) passes unchanged.
- `cargo test -p vam-orchestrator --lib -- a_stronger_cause_replaces_others others_has_its_card_text others_is_not_a_foreign_start`

**TM-1.6 The ways it takes (TM-R32, R33).** `whose_words/links.rs`: `Walk` and `follow` :115 (`Link::Report`), `linked` :165,
`whole_chat` :228, `seen` :245. R33 follows from TM-1.5 (`note_grant` :939, `copy_chat_mark` :953) and is tests.
- Accept: everything behind a report drops `others` and nothing else. The three sets of visited runs and chats must tell "by
  report" from "in full", or what is reached by report first is never counted in full.
- `cargo test -p vam-orchestrator --lib -- others_stops_at_a_report suspicious_text_after_others_still_travels
  unchecked_after_others_still_travels reached_twice_counts_in_full others_travels_on_every_way_but_a_report report_from_a_paused_run_pauses_the_reader`

**TM-1.7 The mark in the manifest and the session (TM-R20).** `proto/vam/v1/skills.proto` (`ToolSpec`, field 17);
`crates/vam-spec/src/validation.rs` (`Validate for ToolSpec`, near :2830); `session.rs`: `ToolCatalogEntry` :939,
`parse_skills_catalog` :953 (both `hostExec` and `localExec` pushes), `record_tool_catalog` :836, `get_tool_catalog`, `get_tool`
:905, the column by `add_column_if_missing` as at :1419.
- Accept: a manifest without the mark gives the same JSON, digest and summary as before.
- `cargo test -p vam-spec --lib -- brings_outside_words_reads_and_defaults_to_no a_bad_mark_is_refused`
- `cargo test -p vam-orchestrator --lib -- the_session_knows_which_tools_bring_outside_words`
- `the_model_is_not_told_the_mark`: where the guest builds the model's tools, `cargo test -p vam-runtime --lib`
  (`skills.rs:351` `parse_manifest_tools`). A test only, no guest change.

**TM-1.8 The pause at the call (TM-R21, R22, R23).** A new function in `whose_words.rs` reads the bound run and its chat
(`bound_run` :680, `chat_of_run` :442) and writes both rows in one transaction, without `pause` or `UnsavedMarks`. It is called in
`security.rs` `handle_tool_intent_request_gated` (:1262), after the last gate (`choose_route`, :2177) and before "leaves no pass
behind" (:2187). An error goes through `decided(.., &mut fault)` as a fault, so record, events and answer agree (`check_fault`).
- Accept: S5, S6 green. `run_step`'s inner call and a verify read come through the same function, so they are covered.
- `cargo test -p vam-orchestrator --lib -- the_pause_is_there_before_the_answer a_marked_tool_does_not_run_without_its_pause
  a_failed_pause_leaves_no_trace only_an_allowed_call_pauses the_pause_survives_a_restart_and_a_resume a_script_run_by_hand_gets_no_token`

**TM-1.9 Docs (TM-R40).** `docs/src/content/docs/`: `authoring/skill-manifest.md` (slots by "Skills that need a connector" :221, the mark
by `approvalRequired` :126), `security/permissions.md` (the table of causes and the text after it: a report does not carry this one),
and the renewal in `runtime/tools.md` (question 7).
- Accept: read in review (the spec says Unproven); `scripts/ci/local.sh --fast` green, with its docs checks.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios | none (S1 to S6 red, right reason) | vam | Sonnet low | 60 min | none | `CI: scenarios=S1..S6` (ids above) | [x] | #587 |
| 1 | TM-1.1 to TM-1.4 | S1, S2, S3, S4 | vam | Sonnet high: which addresses get a person's token, and what a renewal asks for | 90 min | 0 | S1 to S4, `tool-declared-as-a-read-cannot-send-mail`, `revoked-microsoft-connection-parks-the-call-and-tells-the-member` | [x] | #589 |
| 2 | TM-1.5, then 1.6, 1.7, 1.8 | S5, S6 | vam | Sonnet high: the policy check and the rule for saved choices, where a wrong "clear" runs a tool | 150 min | 1 | S5, S6, `a-saved-choice-pauses-after-the-chat-reads-flagged-text`, `a-delegated-agent-asks-the-member-in-its-own-thread` | [x] | #593 |
| 3 | TM-1.9 | none | vam | Sonnet low | 30 min | 2 | none | [x] | #593 |

- `lane=yes` in no wave: no VM path changes. (The release PR runs the lane anyway.)
- Wave 2 fits one context by reading. One commit for each item, in that order. If the context gets tight after TM-1.6, open the PR
  there: it stands alone, since nothing writes `others` yet. TM-1.7 and TM-1.8 then become wave 2b, same model.
- The orchestrator reads `exact_admits`, the transaction of TM-1.8 and the walk of TM-1.6 itself before a merge.

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 **owner** | A marked call in a run that was never screened (its row is missing). Writing `others` there would make "could not check" weaker, and it would stop at a report. R21 says `others`, R31 says the strongest | Write `unchecked` for that run, `others` for its chat |
| 2 **owner** | R31 "keep the strongest": do the four causes of today also replace each other in the row? Today the first one stays, and a test says so | No. Only `others` and `unchecked` give way |
| 3 **owner** | The pause is written, then the journal can't be. The call is refused, but the pause stays. R21 sets the place, R23 says a refused call writes nothing | Keep R21's place. One card too many, only in a fault |
| 4 | A stored list of which nothing is left once dropped entries are out | Counts as empty: the file's list |
| 5 | The code for a mark on a tool that can't have it. The spec names none | A new validation code, `outside_words_provider`. It is not a denial code |
| 6 | A skill's `hostExec` tool can name an adapter of an MCP server or a broker (`mcp:…`, `hosted:…`) | The mark is refused there too: both "stay as today" |
| 7 | R40: no docs page describes how Microsoft 365 is renewed | A short paragraph in `runtime/tools.md`, beside the refresh of the other connectors |

#### Risks and traps

- **`Findings::mark` ends in `_ => doubt`.** The compiler finds `card_reason`, `Mark::text` and `words_note`, but not this one: without
  its line, `others` reads as "could not check" and travels.
- **Rank by `min`.** `Cause` is ordered, so adding `Others` last is not enough: `unchecked` is no `Cause`. `stronger`, `Findings::pause`
  and the end of `check_session` all put any cause above a doubt today.
- **`check_session` writes again what it finds**, through `pause` and memory. If that write fails, `others` waits in memory, the next
  check calls it "could not check", and that is stored for good. It should not write an `others` that both rows already have.
- **`security.rs:1429` hides a failed lookup of the run** (`.ok().flatten()`). TM-1.8 needs its own read: an error refuses, "no run"
  writes nothing. The guest's lease never names the run.
- **The store's lock.** `check_session` and the new function take the connection themselves: don't hold it.
- **`ToolCatalogEntry` has about 90 literals in 34 files**, many in `tests/`. The new field breaks them all: change them by script, and run
  `cargo check --workspace --all-targets`. Nearly all `ToolSpec` literals use `..Default::default()`.
- **Existing tests that change:** `bad_exact_paths_are_refused` (`skill_egress.rs:398`) lists `/messages/{id}/send`, which is valid from
  now on: move it to `slot_rules`. Add the new cause to the lists in `chores/tests.rs:906`, `use_app/tests.rs:682`,
  `choice_use/tests.rs:1386`.
- **Generated files:** the proto is compiled at build. `proto/vam/v1/baseline/vam_descriptor.bin` is only checked for deleted or changed
  fields, so leave it. No route or field changes, so `docs/api/openapi.yaml` and `sdk/typescript/src/generated/` stay.
- **Stored rows:** `session_tool_catalog` gets a column (default no). `paused_marks.cause` has no check, so no migration. A session kept
  over the update has unmarked tools: right, since nothing published has the mark.
- **Going back to an older node** with a marked skill installed: its manifest no longer parses there, so its tools declare no address and
  get no token. Safe, but a note for TM2.
- **No fixture lists the connector's scopes.** `e2e/world/fixtures/marketplace-squrell*` is the skill, not the connector: leave it.
- **The e2e node is shared** by the scenarios of a run. `storedScopes` must touch only this scenario's row, and cleanup removes the
  connection at the end.
- **ME1 edits this file too.** Each side adds its own section and row. Merge by keeping both.

#### Phase close

All 18 requirements are met, the six scenarios are active and pass, and each wave had a spec review. Not run: the smoke set, a microVM,
a real Microsoft account. They come with the release and the test below.

**For the next phases**

- TM2: the query of a request is not judged. `GET /v1.0/chats?$expand=lastMessagePreview` passes the exact address `/v1.0/chats` and
  returns message text, so a tool that lists chats needs the mark too.
- TM3: check with Microsoft whether Graph acts on a method-override header, because VAM forwards such headers.
- TM5: read the pause of the opening chat with `whose_words::check_session`; `others` comes back like the other causes.

**Team checklist: TM1**

Setup: a node with this version, a Microsoft 365 sign-in made **before** the update, a second Teams account, and a small test skill
with the addresses for chats, channel messages and replies.

1. Wait over an hour after the sign-in, then ask an agent to search your mail. **See:** it works, with no new sign-in.
2. With the same old sign-in, let the test skill list your chats. **See:** note the exact answer. TM2 needs Microsoft's words.
3. Disconnect Microsoft 365 and connect again. **See:** Microsoft asks nothing new or lists Teams, and mail works, also an hour later.
4. Let the test skill write to the second account's chat, then to a channel, then reply to a post. **See:** all three arrive.
5. Give the test skill's reading tool `bringsOutsideWords`. Choose "Always" for another tool, then let the agent read a message and use
   that other tool. **See:** it asks, with "other people's words are in this chat". In a new chat it doesn't ask.

**Report:** pass, or the step number with the text you saw.

### Phase ME3: About you

**Spec (the authority):** `spec/features/memory/11-about-you.md`, ME-R300 to ME-R317, 18 requirements.
**Breakdown:** 2026-12-27, read against `8e8200c8` (ME1 and TM1 are in). Nothing was run. **Status:** approved by the owner 2026-12-28, all default answers.
Paths: `mem/` is `brokers/vam-memory/src/`, `orch/` is `crates/vam-orchestrator/src/`.

**The order is vamd first, then the service.** The card is there before any service knows `about_you`, so no commit of the lane can
share a fact without it. The rule for pins comes in the same wave, so a shared pin never reaches an agent that may not use memory.

#### Scenario delta

The spec's seven, all new, layer `process`, `needs: process`. All also have `memory-broker` and `org-admin` (S5: `org-administrator` and `org-member`).

| # | Scenario | Proves | Given | Why |
|---|---|---|---|---|
| S1 | `a-shared-fact-is-found-by-another-agent` | ME-R307, R310 | `agent-that-remembers`, `agent-with-every-tool-and-memory` | The main case, and nothing is on disk before the Allow |
| S2 | `a-denied-share-saves-nothing` | ME-R307 | as S1 | Deny means nothing |
| S3 | `sharing-a-saved-fact-leaves-one-copy` | ME-R305, R314 | `agent-that-remembers` | Sharing moves a fact |
| S4 | `one-card-covers-the-retry-after-a-similar-fact` | ME-R303, R308 | `agent-that-remembers` | One question to the person, not two |
| S5 | `an-about-you-fact-never-reaches-another-member` | ME-R300, R303, R310 | `agent-that-remembers` | The security case of the list |
| S6 | `a-shared-pin-is-only-in-the-prompt-of-agents-that-may-use-memory` | ME-R312, R313 | S1's two, `agent-that-may-not-use-memory` | The security case of the pins |
| S7 | `always-allow-does-not-skip-the-share-card` | ME-R308, R317 | new `agent-that-asks-before-it-remembers` | The security case of the card |

Nothing is changed or retired. By unit only: ME-R301, R302, R304, R306, R309, R311, R315, R316. The scenarios that the spec's
"World" paragraph names stay green, unchanged.

#### Wave 0: the scenarios, red for the right reason

All seven land as `status: pending` with `expectFail: { step, class: product }`. Each fails at its first
`expect: { approval: pending, tool: remember }` for a share.

| # | Fails today at | Because |
|---|---|---|
| S1 to S6 | the card of the first share | The guest checks arguments against the tool's list (`crates/vam-spec/src/call_check.rs:204`), and `about_you` isn't in it. The run goes on and ends with no card |
| S7 | the card of the share, after "Always allow" and the second save passed | The same. The steps before it pass today, so `expectFail` must not name them |

**Additions to the runner: none by reading.** Cards: `approval` with `fields: { alwaysOffered: false, approvalMessage: { contains } }`.
Disk: `broker-files-lack` (`crates/vam-e2e/src/cleanup.rs:215`). No event: `event: memory.brief, absent: true`. Prompt: the mock's
`systemContains`. Another agent or person: `chat: { agent, as }`. Count: `receipt.metering.approvals`. The id for `replaces`: `{{last:f_}}`,
as in `a-correction-replaces-the-saved-fact`. If the builder finds a gap, it reports it and adds no step on its own.

**Piece** (`e2e/world/`): [ ] `agent-that-asks-before-it-remembers`: default deny, `builtin:remember` ask, `builtin:memory` allow, `release: true`,
`requires: [memory-broker]`.

**Details that decide right or wrong**

- S1, S2: the marker word stands only in the mock's arguments, never in the chat text, because the service keeps the person's messages.
- S3, S4: the personal fact and the shared text share at least half of their words, or no `memory_similar:` comes in S4. S3 names the id at once.
- S5: the other member's save is `personal`, so it needs no card. A control step shows first that the same save by the first member is stopped.
- S6: the agent with the deny rule must have the memory service in `given`, or it passes for the wrong reason.
- S7: `draft: false` in every chat. The second save has other words than the first, or it is stopped as similar.

#### Items

Commands: `cargo test -p <crate> --lib -- <names>`, with the settings of `scripts/ci/local.sh` (one shared `target`). Then
`scripts/ci/local.sh --fast --base origin/feat/assistant --scenarios <the wave's>`. New vamd code for the card goes in a new
module below `orch/security/` (so the tests keep the spec's `security::` path), and `security.rs` only calls it.

**ME-3.1 What a share is (ME-R307, R309).** One function takes the catalog entry, the arguments and the run and says: no share, a share that asks,
or can't tell. A share: `entrypoint == REMEMBER_ENTRYPOINT` (`orch/security.rs:30`), a `text`, and `scope.trim()` equal to `about_you`.
- It asks when the run has no source and is in no shared App. Both are read strictly, for the run bound to the session, from the same rows
  that `stamp_caller_context` reads (`orch/caller_context.rs:18`, the source at :82). What can't be read refuses the call.
- vamd and the service must judge "a person is present" from the same value: a share whose source can't be read is not sent (question 3).
- `orch/choice_use.rs` `ask_kind` :70: any save to `about_you` is `Ask::Other`, beside `ask_person` :95, so no "Always" is offered or read.
- Accept: a schedule or a shared App gets no share card, and the call goes on to the service, which refuses it.
- `cargo test -p vam-orchestrator --lib -- a_padded_scope_still_asks another_scope_shows_no_share_card a_share_in_a_schedule_or_app_shows_no_card an_unreadable_run_never_shares a_saved_choice_never_skips_the_share_card a_this_run_choice_never_skips_the_share_card`

**ME-3.2 The card (ME-R307, R309).** In `handle_tool_intent_request_gated`: a share that asks joins the list at `orch/security.rs:1797`, so the
policy's own suspend leaves it to the gate. The gate runs where `gate_remember_after_flagged_text` is called (:2089) and takes its place for a share.
Pattern: `gate_ask_person` :3070, with `register_hitl_suspend_custom` (`orch/workflow.rs:987`) and `amendable_schema: {}`, which already refuses an edit.
- The words are quoted as JSON. Escape the other characters that break or turn a line too (U+0085, U+2028, U+2029, the direction marks).
- A playbook guard that denies the call is asked before the card, or a card is written for a call that is then denied (:2167 comes later).
- `cargo test -p vam-orchestrator --lib -- sharing_a_fact_always_asks the_card_names_the_pin_and_the_replaced_fact words_with_line_breaks_stay_in_their_quotes the_share_card_has_no_field_to_edit a_denied_policy_shows_no_card a_share_card_that_cannot_be_written_stops_the_call`

**ME-3.3 One Allow, one run (ME-R317).** `hitl_grants` holds a session, a tool and a digest (`orch/hitl.rs:173`), not which card gave it. So the share
gate counts neither a grant nor a pass (`held`, :1682). It reads the **approval** itself: this run, a share card, decision `APPROVED` (never `AMENDED`),
the same digest, not used yet. Two columns on `approvals` say which call used it and what it covers (ME-3.4), added as at `orch/hitl.rs:192`.
- Using it up is one `UPDATE .. WHERE not used`, and it must succeed, or the call is refused. It keeps the call id: the same call id passes again
  until the journal answers for it (`replay_from_journal` :1196), so a restart between the gate and the send doesn't ask twice.
- The run is the key, so nothing is copied or moved when a run resumes in another session (`copy_session_hitl_grants`, `orch/workflow.rs:2194`, stays).
- `cargo test -p vam-orchestrator --lib -- a_card_edited_into_a_share_asks_again the_same_share_later_asks_again an_allowed_share_runs_once_after_a_restart`

**ME-3.4 One card for every reason, and the one retry (ME-R308).** The share card adds the reason of MS-R8 when `run_untrusted_seen` says so. When the
answer of an allowed share is known (`orch/host_tools.rs:4601`, next to `forget_answered`), an answer that starts with `memory_similar:` stores the ids it
names on that approval. Ids are read only from the head of the lines `- f_<id> (`, never from the quoted texts.
- A retry is covered once: same run; `text`, `category`, `scope`, `pin` unchanged (a missing `pin` is not `false`); plus `keep_both: true` or one of the ids;
  no flagged text by now; not `askEveryTime` (`choice_use::every_time` :308). It is used up like an Allow, with its call id.
- `cargo test -p vam-orchestrator --lib -- a_share_the_policy_asks_for_asks_once a_share_after_flagged_text_asks_once an_approved_share_covers_one_retry a_second_retry_asks_again a_share_that_was_saved_covers_nothing an_id_the_answer_did_not_name_asks_again other_words_category_or_pin_ask_again a_retry_after_flagged_text_asks_again a_retry_under_ask_every_time_asks_again an_approved_share_covers_no_other_run`

**ME-3.5 By id, and the log (ME-R306, vamd's half; ME-R316, the card).** No code for the first: a call without `text` goes the old way.
- `cargo test -p vam-orchestrator --lib -- forgetting_a_shared_fact_after_flagged_text_asks the_share_card_logs_ids_only`

**ME-3.6 Pins follow the memory rule (ME-R313, R316).** One function in `orch/hook_context.rs` answers "could this run call `memory` without a card?".
`dispatch_on_request` (`orch/hsp_hooks.rs:136`, `collect_participants` :455) gets the brokers to leave out.
- Suggested place: move the hook call in `orch/api/run_start.rs:1049` behind `create_session_with_owner` (:1073), before the gate for app calls is dropped.
  Then `resolve_session_policy` (`orch/security.rs:329`) and the App's gate (`orch/brokers.rs:812`) give what decides a real call, with the row that
  `targets_for_agent` (`orch/session_targets.rs:257`) makes from `memory_tool::catalog_entry()`. Only a plain Allow counts, without `hitl_approved`.
- A shared App's switch: `surface.memory_read` of the plan (:912). Saved choices are not read (the spec's owner's choice 5).
- Accept: the row of a resumed run (`restore`) isn't touched. A broker that depends on `vam.memory` is still called.
- `cargo test -p vam-orchestrator --lib -- pins_follow_the_memory_rule an_ask_rule_means_no_pins an_attached_policy_can_take_the_pins_away an_app_with_memory_off_gets_no_pins an_agent_with_no_rules_of_its_own_gets_what_its_policy_says unreadable_rules_mean_no_pins_and_the_run_starts a_resumed_run_keeps_its_pins other_brokers_are_still_asked pins_left_out_are_logged_without_words`

**ME-3.7 The scope, its file and its rules (ME-R300, R301, R315).** `mem/store.rs`: `Scope` :117 with `key` and `kind`, `add_in_tx` :369 (the event's
`agent_urn` too), migration 6 after :111. `mem/gate.rs`: `Caller`, `ScopeKind` :57, `scope_for` :93, `Candidates` :114. `mem/rules.rs`: `MaxFacts` :15, `RawMax` :77, `check_save` :86.
- The key is length-prefixed like the personal one. The migration builds `facts` anew in `rowid` order (it breaks ties in a search) with its three indexes (`facts_scope`, `facts_lobe`, `facts_run`), in the transaction of `migrate` :919.
- `cargo test -p vam-memory --lib -- about_you_has_no_agent_in_its_key about_you_is_refused_in_a_shared_app about_you_needs_a_person_present about_you_needs_the_stamped_ids about_you_defaults_to_100 about_you_takes_zero_and_the_others_do_not about_you_passes_the_same_checks about_you_has_its_own_caps about_you_off_refuses_a_save about_you_off_still_forgets_and_nothing_else about_you_off_is_not_compared an_earlier_file_takes_the_new_scope the_change_keeps_facts_pins_vectors_and_order a_crash_during_the_change_leaves_the_old_file no_file_holds_the_words_after_a_shared_fact_is_forgotten about_you_facts_replay_the_same`

**ME-3.8 Saving (ME-R303, R304).** `mem/remember.rs`: `save` :302, `similar_facts` :366, `check_cap` :282; `mem/similar.rs` `Candidate` :29 gets its scope;
`mem/store/vectors.rs` `facts_to_compare` :193 for both lists. The exact text is looked for in the other list before `keep_both` counts.
- `cargo test -p vam-memory --lib -- both_lists_are_compared three_facts_are_named_in_all a_space_save_compares_the_space_only another_agents_personal_facts_are_never_compared a_personal_save_of_a_shared_text_adds_nothing a_personal_save_with_a_pin_pins_the_shared_text sharing_the_exact_text_moves_the_fact a_text_in_both_lists_ends_in_about_you an_exact_text_comes_before_keep_both`

**ME-3.9 Moving, and by id (ME-R305, R306).** `mem/remember.rs`: `replace` :404, `not_replaceable` :490, `by_id` :534. `mem/store/removal.rs`: `Correction` :312,
`replace` :440, `is_unconfirmed` :495, `confirm_earlier` :528. The answer takes each id's own scope, and one call may make two facts gone.
- `cargo test -p vam-memory --lib -- a_replace_shares_a_personal_fact a_replace_stops_sharing the_same_text_moves_when_the_scope_changes correcting_to_a_shared_text_keeps_it_shared a_share_that_removes_two_names_both a_move_into_a_full_list_is_refused a_space_fact_is_never_moved a_replace_across_lists_is_one_transaction a_shared_fact_takes_its_source_messages_along an_unfinished_removal_across_lists_is_finished another_agent_of_the_person_may_forget_a_shared_fact another_agent_may_pin_and_unpin_it a_forget_removes_the_messages_of_another_agents_run shared_facts_expire_like_personal_ones`

**ME-3.10 Reading (ME-R310, R312; ME-R301 when off).** `mem/recall.rs`: `parse` :34 keeps `personal` and `space` only, `recall_with` :101, `hybrid` :191. `mem/store.rs` `search` :685 and
`mem/store/vectors.rs` `nearest` :115, `pending` :160, `has_vectors` :227 for two keys: one ranking, not two lists put together. `mem/brief.rs` `readable_scopes` :42.
- vamd passes the answer on as it is (`orch/memory_tool.rs` `valid_recall_answer` :983): a test only.
- `cargo test -p vam-memory --lib -- personal_reads_both_lists_in_one_ranking meaning_works_when_one_list_has_no_vectors each_fact_names_its_scope another_agents_facts_and_messages_stay_out answers_with_scopes_fit_4_kb about_you_is_no_recall_scope about_you_off_is_not_read about_you_off_has_no_pins about_you_pins_join_the_list an_app_never_gets_about_you_pins`; `cargo test -p vam-orchestrator --lib -- an_answer_with_scopes_passes_unchanged`

**ME-3.11 The receipt and the saved machines (ME-R314).** `orch/memory_tool.rs` `written` :284 learns ` (about_you)`. `forget_answered` :337 uses it, so this must not come later than the service.
- `cargo test -p vam-orchestrator --lib -- writes_name_about_you a_share_lists_both_scopes forgetting_a_shared_fact_drops_the_persons_snapshots`

**ME-3.12 The tool offers it, last (ME-R302; ME-R316, the service).** `mem/tools.rs`: `remember_description` :32, `remember_schema` :82. S1 to S7 become `active`.
- `cargo test -p vam-memory --lib -- about_you_is_offered_and_explained about_you_off_is_not_named shared_words_are_never_logged`

**ME-3.13 The guest's texts (ME-R311).** `crates/vam-runtime/src/instruction.rs`: `memory_map_section` :524 and its caller :772, which reads the scopes from the
offered `remember` schema, not only its name. `crates/vam-runtime/src/memory.rs` `description_with` :203. The texts are the spec's, byte for byte.
- `cargo test -p vam-runtime --lib -- the_personal_line_names_shared_facts the_share_line_follows_the_offered_scope the_personal_description_names_shared_facts`

**ME-3.14 Docs and spec rows (the spec's "Docs and trackers to change").** The six pages it names, all in `docs/src/content/docs/`, the rows in `4-`, `5-`, `6-` and `10-*.md`, and the release notes for the close.
- Accept: read in review; `scripts/ci/local.sh --fast` green, with its docs checks.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios, one piece | none (S1 to S7 red, right reason) | vam | Sonnet low | 60 min | none | `CI: scenarios=S1..S7` (ids above) | [ ] | |
| 1 | ME-3.1 to ME-3.6 | none yet: the tool doesn't list the scope | vam | Sonnet high: the approval gate, where a wrong "yes" shares a fact unasked, and what reaches a prompt. Reviewer Sonnet high | 150 min | 0 | `remember-asks-after-the-run-reads-flagged-text`, `always-allow-and-always-deny-are-remembered`, `a-pinned-fact-is-in-the-next-threads-prompt`, `the-pinned-brief-rides-in-the-second-system-message`, `a-shared-app-brief-holds-only-space-facts`, `app-memory-is-off-by-default-and-read-only-when-on`, `a-stopped-memory-broker-means-no-brief-and-the-run-goes-on` | [ ] | |
| 2 | ME-3.7 to ME-3.12, in that order | S1 to S7 | vam | Sonnet medium: a migration, two crates. Reviewer Sonnet high for `gate.rs` and every SQL with a scope key | 180 min | 1 | S1 to S7, the eight of ME1, and the others with the memory service that the spec names | [ ] | |
| 3 | ME-3.13, ME-3.14 | none | vam | Sonnet low | 45 min | 2 | S1, `the-assistant-recalls-a-personal-preference-in-a-new-thread` | [ ] | |

**Where a requirement is complete.** Wave 1: R309, and all code and units of R307, R308, R313, R317, which are set to `met` in wave 2 with their scenarios. Wave 2: R300 to R306, R310, R312,
R314 to R316 (R306 and R316 have their vamd units in wave 1). Wave 3: R311. Each unit is in exactly one item above.

- `lane=yes` in no wave: no VM path changes. The guest image changes in wave 3, for texts only, so the release PR is the first to boot it.
- One commit for each item. If wave 1 gets tight, open the PR after ME-3.5; ME-3.6 is then wave 1b, same model, and still comes before wave 2.
- If wave 2 gets tight, open the PR after any item: without ME-3.12 no agent is offered the scope, and the card is there anyway.
- The orchestrator reads ME-3.1, the `UPDATE` of ME-3.3 and the function of ME-3.6 itself before a merge.

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 **owner: behaviour** | The person saved "Always deny" for `remember`, then the agent shares. ME-R317 and the build note read no saved choice for a share, so a card appears instead of a silent no | Follow the spec: the card appears, and nothing is shared without an Allow |
| 2 | The first line of `memory_similar:` names one list today, and now facts of two can follow | For `personal` and `about_you`: "not saved yet, because memory already holds:". For `space` the words stay |
| 3 | A run's source that can't be read between the gate and the send. `stamp_caller_context` serves every broker | Read it strictly there for the call of a share only; the stamp of other calls stays |
| 4 | An id of a shared fact in `forget`, `pin` or `unpin` from a shared App | `memory_scope_refused:`, as for a personal fact (`by_id`), by ME-R300 |
| 5 | TM5 and wave 1 both touch `orch/host_tools.rs`, about 3,300 lines apart | Neither waits. The second one to merge takes the lane in first and runs its scenarios again |

Only question 1 changes behaviour. None changes a route or a locked decision.

#### Risks and traps

**Files that TM5 changes too** (from its breakdown)

| File | TM5 | ME3 | ME3 wave |
|---|---|---|---|
| `orch/host_tools.rs` | the guard on the adapter and the call, :1266-1295 | one call after the service's answer, :4601 | 1 |
| `docs/src/content/docs/runtime/tools.md` | a new section after :360 | the `memory` part, :536-585 | 3 |
| `.cursor/workstreams/assistant.md` | its section and row | this section and row | all |

- Near, but not the same: TM5 changes `run_lifecycle` in `orch/api/mod.rs` and `orch/api/resume_run.rs`, ME3 `orch/api/run_start.rs`. TM5 adds a table in `orch/workflow.rs:782`, ME3 only
  calls that file. In `session_targets.rs`, `session.rs`, `whose_words.rs`, `requests` and `spaces.rs` ME3 changes nothing. If TM5 moves away from its breakdown, compare again before wave 1.
- **ME3 doesn't change `orch/memory_ingest.rs`.** The spec doesn't force it: messages stay personal, and forgetting a shared fact finds them by run and person, whatever the agent (`mem/store/removal.rs:159`).

**Traps**

- **The guest's check hides the gate.** It refuses a scope that isn't in the tool's list, so no scenario shows a padded scope or wave 1's card. The units must call the gate as a guest would that checks nothing.
- **`delete_hitl_grant` (`orch/workflow.rs:2244`) reports no error.** Don't build "used up" on it.
- **A repeated call across lists.** The stored answer has one scope key. Store it under the scope that the call names, and look it up there first, also when the fact that stays is in the other list.
- **An unfinished removal** knows only the old scope key (`unconfirmed`). `replace` must look in both lists, and the answer must say the old fact's own scope.
- **Caps in a move.** Within one list a replace works when it is full; across lists it is one more fact, and the freed pin counts only in the list it leaves.
- **Expired facts:** `retire_unused` runs for both keys, before the comparison, the search and the exact text.
- **`resolve_session_policy` writes an event when a pinned policy is broken.** The later start writes it again. Ask for the pins without a second event, and let the run fail where it fails today.
- **Before the session exists** its owner reads as `local`, so a draft or a private policy isn't found. That is why ME-3.6 moves the hook.
- **Tests that change:** the count in `mem/store.rs:1647`; `the_remember_lines_follow_the_remember_tool` (`instruction.rs:1264`); full recall answers in `mem/recall.rs`; the quoted text in `orch/memory_tool.rs:2891`.

#### Phase close (draft)

Closed when all 18 requirements are `met`, S1 to S7 are active and green, and each wave had its review. For the release: the spec's "Release notes" as they are; one registration of the service covers ME1 and ME3.

**Team checklist: ME3**

Setup: a node with this version, vamd and the memory service together (`vam upgrade`). Two agents of yours that may use `remember` and `memory`, one agent whose rule denies `memory`, and a second person.

1. Tell the first agent "All my agents should reply in German". **See:** a card with the exact words that says all your agents will see them. It has only Allow and Deny.
2. Press Deny, and ask the second agent how you like answers. **See:** it doesn't know.
3. Say it again and press Allow. Ask the second agent in a new chat. **See:** it knows.
4. Tell the first agent something for itself only, then "share that with all my agents". **See:** a card, then one fact, not two. The receipt lists one saved and one replaced.
5. Tell the second agent "forget that I like German". **See:** no card, and in new chats neither agent knows it.
6. Share a fact and have it pinned. **See:** the card says that it is in view in every chat. A new chat with the second agent uses it at once; the agent that denies `memory` doesn't know it.
7. Let an agent ask before it remembers, save something and press "Always allow". Then share a fact. **See:** the card comes all the same.
8. Let the second person ask the same agent about you. **See:** nothing of yours.

**Report:** pass, or the step number with the text you saw.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-27 | ME2 | Chores merged into the lane in vam-marketplace (`20fe214`), then ME2 (#51) |
| 2026-12-27 | ME1 | Real removal of words (#585), corrections and similar facts (#586), deleted Spaces and receipts (#588) |
| 2026-12-27 | TM1 | Scenarios first (#587), permissions and open slots (#589), the pause and the docs (#593). Scenarios: 6 green, 0 red, 1 fix after review |
