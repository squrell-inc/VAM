---
feature: agent-apps
code: UA
lane: feat/agent-apps
phase: UA1
title: Button settings
status: verified
approved_by: the coordinator, under Roshan's delegation of 2026-12-24 19:31Z (yes to questions 1 to 3); Roshan can still change it
approved_at: 2026-12-24T19:42Z
design: "https://claude.ai/artifact/QRVjNdymJnxpnSAWfaNnDo and design/agent-apps.md (sections 3, 4, 5 'If a mark is missed', 6, 8)"
tracker: .cursor/workstreams/agent-apps.md
repos:
  - VAM               # the checks, the handler's input, the agent's app guide
  - vam-marketplace   # the same rule in Squrell PA's own guide
new_routes: []
changed_routes:
  - POST /v1/pages/{pageId}/calls                      # accepts rows for a `list` value, and 5.0 as a whole number; no new field
  - POST /v1/pages/{page_id}/actions/{name}/start      # accepts 5.0 as a whole number; no new field
new_fields:
  - "`description`, `askFirst` and value type `list` in an app's `page.json` `actions` (approved in the design, section 3)"
  - "`by` in the JSON the app's handler reads (approved in the design, section 3)"
  - "`warnings` in the answer of the `page_publish` tool, kind app (optional list of strings). Not in the design; approved with this spec, question 1"
id_range: UA1 uses UA-R1 to UA-R17
depends_on_specs:
  - page-apps/1-page-apps.md (AP-R1, AP-R2, AP-R8, AP-R10, AP-R11, AP-R15, AP-R20, AP-R27, AP-R35, AP-R43)
  - page-protocol/3-blocks-compiler.md (BK-R55 to BK-R58)
  - page-actions/3-actions.md (OA-R1 to OA-R5, OA-R7)
  - harness-pages/1-built-in-pages-skill.md (HP-R6, HP-R7)
  - artifacts-dashboard/1-store-viewer.md (PG-R20)
  - chat-order/3-printing.md (CO-R205, CO-R210)
  - app-repairs/1-app-repairs.md (AR-R13 to AR-R15)
