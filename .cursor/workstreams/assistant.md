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
| TM2 | Read Teams: the skill `m365-teams`, the mark on mail reads, "Sign in again". Spec, tracker and team checklist in vam-marketplace, `spec/features/assistant/`. VAM has the connector's text (TM-R150) | vam-marketplace, VAM, Squrell-App | verified 2026-12-27 (vam-marketplace #55, #595, Squrell-App #169), not released |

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

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-27 | ME2 | Chores merged into the lane in vam-marketplace (`20fe214`), then ME2 (#51) |
| 2026-12-27 | ME1 | Real removal of words (#585), corrections and similar facts (#586), deleted Spaces and receipts (#588) |
| 2026-12-27 | TM1 | Scenarios first (#587), permissions and open slots (#589), the pause and the docs (#593). Scenarios: 6 green, 0 red, 1 fix after review |
| 2026-12-27 | TM2 | The connector says "Mail, calendar and Teams" (#595). The rest is in vam-marketplace (#55) and Squrell-App (#169) |
