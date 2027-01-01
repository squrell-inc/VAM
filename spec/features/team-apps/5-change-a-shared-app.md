---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 5 (size L)
title: Change a shared app, copy, publish back, go back a version
status: verified
approved_by: "the coordinator for Roshan (his messages of 2026-12-30 18:59Z and 19:08Z give it the approving of specs): yes to all questions"
approved_at: 2026-12-30T19:20Z
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 2 to 6, and question 9.4"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes:
  - "POST /v1/pages/{id}/versions/restore"   # design, section 4; scope, item 3
changed_routes:
  - "GET /v1/pages/{id}/versions"            # open to "change"; `publishedBy`, `madeFrom`
new_tools: []               # `use_app` takes `copy` (design, section 4)
changed_internal_messages:
  - "one new message to the machine of a running agent: put these files in a new folder (design, question 9.4)"
changed_requirements: [UA-R19, UA-R45, FA-R30, FA-R32, FA-R38, FA-R73, FA-R93, TA-R16, TA-R51, TA-R109]
id_range: phase 5 uses TA-R130 to TA-R152 (TA-R153 to TA-R169 stay free)
depends_on_specs:
  - team-apps/2-levels.md, 4-agents-use-shared-apps.md
  - full-apps/2-publish-and-press.md (FA-R30 to R39), 3-tables-that-change.md (FA-R60 to R77), 4-agents-test-and-use.md
locked_decisions_relied_on:
  - Publishing a shared app always asks on a card first (scope, item 12).
  - The real data never leaves the app's own place.
  - A shared app keeps the versions and the history it has. Going back makes a new version.
  - An app never moves back into a workspace.
---

# TA5: Change a shared app

Notes: code read on `feat/team-apps` `62c41fdb`, phases 2 and 4 from their specs. Going back was tried in the design (`back.py`, seven kinds
of table change). Nothing was run for this spec. **Editor** is the owner or a person with "change". **Linked folder** is a folder with a row in `app_copies`; its **base** is the version it was made from.

## Intent

An editor says in their own chat "add a chart of deals per month". Their agent takes a copy, changes and tests it with made-up data, and publishes it for everyone after a yes. If that was a mistake, any editor goes back a version.

## Out of scope

- Joining two people's changes by itself: the second one starts again from the new version.
- Giving an agent the going back. A person does it, in Squrell App (phase 8).
- Looking at an older version's screens as a colleague: a stored version has a picture of old data in it, which only the owner sees.
- An app that came back from a copy without any published file. It stays closed as FA-R63 says; tracked as a follow-up.
- `:approvers` (phase 6). The screens (phase 8).

## Allowed routes

**`POST /v1/pages/{id}/versions/restore`**, body `{"version": 5, "newest": 8}`, scope and `Idempotency-Key` as for a press. `newest`, optional, is the newest version that the person saw.

| Answer | When |
|---|---|
| 200 `{"version": 9, "madeFrom": 5}` | Went back. 9 is the newest now |
| 400 `input_invalid` | `version` isn't a whole number above 0, or is the newest one |
| 403 `level_too_low` | "Look" or "use" |
| 404 `page_not_found` | No access, or no such page |
| 404 `version_not_found` | VAM no longer has it (20 are kept) |
| 404 `not_an_app`, 409 `not_shared` | The page is no small app, or the app is still in a workspace, question 1 |
| 409 `version_changed` | `newest` was sent and is not the newest any more, question 5 |
| 409 `does_not_fit`, `appMessage` | A question or button doesn't fit today's data, with file, line and reason |
| 429, 503 | As for a press: `rate_limited`, `app_busy`, `node_full`, `machine_unavailable`, `app_data_unavailable` |

**`GET /v1/pages/{id}/versions`** gives each version also `publishedBy` (`userId`, `displayName`) and `madeFrom`, a number; both are left out when VAM doesn't know them. `runId` is only for the owner.

## Requirements

### Taking a copy

**TA-R130** WHEN an editor's agent calls `use_app` with `app` and `copy: true` for a shared app THE SYSTEM SHALL put the files of the newest version into a new folder `apps/<name>/` of the run's workspace, link the folder with that version as its base, and answer the folder, the version, the files' names and the next steps: change, `try_app` with `sample`, then `page_publish` in a later step.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat
Status: met