locked_decisions_relied_on:
  - New apps must state `askFirst` on every button; a button with no mark, in an app published earlier, asks (coordinator, 2026-12-24, under Roshan's delegation; Roshan can change it).
  - VAM decides from the version pinned at publish, never from the live file or the app's logic.
  - Every button for a connected tool is confirmed on every press (page-actions design question 3).
---

# UA1: Button settings

Notes: line numbers are VAM `fix/app-repairs` `3341220`, in `crates/vam-orchestrator/src/` unless said otherwise.
Manifest check: `app_manifest.rs:244` `validate`, 155 `check_fields` (shared by `actions` `input` and `effects`
`values`). It runs at publish (`page_publish.rs` `check_app`), and again on open (1882), on a press
(`app_call.rs:467`), in a template copy (774) and for the page's effect names (`api/pages.rs:356`). Value check:
`page_calls.rs:812` `check_input`, shared with `outside_action.rs:333`. Handler input: `app_call.rs:785`
`handler_stdin`. Blocks check: `crates/vam-spec/src/blocks/check.rs` 355 (unused action), 2008 `check_action`.
Publish answer: end of `page_publish::run`. Guide: `crates/vam-orchestrator/skills/vam-pages/apps.md`.

"Action" means an entry of `actions` in `page.json`. "Unmarked" means `askFirst` is missing or is not true or
false. "The page asks" means a `Form` or `Button` that uses the action, a row button in a `Table` included, has a
`confirm` or the tone "danger". `effects` entries get none of these settings.

## Intent

An app says, for each button, what it does and whether the agent must ask first. One press can carry many rows,
and the app's logic is told who pressed. Nothing presses for an agent yet; UA2 does.

## Out of scope

- `use_app` and the approval card, and columns `pressed_by` and `run_id` of `page_app_calls` (UA2).
- `try_app` and the new test step in the guide (UA3). Anything in Squrell App (UA4).
- Showing or changing the marks on a screen (later).
- `description`, `askFirst` or `list` on `effects`. Tables with many rows on the page itself. The data layer.

## Allowed routes

None new. The two routes in `changed_routes` accept more values; their shapes and codes stay.

## Requirements

### The marks

**UA-R1** WHEN `page_publish` with kind `app` gets a `page.json` with unmarked actions THE SYSTEM SHALL refuse it with `manifest_invalid` and store nothing. The one message names every unmarked action, says to set `askFirst` to true or false, and says which of them must be true because the page asks.
Proves: an-app-with-unmarked-or-contradicting-buttons-is-not-published
Status: met

**UA-R2** WHEN an action has `askFirst` false and the page asks THE SYSTEM SHALL refuse the publish with `manifest_invalid`, name every such action, and say to set `askFirst` to true. It SHALL NOT suggest removing the `confirm` or the tone.
Proves: an-app-with-unmarked-or-contradicting-buttons-is-not-published; Unproven (unit test: vam-orchestrator a Form, a Button and a row button, each with confirm and with danger)
Status: met

**UA-R3** WHEN an action has a `description` that is not a text of 1 to 200 characters after trimming, or that holds a line break, THE SYSTEM SHALL refuse the publish with `manifest_invalid`. A missing or null `description` is fine.
Proves: Unproven (unit test: vam-orchestrator description rules at publish)
Status: met

**UA-R4** WHEN one publish breaks more than one rule of UA-R1 to UA-R3 THE SYSTEM SHALL name all of the faults in one refusal, one per line, with the JSON pointer of the first. These rules are checked last, after every other check of `page.json`, the page and its print style, so today's refusals do not change.
Proves: Unproven (unit test: vam-orchestrator all setting faults come in one answer, after the page's own faults)
Status: met

**UA-R5** WHEN an app is published and an action with `askFirst` false has delete, remove, send, approve or pay as a whole word of its name (split at `_`) THE SYSTEM SHALL publish it and add a warning that names the action and says to set `askFirst` to true if the press can't be undone or reaches other people. The `page_publish` answer for kind `app` gains `warnings`, a list of strings: the message texts of these first, then those of the Blocks check, at most 10 in all, and no field when there are none. The stored report gets all of them, without the limit, as `{path, message}` like today; the path of a name warning is `/actions/<name>/askFirst`.
Proves: a-free-button-with-a-risky-name-is-published-with-a-warning; Unproven (unit test: vam-orchestrator warnings order, limit, absent when empty, absent for other kinds)
Status: met

**UA-R6** WHEN an app version published before this change is opened, pressed or copied from a template THE SYSTEM SHALL refuse nothing because of `askFirst` or `description`: UA-R1 to UA-R3 run only at publish. A press changes only by UA-R11 and UA-R12. A copy keeps the marks as they are. Wherever VAM reads a mark, only `askFirst` false means free; anything else means ask.
Proves: Unproven (unit tests: vam-orchestrator an unmarked pinned app opens and is copied, `page_calls_api_tests` presses one; every value of askFirst is read as free or ask)
Contract: GET /v1/pages/{id}, 200; POST /v1/pages/{pageId}/calls, 200; POST /v1/page-templates/{pageId}/copy, 200
Status: met

### Many rows in one press

**UA-R7** WHEN a value in an action's `input` has type `list` THE SYSTEM SHALL accept it with `fields` (1 to 32 fields, plain types, the same rules as other fields), optional `maxItems` (a whole number from 1 to 200; left out means 200) and optional `required`. It SHALL refuse with `manifest_invalid` and a pointer any other `maxItems`, `fields` that are missing, empty or over 32, a list inside a list, a list in `effects` `values`, and `min`, `max`, `enum` or `maxLength` on the list itself.
Proves: Unproven (unit test: vam-spec list rules, one case per rule)
Status: met

**UA-R8** WHEN a `Form` or `Button` sends a field or a `values` entry to a list, or uses an action whose list is `required`, THE SYSTEM SHALL refuse the page in the Blocks check and say that only an agent can send rows. An action with a list SHALL NOT get the warning "is not used by any Form or Button". No app published earlier can have a list, so this cannot stop one from opening.
Proves: Unproven (unit test: vam-spec a form field, a values entry, a required list, an optional list left out, and no unused warning)
Status: met

**UA-R9** WHEN a press sends rows for a list THE SYSTEM SHALL give each row the same conversions and checks as a plain value and hand the handler a list of objects in the order sent. A list that is `required` and missing or empty is refused. One that is not required gives the handler `[]` when it was sent empty, and nothing when it was not sent.
Proves: a-press-with-many-rows-runs-once-or-names-the-bad-row; Unproven (unit test: vam-spec empty, missing and converted rows)
Contract: POST /v1/pages/{pageId}/calls, 200, 400
Status: met

**UA-R10** WHEN a row breaks a rule THE SYSTEM SHALL answer today's 400 `input_invalid` before anything runs, with `field` the list's name. The `message` gives the first bad row, counted from 1, the name of its bad value and today's text for that fault: "row 3, amount: must be a number". The value that was sent is not repeated. Within a row the order is today's: unknown names first, then by name. Other faults read "at most 50 rows" (the list's own limit), "row 3: must be a map of values", "must be a list of rows" and, for a required list, "needs at least one row". The 64 KiB cap for the whole input stays (AP-R15).
Proves: a-press-with-many-rows-runs-once-or-names-the-bad-row; Unproven (unit test: vam-spec each row fault and its message)
Contract: POST /v1/pages/{pageId}/calls, 400, 413
Status: met

### Whole numbers

**UA-R11** WHEN a value or a row's value has a number with no fraction and a size under 9.0e15, such as `5.0`, THE SYSTEM SHALL accept it for type `integer` and hand on `5`. For type `number` it hands on `450` for `450.0`, as it does today for the text "450". This holds for people and agents, and for `effects` `values`. `5.5` for an `integer` is still refused.
Proves: a-press-with-many-rows-runs-once-or-names-the-bad-row; Unproven (unit test: vam-spec whole numbers for integer and number, both limits)
Contract: POST /v1/pages/{pageId}/calls, 200, 400; POST /v1/pages/{page_id}/actions/{name}/start, 200, 400
Status: met

### Who pressed

**UA-R12** WHEN a person presses THE SYSTEM SHALL add `"by": {"kind": "person", "name": "<name>"}` to the JSON the handler reads, where the name is the user's display name, else the username, else "" when it can't be read; that never stops the press. `v` stays 1 and every other part stays.
Proves: an-apps-logic-is-told-who-pressed; Unproven (unit test: vam-orchestrator display name, username, unreadable user)
Contract: POST /v1/pages/{pageId}/calls, 200
Status: met

**UA-R13** WHEN VAM writes `by` THE SYSTEM SHALL take it only from what VAM knows: a `by` in the request body is ignored, and an input value named `by` stays in `input`. The kind `agent`, `{"kind": "agent", "name": "<agent name>"}`, is built and tested here, but nothing sends it before UA2.
Proves: an-apps-logic-is-told-who-pressed; Unproven (unit test: vam-orchestrator the agent form of `by`)
Contract: POST /v1/pages/{pageId}/calls, 200
Status: met

### Guide and API text

**UA-R14** WHEN an agent reads `apps.md` THE SYSTEM SHALL show `askFirst` and `description` on both actions of the to-do example, and say that every action needs `askFirst`: true when the press deletes, sends, pays, approves, can't be undone or reaches other people, or when the page asks "Are you sure?"; false for the rest. It says to read `warnings` in the publish answer. Step 4 tells the agent to say in its reply which buttons it may press freely and which ask first.
Proves: Unproven (unit test: `vam_pages_app_example_passes_the_checks`, extended: the example also passes the publish-only rules with no warning, and the sentences are there)
Status: met

**UA-R15** WHEN an agent reads `apps.md` THE SYSTEM SHALL also show `by` in the handler's input line and one short `list` example, with the rules that only an agent can send rows and that the handler saves all rows or none. The file stays at or under 8 KiB, counted with the text of `fix/app-repairs` and `fix/chat-order`.
Proves: Unproven (unit tests: `vam_pages_stays_within_its_size` (existing); vam-orchestrator the list example passes `validate`)
Status: met

**UA-R16** WHEN this phase ships THE SYSTEM SHALL say in `docs/api/openapi.yaml` that `AppCallRequest.input` takes rows for a list and `5.0` as a whole number, that the 400 of the calls route names the row in `message`, and that `OutsideActionStartRequest.values` takes `5.0`. Only wording changes, and the SDK types are regenerated.
Proves: Unproven (review only, as for AR-R9: the wording in `openapi.yaml`; the SDK `check:gen` step)
Contract: POST /v1/pages/{pageId}/calls, 400; POST /v1/pages/{page_id}/actions/{name}/start, 400
Status: met

### Squrell PA's guide

**UA-R17** WHEN Squrell PA reads its `squrell-pages` guide THE SYSTEM SHALL show it `askFirst` and `description` on the example's actions and the rule of UA-R14, and SHALL NOT teach `list` yet.
Proves: Unproven (unit test: vam-marketplace `tests/squrell-pa/pages.test.ts`: every action of the example has both keys, the rule is there, and `list` is not)
Status: met

## Scenarios added

VAM `e2e/scenarios/` (process):
- `an-app-with-unmarked-or-contradicting-buttons-is-not-published`: one app has two unmarked actions, and the
  answer names both. A second has `askFirst` false on a button with `confirm`. The owner's list of apps stays empty.
- `a-free-button-with-a-risky-name-is-published-with-a-warning`: `delete_row` has `askFirst` false and no
  `confirm`. The tool answer holds `warnings` with its name, and the app is in the owner's list.
- `a-press-with-many-rows-runs-once-or-names-the-bad-row`: three rows, the third with a bad amount: 400, `field`
  `rows`, message "row 3, amount: must be a number", and the data is unchanged. Then three good rows, one with
  the whole number `5.0`: 200, all rows added, and the handler got `5`.
- `an-apps-logic-is-told-who-pressed`: the handler puts `by` in its state. The body also sends a false `by`. The
  state says `person`, and the name is not the false one.

## Delivery

- One pull request into VAM `feat/agent-apps`, cut from main with `feat/always-allow`, `fix/app-repairs` and
  `fix/chat-order` taken in, and one into `feat/agent-apps` in `vam-marketplace` for UA-R17. No CI on lanes: the thread runs the tests itself. It needs a node update.
- First step, with no change in behaviour: move the manifest check and the value check into `vam-spec`, so the
  host (UA2) and the agent's machine (UA3) use the same code. They must sit outside the `blocks` feature, which the
  musl guest build leaves out. Take care with `call_max_secs` (reads the environment), `data_folder_field` (uses
  `app_data`) and the date check (uses `chrono`, which `vam-spec` does not have).
- The publish-only rules follow the pattern of `print_css` on `fix/chat-order`: `validate` accepts, publish refuses.
- The mark goes into test data: about 36 scenarios, `e2e/world/fixtures/apps/counter/page.json` and the Rust test
  manifests that publish an app. Only their given data changes. No `then` may change.
- `apps.md` is 6,103 bytes here and `fix/chat-order` adds 851, so about 1,200 are left for UA-R14 and UA-R15.
- Going back to an older VAM: marked apps still open and run. An app with a `list` does neither there.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AP-R1, AP-R2 (page-apps) | B | coordinator 2026-12-24 19:42Z | | `actions` entries gain `description`, `askFirst` (needed at publish) and the value type `list` (UA-R1 to UA-R4, UA-R7). Same row to add there. |
| 2026-12-24 | AP-R10, AP-R11 (page-apps) | B | coordinator 2026-12-24 19:42Z | | Whole numbers such as `5.0` pass, and a bad row is named in `message` (UA-R9 to UA-R11). Same row to add there. |
| 2026-12-24 | AP-R27 (page-apps) | B | coordinator 2026-12-24 19:42Z | | The handler's input gains `by` (UA-R12, UA-R13). Same row to add there. |
| 2026-12-24 | BK-R56, BK-R57, BK-R58 (page-protocol) | B | coordinator 2026-12-24 19:42Z | | A page cannot send a list, and an action with a list gets no unused warning (UA-R8). Same row to add there. |
| 2026-12-24 | OA-R7 (page-actions) | B | coordinator 2026-12-24 19:42Z | | `effects` `values` also take `5.0` (UA-R11). Same row to add there. |
| 2026-12-24 | PG-R20 (artifacts-dashboard) | B | coordinator 2026-12-24 19:42Z (question 1) | | The publish answer for an app gains the optional `warnings` (UA-R5). Same row to add there. |
| 2026-12-24 | HP-R6 (harness-pages) | A | coordinator 2026-12-24 19:42Z | | The guide teaches the marks, `by` and one list (UA-R14, UA-R15). Same row to add there. |
| 2026-12-24 | UA-R13 | A | coordinator 2026-12-24 19:53Z | | `by` with kind `agent` is also sent by a test (UA-R50 (`agent-apps/3-try-app.md`)), so by UA2 or UA3, whichever comes first. |
| 2026-12-24 | AP-R1, AP-R2 (page-apps) | B | coordinator 2026-12-24 19:42Z | #526 | `actions` entries gain `description`, `askFirst` (needed at publish) and the value type `list` (UA-R1 to UA-R4, UA-R7). |
| 2026-12-24 | AP-R10, AP-R11 (page-apps) | B | coordinator 2026-12-24 19:42Z | #526 | Whole numbers such as `5.0` pass, and a bad row is named in `message` (UA-R9 to UA-R11). |
| 2026-12-24 | AP-R27 (page-apps) | B | coordinator 2026-12-24 19:42Z | #526 | The handler's input gains `by` (UA-R12, UA-R13). |
| 2026-12-24 | BK-R56, BK-R57, BK-R58 (page-protocol) | B | coordinator 2026-12-24 19:42Z | #526 | A page cannot send a list, and an action with a list gets no unused warning (UA-R8). |
| 2026-12-24 | OA-R7 (page-actions) | B | coordinator 2026-12-24 19:42Z | #526 | `effects` `values` also take `5.0` (UA-R11). |
| 2026-12-24 | PG-R20 (artifacts-dashboard) | B | coordinator 2026-12-24 19:42Z (question 1) | #526 | The publish answer for an app gains the optional `warnings` (UA-R5). |
| 2026-12-24 | AP-R11 (page-apps) | A | build thread (wording) | #523 | The date check lost `chrono`: only a real day written as YYYY-MM-DD passes. Forms such as `+2026-1-01`, which the parser let through, are refused. When two values are bad, the first by name is named on every machine. |
| 2026-12-24 | HP-R6 (harness-pages) | A | coordinator 2026-12-24 19:42Z | #526 | The guide teaches the marks, `by` and one list (UA-R14, UA-R15). |

## Questions to the owner

Answered by the coordinator under Roshan's delegation, 2026-12-24 19:42Z: yes to all three.

1. May the answer of the agent's `page_publish` tool gain one optional field, `warnings`, for apps: a list of at
   most 10 short texts, left out when empty? The design says VAM warns the builder, but today the agent never sees
   a warning. It would also carry the warnings of the page check, which are only stored today. It is a tool answer, not an API field. **Recommended: yes.** If no, UA-R5 only stores the warning.
2. May a whole number for type `number` also be handed over without its fraction (`450.0` as `450`)? The design
   only names whole numbers. The text "450" from a form already arrives as `450`, so a press by an agent and by a
   person would give the app the same value. **Recommended: yes.** If no, only `integer` changes.
3. May this lane also change the `vam-marketplace` repo, which the design does not name? Squrell PA's own guide
   there (`squrell-pages`) teaches the same app format without `askFirst`, so its first publish would be refused
   once. **Recommended: yes**, on a `feat/agent-apps` branch: `askFirst`, `description` and the rule, but not
   `list` until nodes are updated. Older nodes ignore the two new keys, so it can ship before or after VAM: in `v0.1.0-rc.6`
   to `rc.9` and on main, the manifest check reads only `input` of an action and has no rule against unknown keys.
