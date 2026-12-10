---
feature: App switches
code: AS
lane: app-switches (branch feat/app-switches)
phase: AS1
status: verified
approved_by: coordinator for Roshan (owner), 2026-12-10, harness delegation
design: design/app-switches.md (§3 switches and presets, §4 Data, §5 GET/PUT and CLI, §6 Safety, §7 Failure paths, §9 AS1, §11 answers 6 and 7)
new_routes:
  - GET /v1/apps/{id}/surface
  - PUT /v1/apps/{id}/surface
locked_decisions_relied_on:
  - Switches only remove power; presets only fill in switches (scope lane 5, Roshan 2026-12-09)
  - GET/PUT /v1/apps/{id}/surface (A1); answer preset, markdown only, memory off is the default for a shared App with nothing set (A3); owner changes a staging App, only an org admin a prod App (A5); App keys may only narrow, never set the ceiling (A6)
  - App limit roles and history pattern (vam-apps-spaces.md Phase 5) reused as is
  - Personal Apps, and so the Squrell App, are unchanged
---

# AS1: Switches record and routes

## Intent

A shared App gets one stored, versioned record of switches. Its owner (or an org admin for a
`prod` App) sets it with a preset and single switches; the owner, an admin or the App's own key
reads it. A shared App with nothing set reads as the answer preset. This phase stores and serves
the record only: runs do not act on it until AS2.

## Out of scope

- Any effect on runs: `inputs.surface`, the forbid overlay, the memory offer, the per-run note,
  the receipt, refusing raw `inputs.harness` (all AS2).
- SDK changes (AS3). Any Squrell App change.
- A history route (design answer 6: history is stored, not served).
- Later-list switches (`web`, `schedules`, `fix_cards`, `background`) and show values
  `streaming`, `files`, `progress`; `memory: read_write`; `show: pages` on shared Apps.

## Allowed routes

`GET /v1/apps/{id}/surface` and `PUT /v1/apps/{id}/surface`, shapes in `docs/api/openapi.yaml`.
The App key allowlist (`api/auth.rs`) gains `GET /v1/apps/{own}/surface` only. No other route,
and no guest, broker or run-input change.

## The record

Switches and values, in this canonical order:

| Switch | Values |
|---|---|
| `ask_user` | `true` / `false` |
| `ask_person` | `true` / `false` |
| `approvals` | `"owner"` / `"deny"` |
| `delegate` | `true` / `false` |
| `make` | `true` / `false` |
| `memory` | `"off"` / `"read"` |
| `tools` | `"all"` / `"read_only"` / array of 1 to 64 tool names |
| `show` | array, subset of `"markdown"`, `"cards"`, `"asks"`, `"pages"` |

Presets (design §3):

| Preset | ask_user | ask_person | approvals | delegate | make | memory | tools | show |
|---|---|---|---|---|---|---|---|---|
| `answer` | false | false | deny | false | false | off | read_only | markdown |
| `assistant` | true | false | owner | false | true | read | all | markdown, cards, asks |
| `agent` | true | true | owner | true | true | read | all | markdown, cards, asks |

## Requirements

### Storage

**AS-R1.** WHEN vamd starts, THE SYSTEM SHALL create the table `app_surfaces` (`app_id`, `seq`, `surface_json`, `digest`, `set_by`, `set_at`, key (`app_id`, `seq`)) if missing, without changing any other table.
Unproven: schema; unit test `app_surfaces_table_is_created_once` (new) in `apps.rs`.
Status: met

**AS-R2.** WHEN a PUT succeeds, THE SYSTEM SHALL append a new row with the next `seq`, the full resolved record as canonical JSON (keys in the order above, `preset` label first, `show` in the order above, tool names as given with duplicates removed), its `sha256:<hex>` digest, the caller's user id and the time, and never update or delete an earlier row.
Unproven: unit test `each_put_appends_a_row_and_keeps_history` (new); roles and stage also in `surface_roles_follow_stage_and_kind`.
Status: met

### Reading `GET /v1/apps/{id}/surface`

**AS-R3.** WHEN the owner, an org admin, or an App key of this App reads a shared App that has a stored record, THE SYSTEM SHALL answer 200 with `{appId, surface: {preset, ask_user, ask_person, approvals, delegate, make, memory, tools, show}, digest, seq, setBy, setAt, isDefault: false}` from the latest row.
Scenario: `an-owner-sets-app-switches-and-the-app-key-reads-them` (new)
Contract: openapi `GET /v1/apps/{id}/surface` (`AppSurface`)
Status: met

**AS-R4.** WHEN a shared App has no stored record, THE SYSTEM SHALL answer 200 with the answer preset, its digest, `seq: 0`, no `setBy` or `setAt`, and `isDefault: true`.
Scenario: `a-shared-app-with-nothing-set-reads-as-answer-only` (new)
Contract: openapi `AppSurface.isDefault`
Status: met

**AS-R5.** WHEN the App is personal, THE SYSTEM SHALL answer 400 `a personal App has no switches`; WHEN the App is unknown, or belongs to another owner (and the caller is not an org admin), THE SYSTEM SHALL answer 404 as other App routes do; WHEN an App key names another App, THE SYSTEM SHALL answer 403, the App key allowlist refusal every App route gives.
Scenario: `app-switches-are-refused-for-personal-apps-and-other-owners` (new)
Contract: openapi `GET /v1/apps/{id}/surface` (400, 404)
Status: met

