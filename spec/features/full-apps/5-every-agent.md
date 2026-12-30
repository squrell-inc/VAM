---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA5 (size S)
title: Every agent, now and later, can make, test and use apps with no setting
status: approved
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all nine questions, by name"
approved_at: 2026-12-29T12:18Z
spec_page: https://claude.ai/artifact/QZr7kxXk5JBBkfjVArm4ow
design: "design/full-apps-small-app.md (approved 2026-12-29), sections 4, 5, 7 and 8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []
new_tools: []
changed_internal_messages: ["one host-written run input, `app_tools_only` (FA-R131, question 5)"]
changed_requirements: [FA-R101, UA-R18, UA-R25, UA-R41, UA-R83, HP-R10, HP-R13, GN-R30]
id_range: FA5 uses FA-R120 to FA-R134 (FA-R135 to FA-R149 stay free)
depends_on_specs:
  - full-apps/2-publish-and-press.md, 4-agents-test-and-use.md (all of both)
  - full-apps/3-tables-that-change.md (only the names in `changes/`)
  - agent-apps/2-use-app.md, 3-try-app.md; harness-pages/1-built-in-pages-skill.md
  - read-threads/2-read-earlier-threads.md (ET-R7, the pattern), gap-notes/3-capability-map.md
locked_decisions_relied_on:
  - Every agent can make and use apps without a setting. A rule that names the tool as denied still wins.
  - No new agent tool. Background jobs get no `use_app`.
  - A test of a small app runs only the core (FA-R97).
---

# FA5: Every agent

Notes: code read on `feat/full-apps` `e2c07185`, not run. FA1 to FA4 are not built, so their specs count.

**Small app** and **old app** are as in FA2. **Own settings**: the agent's tool rules and its default. A rule **names** a tool if
its target is exactly that tool, such as `builtin:page_publish`. `tools:*` is a default and names nothing. **App call**: a call
that FA-R122 lists.

## Intent

Making, testing and using small apps is part of VAM, like answering in the chat. No agent, listing or person has to allow it. It
gives an agent nothing beyond apps.

## Out of scope

- Any other right: running commands, other files, cards, documents, decks and old apps follow the agent's own settings, as today.
- A switch to turn it off for a whole node. The design has none.
- Apps shared with colleagues (team apps). The company's rules (FA9).
- Changes to listings. None is needed. Squrell PA's own guide is on the tracker's list before the release (FA4, question 7).

## Allowed routes

None new or changed.

## Requirements

### Who gets it

**FA-R120** WHEN a run's tools are put together THE SYSTEM SHALL offer `page_publish`, `try_app`, `use_app`, `load_skill`, `read_file`, `write_file`, `edit_file`, `delete_file` and `glob` to every agent that has no rule naming that tool as denied, whatever its default says. That holds for agents that exist, new ones and installed ones, from their next run, with nothing saved on the agent. Three limits of today stay: `use_app` only in the owner's own workspace and never in a background job (UA-R18), `try_app` only together with `page_publish` (UA-R41), and nothing for shared Apps (FA-R128).
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app; Unproven (unit test: vam-orchestrator defaults `deny`, `ask`, `allow` and `bySideEffect`, a `tools:*` rule, a background job)
Status: pending