**TA-R131** WHEN the folder is named THE SYSTEM SHALL make the name from the app's title (small letters, digits and `-`, at most 40, `app` if nothing is left), and add `-2`, `-3` and so on until neither a file, a page nor a link has it. So a copy never overwrites anything and tells nothing of the owner's workspace.
Proves: two-people-change-a-shared-app-and-the-second-starts-again (the second copy); Unproven (unit test: vam-orchestrator titles in other scripts, a folder that exists, a link whose folder was deleted)
Status: met

**TA-R132** WHEN the copy is put into the machine THE SYSTEM SHALL send the files to the machine of the agent's own live run alone, in one message of at most 2 MiB, which the machine takes only for a new folder under `apps/`, follows no link for, and writes as the agent's user, all files or none. VAM stores the link as "being made" before it sends, and as made once the machine answered. A refusal takes the link away: `copy_failed` and "nothing was copied". When no answer comes, the link stays as "being made", the answer is `copy_failed` with "the folder may be there; take a new copy", and a publish from that folder is refused with the same words, so it never makes a private app by mistake.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat; Unproven (unit test: vam-runtime a folder that exists, a link on the way, `../`, a full disk, a name that isn't an app's file; vam-orchestrator VAM stopped before and after the message, an answer that never comes, a publish from a folder that is "being made")
Contract: a new message in `vsock_rpc.proto`, not a route
Status: met

**TA-R133** WHEN the copy is asked for THE SYSTEM SHALL refuse with `level_too_low` for "look" and "use", with `app_bad_request` for a workspace app and for `copy` beside `button`, `values` or `query`, with `not_supported` and "this node needs the new image" for a machine that doesn't know the message, and with `run_ended` as today. A copy needs no card unless the agent's rule asks, marks the chat as TA-R109 says, and never has rows of the app's data: only the published files, `sample.sql` among them.
Proves: only-an-editor-copies-publishes-and-goes-back; Unproven (unit test: vam-orchestrator each refusal, no `data/` in the message)
Status: met

**TA-R134** WHEN `try_app` gets a linked folder THE SYSTEM SHALL test it with `sample` or `empty`, and refuse `copy` with "this app's data is in its own place; test with `sample`, and VAM tries your version on a copy of the real data when you publish".
Proves: a-colleague-changes-a-shared-app-from-their-own-chat
Status: met

### Publishing back

**TA-R135** WHEN `page_publish` gets kind `app` and a linked folder THE SYSTEM SHALL publish to the shared app and never make an app of its own, first checking, before any card: the person is an editor now (`level_too_low`, or `app_not_found` without a level), the app still exists, the run is no background job's copy, and the base is the newest version. The old folder of a moved app is a linked folder with the version of the move as its base.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat; the-owner-publishes-from-the-old-folder (replaces publishing-from-the-old-folder-of-a-moved-app-is-refused); only-an-editor-copies-publishes-and-goes-back
Status: met

**TA-R136** WHEN the base is not the newest version THE SYSTEM SHALL refuse with `page_refused:` "version 8 was published by Omar since you took your copy (version 7). Take a new copy with use_app and make your change there. Your folder stays as it is", store nothing and show no card.
Proves: two-people-change-a-shared-app-and-the-second-starts-again
Status: met

**TA-R137** WHEN the checks of TA-R135 pass THE SYSTEM SHALL ask the person on a card, whatever the agent's rule or a saved choice for `page_publish` allows, unless the rule denies: "Publish a new version of "Harbour CRM" (shared by Omar)", "For 5 people", "for everyone in your company" or "only you have it", "Made from version 7" and the title if it changes. The card has no "Always". One yes is for one call, this app, this base, this title and these files, as they were saved at the step that the call names.
WHEN someone who isn't the owner publishes to a shared app or goes back a version, and a button that is `:approvers` in the newest version would be `:free`, `:ask` or gone, THE SYSTEM SHALL refuse with "only the owner can change who may press this" and the button's name, before any card, and store nothing. Deleting an approvers-only button counts. WHEN the owner's agent publishes such a version THE SYSTEM SHALL say on the card which buttons anyone who may press can now press.
Proves: only-the-owner-opens-an-approvers-only-button; a-colleague-changes-a-shared-app-from-their-own-chat; Unproven (unit test: vam-orchestrator an agent whose rule or saved choice allows still asks, a rule that denies shows no card, an app, base, title or file that changed during the card, an audience that grew or shrank during it, a button for approvers loosened, deleted or gone back past, and an owner who changed before the commit)
Status: met

