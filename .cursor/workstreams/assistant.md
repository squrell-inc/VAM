# Workstream: Assistant (memory, own sources, Teams)

```yaml
status: active
slug: assistant
current_phase: ME7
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
| ME1 | Memory repairs: a correction replaces, a delete removes the words, a deleted Space takes its facts along | VAM | verified 2026-12-27 (#585, #586, #588), released with v0.1.0-rc.11 |
| TM1 | Teams permissions, open slots in an allowed address, and the pause for other people's words | VAM | verified 2026-12-27 (#587, #589, #593), released with v0.1.0-rc.11 |
| TM2 | Read Teams: the skill `m365-teams`, the mark on mail reads, "Sign in again". Spec, tracker and team checklist in vam-marketplace, `spec/features/assistant/`. VAM has the connector's text (TM-R150) | vam-marketplace, VAM, Squrell-App | verified 2026-12-27 (vam-marketplace #55, #595, Squrell-App #169), released with v0.1.0-rc.11 |
| TM5 | Prepared threads: an agent opens a thread with its question, and it waits for the person | VAM | verified 2026-12-28 (#594, #597), released with v0.1.0-rc.11 |
| TM3 | Send in Teams after a card whose words can be edited. Spec, tracker and team checklist in vam-marketplace, `spec/features/assistant/`. VAM has TM-R250 to R252 | vam-marketplace, VAM, Squrell-App | built 2026-12-28 (vam-marketplace #56, #599, Squrell-App #171), released with v0.1.0-rc.11 |
| ME3 | About you: a list that a person shares with all their agents, after a card, and pins only for agents that may use memory | VAM | verified 2026-12-28 (#598, #602, #603, #604), released with v0.1.0-rc.11 |
| ME4 | Memories with your message: up to three saved facts that fit the person's message go to the model beside it, as data. Behind a switch that is off | VAM | verified 2026-12-29 (#606 to #612), not released |
| ME5 | Memory routes: a person lists, changes and deletes what memory keeps about them. Spec: `spec/features/memory/13-memory-routes.md` | VAM | verified 2026-12-29 (#614, #618, #620, #621, #622), not released |
| ME6 | The Memory screen: a person sees, corrects, pins, shares and deletes what memory keeps, and takes a saved fact back in the chat. Spec: Squrell-App `spec/features/memory/14-memory-screen.md` (ME-R600 to ME-R620) | Squrell-App | spec approved 2026-12-30, plan below waits for the owner |
| ME7 | The paid test of memory with real models. Spec: `spec/features/memory/14-paid-test.md` (ME-R700 to ME-R709) | VAM | test built (#636), real models open |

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

### Phase TM5: Prepared threads

**Spec (the authority):** `spec/features/assistant/5-prepared-threads.md`, TM-R500 to TM-R513, 14 requirements.
**Breakdown:** 2026-12-27, read against `c3d38d62` (TM1, ME1 and Chores are in). Nothing was run. Paths are in
`crates/vam-orchestrator/src/` unless they say otherwise. **Status:** verified 2026-12-28, not released. Approved by the
owner 2026-12-27 with the default answers to all open questions, question 1 by name.

The pattern is `pin_app` (Chores): a host tool with no skill, offered only on its own exact rule, checked again at the call.

#### Scenario delta

Six new, all layer `process`, `needs: process`. Every one also has `org-member` (S6: `org-member` and `org-member-email`).

| # | Scenario | Proves | Given | Why |
|---|---|---|---|---|
| S1 | `a-scheduled-round-opens-a-thread-that-waits` | TM-R502, R503 (second call), R507 | `schedule-broker`, new `agent-that-opens-threads` | The main case: a round asks and stops |
| S2 | `an-answered-thread-gives-its-question-once` | TM-R503 (new after the answer), R507, R508, R509 | `agent-that-opens-threads` | The question comes back once, with the words |
| S3 | `a-sixth-thread-from-one-chat-is-refused` | TM-R504, R503 (at the limit) | `agent-that-opens-threads` | An agent can't fill the sidebar |
| S4 | `a-report-opens-a-thread-for-what-is-missing` | TM-R502, R501 (`report:`) | `agent-that-opens-threads`, `agent-plain` | The third kind of run that may |
| S5 | `only-an-agent-with-the-rule-may-open-a-thread` | TM-R500, R501 | `agent-that-opens-threads` twice (as the boss and as the child), `agent-plain` | The security case: no rule or a child, no tool |
| S6 | `a-thread-opened-from-a-colleagues-request-asks-despite-a-saved-choice` | TM-R506 | `agent-that-asks-colleagues`, new `agent-that-answers-colleagues-and-opens-threads` | The pause goes along |

Nothing is changed or retired. TM-R505, R510, R511, R512 and R513 are proved by units, as the spec says. These stay green:
`only-the-chosen-assistant-with-the-rule-may-pin`, `a-colleagues-request-asks-despite-a-saved-choice`,
`a-report-leaves-the-outside-words-pause-behind`, `a-continued-thread-keeps-its-origin`,
`a-scheduled-assistant-hands-work-off-and-reports-back`, `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`.

#### Wave 0: the scenarios, red for the right reason

All six land as `status: pending`, with `expectFail: { step, class: product }`. In each, the mock model calls `open_thread` in a run
that isn't offered it, which the runner reports as class `product` (`crates/vam-e2e/src/engine.rs:1392`).

| # | Fails today at | Because |
|---|---|---|
| S1 | `run: succeeded` of the scheduled run | The tool doesn't exist. The schedule and "run now" before it work |
| S2, S3 | the first `run: succeeded` | The same |
| S4 | `run: succeeded` of the report run | The same. The hand-off and the child before it work |
| S5 | the `then` step that wants the boss to say "The tool is here" | The mock asks `offersTool: open_thread` and gets no. The "missing" steps pass today, so they must not be the ones named |
| S6 | `run: succeeded` of the run in the request thread | The tool doesn't exist. The saved choice and the request before it work |

**Additions to the runner: none by reading.** What each needs is there:

| Need | Already there |
|---|---|
| A schedule fires | `schedule-broker`, `schedule_run_now`, `wait-scheduled-run`, `scheduled-runs: { count }`. Pattern: `a-scheduled-assistant-hands-work-off-and-reports-back` |
| The report of a hand-off | `wait-run: { agent, label }`, the mock's `contains: "<vam:report"`, `of:` to pick the run |
| A colleague's request thread | the notification gives `threadId`, then `chat.thread: { id, space }`. Pattern: `a-colleagues-request-asks-despite-a-saved-choice` |
| Read any thread or workspace | `identity-request` with `fields` and `remember`. A list takes a selector, such as `threads.name=Units for the March order.threadId` (`get_path`, `engine.rs:3665`) |
| What the model got | the mock's `contains` and `offersTool`, and `thread-records` with `role: user`, `contains`, `max` |
| No second run, no card | `runs: { count }`, and `run: succeeded` with no approval before it |
| A clock that can be set | **not there and not needed**: the edge of the 12 hours is a unit test |

If the builder finds a gap, it reports it and doesn't add a step on its own.

**Pieces** (`e2e/world/`; no plan numbers in names, files or mock labels):

- [x] `agent-that-opens-threads`: default deny; `builtin:open_thread` allow; `schedule_create`, `schedule_run_now`, `delegate_run`
  ask; the schedule reads allow, and `requires: [schedule-broker]`, both as in `agent-that-schedules-and-delegates`.
- [x] `agent-that-answers-colleagues-and-opens-threads`: `agent-that-answers-colleagues-and-asks-before-writing` plus
  `builtin:open_thread` allow. The spec names one piece. S6 needs a tool with "Always allow" and `request_reply`, so it needs its own.

**Details that decide right or wrong**

- S1: the two calls have one key but another title and message. So the loop guard stays quiet, and the reads can show that the
  first question is unchanged. Expect `"opened":true`, then `"opened":false`, one thread with this name, `scheduled-runs` 1, and no `prepared.key`.
- S2: the user message holds `</vam:prepared>`, an empty line and the words. A second message has no frame (`max: 1`). `task_start`
  names the person as its source. The thread read still has `prepared`. Then the opening chat uses the key again: `"opened":true`.
- S3: five calls in the first message, then a second message in the same chat with the sixth key and after it the first key. With all six
  in one answer of the model, the order would decide which is refused.
- S5: the child has the rule and is still not offered the tool. That is the point of using the piece twice.
- S6: the owner saves "Always allow" for `write_file` first. In the opened thread the card has `alwaysOffered: false` and the
  colleague's reason. Before that, the same tool ran with no card in the owner's own chat.

#### Items

Commands: `cargo test -p <crate> --lib -- <names>`, with the settings of `scripts/ci/local.sh` (one shared `target`). Then
`scripts/ci/local.sh --fast --base origin/feat/assistant --scenarios <the wave's>`.

**TM-5.1 The tool's name, gate and words (TM-R500, R513).** New module `open_thread.rs` with `open_thread/tests.rs`, shaped as
`pin_app.rs:20-65` (`catalog_entry`: host command, `brings_outside_words: false`). Places that must know the name:
- `session.rs`: `gate_open_thread` beside `gate_pin_app` :1285, and the reserved names in `merge_tool_catalog` :1305. `manager.rs:2566`: the call.
- `crates/vam-spec/src/validation.rs:2785`: the reserved adapters. `host_tools.rs:1266-1295`: the guard on the adapter, then the call.
- `session_targets.rs:54`, `app_surface.rs:419`: the two lists. `effect_path.rs:73` `is_internal_adapter`: it saves in one transaction of
  its own, and a repeated call is covered by the key, so it needs no effect journal.
- `crates/vam-runtime/src/skills.rs`: the name :56, a spec function beside `pin_app_tool_spec` :837, `boot_candidate_tools` :1132.
- Accept: a rule that allows gives the tool with no card. A company's ask gives a card, a company's deny refuses. A skill's own tool with
  this name is refused, also in a session that isn't offered it. The description is at most 600 characters and says the five things of TM-R513.
- `cargo test -p vam-orchestrator --lib -- open_thread_needs_its_own_rule a_company_rule_still_asks_or_denies a_skill_tool_named_open_thread_is_refused`
- `cargo test -p vam-spec --lib -- the_open_thread_adapter_is_reserved`; `cargo test -p vam-runtime --lib -- open_thread_schema_and_description`

**TM-5.2 Who may open one (TM-R501).** One function, `may_open(store, session_id)`, asked by the gate and again by the call. It reads
the bound run from VAM's records, then: the rule by `chores::offers` (:65) for exactly `builtin:open_thread`; `run_source` against
none, `SCHEDULE_RUN_SOURCE` and `REPORT_SOURCE_PREFIX` (`delegation.rs:34,37`); `SYSTEM_RUN_PREFIX` (`outside_action_confirm.rs:54`);
the shared App of the run and of the workspace; the person, by the part of `check_with_limit` (`delegation.rs:650`) that reads
`run_caller` and `to_caller`, compares the owner and refuses an App key.
- Take that part out into one helper that both use. The texts of `delegate_run` stay byte-equal, and its tests stay unchanged.
- Don't use `chores::standing` (:163): it wants the chosen assistant and a run the person started.
- An allow list for the source: anything else is refused, also a source that doesn't exist yet.
- Accept: S5 green. Each row of the unit, both offered and called. Unreadable means refused.
- `cargo test -p vam-orchestrator --lib -- each_kind_of_run_may_or_may_not_open_a_thread`, and the tests of `delegation`

**TM-5.3 The record and the opening (TM-R502 to R505, R512).** The table is made in `open_thread::initialize_schema`, called in
`workflow.rs` beside :782, with an index on (`space_id`, `key`) and one on `from_thread_id`. `spaces.rs`: `OriginKind::Prepared` (:165, `as_str`
:176, `parse_strict` :187) and `create_prepared_thread_in(conn, ..)` after the pattern of `create_background_thread_in` :1005, with
`created_via = 'run'`. The call, in this order:
1. The shape of the arguments, with the texts of the spec's table. Characters are counted for `title` and `key`, bytes for `message`.
2. `may_open`, then the pause (TM-5.4). Both take the store's lock, so they come before the transaction.
3. One immediate transaction: an unanswered thread with this key in this workspace, else the limit, else the three rows.
- **Answered** is one SQL function: a row in `runs` names the thread, except `state = 'CANCELLED' AND session_id IS NULL`
  (`inbox_store.rs`, `cancel_queued_run`). Use the indexed columns of `RUNS_OF_CHAT` (`whose_words.rs:46`), without its `session_id` filter.
- **The limit** walks `parent_thread` from the opening chat upwards, with a cap and a guard against a circle, as `judge_chat` :591.
- The limit's clock is an argument of the inner function, so the unit can stand at the edge.
- **Erasing:** `app_retention.rs`, `erase_space_rows_except` :215, one `DELETE` before the threads go (:290).
- Accept: S3, S4 green. No run, no queued message, no notification, no card. A refusal writes nothing.
- `cargo test -p vam-orchestrator --lib -- a_thread_without_its_question_is_not_saved one_unanswered_thread_for_each_key
  five_threads_in_twelve_hours each_refusal_has_its_text an_erased_workspace_keeps_no_questions`

**TM-5.4 The pause goes along (TM-R506).** `whose_words.rs`: one small `pub(crate)` function that calls `check_session` :957 and gives the
mark to save, with the mapping of `note_grant` :1036 (clear gives none, a cause gives its text, "could not check" and "not counted" give `unchecked`).
A second one writes the `chat` mark on a connection the caller holds (`write_mark_on` :686, as `copy_chat_mark` :1050 does).
- Accept: S6 green. A mark that can't be written opens no thread.
- `cargo test -p vam-orchestrator --lib -- a_prepared_thread_starts_with_the_pause_of_its_opener`

