---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 6 (size M)
title: Approvers-only buttons, typed values and the activity list
status: approved
approved_by: "the coordinator for Roshan (his messages of 2026-12-30 18:59Z and 19:08Z give it the approving of specs): yes to all questions"
approved_at: 2026-12-30T19:26Z
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 3, 4 and 5, and question 9.3"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes:
  - "GET /v1/pages/{id}/activity"            # design, section 4
changed_routes:
  - "PUT, GET /v1/pages/{id}/audience"       # `approver` for each person
  - "GET /v1/pages/{id}"                     # `approver`, `typedValuesNote`, question 4
  - "POST /v1/pages/{id}/calls"              # 403 `approvers_only`
new_tools: []
changed_internal_messages:
  - "the request of a press to the core: the name for `:person`"
changed_requirements: [FA-R3, TA-R40, TA-R41, TA-R49, TA-R61, UA-R25]
id_range: phase 6 uses TA-R170 to TA-R187 (TA-R188 to TA-R199 stay free)
depends_on_specs:
  - team-apps/2-levels.md, 4-agents-use-shared-apps.md (only TA-R173)
  - full-apps/1-the-core.md (FA-R3), 2-publish-and-press.md
locked_decisions_relied_on:
  - VAM checks the person at every step. An agent never gets more than its person.
  - Typed values are kept for shared apps only, for 90 days, and only the owner sees them.
  - Receipts never hold typed values.
---

# TA6: Approvers and activity

Notes: code read on `feat/team-apps` `62c41fdb`, phases 2 and 4 from their specs. Nothing was run. An **approver** is a named person with "use" or "change" whom the owner picked.
An **approvers-only button** is an action marked `:approvers`.

## Intent

The owner picks who may press "Approve payment". A button can save who pressed it. And the owner can see who did what in the app, and what they typed.

## Out of scope

- The screens (phase 8). Until then VAM alone refuses.
- An approval by two people, or an order of approvals.
- An export of the activity, and searching in it.
- `:person` in questions: a screen stays the same for everyone.
- Activity in the copies on your own storage (question 6).

## Allowed routes

**`GET /v1/pages/{id}/activity?before=<next>`**, owner only, 50 at a time, newest first.

```json
{"items": [
  {"kind": "press", "at": "...", "user": {"userId": "...", "displayName": "Asha"}, "agent": {"name": "Sales helper"},
   "action": "add_customer", "result": "done", "values": {"name": "Acme"}},
  {"kind": "level", "at": "...", "user": {"...": "..."}, "about": {"...": "..."}, "from": "look", "to": "use"}
], "next": "..."}
```

| Answer | When |
|---|---|
| 200 | `next` is left out at the end. An app that was never shared has the list too, without values |
| 400 `input_invalid`, `field` `before` | It isn't a `next` that VAM gave for this app |
| 403 `owner_only` | A person with a level |
| 404 `page_not_found` | Without access, an admin too |
| 404 `not_an_app` | The page is no small app |

**`people` in the body of `PUT .../audience`** may have `approver`, `true` or `false`, and without it `false`. The answers of `PUT` and `GET` always have it for an app.

## Requirements

### The mark

**TA-R170** WHEN the reader reads `actions.sql` THE SYSTEM SHALL take `:approvers` as a third mark beside `:free` and `:ask`, still exactly one of the three, with the faults of today for two marks, none or an unknown one.
Proves: only-approvers-press-an-approvers-only-button; Unproven (unit test: vam-spec `app_files` each mark, two marks)
Status: met

**TA-R171** WHEN a person presses an approvers-only button THE SYSTEM SHALL press it for the owner and for approvers, and answer anyone else who may press 403 `approvers_only` before the key, a stored answer and the values are looked at, and check it again at its turn by the version that runs then. "Look" gets `level_too_low`, as for every button.
Proves: only-approvers-press-an-approvers-only-button; Unproven (unit test: vam-orchestrator an approver who is no longer one: while the press waits, and with an old key; a new version that adds the mark while a press waits)
Contract: `POST /v1/pages/{id}/calls`, 403 `approvers_only`
Status: met

**TA-R172** WHEN such a press is refused THE SYSTEM SHALL count nothing against the 30 a minute and keep it as refused without its key and its values. Of all presses that VAM refuses before they reach the machine, for any reason, it keeps at most 30 a minute for each person and app, and refuses the rest without a row. A refusal at the turn, after the press was let in, still counts in the press rate.
Proves: the-owner-sees-who-did-what; Unproven (unit test: vam-orchestrator 31 refused presses, and the same key later)
Status: met

**TA-R173** WHEN an agent presses an approvers-only button of any app, shared or private, also for its owner, THE SYSTEM SHALL refuse with `approvers_only`, "a person must press this button in the app; nothing was pressed", before any card, and show the mark when the agent reads the app.
Proves: an-agent-never-presses-an-approvers-only-button
Status: met

