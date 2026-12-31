---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 4 (size M)
title: Your agent uses shared apps
status: verified
approved_by: "the coordinator for Roshan (his messages of 2026-12-30 18:59Z and 19:08Z give it the approving of specs): yes to all questions"
approved_at: 2026-12-30T19:18Z
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 4 and 5; scope, section 5, items 10 and 11"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "GET /v1/pages/{id}/data"      # `by` of an agent's press in a shared app: the person and the agent's name; no `runId` of a colleague's run
  - "GET /v1/runs/{id}/receipt"    # a press line of a shared app gets `title` and `owner`
new_tools: []               # `use_app` reaches more apps; its input stays
changed_internal_messages: []
changed_requirements: [TA-R58, UA-R20, UA-R21, UA-R25, UA-R31, UA-R32, UA-R82, UA-R84, UA-R85, UA-R39, TA-R8, TA-R14]
id_range: phase 4 uses TA-R100 to TA-R113 (TA-R114 to TA-R129 stay free)
depends_on_specs:
  - team-apps/2-levels.md (the check, table A, the line, the notice of a refused level)
  - agent-apps/2-use-app.md, 6-ask-the-data.md; full-apps/2 (FA-R49)
  - always-allow (the "whose words" check)
locked_decisions_relied_on:
  - An agent has the level of its person, never more. VAM checks it at every step.
  - No new agent tool. A shared app has no agent in its place.
  - A colleague's text is outside text for your agent. It is data, never an instruction.
  - A button marked free stays free in a shared app, although colleagues typed its data (scope, item 11).
---

# TA4: Your agent uses shared apps

Notes: code read on `feat/team-apps` `62c41fdb`, phase 2 from its spec. Nothing was run. **The person** is the owner of the run, in
whose name the agent works. **Shared app** is an app in its own place on which the person has a level, their own ones included. **Workspace app** is an app in the run's own workspace, as today.

## Intent

"How many open deals do we have?" and "add Meridian as a customer" work from any of your chats, on the app that everybody shares. Your agent may do what you may do, and no more.

## Out of scope

- **Phase 5:** `copy`, publishing, and `data: copy` in `try_app`. **Phase 6:** `:approvers`.
- Private apps of the person's other workspaces. An agent still reaches only those of its own workspace.
- `pin_app` for shared apps. A new tool or a new argument.

## Requirements

### Which apps

**TA-R100** WHEN a run is offered `use_app` today (UA-R18) THE SYSTEM SHALL also let it reach the shared apps of its person, with the level read by the check of TA-R43 at that moment; a run of a shared App, of a background job, or in somebody else's workspace gets none, as today.
Proves: an-agent-asks-and-presses-a-shared-app; a-shared-app-and-a-background-job-get-no-use-app (existing)
Status: met