**TA-R138** WHEN the person said yes THE SYSTEM SHALL read the folder as today (FA-R31), let the shared reader judge it, take the app's place in the line, check again that level, base, title and audience are as the card showed them, and then do every request of the publish in the machine of the app's own place: the check with the old tables (FA-R63), the look, and the trial on a copy of the real data (FA-R70, FA-R73). The agent's own machine is asked nothing about the app. If the app is now for more people than the card said, or has another title, nothing is stored and the agent is told to publish again, which shows a new card. Fewer people need no new card.
Proves: a-change-that-does-not-fit-the-real-data-is-refused; Unproven (unit test: vam-orchestrator the machine that each request goes to; a level that ended while waiting)
Status: met

**TA-R139** WHEN any of these finds a fault THE SYSTEM SHALL refuse with the words of FA2 and FA3, file and line, store nothing and leave the published version and the data as they are. The words may name a column or a row count, and never a value.
Proves: a-change-that-does-not-fit-the-real-data-is-refused
Status: met

**TA-R140** WHEN the version fits THE SYSTEM SHALL store it in one commit as the app's next version, with `published_by` the person, `made_from` the base, the run and the agent, and the folder's base set to the new version; then update the tables with the one prepare of FA-R38, still in the line. Page id, address, owner, levels, path and history stay. A title is changed for everybody, `size` changes no pin that exists, and `refresh` is left out with a warning.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat; the-owner-publishes-from-the-old-folder (a second publish from the same folder works); Unproven (unit test: vam-orchestrator VAM stopped before and after the commit)
Status: met

**TA-R141** WHEN two publishes or a publish and a going back come at once THE SYSTEM SHALL let the first in the line win. A publish that comes second is refused with TA-R136's words, also when its card was already answered. A going back that comes second is refused with `version_changed` when its `newest` is no longer true, and without `newest` it goes ahead on the new newest version.
Proves: two-people-change-a-shared-app-and-the-second-starts-again; Unproven (unit test: vam-orchestrator each pair in the line, with and without `newest`)
Contract: `POST /v1/pages/{id}/versions/restore`, 409 `version_changed`
Status: met

