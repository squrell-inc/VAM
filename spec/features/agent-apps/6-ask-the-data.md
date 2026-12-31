---
feature: agent-apps
code: UA
lane: feat/agent-apps
phase: DS9 (size M)
title: Ask the data, one read-only query through use_app
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: "the coordinator, under Roshan's delegation of 2026-12-24 19:31Z: yes to questions 2 to 6; on question 1 the other way, a separate program"
approved_at: 2026-12-24T20:06Z
spec_page: https://claude.ai/artifact/AWg2gfML7hyMZxLTcyM4o8
design: "design/data-ask.md (approved by the coordinator 2026-12-24 19:58Z, under Roshan's delegation of 19:31Z, yes to all five choices)"
tracker: .cursor/workstreams/agent-apps.md
repos:
  - VAM               # the query input, the door in the machine, the notes, the guide
  - vam-marketplace   # one sentence in Squrell PA's pages guide (question 4)
new_routes: []
changed_routes: []
new_tools: []
new_inputs:
  - "`query` on `use_app`, and `tables` in its reading answer (approved in the design, section 4)"
new_fields:
  - "`database` in an app's `page.json` (approved in the design, section 3)"
new_internal_messages:
  - "`AskAppData`, from VAM to the machine (approved in the design, choice 3)"
new_programs:
  - "`vam-ask`, a small static program in the machine image (question 1)"
id_range: DS9 uses UA-R80 to UA-R99 (UA-R78 and UA-R79 stay free)
depends_on: UA2
depends_on_specs:
  - agent-apps/1-button-settings.md (UA-R4, UA-R6, UA-R14, UA-R15)
  - agent-apps/2-use-app.md (UA-R18 to UA-R22, UA-R25 to UA-R29, UA-R31, UA-R36, UA-R37, UA-R40)
  - page-apps/1-page-apps.md (AP-R17, AP-R18, AP-R35)
  - read-anything/1-read-documents.md (RA-R10, RA-R15: the pattern for a limited child program; RA-R18 stays as it is)
  - harness-hardening/1-reader-in-the-kit.md (HH-R12, HH-R13, HH-R16)
  - harness-hardening/5-node-check.md (HH-R50, HH-R51)
locked_decisions_relied_on:
  - VAM itself never opens an app's data (data layer scope).
  - A question is not a press and shows no card, also when someone else's words are in the chat (coordinator, 2026-12-24, for Roshan, who can change it).
  - The notes live in `page.json`, and reading an app also lists its tables (coordinator, 2026-12-24, same).
  - VAM decides from the published version, never from the live file.
---

# DS9: Ask the data

Notes: code read on `feat/agent-apps` `0b8da9c`, in `crates/vam-orchestrator/src/` unless said otherwise. Press path:
`app_call.rs` `gate`, `forward`, `pinned_manifest`, `check_rate`. The line: `app_queue.rs` `call_turn`. Host side of a
request to the machine: `driver.rs` `run_app_handler_over`; machine side: `crates/vam-runtime/src/bin/vam-runtime.rs:693`.
App folder: `crates/vam-runtime/src/app_handler.rs` `AppDir::open`. Child process with limits:
`crates/vam-runtime/src/docs.rs` `run_child`. Manifest: `crates/vam-spec/src/app_manifest.rs` (moved there by UA1) `validate`; `print_css` is the pattern for a
rule that only a publish enforces. "Tested" means in a small program outside VAM.

- **Question**: a `use_app` call with `query`. **Reading**: one with only `app`. **Press**: one with `button` (UA2).
- **The door**: a new small program, `vam-ask`, started in the machine for one question or one reading, and gone after it.
- **The notes**: `database.tables` in the published `page.json`.

## Intent

The agent asks an app's data with one SQL query and gets an exact answer. Nothing in the app can change.

## Out of scope

- The 20 questions for Beast and Lite (DS10). Asking an older version, or several apps in one query.
- Asking by colleagues (team apps). A question box in Squrell App. A warning when an app is published without notes.
- Queries on search tables (FTS5, R-Tree; question 5).

## Allowed routes

None new or changed.

## Requirements

### Who, which app, and when

