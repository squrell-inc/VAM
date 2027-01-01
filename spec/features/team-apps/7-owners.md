---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 7 (size S)
title: Pass a shared app on to a new owner
status: approved
approved_by: "the coordinator for Roshan (his messages of 2026-12-30 18:59Z and 19:08Z give it the approving of specs): yes to all questions"
approved_at: 2026-12-30T19:26Z
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 2, 4, 5 and 6, and questions 9.5 and 9.6"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes:
  - "PUT /v1/pages/{id}/owner"               # design, section 4
changed_routes:
  - "POST /v1/users/{id}/deactivate"         # `sharedApps` in the answer (design, question 9.5)
new_tools: []
changed_internal_messages: []
changed_requirements: [TA-R51, TA-R53, TA-R59]
id_range: phase 7 uses TA-R200 to TA-R210 (TA-R211 to TA-R219 stay free)
depends_on_specs:
  - team-apps/1-own-place.md, 2-levels.md
locked_decisions_relied_on:
  - An admin never sees an app's data by being an admin.
  - A shared app lives in its own place and never moves back into a workspace.
  - Every person who gets in is checked fresh at every step.
---

# TA7: Owners

Notes: code read on `feat/team-apps` `62c41fdb`, phase 2 from its spec. Nothing was run.

## Intent

The owner gives a shared app to somebody else. When an account is closed, the admin learns which shared apps it had and passes them on, so sharing and deleting work again.

## Out of scope

- Private apps, and pages that aren't apps. They close with their owner, as today.
- Two owners at once. Asking the new owner first: they are told, and can pass it on again.
- Files in the old owner's workspace. They stay there.
- The screens (phase 8).

## Allowed routes

**`PUT /v1/pages/{id}/owner`**, body `{"userId": "..."}`, `Idempotency-Key` as for the other writes. The owner, or a person with `users:admin` for an app whose owner's account is closed (question 1). No App key.

| Answer | When |
|---|---|
| 200 `{"pageId", "title", "owner": {"userId", "displayName"}}` | Passed on. Nothing else about the app, because an admin may be asking |
| 400 `input_invalid` | Another body, or the person is the owner already |
| 400 `person_not_active` | The person doesn't exist, is closed, or is one of VAM's own accounts |
| 403 `owner_only` | A person with a level who isn't the owner |
| 404 `page_not_found` | Without access, also an admin while the owner's account is open |
| 404 `not_an_app`, 409 `not_shared` | No small app, or it is still in a workspace. For an admin also: nobody but the closed owner has it (question 4) |
| 429 `app_busy`, 503 `app_data_unavailable` | It is in use for longer than 15 s, or its last changes can't be saved now. Nothing changed |

**`POST /v1/users/{id}/deactivate`** also answers `sharedApps`: `[{"pageId", "title", "people": 5, "wholeCompany": false}]`, empty if there are none.

## Requirements

**TA-R200** WHEN the owner or, for an owner whose account is closed, an admin passes an app on THE SYSTEM SHALL make the active person named its owner, and refuse everything else as the table above says, checked in that order and again at its turn.
Proves: an-owner-passes-an-app-on; an-admin-passes-on-the-apps-of-a-closed-account; Unproven (unit test: vam-orchestrator each refusal; a person closed while it waits)
Contract: `PUT /v1/pages/{id}/owner`
Status: met