**TM-5.5 The reads (TM-R507, and the list half of R509).** `api/threads.rs`, `get_thread` :620: the field `prepared` from the record, beside
`request` :675. Both reads give the kind through `origin_json` (`delegation.rs:2045`; `api/spaces.rs:132`), which needs no change. A thread
with no history is read already (`empty_loaded` :732). `read_threads/answer.rs:149` `plain` leaves the new kind out by itself: a test only.
`docs/api/openapi.yaml`: `ThreadOrigin.kind` :8330, new `ThreadPrepared` beside `ThreadRequest` :8351, `prepared` on the thread read :6119.
Then regenerate `sdk/typescript/src/generated/openapi.d.ts` (`npm run gen`), because CI compares it.
- Accept: S1 green. The key is in no answer. Another person gets the same answer as for any thread that isn't theirs.
- `cargo test -p vam-orchestrator --lib -- only_a_prepared_thread_has_the_field read_threads_is_not_offered_in_a_prepared_thread`
- `cargo test -p vam-spec --test openapi_yaml`

**TM-5.6 The question comes with the answer (TM-R508, R509).** The frame is built in `open_thread.rs` from the record, with `neutralise`
(`delegation/report.rs:226`). It goes in **where the history was read, in one place used by both callers** of `prepare_thread_context` and
`apply_thread_start`: `run_lifecycle` (`api/mod.rs:3255`) and the task that starts over (`api/resume_run.rs:392-430`).
- "Holds no message" means the thread's **log** has none: both `ThreadStart::Fresh` and `ThreadStart::Legacy` (:3894). See the traps.
- For `Legacy` the frame stands directly before the new words, so it is put before `user_prompt` ahead of `replay_prompt`.
- The stored spec, `task_start` (:3297), the timeline and the run's title keep the typed text. The guest sends the frame back as part of the
  user message, and so it gets into the history.
- A record that can't be read ends the run like a history that can't be read. A thread of another kind asks the table nothing.
- Queued answers start through the same function, so they need no code of their own, only the test.
- Accept: S2 green.
- `cargo test -p vam-orchestrator --lib -- the_question_is_given_until_it_is_in_the_history`

**TM-5.7 Only the person's own words go to memory (TM-R510).** One function in a new small module, `own_words.rs`: it takes a run and a text
and gives back what the person typed. The caller says which text it has: the one stored with the run, or the one given to the agent.
`memory_ingest.rs`, `build_request` :171, uses it before its check for an empty text. ME4 uses the same function when it searches with the
person's words at the start of a run.
- **A prepared question** is cut only if it equals the frame built from this thread's record, at the very start.
- **A request's frame** is cut only from the run VAM put it in (question 5), with the id of this thread's request, at the very start.
- The function never searches for a tag in the middle of a text. `typed_prompt` (`read_threads/view.rs:685`) serves another reader and stays.
- Accept: each row of the unit. A tag that a person typed stays, in every kind of thread. Nothing left means nothing sent.
- `cargo test -p vam-orchestrator --lib -- memory_gets_no_words_put_in_front`, and the tests of `memory_ingest`

**TM-5.8 An upgrade waits for the answer (TM-R511).** `spaces.rs`: the two `SELECT`s of `mark_threads_fresh_start` :661 and
`mark_threads_fresh_start_using` :700 leave out prepared threads in which no run has started (question 1). `continue_thread_fresh` :761 copies the origin
already, so the kind stays. The record stays on the old thread, so the new one has no field and no question: a test only.
- Accept: both ways of marking. After the upgrade the answer runs in the same thread, on the new version, with its question.
- `cargo test -p vam-orchestrator --lib -- an_upgrade_leaves_an_unanswered_thread_in_place a_continued_prepared_thread_does_not_ask_again`

**TM-5.9 Docs (TM-R513).** `docs/src/content/docs/runtime/tools.md`: a section `## Opening a thread that waits` after "Delegating to another
agent" (:360): who gets it, the three fields, the answer, the limit, the refusals, what the agent gets with the answer, the pause.
- Accept: read in review (the spec says Unproven); `scripts/ci/local.sh --fast` green, with its docs checks.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios, two pieces | none (S1 to S6 red, right reason) | vam | Sonnet low | 60 min | none | `CI: scenarios=S1..S6` (ids above) | [x] | #594 |
| 1 | TM-5.1, then 5.2, 5.3, 5.4, 5.5 | S1, S3, S4, S5, S6 | vam | Sonnet high: who may use the tool, and a pause that must not get lost. Reviewer Sonnet high | 150 min | 0 | S1, S3 to S6, `only-the-chosen-assistant-with-the-rule-may-pin`, `a-colleagues-request-asks-despite-a-saved-choice`, `a-report-leaves-the-outside-words-pause-behind`, `a-scheduled-assistant-hands-work-off-and-reports-back` | [x] | #597 |
| 2 | TM-5.6, then 5.7, 5.8, 5.9 | S2 | vam | Sonnet high: the start of every run, and what goes to memory. Reviewer Sonnet medium | 120 min | 1 | S2, S1, `a-continued-thread-keeps-its-origin`, `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`, `queued-message-runs-after-the-task` | [x] | #597 |

- CI doesn't run on lanes, so the scenarios of the CI column run locally before each merge. `lane=yes` in no wave: no VM path changes.
- One commit for each item, in that order. If the context gets tight in wave 1, open the PR after TM-5.4 and give TM-5.5 with S1 to wave 2.
- Between waves 1 and 2 an answer has no question in front. Nothing published has the rule, so nobody meets it. Don't release between them.
- The orchestrator reads `may_open`, the transaction of TM-5.3 and the place of the frame in TM-5.6 itself before a merge.

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 **decided by the owner: the default** | TM-R511 keeps only an unanswered thread in place, and "answered" includes an answer that still waits to start. If an upgrade comes while it waits, the thread is marked, the answer starts in a new thread, and the agent never gets its question. TM-R508 wants it to get the question "also when the message had to wait" | An upgrade also leaves a prepared thread alone while no run in it has started. For the key (TM-R503) "answered" stays as the spec says |
| 2 | The first run started and failed before its message was saved, then an upgrade comes. The next answer goes on in a new thread, without the question | Follow TM-R511 as written. It is rare, and the person still sees the question in the old thread |
| 3 | A field that is missing or not a text is stopped in the guest, by the check every tool has (`invalid arguments for open_thread: ..`), before VAM's own text | Keep it. VAM has the spec's texts too, and the unit tests them there |
| 4 | The chain of continued chats is longer than the cap, or a stored run that may name the thread can't be read, so the key or the limit can't be judged | Refuse with "VAM could not save this. No thread was opened" |
| 5 | How `own_words` knows that VAM put a request's frame in a run: no record says it | It is the first run that names this request thread, and the text starts with a frame that has this thread's request id. A new record would be more than the spec asks |

Only question 1 changes behaviour. None changes a route or a locked decision.

#### Risks and traps

- **`Fresh` isn't the only start without history.** A run that failed after its start leaves a turn in the timeline and nothing in the log. The
  next start is `Legacy`. A check for `Fresh` alone loses the question, and S2 doesn't see it. The unit must have this row.
- **Two callers.** `resume_run.rs` starts a task over by the same two functions. A frame put in only in `run_lifecycle` is lost there.
- **Don't store the frame.** TM-R508 wants the run's stored text as typed, so the frame goes in after the history was read and never in
  `api/run_start.rs`.
- **The store has one connection behind a lock.** `check_session` and `to_caller` take it themselves. Called inside the transaction they hang.
- **A small gap** lies between the check of the pause and the transaction. The spec accepts it. Keep nothing slow between the two.
- **The pause of a report.** `others` in the child doesn't pause the run that got its report, so such a thread starts with none. That is right
  (TM-R506), and the unit has it next to the other causes, which do travel.
- **Both checks in one transaction.** With the key read before it, two calls at once give two threads. With the count read before it, they pass the limit.
- **The key comes before the limit, the shape before both** (TM-R505, R503).
- **The default thread.** The pattern functions set `default_thread_id` when it is empty. A prepared thread must not become the workspace's
  default: leave that line out.
- **`clean_label` (`spaces.rs:75`)** turns an empty name into a fallback and has its own error texts. Check the title with the spec's rules first.
- **`OriginKind` is matched in several files,** and tests list its kinds (`spaces.rs:1649`, :1860). Read every `_ =>` arm, not only what the
  compiler finds.
- **Tests that count or list tools** (`app_surface`, `session_targets`, `skills.rs:1851`) get one more. The tool must not show up in a session
  without the rule.
- **The mock model** must not make the same call twice: the loop guard would end the run for another reason.
- **The e2e node is shared.** Find threads by name inside the scenario's own workspace, and count runs there only.
- **An older node** ignores the table and reads the kind as a person's thread. No migration is needed in either direction.
- **An app from before TM6 shows the frame** as part of the person's message. So no listing gets the rule before TM6 (the spec's release notes).
- **Other phases edit this file too.** Merge by keeping both sections and both rows.

#### Phase close

All 14 requirements are met and the six scenarios are active and green.

- [ ] At the release: nodes first, then the app with TM6, then the listing that gets the rule.

**Left for later:** `read_threads` doesn't show prepared threads. ME4 uses `own_words` when it searches with the person's words.

**Team checklist: TM5**

Setup: a node with this version, and a test agent with the rule `builtin:open_thread` set to `allow` and a schedule. The
published listings don't have the rule before TM6.

1. Let the schedule run with a job that lacks a number. **See:** a new thread with the agent's title, no card, and no run in it.
2. Let the same schedule run again before you answer. **See:** still one thread.
3. Answer in the thread. **See:** the agent knows what it asked. Until TM6 the app shows the question as part of your message.
4. Send a second message there. **See:** the question isn't repeated.
5. Upgrade the workspace while another such thread waits, then answer it. **See:** the answer runs in that same thread.

**Report:** pass, or the step number with the text you saw.

### Phase TM3: Send in Teams (VAM's part)

**Spec:** vam-marketplace `spec/features/assistant/3-teams-send.md` (TM-R250, TM-R251, TM-R252). One wave, one pull request.

| Requirement | Where | Proof |
|---|---|---|
| TM-R250: a header that changes the method is refused before the token is read | `Envelope::screen`, `connection_envelope.rs` | unit `a_method_override_is_refused` |
| TM-R251: a tool that can write to more than one address isn't called "Done" after a stop | `reserve_write` and `settle_confirmed`, `effect_path.rs` | unit `a_tool_that_can_write_twice_is_not_called_done` |
| TM-R252: one request leaves, with the edited words, and the same call asks again | no code: it guards what is there | scenario `a-message-goes-out-once-with-the-edited-words` |

The Graph mock logs the words of a Teams message (`text=`).

- R250 is for every connection, not only Microsoft's. A skill that sends one of the three headers with a placeholder now fails.
- R251 counts addresses to write to, not writes: a tool with one address that writes there twice still reads "Done",
  also when a slot lets it reach two chats.
- The row of a half-done call stays `confirmed`. Under a plain `allow` rule the same call isn't asked about again, so such a tool needs
  "ask" or "ask every time".