**TA-R174** WHEN `try_app` tests an approvers-only button THE SYSTEM SHALL run it like any other: it is a test on a copy.
Proves: an-agent-never-presses-an-approvers-only-button (the test before the publish)
Status: met

**TA-R175** WHEN VAM draws a button whose action is approvers only THE SYSTEM SHALL mark it in the page that it sends out, the same for everybody, so that an app window can grey it, and take that mark from no page source.
Proves: Unproven (unit test: vam-page a source that writes the mark itself; vam-orchestrator the drawn page of an open, a press and a read)
Contract: `GET /v1/pages/{id}`, `/open`, `/calls`: the `html`
Status: met

### Picking approvers

**TA-R176** WHEN the owner saves the audience THE SYSTEM SHALL store `approver` for each named person in the same commit, and refuse with 400 `audience_invalid` an approver with "look", or a value that is neither `true` nor `false`. Nobody is an approver through the whole company.
Proves: only-approvers-press-an-approvers-only-button; Unproven (unit test: vam-orchestrator each refusal, a level that goes down to "look")
Contract: `PUT`, `GET /v1/pages/{id}/audience`
Status: met

**TA-R177** WHEN a colleague reads the app THE SYSTEM SHALL say with `approver` if they are one, and the owner always reads `true`.
Proves: only-approvers-press-an-approvers-only-button
Contract: `GET /v1/pages/{id}`, `page.approver`
Status: met

**TA-R178** WHEN an app is copied and restored THE SYSTEM SHALL bring back who is an approver, and read a list without that field as nobody.
Proves: Unproven (unit test: vam-storage a list with and without the field; vam-orchestrator a change of approver sends a new list)
Status: met

### Who pressed: `:person`

**TA-R179** WHEN an action's SQL uses `:person` THE SYSTEM SHALL fill in the person who pressed as `Asha Rao (asha)`, the name others see and the login name, or only `asha` without one, taken from VAM's own records at its turn (question 1). For an agent's press it is the agent's person. It works in every small app.
Proves: a-button-saves-who-pressed-it; Unproven (unit test: vam-app it is a text value; vam-orchestrator a person who took somebody else's display name, an agent's press)
Status: met

**TA-R180** WHEN an app declares a value named `person`, uses `:person` in a question, a table file or a change, or a press sends a value `person` THE SYSTEM SHALL refuse: the first two as faults with file and line, the last with 400 `input_invalid`. `:person` in an action isn't a value that must be declared.
Proves: a-button-saves-who-pressed-it (a press that sends it); Unproven (unit test: vam-spec each fault)
Status: met

**TA-R181** WHEN `try_app` tests such a button THE SYSTEM SHALL fill in the person of the run.
Proves: a-button-saves-who-pressed-it (the test before the publish)
Status: met

### Typed values

**TA-R182** WHEN a press of an app that is shared with anyone at that moment passed the checks at its turn THE SYSTEM SHALL keep its values before the machine gets them, for a person and an agent alike. An app that only its owner has, private or no longer shared, keeps none. If they can't be kept, the press doesn't run: 503.
Proves: the-owner-sees-who-did-what; what-people-typed-goes-with-the-data; Unproven (unit test: vam-orchestrator an app in a workspace, an app that is no longer shared, a press refused at the values or at its turn, VAM stopped right after)
Status: met