**TA-R142** WHEN a new version is there THE SYSTEM SHALL let an open that comes next show it, answer `?since=` with the new number, end shared answers (TA-R57), and treat a press that waited as FA-R46 says.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat (the owner's `?since=` and open)
Status: met

**TA-R143** WHEN the publish made a version THE SYSTEM SHALL show its card in the agent's chat, list it on the run's receipt with the app's title and owner, and give the agent the company's rules (FA9), as for any publish.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat
Status: met

### Links

**TA-R152** WHEN a link is stored THE SYSTEM SHALL keep its kind, `moved` for the old folder of an app that was shared and `copy` for a folder that TA-R130 made, and let every rule about an app that left a workspace (data kept out of the saves, old saves that hold its data, lists of the copies, deleting) read `moved` only. So a copy's folder is an ordinary folder of its workspace, and deleting the app's data never reaches into a colleague's saves.
Proves: Unproven (unit test: vam-orchestrator each reader of `app_copies` with a link of each kind)
Status: met

**TA-R144** WHEN a linked folder's app is deleted THE SYSTEM SHALL let the folder publish an app of its own from then on. When the person's level ends the link stays, so publishing is refused until they have "change" again, and the files stay in their workspace. When a workspace is deleted its links go, but for those that TA-R18 needs. A folder that the agent copies or renames has no link, and makes a private app.
Proves: only-an-editor-copies-publishes-and-goes-back; Unproven (unit test: vam-orchestrator each case; a deleted workspace whose old saves hold the app's data)
Status: met

**TA-R145** WHEN a background job works in a copy of a workspace with a linked folder THE SYSTEM SHALL refuse its publish to the shared app with "publish it from the chat, after you applied the job", and keep the link and its base when the job's files are applied.
Proves: Unproven (unit test: vam-orchestrator a job made before and after the copy was taken)
Status: met

### Going back a version

**TA-R146** WHEN an editor sends `POST .../versions/restore` THE SYSTEM SHALL make a new version from every file of the asked version (the screens, questions, buttons, parts, logic, design and pictures) but `tables.sql`, `sample.sql` and `changes/`, which come with the title from the newest one, so that no data and no table changes.
Proves: going-back-a-version-keeps-todays-data
Contract: `POST /v1/pages/{id}/versions/restore`, 200
Status: met

**TA-R147** WHEN that version is put together THE SYSTEM SHALL, in the app's place in the line and in its own machine, check it like a publish and look with it at today's data, and answer 409 `does_not_fit` with the first question or button that doesn't fit, its file, line and reason, and store nothing. An app without data yet is only checked.
Proves: going-back-to-a-version-that-does-not-fit-is-refused
Contract: 409 `does_not_fit`
Status: met

**TA-R148** WHEN it fits THE SYSTEM SHALL store it like a publish, with `published_by` the person, `made_from` the asked version and no agent and no run, and leave the base of every linked folder as it is, so that their next publish starts from a new copy (TA-R136).
Proves: going-back-a-version-keeps-todays-data
Status: met

**TA-R149** WHEN the same request comes again with its key THE SYSTEM SHALL give the first answer to a person who is still an editor and make no second version; one request counts as one press in the 30 a minute and in the line.
Proves: Unproven (unit test: vam-orchestrator the key of another person, a level that ended, a request that was cut off by a stop)
Contract: `POST /v1/pages/{id}/versions/restore`, 429
Status: met

**TA-R150** WHEN an editor reads the versions THE SYSTEM SHALL answer as "Allowed routes" says, and keep 404 for "look", "use" and everyone without access. Versions from before this phase have no `publishedBy` and no `madeFrom`.
Proves: going-back-a-version-keeps-todays-data; only-an-editor-copies-publishes-and-goes-back
Contract: `GET /v1/pages/{id}/versions`, 200, 404
Status: met

### What the agent is told

**TA-R151** WHEN an agent reads `apps.md` THE SYSTEM SHALL tell it in at most 500 bytes, within its 8 KiB: to change a shared app, take a copy, never edit a published change file, add a new one for new columns, test with `sample`, publish from that folder, and take a new copy if someone was first. The schema of `use_app` gets `copy`, and its description stays within 1,000 characters.
Proves: a-colleague-changes-a-shared-app-from-their-own-chat (the agent follows the answers); Unproven (unit test: vam-orchestrator the lengths)
Status: met

## Notes for the builder

- `page_publish::run` ties three things to one workspace: the files (the run's commit), the app (`page_at(space, path)`) and the machine (`own_machine`). For a linked folder the first stays, the other two are the place. `in_the_line::Publishing` and `prepare_small_app` need the target handed in.
- The place's machine never gets files written: each request to the core carries them (FA-R40).
- The gate for the card is like `gate_use_app` (`security.rs`): a plan before, the yes spent, the plan compared after. `page_publish` for anything but a linked folder must take today's path without a change.
- `app_copies` is read today as "an app moved out of this folder": `app_place.rs:212-224`, `cleanup/moved.rs:244-295`, `manager.rs:825`, `app_retention.rs:289`. Rows that exist get the kind `moved`. Look for more readers before you add the first `copy` (TA-R152).
- `app_copies` has one row for each space, path and page. A folder may have links to a deleted app and to a living one: the living one counts.
- `page.json` is made with the entry's path. For the shared app use the page's own path, not the folder of the copy.
- `page_versions.run_id` and the agent fields are filled today for each version: see who reads them before a version without a run exists (the copies' lists, receipts, `mark_pin_refreshed`).
- The lists of the copies (DS-R616) take the new version by themselves. `publishedBy` and `madeFrom` aren't in them: after a restore they are unknown (question 3).

- Data with change files that have not run (after going back in the data) is not tried by a going back: it answers 503 `app_data_unavailable`, "open the app and try again" (TA-R147).
- A guest image from before this phase ignores `no_values`, so it could name a value of the real data in a fault (TA-R139). The image and the daemon ship together.

## Tested

In the design: going back with seven kinds of table change. One gap is left: a column that must be filled, added later, passes the check, and the old "add" button then fails when pressed. The person sees the error, and no data changes. Only read in code: everything else.

## Scenarios

All new, `needs: process`, with `agent-that-builds-apps`. The process guest needs the new message too.

| Scenario | What it shows |
|---|---|
| `a-colleague-changes-a-shared-app-from-their-own-chat` | "Change": copy, a new column with a change file, `try_app` with `sample` works and with `copy` is refused, publish shows the card with "shared by" and the number of people. After the yes the owner's `?since=` has the new version and the rows are all there |
| `the-owner-publishes-from-the-old-folder` | The owner's agent changes the old files, publishes, says yes, and does it a second time |
| `two-people-change-a-shared-app-and-the-second-starts-again` | Two copies of version 1. The second publish is refused with the name of the first person; a new copy gets a new folder, and its publish works |
| `a-change-that-does-not-fit-the-real-data-is-refused` | A change file fails on a real row: refused with file and line. Version and rows are as before |
| `only-an-editor-copies-publishes-and-goes-back` | "Use": no copy, no versions, no going back. "Change" is taken away after the copy: the publish is refused and shows no card; the files are still there |
| `going-back-a-version-keeps-todays-data` | Version 2 adds a column, rows are added, back to 1: version 3 has the old screen and all rows, `madeFrom` 1. The same key again: still 3 |
| `going-back-to-a-version-that-does-not-fit-is-refused` | Version 2 drops an empty column that version 1 shows: 409 with `queries.sql` and the column |

`publishing-from-the-old-folder-of-a-moved-app-is-refused` goes. All scenarios of full-apps 2 to 4 stay green.

**By hand, before the release:** one real run on a microVM, because the new message needs the new guest image.

## Safety

- "Change" is full trust: that person decides what every button does. The card protects against an agent that publishes without its person, not against the person.
- Known limit: the `:approvers` rule (TA-R137) goes by the button's name. A person with "change" can add a differently named button that does the same, because "change" means trust.
- The check, the look and the trial run in the app's own place, so an agent that broke its own machine can't fake "it fits".
- The new message writes only into a new folder of a workspace of the same person, whose live run asked for it. It has no way to read.
- Files taken by copy are other people's text. The chat that took them is marked. Another chat of the same workspace that reads them later isn't, as with every file an agent saved before.
- This phase needs its own security review: the message, the card that can't be skipped, and the two machines.

## Delivery

Three pull requests: (1) the message, the copy and links; (2) publishing back; (3) going back and the versions. (3) needs only TA2 and can be built beside (1). (2) needs (1) and phase 4. Update `openapi.yaml` and its types, `tools.md`, `apps.md`, `vsock_rpc.proto`. The guest image must be built anew.

## Hand-offs

- **Phase 6:** publishes and goings back are in the activity list by `published_by`, `made_from` and the run. Only the owner's publish or going back may remove or loosen the mark `:approvers` (TA-R137): the list shows who.
- **Phase 8:** a version whose `madeFrom` isn't the one before it was a going back.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | TA-R16 | B | coordinator for Roshan | | The old folder publishes to the shared app (TA-R135). In the design |
| 2026-12-30 | FA-R30, FA-R32, FA-R38, FA-R73 | B | coordinator for Roshan | | From a linked folder all requests go to the app's own place, after a card (TA-R137, TA-R138). In the design |
| 2026-12-30 | UA-R19 | B | coordinator for Roshan | | `use_app` takes `copy` (TA-R130). In the design |
| 2026-12-30 | UA-R45, FA-R93 | B | coordinator for Roshan | | No `copy` of data for a linked folder (TA-R134). In the design |
| 2026-12-30 | TA-R51 | B | coordinator for Roshan | | The versions open to "change" (TA-R150). In the design |
| 2026-12-31 | TA-R137, TA-R146 | B | coordinator for Roshan | | Only the owner removes or loosens `:approvers` on a shared app, deleting the button included; the owner's card names what anyone may now press |
| 2026-12-31 | TA-R150 | B | coordinator for Roshan 2026-12-31 | | `only-the-owner-manages-a-shared-app` then.1: a person with "change" reads the versions, 200 in place of 404; "look" and "use" stay 404 |
| 2026-12-30 | TA-R109 | B | coordinator for Roshan | | A list marks the chat too when someone else published the person's own app last |

## Questions to the owner

All answered as recommended, by the coordinator for Roshan, 2026-12-30.

1. **Is going back a version only for apps that were shared once?** The design draws it for shared apps. A private app has its files in a workspace, and going back would leave them behind. **Recommended: yes, shared only**, with the answer 409 `not_shared`, a code the design doesn't list. For a private app you ask the agent.
2. **Is the publish judged only in the app's own machine?** The design says so for the trial. **Recommended: for all checks.** Colleagues then don't depend on the state of one agent's machine. It costs the start of the app's machine if it sleeps.
3. **After a restore from a copy, may "published by" be unknown?** **Recommended: yes.** Only one version comes back anyway, and the list format stays as it is.
4. **An app that came back without any published file stays closed until its owner deletes its data. Leave that for later?** **Recommended: yes.** It needs a copy that lost its files, and mending it means comparing new tables with bare data.
5. **May "go back" say which newest version the person saw?** Two people can press at once, and the second would undo the first without knowing. **Recommended: yes.** One optional field, `newest`, and one answer, 409 `version_changed`. Neither is in the design.