### Writing `PUT /v1/apps/{id}/surface`

**AS-R6.** WHEN a PUT names `preset`, THE SYSTEM SHALL start from that preset; WHEN it names none, THE SYSTEM SHALL start from the current record (the answer preset when none is stored); THE SYSTEM SHALL then apply each switch given in the body, store the result (AS-R2) with `preset` set to the named or current preset label, and answer 200 with the record as GET returns it.
Scenario: `an-owner-sets-app-switches-and-the-app-key-reads-them` (new)
Contract: openapi `PUT /v1/apps/{id}/surface` (`PutAppSurfaceRequest`, `AppSurface`)
Status: met

**AS-R7.** WHEN the body has an unknown key, a preset other than `answer`, `assistant` or `agent`, or a value outside the table above (wrong type, unknown show value, empty or over-64 tool list, a tool name empty, over 128 characters or with characters outside `[A-Za-z0-9._:/-]`), THE SYSTEM SHALL answer 400 naming the switch and save nothing.
Scenario: `bad-app-switches-are-refused-and-nothing-is-saved` (new)
Contract: openapi `PUT /v1/apps/{id}/surface` (400)
Status: met

**AS-R8.** WHEN the body names a later-list switch (`web`, `schedules`, `fix_cards`, `background`) or a show value `streaming`, `files` or `progress`, or `memory: "read_write"`, THE SYSTEM SHALL answer 400 `switch '<name>' is not built on this version` (`memory 'read_write' is not available for shared Apps yet` for memory) and save nothing.
Scenario: `bad-app-switches-are-refused-and-nothing-is-saved` (new)
Status: met

**AS-R9.** WHEN the resolved `show` contains `pages`, THE SYSTEM SHALL answer 400 `a shared App can't show pages yet` and save nothing.
Scenario: `bad-app-switches-are-refused-and-nothing-is-saved` (new)
Status: met

**AS-R10.** WHEN the App is `staging`, THE SYSTEM SHALL accept a PUT from its owner or an org admin; WHEN it is `prod`, THE SYSTEM SHALL accept it only from an org admin and answer 403 to the owner; WHEN the caller is an App key, THE SYSTEM SHALL answer 403 (the allowlist refuses the method), and in every refused case save nothing.
Scenario: `only-an-admin-changes-a-prod-apps-switches-and-an-app-key-never-can` (new)
Contract: openapi `PUT /v1/apps/{id}/surface` (403)
Status: met

**AS-R11.** WHEN a PUT targets a personal, unknown or foreign App, THE SYSTEM SHALL answer as AS-R5 (400 or 404); WHEN the App is deactivated, 409 as the App limit does; in both cases it SHALL save nothing.
Scenario: `app-switches-are-refused-for-personal-apps-and-other-owners` (new)
Status: met

**AS-R12.** WHEN the resolved `tools` list names tools that the App's pinned agent version does not declare, THE SYSTEM SHALL still store the record and add `unknownTools` (those names, sorted) to the 200 answer; GET SHALL not carry `unknownTools`.
Scenario: `an-owner-sets-app-switches-and-the-app-key-reads-them` (new)
Contract: openapi `PutAppSurfaceResponse.unknownTools`
Status: met

**AS-R13.** WHEN a PUT succeeds, THE SYSTEM SHALL write an audit event `app.surface_set` naming the caller, the App, the new `seq` and digest on the audit ledger.
Unproven: review; the PUT handler calls `record_audit_event` (the ledger is not available to unit tests in memory).
Status: met

### Failure path

**AS-R14.** WHEN the latest stored row does not parse as a valid record, THE SYSTEM SHALL answer GET with 500 naming the App, and SHALL never serve the default or a wider record in its place; a PUT with a preset SHALL still be accepted and replace it.
Unproven: unit test `an_unreadable_row_is_an_error_not_a_default` (new).
Status: met

### CLI

**AS-R15.** WHEN an operator runs `vam apps surface show <app>`, THE SYSTEM SHALL print each switch on one line with the preset label, seq and whether it is the default; `vam apps surface set <app>` with `--preset`, `--ask-user`, `--ask-person`, `--delegate`, `--make` (`on|off`), `--approvals owner|deny`, `--memory off|read`, `--tools all|read_only|<a,b,...>` and `--show <a,b,...>` SHALL send only the flags given (plus the preset) and print the result, any `unknownTools`, or the route's error.
Scenario: `an-owner-sets-app-switches-from-the-cli` (new)
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model:

| Scenario | Proves |
|---|---|
| `an-owner-sets-app-switches-and-the-app-key-reads-them` | AS-R3, R6, R12 |
| `a-shared-app-with-nothing-set-reads-as-answer-only` | AS-R4 |
| `app-switches-are-refused-for-personal-apps-and-other-owners` | AS-R5, R11 |
| `bad-app-switches-are-refused-and-nothing-is-saved` | AS-R7, R8, R9 |
| `only-an-admin-changes-a-prod-apps-switches-and-an-app-key-never-can` | AS-R10 |
| `an-owner-sets-app-switches-from-the-cli` | AS-R15 |

AS-R1, R2, R13 and R14 are proven by the unit tests named on them.
