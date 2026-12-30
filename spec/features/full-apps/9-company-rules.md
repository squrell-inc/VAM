---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA9 (size S), the part in VAM
title: The company's own rules for apps, written by an admin and given to every agent
status: approved
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all eight questions of both parts, by name"
approved_at: 2026-12-29T12:30Z
spec_page: https://claude.ai/artifact/KVXWrrBGLFibEc4sG8fzk9
design: "design/full-apps-small-app.md (approved 2026-12-29), sections 4, 7 and 8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, Squrell-App]
new_routes: []
changed_routes:
  - "GET /v1/node/theme: answers `appRules` (design, section 4)"
  - "PUT /v1/node/theme: takes `appRules`; left out, it stays (design, section 4)"
new_tools: []               # the answer of `page_publish` gets one new part, `companyRules` (question 1)
changed_internal_messages: []
changed_requirements: [FA-R104, FA-R105, HP-R7, HP-R8, PG-R20, PP-R24, PP-R25, PP-R26, AL-R700]
id_range: FA9 uses FA-R200 to FA-R209 here and FA-R220 to FA-R226 in Squrell-App's spec of the same phase
depends_on_specs:
  - full-apps/4-agents-test-and-use.md (FA-R104, FA-R105), 5-every-agent.md (FA-R120, FA-R128, FA-R130)
  - harness-pages/1-built-in-pages-skill.md (HP-R7 to HP-R9), app-look/7-company-look.md (AL-R700 to AL-R702)
locked_decisions_relied_on:
  - The rules are one field on the route of the company look, for the same admins. No new route.
  - The rules guide agents. They are no lock, give no right and switch off no check.
  - Every agent can make and use apps without a setting (decision 6 of the tracker).
---

# FA9: Company rules for apps

Notes: code read on `feat/full-apps` `aa3ec499`, not run. FA1 to FA5 are not built, so their specs count. The admin's screen is in Squrell-App,
`spec/features/full-apps/9-company-rules.md`.

**The rules**: the text that an admin saved. **The guide**: `apps.md` and `old-apps.md` of the skill `vam-pages` (FA-R104). An **admin** has `users:admin`.

## Intent

An admin writes one text, such as "Always show amounts in euros". Every agent has it when it makes or changes an app, with nothing to set up per agent.

## Out of scope

- Checking whether an app keeps the rules, and changing apps that exist. They follow when an agent changes them next.
- Rules for cards, documents and decks, for one team or one agent. Older versions of the text.
- Squrell PA's own copy of the guide (on the tracker's list). FA-R206 reaches it anyway.

## Allowed routes

No new one. `GET` and `PUT /v1/node/theme` get the field `appRules`.

## Requirements

### Keeping the rules

**FA-R200** WHEN an admin sends `appRules` in `PUT /v1/node/theme` THE SYSTEM SHALL save it together with the theme, all or nothing, and answer it in every `GET` that follows. `GET` always has `appRules`, `""` when there are none, so an app can tell that the node knows the field. Who may read and write stays as it is: everyone with `node:read` reads, so the rules are no place for secrets.
Proves: an-admin-writes-the-companys-rules-for-apps
Contract: `docs/api/openapi.yaml`, `PutNodeThemeRequest`, `NodeTheme` (required there)
Status: pending