**FA-R121** WHEN something else limits a tool THE SYSTEM SHALL keep that limit, because only the agent's own default steps aside. A rule that names the tool wins: denied is denied, `ask` and `askEveryTime` show the card. A `forbid` in an advanced policy, a playbook's guard and the path limits also win. So does a saved "Always deny" for this agent and tool: it is read for every app call, not only where a rule asks as today, and if it can't be read, the call is decided by own settings. If an "Always deny" is paused, own settings decide.
Proves: a-rule-that-blocks-an-app-tool-still-wins; Unproven (unit test: vam-orchestrator each limit, once per kind of app call; a saved "Always deny" with default `deny` and with default `ask`, one that is paused, one that can't be read)
Status: pending

### What it covers

**FA-R122** WHEN an agent makes one of these calls, and no rule names the tool, THE SYSTEM SHALL allow it without a card that comes from the default:

| Tool | Allowed as an app call |
|---|---|
| `read_file`, `glob` | A path in `apps/`, or in `/mnt/drive9/skills/vam-pages/`. `glob` must give `path` |
| `write_file`, `edit_file`, `delete_file` | Only the files that an agent writes for a small app (FA-R124) |
| `page_publish` | Kind `app` with a path that FA-R30 takes as a small app |
| `try_app` | A small app (FA-R126) |
| `use_app` | Every call, on every app of the workspace. Its own cards stay (FA-R127) |
| `load_skill` | Only `vam-pages` |

vamd decides this for each call, from exactly the argument that the tool will use, when it checks the call. A tool that own settings allow anyway works as before, everywhere.
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app; an-agent-that-asks-by-default-makes-an-app-without-a-card; Unproven (unit test: vam-orchestrator each row, a call inside and one outside)
Status: pending

**FA-R123** WHEN a call is not an app call THE SYSTEM SHALL decide it by own settings, as today: with default `deny` it is refused, with `ask` it shows the card. The refusal keeps today's offer to allow the tool, and adds one sentence with the limit, such as "Without a permission of its own, this agent may write only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/." For a write in the folder of a published old app the sentence is "Without a permission of its own, this agent may not change files in the folder of a published app with page.json."
Proves: an-agent-with-no-tool-rules-reaches-nothing-beyond-apps; an-agent-that-asks-by-default-makes-an-app-without-a-card; Unproven (unit test: vam-orchestrator the sentence for each tool, the offer stays)
Status: pending

**FA-R124** WHEN an agent writes, edits or deletes a file as an app call THE SYSTEM SHALL allow only `apps/<name>/` with the names that the shared reader takes (FA-R2, FA-R60), with `<name>` as in FA-R30. `data/`, `page.json`, scripts and every other name are not app calls. So such an agent can't delete an app's data, and can't change the program of an old app, which would run at the next press (question 2). When a later part of the lane teaches the reader more files, they count here too, from the same list in `vam-spec`. While an app with the path `apps/<name>/page.json` is published in the workspace, no write in `apps/<name>/` is an app call, because that app's program could read the file. Inside `apps/`, `write_file` and `edit_file` give a file that has two names its own copy before they write, for every agent, so the other name keeps its content.
Proves: an-agent-with-no-tool-rules-reaches-nothing-beyond-apps (`handler.py`, `data/app.db`); Unproven (unit test: vam-orchestrator each name, `apps/app.blocks`, a folder too deep, `APP.blocks`, the folder of a published old app; vam-runtime a file with two names, for write, append and edit)
Status: pending

**FA-R125** WHEN a path is judged for an app call THE SYSTEM SHALL compare it part by part, after dropping `.` and empty parts, in the forms that the file tools accept today. A path with `..` is refused as today. Each tool's path is read as that tool reads it: `path`, or else `filepath`, for the four file tools; only `path` for `glob`, which ignores `filepath` and would search everything; and `page_publish` and `try_app` also take `workspace/apps/...`, which for a file tool is another folder and so no app call. The host can't see links, so the machine refuses, for every agent, a file tool's path in `apps/` that goes through a link, also at `apps` itself: "apps/todo/notes is a link. Use the real path". `glob` doesn't follow links, as today (question 3).
Proves: Unproven (unit tests: vam-orchestrator `./apps`, `apps//x`, `apps/./x`, `/mnt/drive9/workspace/apps/x` (an app call, though the machine refuses it as today), `apps2/x`, `workspace/apps/x` for a file tool, `glob` with only `filepath`; vam-runtime a linked file, folder and `apps`, for read, write, edit, delete and glob)
Status: pending

**FA-R126** WHEN an agent has `try_app` THE SYSTEM SHALL test a small app also if the agent may not use `run`, by a rule or by its default, because the test starts only the core (FA-R97). A test of an old app runs its program, so it still needs `run`, and without it is refused before any card: "testing an app with page.json runs its program, and this agent may not use run". `try_app` is offered only with `page_publish`, as today; the need for `run` moves from the offer to the call. The guest's own check of the offer changes in the same way. This replaces FA-R101, and UA-R41 for small apps. The path is still checked as a file read.
Proves: an-agent-that-may-not-run-commands-tests-only-apps-made-of-files; an-agent-that-may-not-publish-is-not-offered-the-app-test (existing); Unproven (unit tests: vam-orchestrator `run` denied by a rule and by default, both kinds of app; vam-runtime the offer without `run`)
Status: pending

**FA-R127** WHEN an agent uses an app as an app call THE SYSTEM SHALL keep every card of `use_app` itself: a button marked `:ask`, someone else's words in the chat, and an answer given for another version (UA-R25, UA-R29). Only the card that comes from the default `ask` goes away, for presses and for questions to the data (UA-R83).
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app (a `:free` press without a card, an `:ask` press with one); Unproven (unit test: vam-orchestrator default `ask`, someone else's words)
Status: pending

**FA-R128** WHEN a run belongs to a shared App, or works in its workspace, THE SYSTEM SHALL give nothing of FA5, not even the files. There, outsiders write to the agent, and `make` is off (UA-R42; question 9).
Proves: Unproven (unit test: vam-orchestrator a shared App's run gets the tools of its own settings and no more)
Status: pending

**FA-R129** WHEN an agent still has a policy in the old format THE SYSTEM SHALL give it the same, at both checks that a file call passes, the tool's and the path's. There, only a `forbid` that hits the call, or a tool that the policy asks for, counts as naming the tool; a missing permission doesn't (question 6).
Proves: Unproven (unit test: vam-orchestrator an old policy without the tools, one with a `forbid` on the tool and one on the path, one that asks)
Status: pending

### What the agent is told

**FA-R130** WHEN `page_publish` and `load_skill` are offered THE SYSTEM SHALL list the skill `vam-pages`, as HP-R10 says. So every agent finds the guide, and one with a rule against `page_publish` or `load_skill` doesn't (HP-R11). HP-R13 stays true: the skill itself still grants nothing.
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app; an-agent-that-may-not-publish-is-not-offered-the-pages-skill (existing)
Status: pending

**FA-R131** WHEN a tool is offered only because of FA5 THE SYSTEM SHALL say so in the tool's description, with one sentence at its end of at most 120 characters: "Here it works only on the files of apps, in apps/." for file tools, "Here it publishes only apps made of files (app.blocks)." for `page_publish`, and "Here it loads only `vam-pages`." for `load_skill`. For this, vamd writes the names of these tools into the run's inputs at the start, as `app_tools_only`, like `capability_map`: only the host can write it, and it grants nothing (question 5). The line of the capability map, "Make: ...", also appears without a rule: as "Make: apps with page_publish." if `page_publish` is offered only because of FA5, and in today's words if the default allows it or asks. The general advice on files in the system text leaves out the tools of `app_tools_only`, so an agent that has file tools only for apps isn't told to keep a plan or its work in files.
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app (the sentence is in the request); Unproven (unit tests: vam-orchestrator a caller can't set the input, both forms of the line, with each default; vam-runtime each sentence, none without the input, the system text without the advice on files)
Status: pending

### What people see

**FA-R132** WHEN someone asks how a tool is decided (`explain`, `vam policy explain`) THE SYSTEM SHALL keep the decision of own settings and add to `text`, for a tool of FA-R120 that no rule names: "Allowed for apps made of files: part of VAM." `vam policy explain` prints `text`'s sentence too, which it leaves out today. `vam agent permissions get --effective` prints one fixed line under its table: "Every agent may also make and use apps made of files, unless a rule names the tool." `explain` also answers for `page_publish` and `use_app`, which it doesn't know today. The list that Squrell App reads gets no new tool and no new field, so its permissions screen still shows the default until the app says it too (question 7).
Proves: Unproven (unit tests: vam-orchestrator `text` with and without a naming rule, `page_publish` and `use_app`; vam-cli both lines)
Status: pending

**FA-R133** WHEN an app call was allowed by FA5 THE SYSTEM SHALL record it like every call, with scope `platform` and the rule "apps are part of VAM". So a record never says that the agent's own rule allowed it.
Proves: Unproven (unit test: vam-orchestrator the decision record of an app call, and of the same tool with a rule)
Status: pending

### Nothing else changes

**FA-R134** WHEN FA5 is built THE SYSTEM SHALL need no change in any listing, and no list of agents in code. A test installs an agent with default `deny` and no rule and finds the nine tools, and `run`, `grep`, `view_page` and `todo_write` stay denied.
Proves: an-agent-with-no-tool-rules-makes-tests-and-uses-an-app; an-agent-with-no-tool-rules-reaches-nothing-beyond-apps (`run` is not offered); Unproven (unit test: vam-orchestrator the exact list)
Status: pending

## Scenarios

New, all `needs: process`, with `org-admin` and three new test agents: `agent-with-no-tool-rules` (default `deny`, no rule),
`agent-that-asks-by-default` (default `ask`, no rule) and `agent-that-may-not-use-apps` (default `deny`, `use_app`: deny).

| Scenario | What it shows |
|---|---|
| `an-agent-with-no-tool-rules-makes-tests-and-uses-an-app` | The agent loads the guide, reads `apps.md`, writes the files, tests with `sample`, publishes and presses a `:free` button, all without a card. An `:ask` button shows its card |
| `an-agent-with-no-tool-rules-reaches-nothing-beyond-apps` | Refused, each with the sentence of FA-R123: reading `notes.md`, writing `notes.md`, `apps/todo/handler.py` and `apps/todo/data/app.db`, `glob` without a path, publishing a card and a `page.json`. `run` is not offered |
| `a-rule-that-blocks-an-app-tool-still-wins` | With a rule against `page_publish`, no publishing, no test and no guide are offered, and `use_app` still works. With one against `use_app`, that one is missing |
| `an-agent-that-asks-by-default-makes-an-app-without-a-card` | Writing an app's file and publishing it show no card. Writing `notes.md` does |
| `an-agent-that-may-not-run-commands-tests-only-apps-made-of-files` | With `run` denied by a rule, a small app is tested and an old one is refused. It replaces `an-agent-that-may-not-run-commands-is-not-offered-the-app-test`, with the same test agent |

Four existing scenarios would break, because their test agents rely on the default. Each agent gets a rule that names the tool, and no expectation
changes:

| Test agent | New rules | Scenarios |
|---|---|---|
| `agent-that-tests-apps-but-may-not-publish` | `page_publish`: deny | `an-agent-that-may-not-publish-is-not-offered-the-app-test` |
| `agent-that-only-edits-files` | `page_publish` and `write_file`: deny | `every-agent-starts-with-an-introduction`, `a-tool-description-names-only-tools-the-run-has` |
| `agent-that-remembers` | the five file tools: deny | `an-agent-without-file-or-shell-tools-reads-nothing-about-them` |

Found by reading. The build runs all process scenarios once, and handles any other of this kind in the same way.

## Safety

- **No code of its own.** Without `run`, an agent can't write, change or publish a program through apps: it writes only `app.blocks` and SQL,
  publishes only small apps, and the core runs their SQL under the locks of FA-R42 and FA-R97. It can press the buttons of an old app that is
  already there, which runs that app's own program, as a press does today.
- **An app may hold what the agent may not otherwise see.** Reading in `apps/` and `use_app` show it the data of every app in this workspace.
  That is the decision of 29 December. It sees no other workspace and no other files.
- **Someone else's words.** An agent that reads mail could be talked into changing an app, without a card, as agents that may publish today.
  The data history and the older versions let the owner go back. Presses then ask (UA-R25).
- A change file can change the app's data at a publish (FA3). It can be undone in the data history.

## Cost

Eight more tool descriptions go with each model call of an agent that had only `load_skill`: about 7 KB of text, or roughly 1,700 tokens, estimated from today's
texts, not measured. Most models keep them in their cache. The build measures it on one listing and writes the number here.

## Delivery

- Two pull requests into `feat/full-apps`: (1) the decision, its record and its views (FA-R120 to FA-R125, FA-R127 to FA-R129, FA-R132, FA-R133); (2) `try_app`, the texts and
  the scenarios.
- **Order.** FA5 needs FA4 in the lane.
- The session's tool row keeps the decision of own settings and gets a mark "for app calls". The offer reads the mark, and the check of a call
  (`security.rs`), which has the arguments, turns it into an allow. `resolve_tool` has no arguments, so the rule can't live there. The nearest pattern is
  `keep_outbox_tool` (`session_targets.rs`), but that one allows a whole tool.
- Nodes need the new vamd **and** a rebuilt machine image, as for FA4, and at the same time: an old image doesn't refuse links (FA-R125).
- Update `docs/src/content/docs/security/permissions.md` ("Defaults"), `runtime/tools.md`, `AGENTS.md` and the tracker.

## Hand-offs

- **FA7**: the permissions screen of Squrell App says that apps are part of VAM (question 7).
- **FA9**: the company's rules go with the guide, so every agent gets them.
- **Team apps**: colleagues' agents use a shared app under their own rules. FA5 stays inside the workspace.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | FA-R101 (full-apps), UA-R41 (agent-apps) | B | coordinator 2026-12-29 12:18Z | | `try_app` no longer needs `run` for a small app (FA-R126) |
| 2026-12-29 | UA-R18 (agent-apps) | B | coordinator 2026-12-29 12:18Z | | `use_app` is offered whatever the default says (FA-R120) |
| 2026-12-29 | UA-R25, UA-R83 (agent-apps) | B | coordinator 2026-12-29 12:18Z | | A default `ask` no longer shows a card for `use_app`; a rule that names it still does (FA-R127) |
| 2026-12-29 | HP-R10, HP-R13 (harness-pages) | A | coordinator 2026-12-29 12:18Z | | The rule stays; more agents now have both tools (FA-R130) |
| 2026-12-29 | GN-R30 (gap-notes) | B | coordinator 2026-12-29 12:18Z | | The "Make" line also without a rule, for apps only (FA-R131) |
| 2026-12-30 | FA-R124 | B | coordinator 2026-12-30 05:46Z | | No app call writes in the folder of a published old app |
| 2026-12-30 | FA-R123 | B | coordinator 2026-12-30 07:58Z | | The sentence for a write in the folder of a published old app |
| 2026-12-30 | FA-R121 | B, **reaches beyond apps** | coordinator 2026-12-30 07:58Z | | For every agent, path rules see a path without `.` and empty parts; only a slash given at the end for `glob` and `grep` stays. A `forbid` on a folder's contents also refuses `glob` and `grep` of that folder. Name it in the release note |
| 2026-12-30 | FA-R131 | B | coordinator 2026-12-30 05:46Z | | The general advice on files leaves out tools that are only for apps |
| 2026-12-30 | FA-R132 | B | coordinator 2026-12-30 05:46Z | | `explain` learns `page_publish` and `use_app`; it answered 404 for both |
| 2026-12-30 | FA-R124 | A | coordinator 2026-12-30 05:46Z | | A file with two names gets its own copy before a write in `apps/` |
| 2026-12-30 | FA-R121 | A | coordinator 2026-12-30 05:46Z | | A paused "Always deny": own settings decide |
| 2026-12-30 | Scenarios | A | coordinator 2026-12-30 05:46Z | | A fourth scenario that would break, and a third new test agent |

## Questions to the owner

The design says that every agent gets `page_publish`, `try_app`, `use_app`, the guide and files inside `apps/`, and that a rule naming a
tool wins. These points are **not in it**.
The coordinator answered yes to each, under Roshan's delegation, 2026-12-29 12:18Z.

1. May `page_publish`, for an agent that has it only through FA5, publish only apps made of files? Old apps would let an agent without
   `run` run its own program at the next press. Cards, documents and decks stay with own settings, because the decision was about apps.
   **Recommended: yes** (FA-R122).
2. May such an agent write only the files of a small app, and not everything in `apps/`, as the design's table says? Else it could delete an app's
   data or change an old app's program. Reading stays open for all of `apps/`. **Recommended: yes** (FA-R124). This narrows the design.
3. May the machine refuse, for every agent, a file path in `apps/` that goes through a link? Else a link in `apps/` would open other
   files. An agent with full file rights uses the real path. **Recommended: yes** (FA-R125).
4. May the default `ask` step aside too, so that making an app shows no card? "No setting" means it, and earlier threads work so today. A rule that names
   the tool with `ask` still asks. **Recommended: yes** (FA-R122).
5. May vamd tell the machine, in one more run input, which tools are only for apps? Else the agent finds the limit only by a refusal. By name, because it
   is a small addition between VAM and the machine. **Recommended: yes** (FA-R131).
6. May agents with an old-format policy get it too? "Every agent" says so. **Recommended: yes** (FA-R129).
7. May the permissions screen of Squrell App stay as it is until FA7? It would say "denied by default" for a tool that works for apps.
   **Recommended: yes**, with the line in FA7 (FA-R132).
8. May the file tools be `read_file`, `write_file`, `edit_file`, `delete_file` and `glob`, without `grep`? An app has a handful of short
   files, and each tool costs text in every call. **Recommended: yes** (FA-R120).
9. May the runs of shared Apps get nothing of this? The design says "every agent", but there people outside the workspace write to it, and making pages is switched
   off today. **Recommended: yes** (FA-R128).