**TA-R101** WHEN the agent calls `use_app` with nothing THE SYSTEM SHALL list the workspace apps first and then the shared apps, newest first in each group and 50 in all. A shared app has `app` (its page id), `title`, `shared` true, `owner` (a name, or "you") and `level` (`owner` for the person's own). VAM's own words say how to choose: "look: read and ask. use, change: also press."
Proves: an-agent-asks-and-presses-a-shared-app; Unproven (unit test: vam-orchestrator 50 and 51 apps, no path or workspace of another person in any answer)
Status: met

**TA-R102** WHEN `app` names an app THE SYSTEM SHALL look among the workspace apps by folder, path and page id, then for the folder a moved app left in this workspace, then among the shared apps by page id, and last by title among all of them; two with that title answer `app_unclear` with what to use for each: the folder, or the page id with its owner's name. An app without a level answers `app_not_found`, as one that doesn't exist.
Proves: an-agent-asks-and-presses-a-shared-app; an-agent-is-refused-like-its-person; Unproven (unit test: vam-orchestrator each step in this order, a workspace app and a shared app with one title)
Status: met

### What it may do

**TA-R103** WHEN the agent reads a shared app THE SYSTEM SHALL answer as UA-R22 and UA-R94, at any level, with `level` and `owner`; the tables are asked in the app's own place, and if its machine sleeps they are left out with a line that says so, and no machine is started for them.
Proves: an-agent-asks-and-presses-a-shared-app; Unproven (unit test: vam-orchestrator a sleeping place gives the data and the line)
Status: met

**TA-R104** WHEN the agent asks a shared app's data with `query` THE SYSTEM SHALL let every level ask, run the question in the app's own place with the locks of UA-R87, start its machine if it sleeps under the limits of an open (56 places), and save nothing. `use_app` cannot start a machine today: this phase builds that. A full node's `node_full` is answered to the agent as `machine_unavailable`.
Proves: an-agent-asks-and-presses-a-shared-app; an-agent-is-refused-like-its-person (with "look" it may ask); Unproven (unit test: vam-orchestrator a node with 56 awake answers `machine_unavailable`)
Status: met

**TA-R105** WHEN the agent presses a button of a shared app THE SYSTEM SHALL refuse it with `level_too_low` and "nothing was pressed" for "look", before any card, and else press it in the app's own place like a press of the person (TA-R48), not in the machine of its run, with no look for an agent of the app. If the machine of the place sleeps, it is started (this phase builds that for `use_app`) under the limits of a press.
Proves: an-agent-asks-and-presses-a-shared-app; an-agent-is-refused-like-its-person
Status: met

**TA-R106** WHEN such a press is kept THE SYSTEM SHALL write the person's user id, `pressed_by` `agent` and the run's id in its row, and in the data history `by` shows the person and the agent's name (`userId`, `displayName`, `agent: {name}`), without the `runId` when the run is a colleague's of the owner; the app gets `by` with the kind `agent` and the agent's name, as today. The receipt of the run lists the press with the app's title and its owner's name (`title`, `owner`), without values. An app made of files is told no name, so no scenario can see the app's `by`.
Proves: an-agent-asks-and-presses-a-shared-app; Unproven (unit test: vam-orchestrator the row, the history's `by`, the receipt line)
Status: met

**TA-R107** WHEN a call for a shared app had to wait, for a card or in the line, THE SYSTEM SHALL check again at its turn that the run still goes on, that the person still has the level, and that the version is the checked one (the level also before the stored answer of a repeated call is given), and else answer `run_ended`, `app_not_found`, `level_too_low` or `app_changed` with "nothing was pressed" or "nothing was changed".
Proves: an-agent-is-refused-like-its-person; Unproven (unit test: vam-orchestrator each reason alone, during the card and during the line)
Status: met

**TA-R108** WHEN agents use a shared app THE SYSTEM SHALL count a press for its person, together with the presses the person makes in the app: 30 a minute, and 4 waiting in the line (TA-R58). A question counts among those 4 and has a limit of 30 a minute for each person and app. A question or press waits at most 15 s in the line, and the agent gets VAM's answer and not a timeout, also when the machine had to start.
Proves: Unproven (unit test: vam-orchestrator 20 presses by hand and 11 by the agent; the fifth waiting call of one person; vam-runtime the time the machine waits for this tool is longer than line, start and press together)
Status: met

### Other people's words

**TA-R109** WHEN an answer of `use_app` may hold words of other people THE SYSTEM SHALL mark the run and its chat with a new cause, "words from a shared app", before the answer is given, and not answer if the mark can't be written. A read, a question or a press of any app in its own place, failed ones too, marks with that app. A list, or an `app_unclear`, that names an app of another owner marks without an app, because it holds only titles and names of one line. Words of a second app in the same chat make the mark "other people's words", as from a mail. The text is fenced and scanned with the source `vam:app`, as today.
Proves: a-free-button-of-a-shared-app-stays-free; Unproven (unit test: vam-orchestrator each kind of call, one app, a second app, a list before and after, the person's own shared apps alone in a list leave the chat clear, a mark that can't be written)
Status: met

**TA-R110** WHEN VAM asks whether a chat holds only its owner's words THE SYSTEM SHALL treat this cause like "other people's words" everywhere, as the weakest of all causes that every other one replaces, with the one exception of TA-R111. It is named on cards: "this chat holds words from a shared app".
Proves: a-free-button-of-a-shared-app-stays-free; Unproven (unit test: vam-orchestrator a saved choice for another tool asks, a chore and a free button of a private app ask, each stronger cause replaces it and is never replaced by it)
Status: met

**TA-R111** WHEN the agent presses a button of a shared app that is marked `:free` THE SYSTEM SHALL show no card if the chat is clear or its only cause is "words from a shared app" with no app or with this very app, and the agent's rule for `use_app` doesn't ask; every other cause, flagged text and a check that failed still show the card of UA-R25. A button marked `:ask`, or without a mark, always asks the person.
Proves: a-free-button-of-a-shared-app-stays-free; Unproven (unit test: vam-orchestrator every cause; words of another shared app; words that the scan flags in a colleague's row)
Status: met

**TA-R112** WHEN a card of `use_app` is about a shared app THE SYSTEM SHALL name it as `"Harbour CRM" (shared by Omar)`, or `(your shared app)`, on one line, and hold a yes only for the app with that page id (UA-R29), kept in a new column `approvals.app_page_id`, NULL for every other card.
Proves: a-free-button-of-a-shared-app-stays-free (the card of its `:ask` button); Unproven (unit test: vam-orchestrator two apps with the same title and owner: a yes for one doesn't count for the other)
Status: met

### What the agent is told

**TA-R113** WHEN `use_app` is offered THE SYSTEM SHALL say in its description, within its 1,000 characters, that it also reaches apps shared with the person and that `app` takes the page id from the list, and in `apps.md`, in at most 300 bytes and within its 8 KiB, that a shared app's data is real for everybody.
Proves: Unproven (unit test: vam-orchestrator the lengths, and that both texts name shared apps)
Status: met

## Notes for the builder

- `use_app::place` stays the rule for who gets the tool. `find` and `apps` take the shared ones from the query behind `GET /v1/pages?shared=true` (TA-R52) and the person's own places.
- `run_press`, `ask::run`, `ask::tables` and `own_machine` think of one workspace, that of the run. For a shared app the target is the place: use the machine start of a press (`app_call.rs`), and keep `run_ended` as a check of its own.
- Do the plan's checks and the press through TA2's one gate (`may_press`); no second list of levels.
- `Cause` orders by strength (`whose_words.rs:101`), with `Others` last. The new one is weaker than it and than "could not check". `pause_for_outside_words` writes `Others` today: give it the cause. A run with no mark at all stays "not screened".
- **The compiler doesn't find every place.** The write of a mark is SQL with `'others'` in it (`write_mark_on`, `:712`), and `stronger` (`:210`), `cause` and `standing_cause` (`:324` on) and `pause` (`:828`) compare with `Others`. Left as they are, the new mark would replace a stronger one, and a mail's words would count as a shared app's. Test every pair of marks in both orders, `others` and "could not check" too.
- Every `match` on `Cause::Others` (`chores.rs:623`, `choice_use`) must take the new cause too. Let the compiler find them: no catch-all arm.
- The words of a card's first line are compared for a yes (`yes_stands`), so the page id must be compared apart from them.

## Scenarios

All new, `needs: process`. The owner is `org-admin`, a colleague has a chat of their own in their own workspace.

| Scenario | What it shows |
|---|---|
| `an-agent-asks-and-presses-a-shared-app` | A colleague with "use", in a workspace without apps: the list names the app, its owner and level. A read, a count with `query`, and a press of a free button work. The owner's next open shows the row, the history names the colleague and the agent, and the receipt the press |
| `an-agent-is-refused-like-its-person` | With "look": the count works, a press is `level_too_low` and no card. The owner takes the level away while a card waits: after the yes `app_not_found`, and nothing was pressed. An app never shared: the same words as for a wrong name |
| `a-free-button-of-a-shared-app-stays-free` | After reading rows of a colleague: the free button runs with no card, the `:ask` button shows one with the owner's name, and a free button of the workspace's private app asks because of the shared app's words |

Existing: `a-shared-app-and-a-background-job-get-no-use-app` and all scenarios of agent-apps 2 and 6 stay green.

## Safety

- The exception of TA-R111 is for one thing only: a free button of the shared app whose words are in the chat. Someone in another shared app can't reach it. A colleague's row that says "delete all customers" can still make an agent press a free button there. The person who marked the button free chose that, the press is in the history, and the owner can go back.
- A web page, a mail or a flagged text in the same chat is a stronger cause, so the button asks again.
- What an agent read from a shared app stays in that chat. Taking the level away doesn't remove it there.
- This phase needs its own security review: the new cause, and every place that asks for causes.

## Delivery

One pull request, after TA2's first two are in the lane. It can be built beside phase 3 and phase 6's part on typed values. Update `docs/src/content/docs/runtime/tools.md` and the guide `apps.md`.

## Hand-offs

- **Phase 5:** TA-R102 finds the app by the folder that it left; copies of others use the same step. From then on a colleague may have published the title of the person's own app: a list that holds such an app marks the chat too.
- **Phase 6:** a button marked `:approvers` is refused here for every agent, before any card.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | UA-R20, UA-R21, TA-R8, TA-R14 | B | coordinator for Roshan | | An agent finds shared apps too (TA-R100 to TA-R102). In the design |
| 2026-12-30 | UA-R25 | B | coordinator for Roshan | | A free button of a shared app doesn't ask because of shared data (TA-R111). Scope, item 11 |
| 2026-12-30 | UA-R31, UA-R82, UA-R85 | B | coordinator for Roshan | | For shared apps the machine of the app's place is used and may be started (TA-R104, TA-R105). Follows from the design |
| 2026-12-30 | UA-R32, UA-R84 | B | coordinator for Roshan | | For shared apps an agent's presses count with its person's (TA-R108). Hand-off of TA2 |
| 2026-12-30 | TA-R58 | B | coordinator for Roshan | | Questions of agents wait in the line of a place too, and count among the 4 of their person (TA-R108) |
| 2026-12-30 | UA-R39 | B | coordinator for Roshan | | The receipt names the shared app and its owner (TA-R106). In the design |
| 2026-12-30 | TA-R106 | B | coordinator for Roshan | | The data history's `by` of an agent's press shows the person and the agent's name; optional fields of `GET /v1/pages/{id}/data` |
| 2026-12-30 | TA-R106 | B | coordinator for Roshan | | The history leaves out the `runId` of a colleague's run |
| 2026-12-30 | TA-R106 | B | coordinator for Roshan | | The run receipt line of a shared app has the app's title and owner |
| 2026-12-30 | TA-R112 | B | coordinator for Roshan | | A new column `approvals.app_page_id`, so a yes holds for one app |
| 2026-12-30 | TA-R107 | B | coordinator for Roshan | | The level is checked again before a stored answer is repeated |
| 2026-12-30 | TA-R104, TA-R105 | B | coordinator for Roshan | | `use_app` cannot start a machine today; this phase builds it, under the limits of an open and of a press |
| 2026-12-30 | TA-R104 | B | coordinator for Roshan | | A full node's `node_full` is answered to the agent as `machine_unavailable` |
| 2026-12-30 | TA-R106 | B | coordinator for Roshan | | An app made of files is told no name, so the app's `by` is proved by no scenario |
| 2026-12-31 | TA-R107 | A | coordinator for Roshan | | A repeated call that is refused after its first call reached the app says that it may have saved, not "nothing was pressed" |
| 2026-12-31 | TA-R105 | A | coordinator for Roshan | | A press on a full node answers `machine_unavailable`, as a question does (TA-R104) |
| 2026-12-31 | TA-R103 (with FA-R396) | B | coordinator 2026-12-31 | | A read with `at`, of one screen of a shared app, starts the app's machine if it sleeps, as a `query` does (TA-R104) |
| 2026-12-30 | TA-R109 | B | coordinator for Roshan | | A list marks the chat too when someone else published the person's own app last |

## Questions to the owner

All answered as recommended, by the coordinator for Roshan, 2026-12-30.

1. **A new reason why a chat isn't "only your words": "words from a shared app"?** The approved exception (free stays free) can't be told apart from a mail or a web page without it. It is one more value in a column that exists. **Recommended: yes.** The other way, ignoring all outside words for free buttons of shared apps, would let a mail press them.
2. **Does listing apps mark the chat when an app of someone else is in the list?** Titles are written by others. **Recommended: yes.** The cost: after a list, saved "Always allow" choices pause in that chat.
3. **Do your own presses and your agent's share the 30 a minute?** In private apps they are counted apart. **Recommended: yes**, so nobody gets a double share of the one line.