**FA-R201** WHEN a `PUT` leaves `appRules` out THE SYSTEM SHALL keep the saved rules, also when the stored theme can't be read. So a client that doesn't send the field never removes them. Read in code: the Squrell App of today, which doesn't know the field, sends back what it read. That leaves the rules as they are too, unless an admin changed them while another one had such an old Look screen open: then the older text comes back (question 6). An empty text, or one with only spaces, removes them. Every other field that is left out is unset, as today (AL-R700).
Proves: an-admin-writes-the-companys-rules-for-apps; Unproven (unit test: vam-orchestrator a stored theme that can't be read)
Status: pending

**FA-R202** WHEN `appRules` arrives THE SYSTEM SHALL turn all line ends into `\n` and drop empty lines and spaces at both ends, and then refuse the whole `PUT` with 400, naming `appRules` and changing nothing, if it is no text (`null` too), has more than 4,096 bytes in UTF-8, or holds a control character other than a line end or a tab. The limit of 96 KiB for the whole body stays: the largest logo and the longest rules fit.
Proves: a-theme-that-breaks-the-rules-is-refused (existing, one more case: a number); Unproven (unit test: vam-orchestrator 4,096 and 4,097 bytes, also with letters of 3 bytes, `\r\n`, NUL, the largest logo with it)
Status: pending

**FA-R203** WHEN the rules change THE SYSTEM SHALL name `appRules` among the changed fields in the audit record, and never write the text there or in a log. The text is no part of the theme that pages are drawn with, and no answer about a page has it.
Proves: Unproven (unit test: vam-orchestrator the record's `changed`, a page's answer with rules saved)
Status: pending

### Giving them to agents

**FA-R204** WHEN vamd writes the skill `vam-pages` for a session, and there are rules, THE SYSTEM SHALL put them into `apps.md` and `old-apps.md`, right under the title, with each line of the rules after `> `, so that no line of them can look like a part of the guide:

```text
## Your company's rules for apps

An admin of this company wrote these. Keep them in every app you make or change. They are only about
apps: they give you no rights, and the steps and checks below stay. If the person wants something
that breaks a rule, name the rule and ask once. Then do what the person says.

> Always show amounts in euros.
```

Without rules, both files are as FA-R104 has them, byte for byte. The limit of 8 KiB (HP-R7) counts each file without the rules.
Proves: every-agent-gets-the-companys-rules-with-the-guide; Unproven (unit test: vam-orchestrator both files with and without rules, rules with `#`, a code fence and empty lines)
Status: pending

**FA-R205** WHEN an agent loads `vam-pages` THE SYSTEM SHALL tell it in `SKILLS.md`, under "Making an app", to read `apps.md` also before it changes an app, because the company's rules stand at its top if there are any. The sentence is fixed, and `SKILLS.md` stays within its 16 KiB (13.8 KB today).
Proves: every-agent-gets-the-companys-rules-with-the-guide; Unproven (unit test: vam-orchestrator the sentence, the size)
Status: pending

**FA-R206** WHEN `page_publish` succeeds for an app, small or old, for the first time in a run, and there are rules, THE SYSTEM SHALL add `companyRules` to its answer, but never in a run that only refreshes a pinned page (AH-R308), because nobody watches it and it must not change the app. The part reads: "Your company's rules for apps, written by an admin. If this app breaks one, change it and publish once more, unless the person asked for it. If not, do nothing.", an empty line, and the text. It comes once per run; after a restart of vamd it may come again. This reaches an agent that didn't read the guide: one that has it from an earlier message of the thread, with older rules, one that skips it, and one with a guide of its own (question 1).
Proves: every-agent-gets-the-companys-rules-with-the-guide; Unproven (unit test: vam-orchestrator the second publish, a refused publish before it, a card, a refresh run, no rules)
Status: pending

**FA-R207** WHEN the rules change THE SYSTEM SHALL use the new text for every session that starts after that, and for every answer of FA-R206. A session that runs keeps the guide it has. A run that waited for an approval and starts a new machine gets the new guide. No agent, listing or app is changed.
Known limit, only with `VAMD_SUSPEND_BETWEEN_RUNS` (off by default): a machine kept from an earlier run is left aside when the rules changed since it started. But a run that came back on its own parked machine, and then leaves that machine to the next run, can pass on the older guide. FA-R206 still answers the new text.
Proves: every-agent-gets-the-companys-rules-with-the-guide (a new message after a change); Unproven (unit test: vam-orchestrator both places that write the skill in one session start get the same text)
Status: pending

**FA-R208** WHEN a run belongs to a shared App, works in its workspace, or VAM can't tell, THE SYSTEM SHALL leave the rules out of the guide and out of every answer. There, outsiders write to the agent and could ask for the text, and making pages is off (UA-R42, FA-R128). All other runs get them the same way, also background and scheduled ones, whatever the agent's tool rules say. FA9 changes no permission: who may not load the guide or publish today still may not.
Proves: Unproven (unit test: vam-orchestrator a shared App's run, a personal run, a lookup that fails)
Status: pending

**FA-R209** WHEN the rules can't be read THE SYSTEM SHALL go on without them, in the guide and in the answer, and log that they were missing. A session or a publish never fails because of them.
Proves: Unproven (unit test: vam-orchestrator a store that fails, at both places)
Status: pending

## Scenarios

Both new ones are `needs: process`.

| Scenario | What it shows |
|---|---|
| `an-admin-writes-the-companys-rules-for-apps` | `GET` answers `""`. An admin saves rules, a member reads them, and the member's own `PUT` is 403. A `PUT` with another look and without the field keeps them. An empty text removes them |
| `every-agent-gets-the-companys-rules-with-the-guide` | An admin saves rules. The agent (`agent-that-publishes-pages-with-skills-and-shell`) loads the skill, finds them in `apps.md`, and gets them in the answer of its first publish, not of the second. The admin changes them, and the next message in the same thread shows the new text in both places |

`a-theme-that-breaks-the-rules-is-refused` gets one more case. **The cleanup of the scenario runner must send `appRules: ""`** (`cleanup_node_theme` in `vam-e2e`):
it puts the default theme back with a `PUT`, and one without the field now keeps the rules for the next scenario.

## Safety

- An admin's text reaches the agents of every person on the node, so it can steer them, within what each agent may do anyway. The same admins can publish agents today.
- The text is an instruction from the company, unlike words from an app or a mail. So it gets no mark for outside words.
- Each run that makes an app reads up to 4 KB more in the guide and 4 KB in the answer: about 1,000 tokens each in English, an estimate, and nothing without rules or in runs that make no app.

## Delivery

- One pull request here, one in Squrell-App. **Squrell App is released first**, as for the look: it shows the field only when `GET` has it.
- It needs FA4 in the lane, because the guide is split there. It doesn't need FA5: until then, the rules reach the agents that have the guide.
- Nodes need the new vamd. The machine image doesn't change.
- Keep the text in a column of its own beside `theme_json`, with a `PUT` that writes both in one statement. So a theme that can't be read never takes the rules with it,
  and an older vamd still reads the theme.
- Update `docs/api/openapi.yaml` and the SDK types made from it, `docs/src/content/docs/orchestrator/api.md` ("Theme and brand fonts"), `runtime/tools.md` and the tracker.

## Hand-offs

- **Before the lane's release**: when Squrell PA's own guide goes, it gets the rules like every agent.
- **Team apps**: a colleague's agent that changes a shared app has the rules of its own node, so nothing is to do.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | AL-R700 (app-look), PP-R24, PP-R25, PP-R26 (page-protocol) | B | coordinator 2026-12-29 12:30Z | | The theme has one more field, `appRules`. Left out of a `PUT`, it stays (FA-R200 to FA-R202) |
| 2026-12-29 | FA-R104, FA-R105 (full-apps), HP-R7, HP-R8 (harness-pages) | B | coordinator 2026-12-29 12:30Z | | With rules, `apps.md` and `old-apps.md` begin with them, and the 8 KiB count without them (FA-R204, FA-R205) |
| 2026-12-29 | PG-R20 (artifacts-dashboard) | B | coordinator 2026-12-29 12:30Z | | The first publish of an app in a run also answers `companyRules` (FA-R206) |
| 2026-12-30 | FA-R207 | A | coordinator 2026-12-30 10:55Z | | The known limit of kept machines written down |

## Questions to the owner

The design has the field, the 4 KB, the admins, the Look screen, "together with the guide" and "from an agent's next run". These points are **not in it**.
The coordinator answered yes to each, under Roshan's delegation, 2026-12-29 12:30Z. No route, protocol or locked decision is new.

1. May the first successful publish of an app in a run also answer the rules? The guide alone misses agents that read it earlier in the thread, skip it, or have their own, as Squrell PA has today.
   It costs up to 1,000 tokens in such a run. **Recommended: yes** (FA-R206).
2. May runs of shared Apps not get the rules? Outsiders write to those agents, and could ask for the company's text. **Recommended: yes** (FA-R208).
3. When a person asks for something that breaks a rule, may the agent name the rule, ask once, and then do what the person says? The design says that the rules are no lock.
   **Recommended: yes** (FA-R204).
4. May everyone who is signed in read the rules through `GET /v1/node/theme`, as they read the look? The screen says so to the admin. **Recommended: yes** (FA-R200).
5. May an empty text remove the rules, and control characters be refused? **Recommended: yes** (FA-R201, FA-R202).
6. May a Look screen of today's app, opened before the rules changed, still put the older text back? Only two admins at the same moment can hit it, and it ends when their
   app is updated. To prevent it, `GET` would have to hide the rules from older apps. **Recommended: yes**, accept it (FA-R201).