**TA-R201** WHEN the app is passed on THE SYSTEM SHALL take its turn in the app's line, save its data and put its machine away, and then change the owner of the page, its own place, its data and its sharing in one commit. Cut off before the commit nothing changed, and after it everything did. The next open starts the machine for the new owner.
Proves: an-owner-passes-an-app-on; Unproven (unit test: vam-orchestrator VAM stopped before and after the commit; each table that names an owner; a machine that can't save)
Status: met

**TA-R202** WHEN the owner changes THE SYSTEM SHALL keep the page id, the address, versions, data, history, activity, pins, approvers and everyone's level, take away the new owner's own row in the list of people, and give an old owner whose account is open the level "change", not as an approver, which the new owner can take away. The values typed in the old owner's own presses, and the hashes of what they sent, are deleted in the same commit (TA-R184); other people's stay. An app that only its owner had is then shared with the old owner. This may make 51 named people; the next save asks for 50 (question 5).
Proves: an-owner-passes-an-app-on; Unproven (unit test: vam-orchestrator each audience, 50 named people, a closed old owner)
Status: met

**TA-R203** WHEN the new owner reads the app and its versions THE SYSTEM SHALL answer as for every owner, with `path` (TA-R14), but leave out what belongs to an earlier owner's chats: `originThreadId` and the `runId` of versions that somebody else's run published.
Proves: an-owner-passes-an-app-on; Unproven (unit test: vam-orchestrator the page, the list of pages, the versions)
Contract: `GET /v1/pages/{id}`, `GET /v1/pages`, `GET /v1/pages/{id}/versions`
Status: met

**TA-R204** WHEN the old owner goes on THE SYSTEM SHALL treat them as any colleague with that level from the next request: refused for sharing, deleting, the data's history and the activity, and the link of their old folder stays, so with "change" their agent can publish from it (phase 5).
Proves: an-owner-passes-an-app-on
Status: met

**TA-R205** WHEN an app is passed on THE SYSTEM SHALL send the new owner, unless they did it themselves, one notice "<name> passed <app> on to you", which opens the app (question 2), take away their open "shared with you" notice for it, move an open notice that the app's data isn't saved from the old to the new owner, and show everyone the note about typed values again (`app_told` of the app is emptied), because it names who sees them.
Proves: an-owner-passes-an-app-on; Unproven (unit test: vam-orchestrator a not-saved notice; an admin who passes it to themselves gets none)
Contract: the kinds of `GET /v1/notifications`
Status: met

**TA-R206** WHEN an app is passed on THE SYSTEM SHALL write the kind `owner` to its activity, with who did it, the old and the new owner, and whether an admin did it, in the same commit. Whichever of phases 6 and 7 is built first makes the table `app_events`.
Proves: an-admin-passes-on-the-apps-of-a-closed-account (the new owner reads it)
Status: met

**TA-R207** WHEN the same request comes again because its answer was lost THE SYSTEM SHALL answer 200 to the person who passed the app on, as the last `owner` entry of TA-R206 says, as long as the one they named still has it, and send no second notice.
Proves: Unproven (unit test: vam-orchestrator the old owner and an admin repeat it; passed on once more in between)
Status: met

**TA-R208** WHEN an admin closes an account THE SYSTEM SHALL list in the answer all apps that the person owns and that are shared with anyone now, with title and number of people, and nothing of their data. The same request for an account that is closed already gives the list of what is still to pass on (question 3).
Proves: an-admin-passes-on-the-apps-of-a-closed-account
Contract: `POST /v1/users/{id}/deactivate`, `sharedApps`
Status: met

**TA-R209** WHEN an admin has passed an app on to someone else THE SYSTEM SHALL give the admin no access to it: reading, opening and its activity answer 404.
Proves: an-admin-passes-on-the-apps-of-a-closed-account
Status: met

**TA-R210** WHEN an app was passed on THE SYSTEM SHALL send new lists to the copies, so that a restore brings it back with the new owner. A copy from before brings back the owner of then.
Proves: Unproven (unit test: vam-orchestrator the lists of the page, the place and the data after the change; vam-orchestrator a restore from them)
Status: met

## Notes for the builder

- An owner is named in `pages`, `spaces` and `data_sets`. Search for `owner_user_id` in every table with a page or a space before you write the commit, and in what is kept in memory for the place.
- The move of phase 1 (`app_move.rs`) does the same kind of commit after the machine is away. Use its parts.
- The old saves of the old owner's workspace may still hold the app's data (TA-R18). When the new owner deletes the data, those must be cleared too, though the workspace isn't theirs.
- `deactivate_user` (`users.rs:1011`) can be repeated and answers the same user. An account can't be opened again.
- `UPDATE` of the owner and the check `may_press` mustn't cross: a press at its turn reads the owner fresh.
- A template (`template_scope`) stays, under the new owner's name.

## Tested

Nothing. Only read in code: who is named as an owner, and what closing an account does.

## Scenarios

New, `needs: process`, with `agent-that-builds-apps`.

| Scenario | What it shows |
|---|---|
| `an-owner-passes-an-app-on` | The owner names a colleague with "use". The new owner has one notice, shares, sees the data's history and all rows, and no `originThreadId`. The old owner opens and presses, gets 404 for sharing and deleting. The new owner takes them out: 404 |
| `an-admin-passes-on-the-apps-of-a-closed-account` | While the owner is there the admin gets 404. The account is closed: the answer lists the app, and lists it again when repeated. The admin passes it on, still can't open it, and the list is empty. The new owner shares and deletes |

`a-shared-app-works-after-its-owners-account-is-closed` stays green.

## Safety

- An admin can name themselves for an app of a closed account, and then sees its data. That can't be avoided if somebody must take it. The app's activity shows it to every later owner, and colleagues see the new owner's name and the note about typed values again.
- While the owner is there, an admin can't take an app. That is narrower than the table in the design (question 1).
- The new owner sees the whole history of the data and what people typed in the last 90 days.
- The person who passed an app on may repeat the request and gets the app's current title while the named person still owns it, also after losing their admin right (TA-R207).

## Delivery

One pull request. Needs phase 2 only. Can be built beside phases 4, 5 and 6; the table `app_events` comes with whichever of 6 and 7 is first, and emptying `app_told` with whichever is second. Update `openapi.yaml` and its types, `notifications.md` and `AGENTS.md`. Who gets in changes, so it has a review of its own.

## Hand-offs

- **Phase 8:** "Pass on" in the app's menu, the admin's list, the label of the notice.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | TA-R51 | B | coordinator for Roshan | | A new route for the owner and, for a closed account, an admin (TA-R200). In the design |
| 2026-12-30 | TA-R53 | B | coordinator for Roshan | | Sharing and deleting no longer wait for good (TA-R200). In the design |
| 2026-12-30 | TA-R59 | B | coordinator for Roshan | | A second kind of notice about shared apps (TA-R205) |
| 2026-12-31 | TA-R200 | B | coordinator for Roshan | | The check "that person is the owner already" (400) comes after access (403, 404), not with the body: a stranger can't learn that an app exists (TA-R46). Body and `person_not_active` stay first |
| 2026-12-31 | TA-R202 | B | coordinator for Roshan, 2026-12-31 | | The values and hashes of the old owner's own presses are deleted when the app is passed on; other people's stay |

## Questions to the owner

All answered as recommended, by the coordinator for Roshan, 2026-12-30.

1. **May an admin pass an app on only when its owner's account is closed?** The design gives "Pass on" to admins without that limit. But an admin could then name themselves and read the data of any shared app. **Recommended: yes, only then.** While the owner is there, the owner does it.
2. **Does the new owner get a notice?** The design has only `app.shared`. **Recommended: yes**, a new kind `app.passed_on`. Else somebody is responsible for an app and doesn't know.
3. **How does an admin find these apps later, if the list was closed without passing them on?** **Recommended:** repeat the closing. It changes nothing and gives the list again. No new route.
4. **Do apps whose sharing was stopped stay out of the admin's list?** Only the closed owner had them, like a private app. **Recommended: yes.** The admin learns nothing of them and can't take them. Their data can still be deleted by an admin, as today.
5. **May passing on make 51 named people for once?** The design's limit is 50. **Recommended: yes.** The other way is to refuse, or to throw somebody out.