**TA-R183** WHEN values are kept THE SYSTEM SHALL first replace, in every text, each stored secret that is searched for and each text that looks like a key with "[secret]". On a press by the app's owner or their agent, the owner's own secrets are searched for in all the forms the redactor knows and by their parts, at any length, and no other stored secret is. On anyone else's press, the presser's own secrets (for an agent's press those of its person), company secrets, and other keys that are no person's own such as marketplace access keys, are matched only as whole forms, and only if they have 16 characters or more, whitespace not counted. Another person's own secrets are not searched for. It then cuts a text after 2,000 characters with "…". If it can't read the secrets it keeps the press and "not kept" in place of the values.
Proves: a-secret-that-was-typed-is-not-kept; Unproven (unit test: vam-orchestrator a secret across the cut, split by spaces, encoded, in a nested value; a vault that can't be opened)
Status: met

**TA-R184** WHEN values are 90 days old, the owner deletes the app's data, the app is deleted, or the app is passed on (only those of the old owner's own presses) THE SYSTEM SHALL delete them, at the latest with the next hourly clean-up for the age and in the same step for the others. They are in no receipt, log, event of a run, support report or copy.
Proves: what-people-typed-goes-with-the-data; Unproven (unit test: vam-orchestrator 89 and 91 days, a delete that was cut off; each place that must not have them)
Status: met

**TA-R185** WHEN the owner or a person with "use" or "change" reads an app that is shared with anyone THE SYSTEM SHALL say `typedValuesNote` true until their own first press that kept values, and then no more, in `app_told`. "Look" never gets it, because it can't press. A press by an agent doesn't count (question 4).
Proves: the-owner-sees-who-did-what (before and after the first press); Unproven (unit test: vam-orchestrator each level, an app that isn't shared, a refused press)
Contract: `GET /v1/pages/{id}`, `page.typedValuesNote`
Status: met

### The activity list

**TA-R186** WHEN one of these happens to an app THE SYSTEM SHALL have it in the list, those marked "new" written to `app_events` in the same commit as the change itself, except `data_went_back`, which is written right after the change, once more on an error and then only logged (the change stands):

| `kind` | What it holds | From |
|---|---|---|
| `press` | Button, `result` (`done`, `refused`, `failed`, `unknown`, `running`), `errorCode`, values or `valuesGone` | The rows of presses and the kept values |
| `published`, `went_back` | Version, and the version it was made from | The versions, for `published_by` that VAM knows |
| `shared` | The audience before and after | new |
| `level` | For each named person: level and approver, before and after | new |
| `owner` | The old and the new owner, and whether an admin did it (phase 7) | new |
| `data_went_back`, `data_deleted` | Nothing about the content. A delete by an admin says so (question 5) | new |

An open isn't in it: the owner has the list of readers. Saving the same audience again writes nothing.
Proves: the-owner-sees-who-did-what; Unproven (unit test: vam-orchestrator each row, a change that fails writes none)
Status: met (unit tests; `the-owner-sees-who-did-what` is still pending: it presses faster than the limit of calls allows)

**TA-R187** WHEN the owner asks for the activity THE SYSTEM SHALL answer as "Allowed routes" says: every item once, also when new ones come between two pages and when many have the same time, with the person by id and name as today, the name of an agent, and no run, chat or workspace of a colleague. It wakes no machine.
Proves: the-owner-sees-who-did-what; Unproven (unit test: vam-orchestrator 120 items of one second over three pages, a person whose account is closed, a `before` of another app)
Contract: `GET /v1/pages/{id}/activity`, 200, 400, 403, 404
Status: met (unit tests; `the-owner-sees-who-did-what` is still pending: it presses faster than the limit of calls allows)

## Notes for the builder

- The reader: `Mark` in `vam-spec/src/app_files/mod.rs:108`. The published manifest keeps of it only `askFirst` (`small_app.rs:374`), so without a field of its own an approvers-only button would be published as a free one. Add the field to the manifest, its schema and its check. Others that match on the mark: `small_app.rs:455,526`. `rg ':ask'` in the guides too.
- Today the row of a press is written before any check (`app_call.rs:230-248`, the gate at `:312`). TA2 moves `may_press` before it (TA-R46, TA-R49). The mark belongs to the published version, so read that version's actions there and again at its turn.
- `PressedBy` (`vam-spec/src/app_press.rs`) gives the name of the agent for an agent's press. `:person` is another value beside it.
- Display names aren't unique and everybody sets their own; login names are unique. That is why TA-R179 has both.
- `gather_secret_values` in `host_tools.rs` collects for one tool. This phase needs all of them, also those of Apps. Don't open the vault for each press: prepare the search once, again when a secret changes, and hold it as other secrets are held in memory.
- Rows of presses stay, and their answers go after 24 h (`sweep_app_call_retention`). Add the 90 days there.
- `copies/tests/secrecy.rs` checks what isn't in the copies. Add `app_values`, `app_events` and `app_told`.

## Tested

Nothing. Only read in code: the marks, the rows of presses, the hiding of secrets, how names are set.

## Scenarios

All new, `needs: process`, with `agent-that-builds-apps`.

| Scenario | What it shows |
|---|---|
| `only-approvers-press-an-approvers-only-button` | Two colleagues with "use", one an approver. The approver presses, the other gets 403 `approvers_only` and presses a free button. The owner takes the pick away: 403, also with the old key. An approver with "look" is refused at the share |
| `an-agent-never-presses-an-approvers-only-button` | The owner's agent tests the button, publishes it, and is refused when it presses. No card |
| `a-button-saves-who-pressed-it` | The row holds "Asha Rao (asha)". Asha takes Omar's display name and presses: still "(asha)". A press that sends `person`: 400 |
| `the-owner-sees-who-did-what` | Share, level, press, refused press, a second version, going back in the data: all in the list with names and values, over two pages. The colleague gets 403, a stranger 404. The note is there before the first press and gone after it |
| `a-secret-that-was-typed-is-not-kept` | A stored key and a text that looks like a key are typed. The list has "[secret]", the app has what was typed |
| `what-people-typed-goes-with-the-data` | The owner deletes the data: the presses are listed, the values are gone. A private app never had any |

## Safety

- Without phase 8 a person sees a button that refuses. It's never the other way round: VAM checks, not the window.
- "Change" can take the mark away by publishing. The list shows who published.
- An ordinary password typed into a normal field isn't recognised. The note and the Share window say that values are kept.
- The owner sees what colleagues type. People are told before their first press.
- It needs a review of its own for TA-R171, TA-R173, TA-R183 and TA-R187.

## Delivery

Two pull requests: (1) the mark, approvers and `:person`; (2) values, events and the list. Both need phase 2. Only TA-R173 needs phase 4: whichever comes second adds it for shared apps. (1) and (2) can be built side by side, and both beside phases 4, 5 and 7. `went_back` shows once phase 5 is there.
Update `openapi.yaml` and its types, `apps.md` (at most 300 bytes: the mark and `:person`), `tools.md`.

## Hand-offs

- **Phase 7:** writes the kind `owner` into `app_events`.
- **Phase 8:** greys marked buttons if `approver` is false, shows the note while `typedValuesNote` is true, and has the list.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R3 | B | coordinator for Roshan | | A third mark, in the design, and the name `person` is kept free (TA-R170, TA-R180), question 7 |
| 2026-12-30 | TA-R40, TA-R41 | B | coordinator for Roshan | | `approver` is taken in place of 400 (TA-R176). In the design |
| 2026-12-30 | TA-R49 | B | coordinator for Roshan | | Kept refusals have a limit (TA-R172) |
| 2026-12-30 | TA-R61 | B | coordinator for Roshan | | The copies hold the approvers (TA-R178) |
| 2026-12-30 | UA-R25 | B | coordinator for Roshan | | An approvers-only button is refused to every agent, in private apps too (TA-R173). In the design |
| 2026-12-30 | TA-R48 | B | coordinator for Roshan | | Met by TA-R179: the name of the person who pressed goes to the app |
| 2026-12-30 | TA-R186 | B | coordinator for Roshan | | `data_went_back` is written right after the change, not in its commit: the data history is a file of its own. Retried once, then logged |
| 2026-12-30 | TA-R186, TA-R187 | B | coordinator for Roshan | | JSON the spec didn't give: `shared` has `from` and `to` as `{audience, orgLevel}`; `level` has `from` and `to` (`null` for none), `approverFrom`, `approverTo`; `published` has `version` and `madeFrom` if known; `data_deleted` by an admin has `asAdmin` |
| 2026-12-31 | TA-R183 | B | coordinator for Roshan | | Narrows which secrets typed values are checked against: the presser's own, whole and by parts; company and marketplace keys whole only, from 16 characters, and not for the app's owner. Accepted loss: a colleague's own secret typed by someone else is shown to the app's owner |
| 2026-12-31 | TA-R183 | B | coordinator for Roshan | | On a press that isn't the owner's, the presser's own secrets are matched as company ones are: whole forms only, 16 characters or more. Parts and any length stay on the owner's own presses |
| 2026-12-31 | TA-R186 | B | coordinator for Roshan | | JSON the spec didn't give: `owner` has `from` and `to` as people, in the shape of `about`, and `asAdmin` |
| 2026-12-31 | TA-R183 | B | coordinator for Roshan, 2026-12-31 | | The 16 characters are counted without whitespace |
| 2026-12-31 | TA-R184 | B | coordinator for Roshan, 2026-12-31 | | Passing an app on deletes the values of the old owner's own presses (TA-R202) |

## Questions to the owner

All answered as recommended, by the coordinator for Roshan, 2026-12-30.

1. **Does `:person` hold the login name too, as "Asha Rao (asha)"?** The design says "the name, so nobody can fake it". But everyone can change their own display name to any other. **Recommended: yes.** Login names are unique and fixed.
2. **Are only 30 refused presses a minute kept for each person?** Each refusal is kept today, so someone could fill the list. **Recommended: yes.**
3. **May a kept text be cut after 2,000 characters?** A press can send 64 KB. **Recommended: yes.**
4. **How does VAM know that somebody saw the note about typed values?** The design has the table but no way to fill it. **Recommended:** one more field on the page answer, true until the person's first own press. No new route, and nobody presses without having had the note.
5. **Does the list also show that data was deleted?** The design names share, level, owner and going back. **Recommended: yes**, else the list has a hole at the most important point.
6. **Do the activity and the typed values stay out of the copies on your own storage?** **Recommended: yes.** After a restore the list starts empty. Copies would keep values beyond the 90 days.
7. **May no app call a value of its own `person` any more?** A form field named "person" then needs another name, such as `contact`. **Recommended: yes.** Else nobody can tell the name that VAM filled in from one that was typed. The new app format isn't released, so no published app breaks.
