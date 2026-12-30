---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 3, the part in VAM (size S)
title: Pins of shared apps
status: approved
approved_by: "the coordinator for Roshan (his messages of 2026-12-30 18:59Z and 19:08Z give it the approving of specs): yes to all questions"
approved_at: 2026-12-30T19:18Z
design: "design/team-apps.md (approved by Roshan 2026-12-30), section 4, Squrell App, \"pins that work for shared apps\""
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]                # the other part: Squrell-App spec/features/team-apps/3-in-squrell-app.md
new_routes: []
changed_routes:
  - "POST /v1/pins, GET /v1/pins, PATCH /v1/pins/{id}"   # also a page the caller has a level on; `level`
changed_requirements: [DB-R2, DB-R4, DB-R17, TA-R51]
id_range: phase 3 uses TA-R70 to TA-R74 here and TA-R75 to TA-R91 in Squrell App (TA-R92 to TA-R99 stay free)
depends_on_specs:
  - team-apps/2-levels.md (TA-R43, TA-R50, tables A and B)
  - artifacts-dashboard/2-dashboard.md
locked_decisions_relied_on:
  - VAM checks the person's level at every step.
  - No new route in this phase.
---

# TA3 in VAM: Pins of shared apps

Notes: code read on `feat/team-apps` `62c41fdb`, phase 2 from its spec. Nothing was run. Words are as in TA2.

## Intent

A colleague puts a shared app in their own sidebar and on their own dashboard, like an app of their own.

## Out of scope

- Pinning shared pages that aren't apps. The tool `pin_app` stays for apps of the run's own workspace.
- Refreshing a pin by an agent: a shared app needs none (TA-R23).

## Requirements

**TA-R70** WHEN a person pins an app on which they have a level now, with `POST /v1/pins` THE SYSTEM SHALL add the pin as for an app of their own, and answer 404 as for a missing page when they have none.
Proves: a-colleague-pins-a-shared-app
Contract: `POST /v1/pins`, 201, 404, 409
Status: pending

**TA-R71** WHEN a pin of an app that the caller doesn't own is answered THE SYSTEM SHALL show `page` with what table B of TA2 lets a colleague see, with `level` and without `spaceId`, `path` and `originThreadId`, and count no read (SL-R13).
Proves: a-colleague-pins-a-shared-app
Contract: `GET`, `POST`, `PATCH /v1/pins`; schema `Pin`
Status: pending

**TA-R72** WHEN the person has no level any more THE SYSTEM SHALL answer the pin without `page`, as for a page that is gone, keep the pin and its place, and show `page` again if they get a level again. The `ETag` changes with a new level, a new title and a lost access.
Proves: a-pin-of-a-shared-app-ends-with-the-access
Contract: `GET /v1/pins`, 200, 304
Status: pending

**TA-R73** WHEN a pin of a shared app is moved, resized, ordered or removed THE SYSTEM SHALL do it for that person alone, also without a level. When the app is deleted all its pins go (DB-R15).
Proves: a-pin-of-a-shared-app-ends-with-the-access; Unproven (unit test: vam-orchestrator two people pin one app, each change touches one of them; deleting the app)
Status: pending

**TA-R74** WHEN a colleague asks for a refresh of such a pin THE SYSTEM SHALL answer 422 `not_refreshable`, as for the owner (TA-R23), or 404 without a level, and start no run.
Proves: Unproven (unit test: vam-orchestrator both answers, no run and no change of the hourly count)
Contract: `POST /v1/pins/{pin_id}/refresh`, 404, 422
Status: pending

## Notes for the builder

- `place_page_in` (`pins.rs:466`) and `pin_json` (`api/pins.rs:130`) read the page through the owner. `place_page_in` also serves the agents' `pin_app`: that way in must stay with the owner's apps.
- Ask TA2's one check for the level. It needs the caller (person, App key or not), and `pin_json` has only the user id: an App key has no pins of a person today, keep it so.
- The refresh (`api/pin_refresh.rs:83`, `:172`) reads the page through its owner too, and tries a stored call first. For a colleague's pin the level and "is it moved" come before both, else it answers 404 in place of 422.
- One read of all levels for the list, not one per pin.

## Scenarios

Both new, `needs: process`, with `agent-that-builds-apps`.

| Scenario | What it shows |
|---|---|
| `a-colleague-pins-a-shared-app` | Without a level: 404. With "look": 201, the pin has title, owner and level, no `spaceId` and no `path`. The owner's pins are as before |
| `a-pin-of-a-shared-app-ends-with-the-access` | Pinned in sidebar and dashboard. The owner stops sharing: the pin has no `page`. Shared again: it is back at its place. Unpin works |

## Safety

The pins list is read every 30 seconds, so it must not become a way around the check: no level, no title.

## Delivery

One small pull request. It can be built as soon as TA2's first pull request (levels, the check, table B) is in the lane, beside phase 4. Update `openapi.yaml` and its types.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | DB-R2, DB-R4 | B | coordinator for Roshan | | A person with a level on an app may pin it (TA-R70). In the design |
| 2026-12-30 | DB-R17 | B | coordinator for Roshan | | A colleague's pin is not refreshed by an agent (TA-R74). Follows from TA-R23 |
| 2026-12-30 | TA-R51 | B | coordinator for Roshan | | Table A of TA2, row `POST /v1/pins`: "404 until phase 3" ends |

## Questions to the owner

All answered as recommended, by the coordinator for Roshan, 2026-12-30.

1. **Does a pin stay, empty, when access ends?** The design doesn't say. **Recommended: yes.** It reads as "no longer available" with Unpin, as for a deleted page, and comes back if you share again. The other way is to delete it, and then a mistake in the Share window costs people their dashboards.