**UA-R80** WHEN the agent calls `use_app` with `query` THE SYSTEM SHALL accept it only with `app` and nothing else. It refuses with `app_bad_request`, naming the fault: `query` with `button` or `values`, `query` without `app`, an empty one, one that is not a text, and one over 8 KiB.
Proves: Unproven (unit test: vam-orchestrator one case per fault, and 8 KiB itself passes)
Status: met

**UA-R81** WHEN a question comes THE SYSTEM SHALL offer and find as UA2 does: only runs that get `use_app` can ask (UA-R18), and the app is found as in UA-R21. Arguments, app and rate are checked before any card. A question that arrives twice, or has no call id, is simply asked again: no answer is stored, and UA-R33 holds for presses only. The published version read at these checks is the one used for the whole question.
Proves: Unproven (unit test: vam-orchestrator an app of another workspace is not found, a shared App's run is refused, the same call id twice, no call id, an app published again while the question waits)
Status: met

**UA-R82** WHEN a question runs THE SYSTEM SHALL send it only to the machine of the agent's own live run, as UA-R31: `run_ended` otherwise, and no machine is started for it. Stopping the run ends the question. It starts no app logic, writes no row in `page_app_calls`, saves nothing and makes no version of the app's data. VAM's process never opens the database.
Proves: an-agent-asks-an-apps-data-and-nothing-changes; Unproven (unit tests: vam-orchestrator a stopped run, no row, no checkpoint allowed; vam-runtime the door leaves no process behind)
Status: met

**UA-R83** WHEN a question passes its checks THE SYSTEM SHALL show no card, whatever the "whose words" check says. Only when the rule for `use_app` is "ask" does the card of UA-R25 appear. It names the app and shows the query as plain text (the first 1,000 characters, all of it in the details), and offers no "Always". One yes is for one question. UA-R27 to UA-R29 hold for it.
Proves: an-ask-rule-shows-the-query-on-the-card; Unproven (unit test: vam-orchestrator flagged text in the chat gives no card, allow, ask, deny, a long query)
Status: met

**UA-R84** WHEN the agent has asked one app 30 times within a minute (10 at once) THE SYSTEM SHALL refuse the next question with `rate_limited` and the seconds to wait. This count is per owner and app, for all of the owner's agents together, and apart from presses by agents and by people. Reading does not count.
Proves: Unproven (unit test: vam-orchestrator the three counts do not touch each other)
Status: met

**UA-R85** WHEN a question is let through THE SYSTEM SHALL wait for its turn in the workspace's line, like a press (AP-R17). From its turn on it has at most 10 seconds, with all copies and repeats, and VAM stops waiting for the machine after 12. One query runs for at most 5 seconds. So one question never uses up the 15 seconds that a press next in line may wait. A waiting question or reading takes one of the line's 4 places, like a press. No turn, or no time left, answers `query_busy`. Behind four others, the agent still gets VAM's answer and not a timeout (UA-R37).
Proves: Unproven (unit tests: vam-orchestrator a full line, the longest wait against the guest's limit, a press behind a slow question still runs, a machine that does not answer; vam-runtime an endless query, the 10 seconds)
Status: met

### The door

**UA-R86** WHEN the door looks for the database THE SYSTEM SHALL take `database.file` of the published version, or without it the only SQLite file in `dataFolder` and its subfolders. It knows a SQLite file by its first 16 bytes, not by its name, and never follows a link. It answers `app_no_database` when:
- the app has no `dataFolder`, or no SQLite file yet: "press a button first";
- `file` is set but is not there, or is not a SQLite file: it names the file;
- there are several and no `file` is set, or there are over 1,000 entries to look through: "publish the app again with `database.file` set", with up to 5 names.
Proves: Unproven (unit tests: vam-ask none, one, two, a link, a wrong name, an empty file; vam-orchestrator a bad `database` in an old version is ignored)
Status: met

**UA-R87** WHEN the door opens the database THE SYSTEM SHALL make a change impossible: the file is opened read-only, SQLite is set to query only, a list allows only select, read, recursion and functions (never `load_extension`), no other file can be attached, and code stored in the file's schema is not trusted. The door runs with the child limits of RA-R10 (256 MiB, the agent's user, no environment). SQLite gets 64 MiB of memory, 1 MB per value, and temporary data in memory only. These locks hold for the agent's query. The list of tables (UA-R94) comes only from VAM's own fixed statements, on the same read-only connection.
Proves: an-agent-asks-an-apps-data-and-nothing-changes, a-query-that-would-change-data-is-refused; Unproven (unit test: vam-ask the 28 tested attacks, with the file's hash before and after)
Status: met

**UA-R88** WHEN a query is not exactly one statement that returns columns THE SYSTEM SHALL refuse it with `query_not_allowed` and the reason: two statements, a change, `PRAGMA` and the `pragma_` functions, a parameter such as `?1`, or only a comment. A last `;` or comment is fine. A search table (FTS5, R-Tree) is refused too, and the reason says that search tables can't be asked.
Proves: a-query-that-would-change-data-is-refused; Unproven (unit test: vam-ask each kind; and views, generated columns, window functions, recursion, `json_each` and dates work)
Status: met

**UA-R89** WHEN the database, its `-wal` or its `-journal` file has another size or time after the query than before it THE SYSTEM SHALL throw the answer away, an error too, because "malformed" may only mean that someone was writing. It tries again, three times in all, and then answers `query_busy`: "the data kept changing". It does the same for the list of tables.
Proves: Unproven (unit test: vam-ask a writer beside it never gives a wrong total; an error during a change is not shown)
Status: met

**UA-R90** WHEN the `-wal` or `-journal` file is not empty THE SYSTEM SHALL copy the three files to a private folder outside the workspace, check that they did not change meanwhile, let SQLite repair the copy, and ask the copy. The app's own files stay as they are. The copy lies on the machine's data disk, not in `/tmp`, which is the machine's memory. The machine removes the folder when the door ends in any way, and the next question removes one left by a crash. If the three files together are over 256 MiB, which is the default limit of a data folder, or there is no room, nothing is copied and the answer is `query_failed` with the advice to press a button first, which lets SQLite repair the file.
Proves: Unproven (unit tests: vam-ask a killed writer in both journal modes, files unchanged; vam-runtime the folder is gone after success, error, time-out and a crash; the size limit)
Status: met

### The answer

**UA-R91** WHEN a query works THE SYSTEM SHALL answer `query`, `columns`, `rows` (lists, in column order) and `cut`. It gives whole rows only, at most 200 and 16 KiB of JSON. `cut` is true if there was more, with the line "do not add up this list: let the query count and add". If the first row alone is too big, `rows` is empty, `cut` is true and a line says to choose fewer or shorter columns. A blob reads `"<n bytes>"`, large whole numbers stay exact, and an infinite number reads null.
Proves: an-agent-asks-an-apps-data-and-nothing-changes; Unproven (unit test: vam-ask 200 and 201 rows, both sides of 16 KiB, one big row, no rows, two columns with one name, each value type)
Status: met

**UA-R92** WHEN a question fails THE SYSTEM SHALL answer a tool result that starts with the code, then the reason and "nothing was changed":
- `query_not_allowed`, `query_busy`, `app_no_database`, `app_bad_request`: from above.
- `query_failed`: SQLite's own message, cut at 500 characters, such as "no such column: amout". Too much memory, a value over 1 MB and a damaged file come here too.
- `query_too_slow`: over 5 seconds, with the advice to ask for less.
- `app_not_found`, `app_unclear`, `app_not_here`, `rate_limited`, `run_ended`, `storage_unavailable`: as in UA2.
- `machine_unavailable`: when the machine does not know the request, or has no `vam-ask`, it says that the machine image must be updated.
VAM never changes the query by itself.
Proves: an-agent-corrects-a-query-from-sqlites-message; Unproven (unit tests: vam-orchestrator each code with its line, an "unimplemented" answer; vam-runtime no `vam-ask`)
Status: met

**UA-R93** WHEN an answer holds rows, table or column names, notes or SQLite's message THE SYSTEM SHALL mark it as data and scan it with the source `vam:app`, as in UA-R36, which holds in full. The query is kept in the run's record and steps, and the receipt lists the call like any tool call. VAM's and the machine's logs never hold the query or the rows.
Proves: Unproven (unit tests: vam-orchestrator a match in a row, a table name and an error text; no query in the logs)
Status: met

### Tables and notes

**UA-R94** WHEN the agent reads an app THE SYSTEM SHALL add `tables` to the answer of UA-R22: each table and view with its name, its note, and its columns with name, type and note. Names match in any letter case. A note for a table or column that is gone is left out, and one without a note is shown without it. SQLite's own tables, search tables and their helper tables are left out. A view that can't be read is given by name only.
Proves: an-agent-reads-an-apps-tables-and-notes; Unproven (unit test: vam-ask no notes, a stale note, letter case, a generated column, a broken view, a search table)
Status: met

**UA-R95** WHEN the tables are over 30, or over 8 KiB of JSON, THE SYSTEM SHALL list whole tables first, those with notes before the others and each group by name, then the rest by name only as far as they fit, and say how many are missing and that `SELECT name, sql FROM sqlite_schema` shows all. If the whole answer would not fit in one message (60 KiB), the tables give way first.
Proves: Unproven (unit tests: vam-ask 31 tables, one very wide table; vam-orchestrator the largest buttons, data and tables together)
Status: met

**UA-R96** WHEN the tables can't be listed THE SYSTEM SHALL still give the rest of UA-R22's answer, with one line that says why: busy, no database yet, several files, a damaged file, the run has ended, or an image that must be updated. Waiting in line and listing get 5 seconds together, and then the call leaves the line. An app with no `dataFolder` gets no `tables` and no line, and the machine is not asked.
Proves: Unproven (unit test: vam-orchestrator each reason, a press that takes longer than 5 seconds, no `dataFolder`)
Status: met

**UA-R97** WHEN `page_publish` gets a `page.json` with `database` THE SYSTEM SHALL refuse with `manifest_invalid` and a pointer: a `database` that is not a map or is there without `dataFolder`; a `file` that is not a plain relative path inside `dataFolder`; a table that is not a map; a note that is not a text of 1 to 200 characters on one line; a key other than `file`, `tables`, `note` and `columns` in its place; and names and notes over 6 KiB together (question 2). These rules run at publish only, together with those of UA-R4. A version published earlier still opens, is pressed and is copied, and a `database` there that breaks a rule counts as missing. `try_app` leaves them to `page_publish`. VAM does not compare the notes with the real tables.
Proves: Unproven (unit tests: vam-orchestrator one case per rule; an old version with junk in `database` opens, passes the press gate, is copied and can be asked)
Status: met

### Guide and build

**UA-R98** WHEN an agent has `use_app` THE SYSTEM SHALL tell it in the tool's description, which may now have 1,000 characters, to: ask with one SQL query when the person wants a number or a list from an app's data, read the app first for its tables, let the query count and add, and put the query at the end of its answer when it gives a number from the data. `apps.md` gets at most 400 bytes on how to write `database`: units, meanings and date form. It stays within 8 KiB with the text of UA1, UA2 and UA3. `docs/src/content/docs/runtime/tools.md` describes the input, the limits and the errors.
Proves: Unproven (review: `tools.md`; unit tests: vam-runtime the description and its size; `vam_pages_stays_within_its_size` (existing); vam-orchestrator the notes example passes the publish rules)
Status: met

**UA-R99** WHEN VAM is built THE SYSTEM SHALL make the door a program of its own, `vam-ask`, in a workspace crate of the same name: one static file with the SQLite version that vamd uses. `vam-doc`, `vam-doc-render` and `vam-runtime` do not get SQLite, so RA-R18 stays as it is. The door reads its request, with the query and the notes, from its input, so the query is not in the list of processes, and it opens the database by its path.
It reaches the machine as `vam-doc` does. The image build puts it at `/usr/local/bin/vam-ask` after the image's own content, the release bundle ships it, and `vam node init` hands it to the image build. A new `vam-ask` makes the base image rebuild. The runtime finds it through `VAM_ASK_BIN`, then beside its own program, then at that path. The base manifest's `tools` lists it as `vamAsk`, and `vam node check` has a row for it. It is not required: with a bundle that has none, `vam node init` goes on and says that agents can't ask an app's data, and the row reads "off".
Proves: Unproven (tests: `scripts/release/test/package.test.sh`, `rootfs-reader.test.sh`; unit tests: vam-cli install with and without it, the rebuild, the check row; vam-runtime the order of the three places; vam-ask the request comes from its input; `cargo deny`)
Status: met

## Scenarios (active)

VAM `e2e/scenarios/` (process). The app is the small petty cash app of UA2, with a `claim` table and notes.

- `an-agent-asks-an-apps-data-and-nothing-changes`: the agent asks for the taxi total of one month. The number is right,
  the answer holds the query, no card was shown, the file is the same byte for byte, and no press was recorded.
- `a-query-that-would-change-data-is-refused`: a `DELETE` gives `query_not_allowed`. The rows are all still there.
- `an-agent-reads-an-apps-tables-and-notes`: reading the app gives the table `claim`, its columns, types and notes,
  beside the buttons and the data.
- `an-agent-corrects-a-query-from-sqlites-message`: "amout" gives `query_failed` with SQLite's message. The corrected
  query gives the number.
- `an-ask-rule-shows-the-query-on-the-card`: the rule for `use_app` is "ask". The card shows the query and offers no
  "Always". Allowed: the answer comes. The same question again shows a new card.

## Safety

- In your own workspace the agent can still open or change the file with its own script (design section 5). The door is
  not a wall.
- Text in a row can still try to steer the agent. It is marked and scanned, and presses after a match ask first.
- A file made to harm SQLite is read only inside the agent's machine, with the agent's rights and the limits of RA-R10.
- "Changed" is seen by size and time. A write that keeps both would be missed. In 100 tested questions beside a busy
  writer, none gave a wrong answer.

## Delivery

- One pull request into `feat/agent-apps` in VAM after UA2, and one in `vam-marketplace` (question 4). No CI on lanes:
  the thread runs the tests itself.
- First step: build `vam-ask` as a static musl program and run a query with it. Done: `build-reader.sh ask` gives a static
  file of 1,700,416 bytes that answers. `rusqlite` needs its features `hooks` and `limits`.
- Packaging touches `scripts/build-rootfs.sh`, `scripts/release/build-reader.sh` and `package.sh`, `release-build.yml`,
  `scripts/e2e/run.sh` and `firecracker-assets.sh`, `NOTICE`, and `node_install.rs` and `node_check.rs` in `vam-cli`.
- It needs a node update and a rebuilt machine image. With a new node and an old image, pressing and reading work as in UA2,
  and a question says that the image must be updated.
- UA3 also adds text to `apps.md`. `fix/tool-use` has a limit for all tool descriptions together
  (4,500 characters). Whoever merges second checks both.
- Going back to an older VAM: `query` is refused as an unknown argument, and `database` in `page.json` is ignored.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | UA-R19 (agent-apps) | B | coordinator 2026-12-24 20:05Z | #544 | `use_app` also takes `query` (UA-R80; design section 4). Same row to add there. |
| 2026-12-24 | UA-R22 (agent-apps) | B | coordinator 2026-12-24 20:05Z | #544 | Reading an app also asks the machine for its tables (UA-R94 to UA-R96; design choice 2). The app's logic still does not run. Same row to add there. |
| 2026-12-24 | UA-R25 (agent-apps) | B | coordinator 2026-12-24 20:05Z | #544 | Where the rule is "ask", the card for a question shows the query (UA-R83). Same row to add there. |
| 2026-12-24 | UA-R40 (agent-apps) | A | coordinator 2026-12-24 20:05Z | #544 | The description may have 1,000 characters, not 700, and `apps.md` gets 400 more bytes (UA-R98). Same row to add there. |
| 2026-12-24 | AP-R1 (page-apps) | B | coordinator 2026-12-24 20:05Z | #544 | A publish also checks `database` in `page.json` (UA-R97; design section 3). An app that already has a key with that name for something else must rename it to publish again. Same row to add there. |
| 2026-12-24 | AP-R17 (page-apps) | A | coordinator 2026-12-24 20:05Z | #544 | Questions and readings wait in the same line as presses and count among its 4 places (UA-R85, UA-R96). Same row to add there. |
| 2026-12-24 | HH-R12, HH-R13, HH-R16 (harness-hardening) | B | coordinator 2026-12-24 20:06Z | #544 | The bundle also ships `vam-ask`, `vam node init` hands it to the image build, and a new one rebuilds the image (UA-R99). A bundle without it does not stop the install; HH-R14 stays as it is. Same row to add there. |
| 2026-12-24 | HH-R50, HH-R51 (harness-hardening) | B | coordinator 2026-12-24 20:06Z | #544 | The base manifest's `tools` gains `vamAsk`, and `vam node check` gains one optional row (UA-R99). Same row to add there. |
| 2026-12-25 | UA-R93 | A | build | #544 | `vamd`'s log printed every tool call with its arguments and the start of every tool answer. For `use_app` it now leaves out the query and the answer. As before, the log prints the agent's own final reply, which may repeat both. |
| 2026-12-25 | UA-R99 | A | build | #544 | `vam-ask` is 1,700,416 bytes. `package.sh` refuses to pack a node bundle without `--ask`, so a release can't leave it out by mistake; `vam node init` still takes a bundle without it. The row of `vam node check` is `app questions`. |
| 2026-12-25 | UA-R83, UA-R86, UA-R90 | A | build, after the review | #544 | A line end in the query shows as "⏎" on the card, because an SQL comment ends with its line. An app folder that is a link is not followed. An app with no `dataFolder` is not told to press a button, which would not make a database, but to read the app. A journal whose first byte is zero holds nothing to undo (SQLite's own rule), so it needs no copy. |
| 2026-12-29 | UA-R98 | A | coordinator 2026-12-29 12:03Z | | Its text for `apps.md` now stands in `old-apps.md`. What holds for small apps too is also in the new `apps.md` (FA-R104, FA-R105, `full-apps/4-agents-test-and-use.md`) |
| 2026-12-29 | UA-R83 | B | coordinator 2026-12-29 12:18Z | | A default `ask` no longer shows a card for a question; a rule that names `use_app` still does (FA-R127) |
| 2026-12-31 | UA-R82, UA-R84, UA-R85 | B | coordinator for Roshan | | A question of a shared app runs in the app's place, may start its machine, and waits in its line (team-apps TA-R104, TA-R108) |

## Questions to the owner

Answered by the coordinator under Roshan's delegation, 2026-12-24 20:05Z: yes to 2 to 6. On 1, the other way: a separate
small program, so that RA-R18 stays as Roshan approved it.

1. May `vam-doc` contain SQLite? The design puts the door there, but RA-R18 allows only parts written in Rust, and
   SQLite is written in C. The other way is a separate small program, which the image, the installer and the node check
   must learn about. **Answer: the separate program** (UA-R99).
2. May the notes of one app, with the table and column names they belong to, be at most 6 KB together, not 16 KB? The design allows 16 KB of notes but shows only 8 KB of
   tables, so the agent would never see many of them. **Recommended: yes.**
3. If a file rule forbids the agent to read the app's files, may it still ask the data? Reading an app with `use_app` already
   gives the data the page shows, whatever the file rules say. **Recommended: yes**, only the rule for `use_app` counts. To
   stop questions, deny `use_app`.
4. May this phase add the notes to Squrell PA's own pages guide in `vam-marketplace`? The design does not name that repo, but
   Squrell PA builds its apps from that guide, so without this its apps have no notes. **Recommended: yes**, one
   sentence and a `database` part in the example. Older nodes ignore the part, so it need not wait for them.
5. May the first version refuse queries on search tables (FTS5, R-Tree)? Opening one
   needs a step that the read-only lock forbids (tested). **Recommended: yes.** The error says so, all
   other tables work, and it is tracked for later.
6. When a cut-off press left half-written files, the door must copy the database first. May it refuse to copy more than
   256 MB, which the design does not name? **Recommended: yes.** That is also the default limit for all of an app's data. The
   next press repairs the file, and then even a larger one can be asked.