- vamd passes an ask card on without the `decision` that the card may leave out. The app adds it (Squrell-App #171).

### Phase ME3: About you

**Spec (the authority):** `spec/features/memory/11-about-you.md`, ME-R300 to ME-R317, 18 requirements.
**Breakdown:** 2026-12-27, read against `8e8200c8` (ME1 and TM1 are in). Nothing was run. **Status:** verified 2026-12-28 (#598, #602, #603, #604), not released. Approved by the owner 2026-12-28, all default answers.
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

**Piece** (`e2e/world/`): [x] `agent-that-asks-before-it-remembers`: default deny, `builtin:remember` ask, `builtin:memory` allow, `release: true`,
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
| 0 | scenarios, one piece | none (S1 to S7 red, right reason) | vam | Sonnet low | 60 min | none | `CI: scenarios=S1..S7` (ids above) | [x] | #598 |
| 1 | ME-3.1 to ME-3.6 | none yet: the tool doesn't list the scope | vam | Sonnet high: the approval gate, where a wrong "yes" shares a fact unasked, and what reaches a prompt. Reviewer Sonnet high | 150 min | 0 | `remember-asks-after-the-run-reads-flagged-text`, `always-allow-and-always-deny-are-remembered`, `a-pinned-fact-is-in-the-next-threads-prompt`, `the-pinned-brief-rides-in-the-second-system-message`, `a-shared-app-brief-holds-only-space-facts`, `app-memory-is-off-by-default-and-read-only-when-on`, `a-stopped-memory-broker-means-no-brief-and-the-run-goes-on` | [x] | #602 |
| 2 | ME-3.7 to ME-3.12, in that order | S1 to S7 | vam | Sonnet medium: a migration, two crates. Reviewer Sonnet high for `gate.rs` and every SQL with a scope key | 180 min | 1 | S1 to S7, the eight of ME1, and the others with the memory service that the spec names | [x] | #603 |
| 3 | ME-3.13, ME-3.14 | none | vam | Sonnet low | 45 min | 2 | S1, `the-assistant-recalls-a-personal-preference-in-a-new-thread` | [x] | #604 |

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

#### Phase close

All 18 requirements are met, the seven scenarios are active and green, and each wave had its review. Not run: a real model or
embedding provider (ME7), a microVM. For the release: the spec's "Release notes" as they are; one registration of the service
covers ME1 and ME3.

**For ME4 to ME6**

- An approved share uses the columns `share_used_by`, `share_covers` and `share_retried_by` on `approvals`.
- Pins ignore playbook step guards.
- A hook that is slow holds the App's call gate for up to its 30 s limit.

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

### Phase ME4: Memories with your message

**Spec (the authority):** `spec/features/memory/12-memories-with-the-message.md`, ME-R400 to ME-R417, 18 requirements.
**Breakdown:** 2026-12-28, read against `7baf80f1`. Nothing was run. **Status:** approved by the owner 2026-12-29, all default answers. Verified 2026-12-29 (#606 to #612).
Paths: `mem/` is `brokers/vam-memory/src/`, `orch/` is `crates/vam-orchestrator/src/`, `inf/` is `crates/vam-inference/src/`.

**The order is the service, then the parts in vamd that nothing calls yet, then the search with its switch.** A run can only turn the switch
on in the wave that has all of its checks. Two rules, ME-R402 and R405, hold for `ingest` whatever the switch says.

#### Scenario delta

The spec's eight, all new, layer `process`, `needs: process`. All also have `org-admin` and `memory-broker`, unless the table says otherwise.

| # | Scenario | Proves | Given | Why |
|---|---|---|---|---|
| S1 | `a-fitting-memory-comes-with-the-message` | ME-R401, R410, R411, R412, R415 | `agent-that-remembers-with-shell-and-guarded-edit` (it may read a file) | The main case, in each model request |
| S2 | `with-the-switch-off-no-memory-comes-with-the-message` | ME-R400 | `agent-that-remembers` | It ships off |
| S3 | `a-message-that-fits-nothing-gets-no-note` | ME-R404, R406 | `agent-that-remembers` | Pins, messages and one shared word don't count |
| S4 | `a-memory-with-the-message-is-found-by-meaning` | ME-R406, R407 | `mock-embedding-key`, `agent-that-remembers`, `memory-broker-embedding` last | The search with a model |
| S5 | `a-memory-with-the-message-never-reaches-another-member` | ME-R403 | `org-administrator`, `org-member`, `agent-that-remembers` | The security case |
| S6 | `a-run-that-waited-gets-the-same-note` | ME-R413 | S1's agent, `org-member` for the event stream | One search for each run |
| S7 | `a-fact-forgotten-in-the-run-leaves-the-note` | ME-R414 | `agent-that-remembers` | Forgotten means gone at once |
| S8 | `a-stopped-memory-service-sends-the-message-alone` | ME-R408, R415 | `agent-that-remembers` | A service that is down stops nothing |

Nothing is changed or retired. By unit only: ME-R402, R405, R409, R416, R417.

#### Wave 0: the scenarios, red for the right reason

All eight land as `status: pending` with `expectFail: { step, class: product }`. A harness switch that doesn't exist is refused at the start of
the run (`crates/vam-spec/src/harness.rs:798`), and the runner calls that `product`. So each is red at its **first chat with the switch on**.
That is the right reason only for today, so the last column names what keeps it red if the switch alone were there.

| # | Fails today at | Still red with only the switch, at |
|---|---|---|
| S1 | the last chat | the first request without the fact, so the answer isn't the one for both requests |
| S2 | a control chat in `when`, before the last one: the same message with the switch on shows the fact (question 1) | the control's `outcome: shown` |
| S3 | the last chat | the event `memory.suggested` with `outcome: none` |
| S4 | the last chat | the note with the fact |
| S5 | a control chat of the first member, who gets both facts | the control's `shown`, then the other member's `none` |
| S6 | the chat that waits | the first request without the fact, so no card comes |
| S7 | the last chat | the id for `forget` stands only in the note |
| S8 | the chat after `stop-broker` | the event with `outcome: unavailable` |

S2 passes today without its control, and `then` can't help, because it only says what is absent. The control stays in `when`, so `then` is the spec's.

**Runner.** One gap: `check` refuses an event name it doesn't know. Add `memory.suggested` to `PLANNED_EVENTS` (`crates/vam-e2e/src/events.rs:66`); wave 3 moves
it to `KNOWN_EVENTS`. The rest is there: `stop-broker`; `chat: { harness, as, agent, space }`; `create-space`; `event: .., absent: true`; `thread-records` with
`absent: true`; `receipt` fields. `approve` finds the run that waits, also when a later run was started; `expect: { of: N }` reads it after that. `expect: event`
can't count, `stream-expect: { count: 1 }` can: open the stream before the run, as `org-member`, with `data.runId` of that run. If the builder finds another
gap, it reports it and adds no step on its own.

**Details that decide right or wrong**

- **The step label is part of the message.** `e2e-step:gets-the-car` adds five words to what is searched. Use one word that is in no fact. S4 has a cosine of 0.50
  with one word, 0.46 with two and 0.43 with three; the bar is 0.45. Its message is
  embedded again when it is kept, so the number of calls must tell the search from that. No fact holds the words `e2e` or `step`.
- **Mock rules.** The note is the last message, so `stepStart`, `lastRole: tool`, `toolName` and `contains` don't hold. Use `step`, `anyContains` and `afterTool` or
  `notAfterTool`, which look before the last message. `anyContains` takes one text: `personal): Client updates` stands only in the note's line, never in a tool answer.
  "No note" is the rule `anyContains: "[Harness note: saved facts"` with an answer that must not come. Pins are in the system prompt, where `anyContains` doesn't look.
- **Every save is proved** with `Remembered f_` and no `memory_similar:`. Two facts in one scenario share less than half of their words.
- S1: the first request is `notAfterTool: read_file`, the second `afterTool: read_file`, both with the fact. Its last answer says that both had it.
- S5: the second fact is shared, so it needs a card. Both members use the same agent. S6: the better fact shares three words with the message and none with the first fact. It is saved with the same agent in the new workspace.
- S7: `forget: "{{last:f_}}"` reads the id from the note. The second request may hold the id, so look for the words.

#### Items

Commands: with the settings of `scripts/ci/local.sh` (one shared `target`). Then `scripts/ci/local.sh --fast --base origin/feat/assistant --scenarios <the wave's>`.
New code: `mem/suggest.rs`, `orch/suggested_memories.rs`, `bench/memory/src/suggest.rs`.

**ME-4.1 The export (ME-R403, the service).** `mem/tools.rs` :10, `tool_specs` :163; `mem/manifest.rs` :40 with the label; `mem/broker.rs` `run_once` :133; the four
pieces `e2e/world/memory-broker*.yaml`. The stamp checks are those of `ingest` (`mem/ingest.rs` `locked_gate` :36), with their own words.
- In the two embedding pieces `suggest` has `requiredSecrets`, like the other tools; `manifest_json` :15 must do it too.
- `run_once` calls `mark_asked`, which writes. `suggest` skips it (question 3). A file that is being cleaned still answers `at_work`.
- `cargo test -p vam-memory --lib -- the_scope_comes_from_the_stamp no_person_or_an_app_is_refused no_fit_is_an_empty_list equals_the_e2e_piece_manifest suggest_is_host_only`

**ME-4.2 Which facts (ME-R404).** A query of its own beside `facts_to_compare` (`mem/store/vectors.rs:213`), which has no date, no pin and no age. Conditions: the
scope keys of the stamp, live, no message, not pinned, `COALESCE(last_used, recorded)` inside the retention days (as `remove_unused`, `mem/store.rs:608`).
- Never `retire_unused`, `finish_removals` or `mark_used`: they write. `date` is the first ten characters of `valid_from`, as in `mem/recall.rs:174`.
- About you only with `about_you_on` (`mem/rules.rs:125`).
- `cargo test -p vam-memory --lib -- pinned_space_and_messages_stay_out about_you_off_is_not_suggested an_expired_fact_stays_out suggest_writes_nothing being_shown_is_not_use`

**ME-4.3 A password in plain words (ME-R405).** `mem/gate.rs` beside `refuse_secret` :158, a second function that calls it. `ingest` (:118) and `suggest` use the new one,
`remember` (`mem/remember.rs:336`, :494) keeps the old one.
- The check sees the whole text, before the cut to 1,000 characters (characters, not bytes). `ingest` checks its 4,000 first, as today.
- `api key` is two words. "Right after" allows spaces after `:` or `=`. Test the spec's four sentences word for word, and German ones with `ist`.
- `cargo test -p vam-memory --lib -- a_password_in_plain_words_is_a_secret talk_about_passwords_is_not a_secret_is_neither_compared_nor_embedded a_secret_behind_the_cut_still_refuses a_long_text_is_cut a_password_in_plain_words_is_refused`

**ME-4.4 What fits (ME-R406).** All in `mem/suggest.rs`, with its numbers. Shape: `similar::closest` (`mem/similar.rs:40`). Its `COMMON` and `content_words` are private: open
them to the crate, change nothing else there (the words without a final `s` are compared in `suggest.rs`).
- `cargo test -p vam-memory --lib -- the_meaning_bar the_word_bar a_fact_without_a_vector_is_judged_by_words a_failed_model_falls_back_to_words at_most_three_closest_first`

**ME-4.5 The model, without the lock (ME-R407; ME-R416, the service).** `Embedder::embed` (`mem/embed/mod.rs:189`) gets a limit for each call; the others pass `TIMEOUT` :30.
`suggest` reads under the lock (`one_at_a_time`, `mem/broker.rs:86`), lets go, embeds, takes the lock, checks `at_work` again and reads which facts still live.
- The mutex isn't re-entrant, and `run_once` takes it for all exports today. Take it out for this one export only.
- The tokens go out with `usage::attach`, also when it falls back to words.
- `cargo test -p vam-memory --lib -- only_the_text_is_embedded nothing_to_compare_embeds_nothing a_slow_model_falls_back_to_words a_fact_forgotten_meanwhile_is_left_out other_calls_go_on_while_suggest_waits no_words_are_logged`

**ME-4.6 The free test (ME-R417).** A command in `bench/memory/src/main.rs` :45, `bench/memory/suggest/set.json`, and the service's own function, not a copy.
- **Commit the list before the first run.** If it doesn't pass, the bar gets stricter, never the list. Report the printed scores in the pull request.
- The crate has only a binary, so `--lib` finds nothing.
- `cargo test -p vam-memory-bench --bin vam-memory-bench -- the_set_is_complete the_word_search_passes_the_line`

**ME-4.7 Only typed words (ME-R402).** `orch/own_words.rs` :30: after the request's frame, cut the lines for tags at the end, then the app line, the `[Attachment: ..]` lines and the
content in front. `memory_ingest.rs` :183 has it at once; `build_steer_request` :200 needs the last part, for a text without a run's frame.
- The lines for tags: move that part of `typed_prompt` (`orch/read_threads/view.rs:688`) and use it in both. Only ids of `run_mentions`; what can't be read leaves nothing.
- The text is written in Squrell App, `src/components/dashboard/DashboardChatView.tsx:1055-1083`; the two files the spec names read it. Put copies of real messages in the tests:
  one file, two files, a file without text (only its line), a cut one (`...[truncated]`), only files and no words.
- The end is the **last** line that names one of the files, so a file that holds such a line is cut whole. The name in it is the file's name, not its path.
- `Text::Given` has no caller (only the test at `memory_ingest.rs:691`). It may go.
- `cargo test -p vam-orchestrator --lib -- lines_for_tagged_people_are_cut the_app_line_and_files_in_front_are_cut a_file_that_holds_an_end_line_is_cut_whole an_unclosed_file_leaves_nothing the_same_text_further_down_stays memory_gets_typed_words_only a_steer_with_a_file_is_kept_without_it`

**ME-4.8 The note in a request (ME-R411).** `inf/broker.rs`: a source beside `LedgerNoteSource` :137, and a step beside the board note's :1629, on the lanes `Main` and `Note`, also on a resample.
- Place: before the guest's todo note if the last message is one (`is_recitation_note`), else at the end; then the board note, as today.
- Don't change `context_hint`: a resample keeps its label. The number of notes at the end goes to the provider in `WireOptions` (`inf/wire.rs:131`), set by the host only.
- `inf/provider.rs`: the Anthropic body skips one note, by the lane (:1583); the OpenRouter body skips none (:1362). Both skip what the host counted. The board note alone must keep its place.
- The positions of kept thinking (`replays`, :1698) are worked out after the notes are in, and the fallback's copy (:1813) is made after them too. Keep it so.
- `cargo test -p vam-inference --lib -- the_memory_note_is_added_after_the_observer memories_come_before_the_plan_note memories_come_before_the_guests_todo_note a_resample_carries_the_same_memory_note no_memory_note_on_side_lanes an_unreadable_memory_note_sends_the_request_unchanged the_moving_mark_sits_before_both_notes the_openrouter_mark_sits_before_both_notes`

**ME-4.9 The column (ME-R413, its table).** `orch/hook_context.rs`: `initialize_schema` :42 with `add_column_if_missing` (`orch/spaces.rs:369`), `save_row` :99 as an upsert that names its own column.
- A row with lines and no pins has an empty `text`; `load_row` :119 already reads that as none.
- `cargo test -p vam-orchestrator --lib -- an_earlier_table_gets_the_column pins_and_suggestions_do_not_overwrite_each_other the_lines_go_when_the_run_ends`

**ME-4.10 The switch (ME-R400).** `crates/vam-spec/src/harness.rs`: `Context` :221, its default :243, the entry for a switch that is left out :668. The base digest must not move.
- `cargo test -p vam-spec --lib -- suggest_memories_is_off_and_left_out_by_default`

**ME-4.11 Who gets a search, and with which words (ME-R401, R402; ME-R403, vamd's half).** `gated_caller` (`orch/memory_ingest.rs:226`), shared. `brokers_left_out` (`orch/hook_context.rs:240`) is asked
once in `orch/api/run_start.rs:1100` and answers both the pins and the search.
- The words come from `crate::api::extract_prompt_from_inputs` and the stored spec; the function of the same name in `run_context` has a default text that nobody said.
- A steer that became a run has no source (`merged_task`, `orch/inbox.rs:488`). Its text can be several messages in one: the shapes are cut only at the very start and end.
- An approval without `suggest` isn't a search: no call and no event.
- `cargo test -p vam-orchestrator --lib -- only_a_persons_message_starts_a_search a_queued_message_searches_when_it_starts a_steer_that_became_a_run_searches an_agent_that_may_not_use_memory_gets_no_search unreadable_rows_mean_no_search only_the_persons_words_are_searched an_empty_text_is_not_searched an_older_approval_means_no_call`

**ME-4.12 The call, its time and its answer (ME-R407, vamd's half; ME-R408, R409).** Start it after `dispatch_on_request` (`orch/api/run_start.rs:1103`), take it in `run_lifecycle` (`orch/api/mod.rs:3163`) just
before `dispatch_run_prompt` :3305. The call has the shape of `answer_recall` (`orch/memory_tool.rs:1065`): key, `invoke_admitted`, `absorb_usage`, `redact_key`.
- One clock from the start of the search, dialing included, not a new 1.5 seconds when the machine is ready.
- `memory_refused:` and `memory_scope_refused:` are `refused`; every other error or wrong answer is `unavailable`.
- `cargo test -p vam-orchestrator --lib -- the_embedding_is_recorded_for_the_run the_start_answers_before_the_search a_machine_that_is_ready_waits_no_longer_than_the_limit a_late_answer_is_dropped every_failure_sends_the_message_alone a_wrong_answer_is_dropped lines_fit_1_kb_and_are_never_cut a_fact_stays_on_one_line`

**ME-4.13 The note (ME-R410, R412, R413).** The stored thing is the lines; the note is made from them for each request, in the source given to the broker beside :1104 in `orch/brokers.rs`. `fence_block`
(`orch/hook_context.rs:136`) writes `vam:hook:<broker>`: use the same id rule with the source `vam:memory`.
- Resumed runs go through `restore` and never through `run_lifecycle`, so they need no code, only the test.
- `cargo test -p vam-orchestrator --lib -- the_note_has_the_fixed_text a_fact_cannot_close_the_fence the_same_lines_give_the_same_bytes the_note_is_in_no_record_and_no_guest_input a_restarted_run_gets_the_same_note lines_that_cannot_be_written_are_not_used`

**ME-4.14 Forgetting (ME-R414).** Where the saved machines are dropped today: `forget_answered` and `forget_unfinished` (`orch/memory_tool.rs:338`, :350; called in `orch/host_tools.rs:4648`, :4555). One lock covers "note the
removal and clean the rows" and "check the ids and write the lines". Runs by `owner_user_id`, all rows of that person.
- An unfinished removal names its id only in `forget` or `replaces`. For the third case see question 4.
- `cargo test -p vam-orchestrator --lib -- a_forgotten_fact_leaves_the_persons_notes an_unfinished_forget_counts_too a_fact_forgotten_during_the_search_is_not_written another_persons_note_stays`

**ME-4.15 Event, receipt, logs (ME-R415; ME-R416, vamd).** The event after the lines are stored. `MemoryFacts` (`orch/receipt.rs:384`) and its block :1299, beside `brief`; `brief_facts` (`orch/hook_context.rs:391`) shows how ids are
read back. Move the event name in `crates/vam-e2e/src/events.rs`. S1 to S8 become `active`.
- `cargo test -p vam-orchestrator --lib -- the_memory_block_lists_suggested_ids a_run_with_only_suggested_has_the_block only_stored_lines_count_as_shown no_words_are_logged`

**ME-4.16 Docs and spec rows (ME-R400 to R417, the spec's "Docs and trackers to change").** The six pages, `design/harness.md` :163, the rows in `4-`, `5-`, `6-`, `8-`, `9-` and `10-*.md`, in `assistant/5-prepared-threads.md` and in `ledger-views/2-host-plan-note.md`.
- The page about memory states the rules of ME-R402 and R405 for kept messages too. Accept: read in review; `scripts/ci/local.sh --fast` green.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios, one planned event name | none (S1 to S8 red, right reason) | vam | Sonnet low: known steps and pieces. Reviewer Sonnet medium | 60 min | none | `CI: scenarios=S1..S8` (ids above) | [x] | #606 |
| 1 | ME-4.1 to ME-4.6 | none: nobody calls `suggest` | vam | Sonnet medium: one crate and its benchmark, after patterns that exist. Reviewer Sonnet high for the scope keys and the lock | 150 min | 0 | `recall-is-never-offered-to-the-model`, `ingest-is-never-offered-to-the-model`, `a-message-with-a-secret-is-not-kept`, `a-similar-fact-is-found-by-meaning`, `recall-finds-a-fact-by-meaning-with-the-org-embedding-model`, `recall-falls-back-to-keywords-when-the-embedder-is-down`, `node-init-installs-and-registers-the-memory-broker`, `node-init-installs-the-memory-broker-with-an-embedding-model` | [x] | #607 |
| 2 | ME-4.7 to ME-4.9 | none: the note has no source yet | vam | Sonnet medium: two crates and a column, all specified. Reviewer Sonnet high: whose words may leave vamd | 120 min | 1 | `the-host-plan-note-reaches-the-model-when-the-switch-is-on`, `todo-is-recited-each-turn-when-enabled`, `the-assistant-recalls-what-the-person-said-in-an-earlier-thread`, `the-assistant-recalls-what-the-person-said-mid-task`, `an-answered-thread-gives-its-question-once`, `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`, `a-pinned-fact-is-in-the-next-threads-prompt`, `claude-thinking-survives-a-real-tool-loop` | [x] | #608 |
| 3 | ME-4.10 to ME-4.15, in that order | S1 to S8 | vam | Sonnet high, security-critical: who gets whose facts, and a race that could bring a forgotten fact back. Reviewer Sonnet high | 180 min | 2 | S1 to S8, wave 2's, `a-stopped-memory-broker-means-no-brief-and-the-run-goes-on`, `a-shared-app-run-cannot-reach-personal-memory`, `a-shared-pin-is-only-in-the-prompt-of-agents-that-may-use-memory`, and the others with the memory service | [x] | #609 |
| 4 | ME-4.16 | none | vam | Sonnet low: docs and tables. Reviewer Sonnet medium | 45 min | 3 | S1, S2 | [x] | #610, #611 |

**Where a requirement is complete.** Wave 1: R405, R417. Wave 3: all others (R403, R404, R406, R407 and R416 have service units in wave 1; R402, R411 and R413 have units in wave 2). They are set to `met`
with their scenarios or last units.

- `lane=yes` in no wave: no VM path changes. The guest reads the harness, so its image is built anew at the release.
- One commit for each item. If wave 1 gets tight, open the pull request after ME-4.5; the free test is then wave 1b and still comes before wave 3. If wave 3 gets tight, don't merge a part of it: the switch without ME-4.14 would show a forgotten fact.
- The orchestrator reads ME-4.2's query, ME-4.7, the gates of ME-4.11 and the lock of ME-4.14 itself before a merge.

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 | S2 passes before anything is built, because it only says what is absent | A control chat with the switch on stands before the last chat, in `when`. S5 gets one too. `then` stays as in the spec |
| 2 | The release notes say that nothing changes while the switch is off, but ME-R402 and R405 also hold for `ingest`, which has no switch | Build as specified. Wave 4 adds one line to the release notes that states the two rules for kept messages |
| 3 | Each call to the service first marks runs in which a forget could not be written down. That is a write, and ME-R404 says that `suggest` writes nothing | `suggest` skips it. The next other call does it |
| 4 | A share without `replaces` whose answer is lost may have moved a personal fact, and no id is known (ME-R414) | Also take out the line with the same text as the share |
| 5 | The machine doesn't start, or the run is stopped, so nobody takes the answer | No lines are stored, and the event says `late` |

None changes a route, a locked decision or what the spec asks. Question 2 adds a line to an approved spec, so the owner should see it.

#### Risks and traps

**Other open work.** TM6 is in Squrell App and vam-marketplace, so it shares no file. If TM6 changes how the app writes files or the app line into a message, ME-4.7's tests need the new form. ME5 depends only on ME3 and will
touch `mem/broker.rs`, `mem/tools.rs`, `mem/manifest.rs`, the four pieces and `hosted/memory.md`: don't run it beside wave 1. Other branches were not looked for on the remote.

- **A search that overtakes the pins.** Started before `dispatch_on_request`, it holds the service's lock and with it the start's answer.
- **`gated_caller` says nothing about `memory` rules.** Both checks are needed: the person's run, and ME-R313's answer. `brokers_left_out` also returns "nothing to leave out" when there is no memory service.
- **The pins' row.** `apply` writes at the start, the lines come later. Any `INSERT OR REPLACE` that is left loses one of them.
- **Logs.** An error of the service or `Debug` of a request can hold words. Log a cause, never the error.
- **`orch/ledger_note.rs` may import no memory path** (its test at :174), so nothing of ME4 goes there.
- **Tests that change:** the tool counts in `mem/tools.rs` and `mem/manifest.rs`, every `Embedder` in `mem/embed/`, `memory_ingest.rs:584-711`, and the receipt's memory tests from `orch/receipt.rs:2022`.

#### Phase close

ME-R400 to R417 are met, the eight scenarios are active and green, and each wave and the whole phase had a review.
**The free test (ME-R417) passes, with no margin:** 1 of 20 messages that nothing fits gets a fact (at most 1), 9 of 10 shown facts are right
(9 of 10), 8 of 20 fitting messages get theirs (8). With two shared words for every message it missed (2, 9 of 11, 8), so the owner chose on
2026-12-29 that a message with more than 12 different words must share three (#612).

| Check | Result |
|---|---|
| `cargo test -p vam-orchestrator --lib` | 4740 pass |
| `vam-memory`, `vam-inference`, `vam-spec`, `vam-e2e` | pass |
| The 51 scenarios with the memory service or a plan note | 50 pass; 1 shared a call counter with a new scenario, fixed, passes. After #612 only the eight of this phase ran again: 8 pass |

Not run: `local.sh --fast` as a whole (its clean-up test failed from 2026-12-29 on because of a fixed date, fixed in v0.1.0-rc.11), the smoke set, a real
model or embedding provider (ME7), a microVM.

**At the release**

- [ ] vamd first, or vamd and the memory service together. ME1 and ME3 went out with v0.1.0-rc.11, so ME4 needs one more registration of the service.
- [ ] Two rules for kept messages hold from the upgrade on, also with the switch off: typed words only, and no password in plain words.

**For ME5 to ME7**

- ME5: a fact deleted or changed through a route must leave the notes of running runs too. Use `removal_starts` or `apply` in `orch/suggested_memories.rs`.
- ME7: the bar by meaning, the cost and the wait, `thinking_dropped`, the owner's choice 5, and which profiles turn the switch on. A message that
  waits in a busy workspace can't carry the harness input, so it gets a search only once a profile has the switch on.

**Team checklist: ME4**

Setup: a node with this version, vamd and the memory service together. An agent that may use `remember` and `memory`. The switch is off, so steps 2 to 5
start the chat with `POST /v1/runs` and `inputs.harness` `{"context": {"suggestMemories": true}}`.

1. In the app, tell the agent "Client updates: short, numbers first", and ask it to remember that. **See:** it says that it saved it.
2. New thread with the switch: "Write the update for the client". **See:** a short update with the numbers first. The receipt lists one id under `suggested`.
3. The same with "What is a good synonym for happy?". **See:** no `suggested` in the receipt.
4. Stop the memory service and repeat step 2. **See:** the agent answers as usual, without the fact.
5. Start the service again, ask the agent to forget the fact, then repeat step 2. **See:** no `suggested`.
6. In the app, send "my password is hunter2", and in a new thread ask what you said about a password. **See:** it finds nothing.

**Report:** pass, or the step number with the text you saw.

### Phase ME5: Memory routes

**Spec (the authority):** `spec/features/memory/13-memory-routes.md`, ME-R500 to ME-R522, 23 requirements.
**Breakdown:** 2026-12-29, read against `aa6beaf8`. Nothing was run. **Status:** approved by the owner 2026-12-29, question 1 as in its default.
Paths: `mem/` is `brokers/vam-memory/src/`, `orch/` is `crates/vam-orchestrator/src/`.

**The order is the service, then the parts in vamd that nothing calls yet, then all four routes at once.** Until wave 5 no route exists, and nothing in vamd calls
the new forms. The routes, their checks, the notes, the saved machines and the contract reach the lane together, so no state on the lane shows a route without its checks.

#### Scenario delta

The spec's eleven, all new, layer `process`, `needs: process`. The usual limit of 3 to 8 gives way to the approved spec's list. All also have `org-admin`, `org-member` and
`memory-broker`, unless the table says otherwise.

| # | Scenario | Proves | Given | Why |
|---|---|---|---|---|
| S1 | `a-person-sees-what-every-agent-keeps` | ME-R503, R504, R505, R506 | `agent-that-remembers`, `agent-with-every-tool-and-memory` | The list, with each filter and two pages |
| S2 | `a-person-corrects-a-memory` | ME-R508, R509, R517 | `agent-that-remembers` | A new text, once, and the old words off the disk |
| S3 | `a-person-shares-a-memory-and-takes-it-back` | ME-R509, R510 | S1's two agents | Sharing works both ways, without a card |
| S4 | `a-person-deletes-a-memory-and-its-message` | ME-R514, R517 | `agent-that-remembers` | Deleted is as gone as forgotten |
| S5 | `a-person-deletes-everything-one-agent-keeps` | ME-R515 | S1's two agents | A whole list goes, and no other |
| S6 | `a-message-on-its-way-is-not-kept-after-its-list-is-deleted` | ME-R516 | `agent-that-remembers-with-shell-and-guarded-edit` (its `edit_file` asks) | The race with a run that goes on |
| S7 | `a-memory-deleted-on-the-list-leaves-a-waiting-run` | ME-R520 | S6's agent | The note of a run that waits |
| S8 | `nobody-else-reaches-a-persons-memories` | ME-R500, R519 | `agent-that-remembers`, `org-member-email` (the other member), `org-administrator`, `org-publisher`, `shared-app-that-remembers` | The security case |
| S9 | `memory-routes-refuse-what-they-do-not-take` | ME-R502, R503, R508, R512, R515 | `agent-that-remembers` | Each code, and nothing changed |
| S10 | `without-a-memory-service-the-list-says-so` | ME-R501 | no `memory-broker`, no agent | A node without the service |
| S11 | `a-stopped-memory-service-is-said-on-the-list` | ME-R501 | `agent-that-remembers` | A service that is down is no empty list |

Nothing is changed or retired. By unit only: ME-R507, R511, R513, R518, R521, R522.

#### Wave 0: the scenarios, red for the right reason

All eleven land as `status: pending` with `expectFail: { step, class: product }`. None of the paths has a route today, so each is red at its **first `identity-request` that wants
a 2xx**: it gets a 404, which the runner calls `product`. That is the right reason only for today, so the last column names what keeps it red if the routes merely existed
(right status, nothing behind it).

| # | Fails today at | Still red with only the routes, at |
|---|---|---|
| S1 | the first `GET` | the two rows with `agentName`, `scope` and `pinned`; then the second page with the other id |
| S2 | the `GET` that reads the id | the new id in `PATCH`, the same id again, `broker-files-lack` for the marker, and the agent's answer with the new text |
| S3 | the `GET` that reads the id | the second agent finds the fact, and after the second change it doesn't |
| S4 | the `GET` that reads the id | `deleted: 2` twice, then the 404 with its code, and `broker-files-lack` |
| S5 | the `GET` before the first delete, which shows all three facts | which facts the lists show after each delete |
| S6 | `DELETE` by `agentUrn` | the event `memory.ingested` with `outcome: refused` |
| S7 | the `GET` that reads the id | the model request after Allow, which must lack the fact |
| S8 | the member's own `GET`, which shows the fact | the empty lists of the others, `memory_not_found` for the id, `deleted: 0`, and the fact in the member's own list at the end |
| S9 | the `GET` that shows the fact and the message | each code; then the same fact and message again |
| S10 | the `GET` | `available: false`, then the 503 with `memory_unavailable` and `retryable: false` |
| S11 | the `GET` before the service stops | 503 twice with `retryable: true`, then the same fact after the start |

**Two things pass today for the wrong reason.** Every 403 for the App key (its list denies by default), and every 404 (there is no route). So a 2xx for the owner of the fact stands
before them in S4 and S8, and every refusal is checked with its `code`, never by the status alone.

**Runner.** No gap found, so no new step and no new event name. `identity-request` (`crates/vam-e2e/src/identity.rs:146`, run at :905) has all methods, a session, a key or an App key, a fixed
`idempotencyKey` or `false`, `remember`, `fields`, `lacks` and `headers`. `{{urn:piece}}` and `{{word}}` are encoded in paths (`engine.rs:4151`). `get_path` (`engine.rs:3682`) takes an index or `key=value`.
`stop-broker`, `start-broker` and `broker-files-lack` (`cleanup.rs:215`) exist; `memory.ingested` is a known event. Three limits: no matcher counts a list, so say `memories.2: { absent: true }`;
`broker-files-lack` wants 8 bytes or more (`check.rs:1068`); a fixed key is refused on a `get`. If the builder finds a gap, it reports it and adds no step on its own.

**Details that decide right or wrong**

- **Wait for `memory.ingested`** of a run before a message is listed, counted or deleted. A message is kept after its run ends, so `deleted: 2` is 1 without the wait.
- **A marker stands in one message only.** A later chat that holds it is kept again, and `broker-files-lack` is then red for the wrong reason. Ask for the fact with other words. Prove
  first that the marker is there (`present: true`), in the same step form.
- S1 and S5: share the fact in the chat, with its card, not with `PATCH`, so a fault in `PATCH` isn't read as a fault of the list. For `pageSize=1` keep the first id and check that the second page lacks it.
- S6: the delete comes while the card is open, and the `kind=message` list is empty **before** it too. The proof is the event, not the empty list.
- S7: a control in `when` shows the fact in the request before the card. Without it the scenario passes when the switch does nothing. The rules of ME4 for step labels and `anyContains` hold.
- S8: the other member and the administrator use the same agent as the member, and delete with that `agentUrn`. The App key belongs to the shared App, and all four routes are tried.
- S9: the password has no digits and no symbol (`password: sunflower`), so only the wider check catches it. The text of 301 characters holds no secret.

#### Items

Commands: with the settings of `scripts/ci/local.sh` (one shared `target`). Then `scripts/ci/local.sh --fast --base origin/feat/assistant --scenarios <the wave's>`. The names are filters, and some
stand in more than one module (`no_words_are_logged`), so the older tests of that name run too.
New code: `mem/list.rs`, `mem/change.rs`, `orch/api/memories.rs`.

**ME-5.1 The export `list` (ME-R519, reading).** `mem/tools.rs` :10, `tool_specs` :173; `mem/manifest.rs` `manifest_json` :15 and the label :46; `mem/broker.rs` `run_once` :134; the four pieces `e2e/world/memory-broker*.yaml`.
- `manifest_json` gives the embedding key to every tool: leave out `list`. The tests at `mem/manifest.rs` :159 and :268 say "every tool" and "`suggest` is the last": change them.
- `run_once` calls `mark_asked` :92, which writes. `list` skips it, as `suggest` does (question 6), but keeps the `at_work` check and the lock.
- Gate: `locked_gate` as for `ingest` (`mem/ingest.rs`), and an empty Space. A `run_source`, an App or a missing id is `memory_scope_refused:`. The agent `urn:vam:host:me` means "all agents" and **never** goes into
  `scope_for` (`mem/gate.rs:104`): that would make a list of its own.
- `cargo test -p vam-memory --lib -- the_person_comes_from_the_stamp no_person_or_an_app_is_refused equals_the_e2e_piece_manifest`

**ME-5.2 Which rows, and their shape (ME-R503, R504, R507; ME-R521, the service's list).** A query of its own in `mem/list.rs`, from the stamped person: the About you key, and one agent's key or the range `personal:<length>:<user>:`.
- **The range has an exact upper bound, never `LIKE`:** a user id may hold `_` or `%`. The length in the key keeps `ann` and `anna` apart; test exactly that.
- Expiry as in `facts_to_suggest` (`mem/store/vectors.rs:274`): `COALESCE(last_used, recorded)` inside the retention days. Pinned facts and messages never expire. About you is listed whatever `about_you_on` says.
- A tenant without a file gets an empty list, and no file is made. Never `retire_unused`, `finish_removals` or `mark_used`.
- `cargo test -p vam-memory --lib -- filters_are_joined another_persons_rows_are_never_read a_person_id_that_starts_alike_is_another_person a_message_is_whole reading_writes_nothing an_expired_fact_is_left_out about_you_off_is_still_listed no_words_are_logged`

**ME-5.3 Pages and words (ME-R505, R506, the service).** Newest first by `valid_from`, then `id`, with "before (time, id)" as the start; one row more than asked says if there is a next page.
- Never `rowid`: a rewrite of the file may change it. Compare the time as it is stored, and give it back unchanged for the token.
- `search_lists` (`mem/store.rs:763`) joins words with "or" and can't be used. Here it is "and" of quoted words, each with `*` behind the quote. Split as the index does, so that an accent written as a mark of its own doesn't cut a word.
- `cargo test -p vam-memory --lib -- pages_have_no_gap_and_no_repeat a_row_deleted_between_pages_moves_none a_rewrite_of_the_file_moves_none every_word_must_be_there the_start_of_a_word_is_enough search_signs_are_only_text`

**ME-5.4 The export `change`, text and scope (ME-R508, R509, R511; ME-R519, changing).** `mem/remember.rs`: `replace` :472, `save` :319, `other_list` :306. The manifest, label, pieces and pins of ME-5.1 once more, with `change` as the seventh tool.
- Read the row by id first. Its `scope_key` must be the key made from the stamped **person** and the row's own agent, else `memory_not_found:`. Only then build a `Caller` with the stored agent. A Space row fails this check by itself.
- `fact` :244 takes the run and thread of the call; here both are empty. The category comes from the old row.
- For a text that is saved already, `replace` can pin the fact that stays but not unpin it, and it answers early when both are the same fact. `pinned: false` needs its own way, in the same transaction.
- `other_list` leaves About you out while it is off. That is right for ME-R511; the refusal of ME-R512 must come before it.
- `cargo test -p vam-memory --lib -- list_and_change_are_host_only a_message_cannot_be_changed an_expired_fact_is_not_found text_scope_and_pin_change_in_one_step a_change_keeps_category_agent_and_pin a_moved_fact_goes_back_to_its_own_agent the_messages_of_its_run_go_too an_existing_text_leaves_one_copy the_same_text_changes_nothing a_similar_fact_does_not_stop_a_change`

**ME-5.5 The checks of a change (ME-R512, R513; ME-R521, the service's change).** `check_save` (`mem/rules.rs:94`), `check_cap` and `check_pinned_cap` (`mem/remember.rs` :283, :265), `refuse_secret_in_words` (`mem/gate.rs:167`) for a new text only.
- The cap counts the list that grows: a correction in a full list passes, a move into one doesn't. All checks come before the first write.
- `cargo test -p vam-memory --lib -- the_checks_of_a_save_hold a_password_in_plain_words_is_refused a_full_list_and_full_pins_say_so a_correction_works_in_a_full_list about_you_off_takes_no_change a_changed_fact_waits_for_its_vector no_words_are_logged`

**ME-5.6 Only the pin (ME-R510).** `set_pinned_under` (`mem/store.rs:566`) and `pin_in_tx` :1189 don't touch `last_used`. Set it in the same transaction, only when an event is written, and only for this export.
- `cargo test -p vam-memory --lib -- a_pin_keeps_the_id an_eleventh_pin_is_refused a_fact_that_was_just_unpinned_stays`

**ME-5.7 The same change again (ME-R517, changing).** Table `idempotency` (`mem/store.rs:83`), `record_idem` :939, under the person's About you key.
- `event_id` is `NOT NULL`, and a call that changes nothing has no event: write an empty text there. The result of a change is the bare id, so its rows can be found by the fact and told from `Remembered f_...`.
- **Every way a fact goes takes the digest along:** do it in `delete_words` or `remove_in_tx` (`mem/store/removal.rs:82`), which forget, replace, expiry, `erase` and the marks all use.
- `finish_removals` :342 comes before the key is read. A key row can exist while words are still on the disk, and the answer is then still a 503.
- `cargo test -p vam-memory --lib -- a_repeated_change_answers_the_same_fact the_digest_goes_with_the_fact`

**ME-5.8 Delete one (ME-R514; ME-R518, the service; ME-R519, deleting).** `mem/erase.rs` `erase` :15 with exactly one of three forms; `forget` (`mem/store/removal.rs:383`) with the count and the stored agent.
- `{before}` needs a Space and the new forms need an empty one. Check the form against the stamp before anything is read.
- A message takes nothing along: `going_with` :188 is for facts.
- An unfinished delete that is asked again with another key: `is_unconfirmed` :523 leaves messages out, and nothing gives a count. See question 3.
- `cargo test -p vam-memory --lib -- an_id_takes_its_messages_along a_message_leaves_the_facts about_you_off_still_deletes an_unfinished_delete_is_finished_when_asked_again a_space_call_reaches_no_person a_persons_call_reaches_no_space`

**ME-5.9 Delete a list (ME-R515; ME-R517, deleting).** `{all: "agent"}` is the list of the stamped agent, and `urn:vam:host:me` is refused there. `{all: "about_you"}` goes through `going_with` for each fact. One transaction, cause `forgotten`.
- Today `erase` answers `Erased 0` early when the tenant has no file. **The new forms must not:** the key and the mark of ME-5.10 are written for an empty list and a new tenant too.
- `cargo test -p vam-memory --lib -- one_agents_list_goes_and_no_other about_you_goes_with_its_messages all_agents_at_once_is_refused no_file_holds_the_words_after_a_list_is_deleted a_repeated_delete_answers_the_first_count a_repeated_empty_delete_deletes_nothing_new`

**ME-5.10 The mark (ME-R516, the service).** Migration 7 in `MIGRATIONS` (`mem/store.rs:31`): list key and time, one row for each list, overwritten by the next delete. Written in the transaction of ME-5.9, for `{all: "agent"}` only.
- `ingest_with` (`mem/ingest.rs:91`) knows `said_at` only after `parse`: check the mark right after it, before the key, the cap and the embedding. Compare whole seconds, "up to" included.
- `replay` (`mem/store.rs:1023`) empties only the derived tables. Leave the new one alone.
- `cargo test -p vam-memory --lib -- a_message_from_before_the_delete_is_refused a_message_from_after_it_is_kept the_list_mark_survives_a_restart_and_a_rebuild`

**ME-5.11 The notes and the searches (ME-R520).** `orch/suggested_memories.rs`: `Removal` :646, `removal_starts` :656, `apply` :789, table `memory_note_removals` :632. A way in that takes ids or "the whole list" instead of the arguments of a `remember` call.
- `answered` :709 reads ids from the words `Remembered ..., replaced ...` and `Forgot ...`. Let the service give those words beside its data.
- **A whole list** needs a mark in the record: a column through `add_column_if_missing` (`orch/spaces.rs:369`), because a new table is pinned by `orch/app_retention/tests.rs:1157`. An old record reads as "not a whole list".
- It empties the rows of all the person's runs and drops their searches under way, under one lock: the notes first, then the database, as `apply` does. If the rows can't be rewritten, nothing of them is served all the same.
- After a lost answer the person's searches show nothing for one minute. Use a clock that a test can move.
- `cargo test -p vam-orchestrator --lib -- a_fact_deleted_by_a_route_leaves_the_notes a_deleted_list_empties_the_persons_notes a_lost_list_delete_keeps_searches_quiet_for_a_minute a_request_that_never_left_changes_no_note another_persons_notes_stay_after_a_route`

**ME-5.12 The saved machines, and a restart (ME-R520).** `drop_for_person` (`orch/suspend.rs:1514`). In a run, the machines are dropped beside the `Removal` and not by it (`orch/memory_tool.rs` :406, :417), so its `Drop` leaves them.
- For a route both belong together, also when the answer is lost. A pin-only change does neither.
- `finish_removals` :860, called at `orch/bin/vamd.rs:815`, cleans only the notes today. It must also drop the person's saved machines, and start the quiet minute for a whole list (question 5).
- `cargo test -p vam-orchestrator --lib -- a_route_that_removes_drops_the_persons_snapshots`

**ME-5.13 When a message was sent (ME-R516, vamd).** `build_request` (`orch/memory_ingest.rs:172`) takes the time the run was made. For a queued message that is when it was queued. For steers that became a run of their own it is when they were
joined (`merge_steers_into_queued`, `orch/inbox_store.rs:590`), which can be after the delete. Their rows keep their own `created_at` and name the new run in `started_run_id`, so the first time can be read there. See question 1.
- The spec names no test for this: add `a_steer_that_became_a_run_counts_from_its_first_message`, with a row in the spec's change table.
- `cargo test -p vam-orchestrator --lib -- a_steer_that_became_a_run_counts_from_its_first_message`

**ME-5.14 The call (ME-R501, R513, R517, R518, R519, vamd).** `orch/api/memories.rs`. The model for a stamp made by the host is `erase_request` (`orch/memory_erase.rs:158`): tenant, person, agent, all else empty.
- **Read the approval and the address yourself** (`orch/hsp_store.rs` :123, :275): a read error is the usual storage 503, a missing, disabled or older approval is "not usable". `require_enabled_approval` (`orch/hsp_registry.rs:378`) gives an `Hsp` error, which `orch/api/error.rs:343` makes a 403. No `Hsp` error may leave by `?`.
- `preflight_invoke` :272, then `invoke_with_retry` (`orch/hsp.rs:112`). Its timeout is for one try and doesn't cover the dial: put **one** limit of 10 or 30 seconds around it all.
- **`NotSent` does nothing, everything else counts as lost.** Start the `Removal` just before the send, after the dial; a `Removal` that is dropped counts as lost.
- A client that goes away ends the handler. Run a write and what follows it in a task of its own, and only wait for it there.
- The digest covers key, route, id or filter, and body, each with its length, so that two requests can't give the same bytes. No secret is bound to the call.
- `cargo test -p vam-orchestrator --lib -- an_older_approval_is_no_service a_wrong_answer_is_unavailable an_unreadable_approval_is_not_no_service no_key_goes_with_a_route another_request_is_another_key an_unfinished_removal_is_unavailable a_slow_service_is_unavailable the_stamp_holds_the_person_and_one_agent`

**ME-5.15 Who may call, and with what (ME-R500, R502; ME-R503, R505, R508, R517, vamd).** `authorize` for `runs:write`, `ensure_ready` (`orch/api/mod.rs:433`), `require_idempotency_key` (`orch/api/auth.rs:977`). No row in `app_key_allowlist` :168.
- **Codes:** `ApiError.code` is a fixed set, so use the shape of `typed` (`orch/api/pins.rs:52`), with `retryable` as an argument. The service's `memory_bad_request:` is a 400 only for a message, else a 503.
- **Paging:** `orch/api/paging.rs` allows 1,000 and refuses with another code. Map its errors to `memory_bad_request`, clamp to 100, and give the token a kind of its own.
- Read the query by hand: unknown names, a name that comes twice and wrong values are a 400 of ours. The extractors of axum answer with their own body and may repeat the value.
- The shape of an id: `is_fact_id` (`orch/hook_context.rs:427`); another shape is the 404, without a call. The order of refusals is question 2.
- `cargo test -p vam-orchestrator --lib -- an_app_key_cannot_reach_memories the_scope_is_needed a_space_fact_is_not_found each_refusal_has_its_code every_missing_id_answers_the_same wrong_filters_are_refused a_foreign_token_shows_own_rows_only a_page_is_at_most_100 a_change_names_something_to_change the_key_is_needed`

**ME-5.16 The answer (ME-R504, R521, vamd).** The rule for names is in `your_agent_author` (`orch/delegation/report.rs:1227`), but its fallback is the whole URN; here it is `agent_label_of` (`orch/notifications.rs:1831`), and the URN itself if that is empty. One read for each agent of a page.
- Check every row of the service before it is used: id, kind, scope, times. A wrong one makes the whole answer a 503.
- `TraceLayer` (`orch/api/mod.rs:353`): give its span the path alone. An error of the service or `Debug` of a request can hold words: log a cause, never the error. The test reads the log at `TRACE`.
- `Cache-Control: private, no-store` stands on refusals too.
- `cargo test -p vam-orchestrator --lib -- the_shape_of_a_fact_and_a_message a_hidden_or_missing_agent_has_the_end_of_its_urn neither_text_nor_q_is_logged answers_are_not_cached`

**ME-5.17 The routes and the contract (ME-R522).** `.merge(memories::routes())` beside `orch/api/mod.rs:288`, `docs/api/openapi.yaml` beside `/v1/me...` :96, `crates/vam-spec/tests/openapi_yaml.rs`, then `npm run gen` in `sdk/typescript`. S1 to S11 become `active`.
- One commit for all of it: `crates/vam-orchestrator/tests/apps_api.rs` (from :888) wants a `.route("...")` literal for each path in the contract, and tries every route with an App key.
- `cargo test -p vam-spec --test openapi_yaml -- openapi_has_the_memory_routes`; `cargo test -p vam-orchestrator --test apps_api -- the_route_sweep_finds_the_routes_and_an_app_key_reaches_none_but_its_own`; `npm run check:gen` in `sdk/typescript`

**ME-5.18 Docs and spec rows (the spec's "Docs and trackers to change").** `hosted/memory.md`, `hosted/overview.md`, `orchestrator/api.md`, `orchestrator/user-isolation.md`; change rows in `4-`, `8-`, `9-`, `10-`, `11-` and `12-*.md`; here the ME5 row, the team checklist and the note for ME6.
- Accept: read in review; `scripts/ci/local.sh --fast` green.

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios | none (S1 to S11 red, right reason) | vam | Sonnet low: known steps and pieces. Reviewer Sonnet medium | 75 min | none | `CI: scenarios=S1..S11` (ids above) | [x] | #614 |
| 1 | ME-5.1 to ME-5.3 | none: nobody calls `list` | vam | Sonnet medium: one module that only reads. Reviewer Sonnet high: whose rows | 100 min | 0 | `recall-is-never-offered-to-the-model`, `ingest-is-never-offered-to-the-model`, `erase-is-never-offered-to-the-model`, `a-memory-with-the-message-is-found-by-meaning`, `a-similar-fact-is-found-by-meaning`, `node-init-installs-and-registers-the-memory-broker`, `node-init-installs-the-memory-broker-with-an-embedding-model` | [x] | #614 |
| 2 | ME-5.4 to ME-5.7 | none: nobody calls `change` | vam | Sonnet high, security-critical: a fact moves between lists, and digests of words must go. Reviewer Sonnet high | 150 min | 1 | wave 1's, `a-correction-replaces-the-saved-fact`, `sharing-a-saved-fact-leaves-one-copy`, `an-about-you-fact-never-reaches-another-member`, `the-similar-check-never-shows-another-members-fact`, `a-pinned-fact-is-in-the-next-threads-prompt` | [x] | #618 |
| 3 | ME-5.8 to ME-5.10 | none: nobody calls the new forms | vam | Sonnet high, security-critical: deletes, and the race with a message on its way. Reviewer Sonnet high | 150 min | 2 | `erase-is-never-offered-to-the-model`, `a-deleted-workspaces-facts-are-erased-when-memory-is-back`, `forgetting-a-fact-removes-the-message-it-came-from`, `a-message-that-asks-to-forget-is-not-kept`, `a-message-with-a-secret-is-not-kept`, `the-assistant-recalls-what-the-person-said-in-an-earlier-thread` | [x] | #618 |
| 4 | ME-5.11 to ME-5.13 | none: no route calls them | vam | Sonnet high, security-critical: a lock, a restart and a lost answer that could bring a deleted fact back. Reviewer Sonnet high | 120 min | 0 | the ME4 eight, `the-assistant-recalls-what-the-person-said-mid-task`, `approval-suspends-and-resumes`, `steer-changes-the-running-task` | [x] | #618 |
| 5 | ME-5.14 to ME-5.17 | S1 to S11 | vam | Sonnet high, security-critical: who gets whose memories. Reviewer Sonnet high | 210 min | 3, 4 | S1 to S11, the ME4 eight, waves 2's and 3's, `a-saved-choice-is-only-the-owners`, `a-shared-app-run-cannot-reach-personal-memory`, and the others with the memory service | [x] | #620 |
| 6 | ME-5.18 | none | vam | Sonnet low: docs and tables. Reviewer Sonnet medium | 45 min | 5 | S1, S10 | [x] | #621 |

**Where a requirement is complete.** Wave 1: R507. Wave 2: R511. Wave 5: all others. They have service units in waves 1 to 3 (R503 to R506, R508 to R510, R512 to R519, R521) and vamd units in wave 4 (R516, R520). Each is set to `met` with its
scenarios or last units.

- `lane=yes` in no wave: no VM path changes, and the guest image stays. The orchestrating thread runs the tests of the CI column itself; a lane gets no CI run.
- One commit for each item. Wave 4 shares no file with waves 1 to 3 but may not run beside them on one `target`; the table's order is the default.
- If wave 5 gets tight, don't merge a part of it. ME-5.14 to ME-5.16 can stand in a pull request of their own only while no route is merged into the router.
- The orchestrator reads ME-5.2's query, the owner check of ME-5.4 and ME-5.8, the digest rows of ME-5.7, the mark of ME-5.10, the lock of ME-5.11 and `NotSent` in ME-5.14 itself before a merge.

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 | ME-R516 counts a message by when it was sent. Steers that missed their task and became one run are stamped with the time they were joined | Approved by the owner 2026-12-29: use the time of the first of them, so a delete in between refuses them all. `savedAt` and `recall` then show that time too. The other way keeps a message that was typed before the delete |
| 2 | A request is wrong and the service isn't usable: which answer? | Scope, then key, then the request (400), then the id's shape (404), then the service (503). The same request is then refused the same way on every node |
| 3 | An unfinished delete is asked again with a new key (ME-R518): what is `deleted`, and does it work for a message? | The ids that went in the same transaction and that nobody was told of, so the first count. It works for a message too |
| 4 | `pageSize=0`, and a parameter that comes twice | 0 is the default, 50, as in every list. A parameter that comes twice is a 400 |
| 5 | vamd stops while a list is deleted, so the answer is lost and one minute may have passed or not | At the start it counts as lost: all notes emptied, saved machines dropped, and the quiet minute starts then |
| 6 | Each call to the service first marks runs in which a forget could not be written down. That is a write, and ME-R507 says that the list writes nothing | `list` skips it, as `suggest` does (ME4, question 3). The next other call does it |
| 7 | After a `rebuild` every fact has the time of the rebuild as `lastUsedAt` | Leave it. One line in the docs |

None changes a route or a locked decision. **Question 1 changes behaviour** (the time shown on some messages); the owner chose the default on 2026-12-29. Questions 2 to 7 fill in what the spec leaves open.

**Where the spec and the code differ.** Between `47f0c2b2` and `aa6beaf8` nothing changed that the spec builds on. Two sentences don't hold yet and are built here: "a message that waited in the queue counts as sent when it was queued" holds for
queued messages, not for joined steers (ME-5.13); "a restart finishes what was cut off" holds for the notes, not for the saved machines (ME-5.12). "The usual token" needs its own limit and error code (ME-5.15).

#### Follow-ups

- Rebuild the word index so that all accents fold. Today `q` folds only the accents of Latin letters with one mark (ME-R506).
- Web addresses in the text of a memory, decided by the owner 2026-12-29: `list` and `change` of the memory service take them as text, and
  vamd does not scan the arguments of these two calls for addresses (ME-R519).

#### Risks and traps

**Other open work.** TM6 is in Squrell App and vam-marketplace, so it shares no file. ME6 needs this contract: freeze it with wave 5. `docs/api/openapi.yaml`, the SDK's types and `orch/api/mod.rs` are shared with every lane: after a merge of `main`, make the types
again, never merge them by hand. Other branches were not looked for on the remote.

- **The host's agent value.** `urn:vam:host:me` in `scope_for` gives a list that belongs to nobody. Then an id is "not found" for its owner, or a fact is saved where no one sees it.
- **A 403 for a service that is down.** Any `Hsp` error that leaves by `?`. The same path hides whether the request left.
- **The early return for a tenant without a file** (ME-5.9): no mark and no key, so a message comes back and a repeated delete deletes something new.
- **Digest rows.** One way of removing a fact that forgets them leaves a digest that can be guessed. The test must go through forget, replace, expiry and both list deletes.
- **Many deletes in a row** make other calls wait, because each rewrites the tenant's file. That is accepted in the spec; ME6 uses "delete all".
- **Logs.** The query holds `q`. Check the request span, the error paths, the text of a gRPC status and the runner's own output.
- **Assumed, not read** (the sources of the libraries aren't here): that the default span of `TraceLayer` holds the query; that an answer of 100 messages with 4,000 characters stays under gRPC's default limit, also with four bytes for each character; that a lost connection gives
  a text that `is_transport_error` (`orch/hsp.rs:443`) knows. Wave 1 tests the second with a full page, wave 5 the other two.
- **Tests that change:** the label and the tool count in `mem/manifest.rs` (:185, :243, :268), `mem/broker.rs:461` and `orch/suggested_memories.rs:954`; the number of migrations in `mem/store.rs:1728`; the label in the four pieces and in `hosted/memory.md`. Waves 1 and 2 each add one name.

**For ME6**

- The screen must say what sharing does, because no card does (ME-R509): a shared fact is seen by all the person's agents that may use memory.
- Use "delete all" (`DELETE /v1/me/memories` with `agentUrn` or `scope=about_you`), not a loop of single deletes.
- Every write needs an `Idempotency-Key`. Send the same key again after a 503 with `retryable: true`.

**Team checklist: ME5**

Setup: a node with this version, vamd and the memory service together, the service registered once more. An agent that may use `remember` and
`memory`, its URN in `$AGENT`, and your own API key. Set `VAM=<node url>`, `AUTH="Authorization: Bearer <key>"` and `M=$VAM/v1/me/memories`.

1. In the app, tell the agent "I send reports on Fridays", ask it to remember that, and wait for the run to end. Run `curl -H "$AUTH" $M`. **See:** `available` is true and the fact is there with the agent's name, `scope` `agent`.
2. `curl -H "$AUTH" "$M?kind=message"`, then `curl -H "$AUTH" "$M?q=frid"`. **See:** your message in the first, the fact in the second.
3. With the fact's id: `curl -X PATCH -H "$AUTH" -H "Idempotency-Key: me5-a" -H "Content-Type: application/json" -d '{"text":"Reports go out on Mondays"}' $M/<id>`, twice. **See:** the same answer twice, with a new id. In a new thread the agent says Mondays.
4. The same call with the new id, key `me5-b` and `'{"scope":"about_you","pinned":true}'`. **See:** `scope` `about_you`, pinned, and no card. Another of your agents that may use memory knows it.
5. `curl -H "$AUTH" $M` as another member. **See:** nothing of yours.
6. Ask the agent to remember a second thing, wait for the run to end, take that fact's id from step 1's `curl`, then `curl -X DELETE -H "$AUTH" -H "Idempotency-Key: me5-c" $M/<id>`, twice. **See:** `{"deleted":2}` both times, and the fact and its message are not listed.
7. `curl -X DELETE -G -H "$AUTH" -H "Idempotency-Key: me5-d" --data-urlencode "agentUrn=$AGENT" $M`. Then `curl -H "$AUTH" -G --data-urlencode "agentUrn=$AGENT" $M`, `curl -H "$AUTH" -G --data-urlencode "agentUrn=$AGENT" "$M?kind=message"` and `curl -H "$AUTH" "$M?scope=about_you"`. **See:** `deleted` with a number; that agent's facts and messages are both empty; the fact of step 4 is still in About you. Messages kept by another agent may stay.
8. `curl -X DELETE -H "$AUTH" -H "Idempotency-Key: me5-e" "$M?scope=about_you"`. **See:** the fact of step 4 is gone.
9. Stop the memory service (`sudo systemctl stop vam-broker@memory`) and run step 1's `curl`. **See:** 503 `memory_unavailable`. Start it again. **See:** the list answers.

**Report:** pass, or the step number with the text you saw.

#### Phase close

ME-R500 to R522 are met and the eleven scenarios are active and green. The last change: the arguments of `list` and `change` are not scanned
for web addresses (ME-R519, the owner's choice on 2026-12-29).

| Check | Result |
|---|---|
| `cargo test -p vam-orchestrator --lib`, before the last change | 4815 pass, 2 ignored |
| `hsp_registry::` and `api::memories::`, with it | 51 pass |
| `vam-memory` | 371 pass, 1 ignored |
| clippy 1.97.0 on `vam-orchestrator`, fmt, `vam-e2e check` | clean |
| The scenarios with the memory service or a memories note, S1 to S11 among them | 63 of 63 pass; after a last narrowing of that rule S1 to S11 ran again: 11 pass |

Not run: a real model or embedding provider, a microVM, the whole smoke set, `local.sh --fast` as a whole, the team checklist by hand.

**At the release**

- [ ] vamd and the memory service together, and the service registered once more: its manifest has `list` and `change`.
- [ ] The first start adds a table to each tenant's file. Going back needs a copy of the service's state folder from before.

### Phase ME6: The Memory screen, and Undo in the chat

**Spec (the authority):** Squrell-App `spec/features/memory/14-memory-screen.md`, ME-R600 to ME-R620, 21 requirements, approved 2026-12-30.
**Breakdown:** 2026-12-30, read against Squrell-App `feat/assistant` `d6d5f2b` with `main` `f87758f` merged in. **Status:** approved 2026-12-30, BUILT and verified the same day, on Squrell-App `feat/assistant` `56e2925` (#179, #180). Not released. Run here: unit, browser and Rust tests; not run: Mac app, phone, real node, the spec's checks by hand. Left: a chat line for a fact never read on the page still offers Undo after "delete all"; tests use a written copy of the `remember` answer.
All paths are in Squrell-App. No code of VAM changes. Line numbers are those after the merge of step 0.

**The order is the doors, then the page that reads, then what changes something, then the chat.** Wave 1 builds the only ways to the four routes, so waves 2 to 4 can't
send a request that the doors don't know. Nobody sees the page before pull request B is in.

#### Step 0: `main` into the lane (the thread itself, no agent)

`main` is 53 commits ahead, and the lane has one of its own, the spec. **Tried on 2026-12-30, not pushed: no conflict.** On the merged code `tsc` is clean, all 3,218 unit tests pass, so do the 44 browser
tests of the five specs that must stay green, and the 66 Rust tests of `vamd::`. So: a plain merge commit (`git merge --no-ff origin/main`, sign-off, `[skip ci]`), pushed to the lane without a
pull request. If `main` moved since, run `tsc` and the unit tests again first. With a conflict it becomes a pull request.

What `main` brings that this phase meets: `nginx.conf` has more places of its own under `/v1/`, `src-tauri/src/vamd.rs` reads packed answers, and `e2e/` is in the Docker build. None
changes a sentence of the spec.

#### Scenario delta

The spec's fourteen, all new, with a made-up node in the browser. The usual limit of 3 to 8 gives way to the approved spec's list. Nothing is changed or retired.

| # | Scenario | Proves | Wave |
|---|---|---|---|
| S1 | `a-person-finds-what-agents-remember` | ME-R600, R601, R602, R604, R615 | 2 |
| S2 | `a-long-list-comes-in-pages` | ME-R603 | 2 |
| S3 | `the-screen-says-why-there-is-no-list` | ME-R606 | 2 |
| S4 | `a-person-corrects-a-fact` | ME-R607, R608 | 3 |
| S5 | `a-person-shares-a-fact-and-stops` | ME-R601, R609, R610 | 3 |
| S6 | `a-person-deletes-a-memory` | ME-R611 | 3 |
| S7 | `a-person-deletes-everything-one-agent-keeps` | ME-R605, R612 | 3 |
| S8 | `a-person-deletes-all-of-about-you` | ME-R612 | 3 |
| S9 | `a-change-without-an-answer-is-asked-again` | ME-R613 | 3 |
| S10 | `a-refused-change-says-why` | ME-R614 | 3 |
| S11 | `the-memory-page-works-on-a-phone` | ME-R620 | 3 |
| S12 | `the-memory-page-works-by-keyboard` | ME-R620 | 3 |
| S13 | `a-saved-fact-shows-in-the-chat` | ME-R618 | 4 |
| S14 | `undo-takes-a-saved-fact-back` | ME-R619, R620 | 4 |

By unit, Rust or hand only: ME-R616, R617.

#### Wave 0: the scenarios, red for the right reason

`e2e/memory-screen.spec.ts` has S1 to S12, `e2e/memory-line.spec.ts` S13 and S14. Each starts with `pending()`, as `e2e/ask-colleague.spec.ts:22` does: `test.fail` until it is built, and
`MEMORY_STRICT=1` runs it for real. The wave that turns one green removes that one line and changes nothing else in it.

**The made-up node** is `e2e/fixtures/memoriesNode.ts`: a plain function from a request and a state to an answer, and a thin `page.route` around it over `installMyAssistantMock` (`fixtures/myAssistantMock.ts`).
The browser and the unit tests of wave 1 use the same function (`src/` tests may import from `e2e/fixtures`, as `connectorKeyTypes.test.tsx` does). It follows VAM's `spec/features/memory/13-memory-routes.md`, not this plan:

- Unknown filters, a repeated one, a `PATCH` with another field, and a list delete without exactly one of `agentUrn` and `scope=about_you` are a 400. A write without a key is a 400.
- A new text or scope gives a new id. The same key and request give the first answer again. A gone id is a 404 `memory_not_found`. `deleted` counts the messages too.
- 50 to a page and a token, newest first. `q` matches the start of words. An eleventh pin is a 409 `memory_full`.
- Switches for a test: the next answer is this status and body; the next change is made and its answer lost; the list isn't available; an older node (404 without a code).
- It keeps each request with method, query, key and body. A call that isn't planned fails the test.

| # | Fails today at |
|---|---|
| S1 | the link "Memory" in Profile |
| S2 to S12 | the heading of `/profile/memory`: today that address leads to a chat |
| S13, S14 | the first line in the chat, after the turn's own text is visible |

Eleven fail at one place, so a red run says little about the rest. That is why the node function has its own short unit test, and each scenario asserts the **request** that was sent, not only what
the page says. A scenario that is red elsewhere, for example because a call isn't planned, is not done.

**Details that decide right or wrong**

- S13 and S14 give whole thread records (`recordBodies` of the mock), with the `tool_use` part, the record of role `tool` and its `content`. The form of the answer is the one of VAM's unit tests (`fenced` in `memory_tool.rs`: a fence around `{"result":"..."}`);
  wave 4 replaces it with a real one.
- S1 looks for the searched word in the address, both storages, cookies and the text of console messages. The browser itself writes the address of a **failed** request to its console, so no read fails in S1.
- S7 types a search first, then deletes, and checks the one `DELETE` with `agentUrn` alone. S9 checks that the second request has the same key and body.
- S11 is 390 pixels wide, set in the test. The others run in the project "Desktop Web".

#### Items

**Wave 1**

**ME-6.1 The desktop command (ME-R617, R615).** `memories_route`, `memories_timeout` and `memories_request` in `src-tauri/src/vamd.rs` beside `page_apps_route` (:3657), and the command `vamd_memories` in `src-tauri/src/lib.rs` beside `vamd_page_apps` (:1829, list at :3005).
- The address is cut at the first `?` before it is split. The query is checked by name and shape: for the list `scope`, `kind`, `agentUrn`, `q`, `pageSize`, `pageToken`, each once; for the list delete exactly one of `agentUrn` and `scope=about_you`; none with an id. A fragment, a space or a control character is refused.
- 15 seconds for `GET`, 40 for the rest. `strict_request` (:3743) uses `without_url()` in its error text (question 5), and the text for a refused route doesn't repeat the query.
- Accept: `memories_route_takes_the_four_routes_only`, `memories_keep_the_status_and_the_key`, `memories_have_their_time_limits`, `memories_errors_hold_no_address`.

**ME-6.2 The web server (ME-R616).** One more place in `nginx.conf` for `/v1/me/memories`, as the spec's last section says. Write it as `location ^~`, so no pattern below can take it, with the same `proxy_*` lines as `/v1/`.
- Accept: unit `the web server logs no memory request`, which finds the block and both settings (pattern: `src/pageframe/cspHash.test.ts`). There is no Docker service here, so also try `apt-get install nginx-light`, run a copy with a dead upstream and look for the word in both logs. If that doesn't work here, say so: step 7 by hand covers it.

**ME-6.3 The service (ME-R602, R606, R613, R614, R615, R617).** `src/services/memories.ts`, after `pageAppWrite` in `services/pageApps.ts:165`: list, change, delete one, delete a list; `src/services/memoryWords.ts` with every text of ME-R606 and ME-R614 as a table.
- One kind of error, with the case and nothing of the request: refused (status, code, retryable) or **unsure**. Unsure is no connection, time over, 502, 504, 503 with `retryable` true or missing, and a 2xx whose body can't be read (question 3). The node's own `message` is never shown.
- 15 and 40 seconds on the web too (`timeoutMs`; without it 30). The key comes from the caller and is always sent. Without one, `apiRequest` and Rust each make their own, and "Try again" would be a second request.
- The ids that are gone, in memory only, for the page and the chat (question 2), emptied at sign-in and sign-out beside `forgetVoiceSetting` in `App.tsx`.
- Accept: units `a memory row` (the malformed row), `each failed read has its words`, `each refusal has its words`, `one key for one press`, `a list waits 15 seconds and a change 40`, `an error never holds the search`, on the web and through the desktop command (pattern: `pins.desktop.test.ts`), against the made-up node.

**Wave 2**

**ME-6.4 The page and the way to it (ME-R600, R601).** `src/pages/MemoryPage.tsx`, its route beside `profile` in `routes/AppRoutes.tsx:241`, a section in `ProfilePage.tsx` after "My assistant", and the parts under `src/components/memory/`. Three tabs, each read when it is opened.
- `AppLayout.tsx:332` takes `/profile/...` for no chat already. Check the way after a sign-in (`REDIRECT_KEY` in `AppRoutes.tsx:31`) and the back link: that of Profile leads to the last chat, this one to Profile.

**ME-6.5 The rows (ME-R602).** Plain text, with the told agent, days, "Not used yet", pinned, and "Show all" from the seventh line on.
- Accept: unit `a memory row` in full.

**ME-6.6 Pages and search (ME-R603, R604).** A hook that holds the lists. The newest question wins, also over "Show more" of an older one and after a change of tab.
- Accept: units `pages are joined`, `the newest search wins`.

**ME-6.7 The choice of agent (ME-R605).** The agents the app lists (`agents` of `WorkspaceChatContext`) and those on the rows read. Compare by `agentUrn` as the node gives it, never by name; check how the app writes the same URN.
- Accept: unit `the agents to choose from`.

**ME-6.8 No list to show (ME-R606).** Turns S1 to S3 green.

**Wave 3**

**ME-6.9 One change at a time (ME-R613).** One owner of the running change for the whole page: a new key for each press (`hooks/useSubmitKey.ts`: `keyFor`, and `rotate` after a definite answer), a second press refused by a ref and not by state, then the answer, the refusal or "No answer yet".
- After "No answer yet" the person may go on (question 4). Every read that began before a change is thrown away when it answers later.

**ME-6.10 Edit, pin and unpin (ME-R607, R608).** `nameLength` in `services/displayName.ts` counts code points. Accept: unit `an answer takes the place of its fact`.

**ME-6.11 Share and stop sharing (ME-R609, R610).** The question is `components/pages/AppDataConfirm.tsx` with the words of the spec.

**ME-6.12 Delete one, or a whole list (ME-R611, R612).** One request each, and for a list only `agentUrn` or only `scope=about_you`. Accept: unit `a memory that is gone counts as deleted`.

**ME-6.13 Refusals, phone and keyboard (ME-R614, R620).** The words stand beside the memory. After a row is gone the focus goes to the next row, else the one before, else the heading of the list. Each button names its fact. Results are read out from a place that is there from the start.
- Turns S4 to S12 green. S1 to S3 stay green.

**Wave 4**

**ME-6.14 The reader of the history (ME-R618).** `src/utils/memoryLine.ts`, a function from the thread's records to lines, called in `threadRecordsToChatMessages` (`services/workspaces.ts:1205`). `ThreadMessagePart` (`types/vam.ts:1474`) gets `content`. Same rules as `written` in VAM's `memory_tool.rs`.
- Take one real answer first: in VAM run `scripts/e2e/run.sh --scenarios a-correction-replaces-the-saved-fact --keep` and copy the record. If the build takes over 30 minutes or fails, use `fenced` and say so in the pull request.
- A call is paired with the next answer of its id in the same run. For a turn that was saved again, run and place are those of the first copy (`originalsOfCopies` in `utils/threadLog.ts`); see question 1 for a cleared answer.
- The new line is no message of the run: add it to `isOutboxMessage` (`context/mergeThreadMessages.ts:33`), to the skip in `services/approvals.ts:295` and to both message types. It must not take the mark `afterToolCalls` (`workspaces.ts`, `anchors`): the mark is for the next real message, and pin lines and tool cards are placed by it.
- Accept: unit `memory lines of a history`, with each row of the table.

**ME-6.15 The line, Undo and Forget (ME-R618, R619, R620).** `src/components/memory/MemoryLine.tsx` after `components/pinboard/PinLine.tsx`, shown in `DashboardChatView.tsx` (:1663, :1689), with a reader for screen readers. It uses the service and the words of wave 1 and tells the shared list of gone ids.
- Accept: unit `which line can be undone`; unit `signing out forgets the memories` for page and line. Turns S13 and S14 green.

**ME-6.16 The lists and the spec.** Both spec files in `E2E_SPECS` of `.github/workflows/pr-tests.yml`, which only a release uses. In the spec, each requirement to `met`; any change goes into its table "Spec changes".

#### Waves

| Wave | Items | Turns green | Repo | Model, effort | Reason | Budget | Depends on | CI | PR | Status |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios and the made-up node | none (S1 to S14 red, right reason) | Squrell-App | Sonnet medium | The node has rules and a state, and every later proof stands on it | 45 min | step 0 | `CI: none; here: the two new specs, plain and with MEMORY_STRICT=1, the node's unit test, tsc` | A | [x] |
| 1 | ME-6.1 to ME-6.3 | none: no screen uses it | Squrell-App | Sonnet high | Security-critical: which routes the desktop opens, and that no search is written anywhere | 60 min | 0 | `CI: none; here: cargo test vamd::, units of memories, memoryWords, pins, pageApps, nginx, tsc` | A | [x] |
| 2 | ME-6.4 to ME-6.8 | S1 to S3 | Squrell-App | Sonnet medium | A new page that only reads | 60 min | 1 | `CI: none; here: S1 to S3, units of memory and ProfilePage, my-assistant, display-names, tsc` | B | [x] |
| 3 | ME-6.9 to ME-6.13 | S4 to S12 | Squrell-App | Sonnet medium | Deletes and lost answers, but the words, requests and doors are fixed by the spec and wave 1 | 75 min | 2 | `CI: none; here: S1 to S12, units of memory, tsc` | B | [x] |
| 4 | ME-6.14 to ME-6.16 | S13, S14 | Squrell-App | Sonnet medium | Reads the thread's history, which other cards share | 75 min | 3 | `CI: none; here: S13, S14, pin-from-chat, chat-order, prepared-threads, units of memory, threadLog, workspaces, mergeThreadMessages, savedAgainTurns, approvals, tsc` | B | [x] |

**Two pull requests into the lane.** A is waves 0 and 1, with its own review by a Sonnet high agent: the route check, the error texts, the web server's block, the key. B is waves 2 to 4, one review by a Sonnet medium agent against
the spec, after wave 4. It reads first: the requests of ME-R612, what is thrown away in ME-R613, and the reader of ME-R618. The waves of B commit to one branch, one commit for each item.

**The full set runs once for each pull request**, before its review: `tsc`, all unit tests, all browser specs of `E2E_SPECS` and the new two in "Desktop Web". For A also all Rust tests. After fixes, only what they touch. No wave
runs the full set, and no wave PR starts CI.

**Where a requirement is complete.** Wave 1: R616, R617. Wave 2: R600, R602 to R604, R606. Wave 3: R601, R605, R607 to R614. Wave 4: R615, R618 to R620.

#### How to run the tests here (tried 2026-12-30)

- `yarn install --frozen-lockfile` (15 s), `yarn tsc --noEmit` (20 s), `yarn vitest run <files>` (the whole set: 2 min).
- **Playwright** wants a newer Chromium than this machine has, and its download is blocked. Use a config that isn't committed, `pw.local.config.ts` in the root: it spreads `playwright.config.ts` and gives each project `launchOptions: { executablePath: "/opt/pw-browsers/chromium" }`,
  with trace, video and screenshot off. Then `npx playwright test -c pw.local.config.ts --project='Desktop Web' e2e/memory-screen.spec.ts -g "<name>"`. The voice specs set their own `launchOptions` and don't find the browser that way; report them as not run, or give them a folder with a link through `PLAYWRIGHT_BROWSERS_PATH`.
- Only one worktree may use port 1420: `reuseExistingServer` would test the other one's code.
- **Rust:** `apt-get update`, then `apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev libayatana-appindicator3-dev libxdo-dev`, then `cargo test --manifest-path src-tauri/Cargo.toml vamd::` (the first build 2.5 min and 5 GB).
- **Can't be run here:** the real desktop app on a Mac, a real phone, a real node with a model. They are in the spec's "Checks by hand".

#### Open questions

| # | Question | Default |
|---|---|---|
| 1 | VAM can save a turn again with an old answer cleared, and the first copy is still in the history. Does the line stay? | Yes, read from the first copy, as the app does for its time and author. "The line is there after a reload too" then holds. Without a readable first copy there is no line |
| 2 | A fact is deleted on the page, then the person goes back to the chat without a reload | The line has no button: page and chat share the list of deleted ids, in memory only. "Delete everything" gives no ids, so there the button says that the fact is gone. After a reload it is as in "Known limits" |
| 3 | A change answers 2xx, but its body can't be read | Unsure, so "No answer yet. It may have worked." |
| 4 | After "No answer yet", when do the other buttons work again, and what is "goes on without it"? | At once, with "Try again" beside the memory. Any other press, a change of tab or leaving the page drops the old request, and the list is read again |
| 5 | The rule for error texts on the desktop: only for memories, or in the shared function? | In the shared function. The other screens that use it then lose the address in the text of a lost connection, and nothing else changes |
| 6 | Pull requests | Two, as above. One would leave the security part inside a large review |

**None changes a route, a locked decision or a sentence of the spec.** Question 5 is the only one that reaches a screen outside this phase. Questions 1 to 4 fill in what the spec leaves open.

#### Risks and traps

- **Other open work.** Another lane of Squrell-App changes `nginx.conf`, `vamd.rs`, `DashboardChatView.tsx` and `pr-tests.yml` in other places. Keep the additions here in blocks of their own. The two meet at the release.
- **A 404 has two meanings on the page:** with `memory_not_found` the fact is gone; on the list without that code the node is older than ME5. In the chat each 404 has the one text of ME-R619.
- **A second press before the page is drawn again.** State comes too late; use a ref, as `PinLine` does.
- **An old read after a change** brings a deleted row back on the screen.
- **Error texts** go through `useErrorToastSync` in many screens. No text of a memory and no search may get there, or into `console.warn`.
- **Ids of calls** such as `call_0` come again, in one run too. A map from id to call pairs the wrong ones.
- **A 401** leads to the sign-in as today. The page adds no text for it.

### Phase ME7: Paid test of memory

Built 2026-12-30 (#636): `vam-memory-bench answers`, `slices: memory` in `bench.yml`, five `memory-job-*` scenarios, task set 0.9.0.

Free results: the five jobs pass 2 of 2 each on a microVM with a scripted model (bench run 52829860259). No real model has answered yet: the model
gateway refused all calls. The switch `context.suggestMemories` stays off; the owner decides about it after the paid run.

**At the release**

- [ ] Ship the machine image together with vamd: a guest from before ME4 refuses a run that has the switch on.
- [ ] Follow-up: `build_stamp` in `crates/vam-cli/src/cmd/node_install.rs` and `scripts/ci/plan.sh` look at `vam-runtime` only, not at the other crates
  of the guest. `scripts/e2e/firecracker-assets.sh` and the cache keys do, checked by `scripts/ci/check-guest-crates.sh`.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-27 | ME2 | Chores merged into the lane in vam-marketplace (`20fe214`), then ME2 (#51) |
| 2026-12-27 | ME1 | Real removal of words (#585), corrections and similar facts (#586), deleted Spaces and receipts (#588) |
| 2026-12-27 | TM1 | Scenarios first (#587), permissions and open slots (#589), the pause and the docs (#593). Scenarios: 6 green, 0 red, 1 fix after review |
| 2026-12-27 | TM2 | The connector says "Mail, calendar and Teams" (#595). The rest is in vam-marketplace (#55) and Squrell-App (#169) |
| 2026-12-28 | TM5 | Scenarios first (#594), opening a thread, answering it, memory, upgrades and the docs (#597). Scenarios: 6 green, 0 red, 0 fix cycles |
| 2026-12-28 | TM3 | A changed method is refused, no early "Done", and the scenario of an edited message (#599). The rest is in vam-marketplace (#56) and Squrell-App (#171). Scenarios: 1 green, 0 red |
| 2026-12-28 | ME3 | Scenarios first (#598), the card and the pins rule (#602), the list (#603), texts and docs (#604). Scenarios: 7 green, 0 red, 2 fix rounds after review |
| 2026-12-29 | ME4 | Scenarios first (#606), the search in the service (#607), typed words and the note's place (#608), the switch, the search and forgetting (#609), docs (#610), fixes after the last review (#611). Scenarios: 8 green, 0 red |
| 2026-12-29 | ME4 | Three shared words for long messages, the owner's choice (#612). The free test passes, the phase is verified. Scenarios: 8 green, 0 red |
| 2026-12-29 | ME5 | Scenarios first (#614), the service's list, change and delete (#614, #618), the routes (#620), docs (#621), and addresses in a memory's text. The phase is verified. Scenarios: 63 green, 0 red |
