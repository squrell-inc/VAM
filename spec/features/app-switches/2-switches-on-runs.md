---
feature: App switches
code: AS
lane: app-switches (branch feat/app-switches)
phase: AS2
status: shipped
shipped: 2026-12-10
approved_by: coordinator for Roshan (owner), 2026-12-10, harness delegation
design: design/app-switches.md (§2 How it works, §3 switches, §4 Data, §5 POST /v1/runs, §6 Safety, §7 Failure paths, §9 AS2, §11 answers 1 to 5)
depends_on: AS1 (spec/features/app-switches/1-switches-record.md)
new_routes: []
new_fields:
  - inputs.surface on POST /v1/runs (caller object, narrow only; stored as a host record)
  - surface on the run receipt
  - surface_note host-only run input (guest system prompt section)
locked_decisions_relied_on:
  - Switches only remove power; Cedar is never loosened (harness decision 6; scope lane 5)
  - inputs.surface narrow only, switches on the receipt (A1); App keys stop sending raw inputs.harness, raw harness stays for the bench (A2)
  - Answer preset is the default for a shared App with nothing set, including Apps that exist before the upgrade (A3; design answer 1)
  - approvals owner | deny, deny in the answer preset (A4, extends D2)
  - Switches that only remove ship without a benchmark row (A6)
  - Memory switch enforced where vamd offers memory kinds, read_write leaves saves to the memory broker's rules (owner decision 2026-12-10)
  - Shared-App runs never offer personal memory and never ingest (existing, memory_tool.rs, memory_ingest.rs)
---

# AS2: Switches enforced on runs

## Intent

Every shared-App run starts with one effective set of switches: the App's record (AS1, or the
answer default), narrowed by the run's `inputs.surface`, narrowed again by what the client can
show. vamd stamps that set on the run, turns it into forbids inside the session's App limit
gate (so a forbidden tool is neither offered nor run), applies the memory switch to the memory
offer, gives the model one short note on how to behave, and prints the set on the receipt. App
keys can no longer send raw `inputs.harness`. Personal runs, including the Squrell App's, are
unchanged.

## Out of scope

- SDK changes (AS3). Any Squrell App change.
- Later-list switches and show values (AS1 refuses them).
- page reads for App keys, developer escalation text.
- Any change to the App limit routes, Cedar schema, or to personal and non-App runs beyond the
  `inputs.surface` refusal (AS-R17).

## Allowed routes

No new route. `POST /v1/runs` gains the optional `inputs.surface` object (openapi
`RunInputs.surface`, `SurfaceNarrowing`), and the receipt gains `surface`. No new guest or broker
message: the guest reads one more host-only run input, `surface_note`, as it reads `hook_context`.

## Requirements

### Resolving and stamping

**AS-R16.** WHEN an App key starts a run, THE SYSTEM SHALL compute the effective switches once, after the App resolves and before inbox admission: the App's latest record (the answer preset when none is stored), then each switch in `inputs.surface` applied as a narrowing, then the show effects of AS-R22; and SHALL store them on the run spec as `inputs.surface` = `{preset, digest, switches, narrowed}` (`narrowed` true when the caller's object changed anything), replacing the caller's object.
Scenario: `an-app-run-carries-its-switches-on-the-receipt` (new)
Status: met

**AS-R17.** WHEN a run that is not started by an App key carries `inputs.surface`, THE SYSTEM SHALL refuse it with 400 `inputs.surface is for shared App runs` and start nothing.
Scenario: `a-run-cannot-widen-its-app-switches` (new)
Status: met

**AS-R18.** WHEN `inputs.surface` is not an object, has an unknown key, a later-list switch or a bad value (the AS-R7 and AS-R8 rules), or names `digest`, `switches`, `narrowed` or `preset`, THE SYSTEM SHALL refuse with 400 naming the key and start nothing.
Scenario: `a-run-cannot-widen-its-app-switches` (new)
Status: met

**AS-R19.** WHEN a value in `inputs.surface` is wider than the App's (off → on, deny → owner, off → read for memory, a tool or show value the App does not allow, `read_only` → `all`, `read_only` → a list, a list → `read_only` or `all`), THE SYSTEM SHALL refuse with 400 `surface.<switch> can only narrow the App's setting` and start nothing. Narrowing is: on → off; owner → deny; read → off; `all` → `read_only`; `all` → a list; a list → a sub-list; `show` → a subset. (A list is checked by name only, so from `read_only` it could name a tool that changes things; spec change from the AS2 review, approved by Roshan 2026-12-10.)
Scenario: `a-run-cannot-widen-its-app-switches` (new)
Status: met

**AS-R20.** WHEN a run resumes or a session restarts, THE SYSTEM SHALL read the stamped record and never resolve the switches again; a change to the App's record SHALL affect only runs started after it.
Unproven: unit test `resume_reads_the_stamped_switches` (new).
Status: met

**AS-R21.** WHEN an App-key request is admitted into a live task (steered) and carries `inputs.surface` whose resolved digest differs from the live run's stamped digest, THE SYSTEM SHALL refuse with 409 `a live task keeps its switches` and change nothing; a steer without `inputs.surface` SHALL be admitted as today.
Scenario: `a-steer-cannot-change-a-live-tasks-switches` (new)
Status: met

**AS-R22.** WHEN the effective `show` lacks `asks`, THE SYSTEM SHALL set `ask_user` off; lacks `cards`, forbid the `show` tool; lacks `pages`, set `make` off (always, for shared Apps). These are recorded in the stamped `switches`.
Unproven: unit test `show_values_turn_switches_off` (new).
Status: met

**AS-R23.** WHEN the App's latest stored record does not parse, THE SYSTEM SHALL refuse the run with 500 naming the App and start nothing; it SHALL never run with the default or a wider set in its place.
Unproven: unit test `an_unreadable_record_stops_the_run` (new).
Status: met

### Enforcement

**AS-R24.** WHEN a session of a shared-App run starts, THE SYSTEM SHALL build, from the stamped switches, forbid statements each scoped `principal in App::"<app id>"`: `ExecuteTool` on `Tool::"ask_user"` when `ask_user` is off; on `Tool::"ask_person"` when `ask_person` is off; on `Tool::"delegate_run"` when `delegate` is off; on `Tool::"page_publish"` when `make` is off; on `Tool::"show"` per AS-R22; on `Tool::"remember"` unless `memory` is `read_write` (then the memory broker's own rules decide each save); and, when `approvals` is `deny`, on any tool when `context has hitl_approved && context.hitl_approved == true`. Every generated set SHALL pass `validate_app_limit` for that App.
Unproven: unit tests `generated_switch_forbids_pass_the_limit_check` and `each_switch_yields_its_forbid` (new).
Status: met

**AS-R25.** WHEN `tools` is `read_only`, THE SYSTEM SHALL add a forbid for every tool in the session's catalog that is not a built-in tool and whose side effect is not read-only; WHEN `tools` is a list, a forbid for every such non-built-in tool not on the list; built-in tools (those vamd or the guest provides, e.g. `task_complete`, `post_message`, `todo_write`, `memory`) SHALL never be forbidden by `tools`.
Scenario: `answer-only-offers-just-read-tools` (new)
Status: met

**AS-R26.** WHEN a session starts, THE SYSTEM SHALL enforce the generated forbids through the same App gate as the App's own limit, also when the App has no limit set, so that the tool list the model is offered and every call check both apply them; a session whose gate cannot be built SHALL not start, as for an unusable limit today.
Scenario: `answer-only-offers-just-read-tools` (new)
Status: met

**AS-R27.** WHEN a call is denied by a switch, THE SYSTEM SHALL answer the model with `app switch '<switch>' is off in this App`; WHEN it is denied by `approvals: deny`, with `This App does not take approvals, so <tool> can't run here. Say what you would have done.`; and SHALL audit the denial like any other Cedar deny.
Scenario: `an-app-that-denies-approvals-never-waits-for-one` (new)
Status: met

**AS-R28.** WHEN `approvals` is `deny`, THE SYSTEM SHALL not offer a tool that would only run after an approval, and SHALL never create an approval request for the run.
Scenario: `an-app-that-denies-approvals-never-waits-for-one` (new)
Status: met

**AS-R29.** WHEN `memory` is `off`, THE SYSTEM SHALL not offer the `space` memory kind for the run; WHEN it is `read`, THE SYSTEM SHALL offer `space` as today (broker approved and a Space id present); in both, `remember` SHALL be forbidden (AS-R24); WHEN it is `read_write`, as `read` and `remember` is left to the memory broker's rules; the `run` kind SHALL stay in all three.
Scenario: `app-memory-is-off-by-default-and-read-only-when-on` (new)
Status: met

### The model's note

**AS-R30.** WHEN a shared-App run starts, THE SYSTEM SHALL write the host-only run input `surface_note` (at most 600 bytes; a caller value is dropped first) built only from the stamped switches, with these lines as they apply: no `markdown` → "Reply in plain text; this chat does not show markdown."; `ask_user` off → "You can't ask questions with cards here. If you must ask, ask in plain text and end your turn."; preset `answer` → "If a detail is missing, state your assumption and go on."; `approvals: deny` → "Nothing here can be approved; do not plan steps that need approval."; `make` off → "You can't make pages here; answer in text." The guest SHALL put it in the system prompt under `## This chat` after the pinned context section; empty when absent.
Unproven: unit tests `surface_note_follows_the_switches` (host) and `surface_note_section_is_rendered` (guest, `instruction.rs`).
Status: met

### Receipt

**AS-R31.** WHEN a shared-App run's receipt is built, THE SYSTEM SHALL include `surface: {preset, digest, switches, narrowed}` from the stamped record; a run without one SHALL carry no `surface`; `vam receipt` SHALL print one line `switches <preset> <digest-prefix>` plus the switches that are off.
Scenario: `an-app-run-carries-its-switches-on-the-receipt` (new)
Status: met

### Raw harness

**AS-R32.** WHEN an App key's run carries `inputs.harness`, THE SYSTEM SHALL refuse with 400 `inputs.harness is for the bench; App keys use inputs.surface` and start nothing; the host's own catalog profile default (`default_harness_profile`) SHALL still apply after the check.
Scenario: `an-app-key-cannot-send-raw-harness` (new)
Status: met

### Unchanged runs

**AS-R33.** WHEN a run is not a shared-App run, THE SYSTEM SHALL stamp no `inputs.surface`, write no `surface_note`, build no switch forbids and offer memory kinds as today.
Scenario: `personal-runs-are-unchanged-by-app-switches` (new)
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model:

| Scenario | Proves |
|---|---|
| `an-app-run-carries-its-switches-on-the-receipt` | AS-R16, R31 |
| `a-run-cannot-widen-its-app-switches` | AS-R17, R18, R19 |
| `a-steer-cannot-change-a-live-tasks-switches` | AS-R21 |
| `answer-only-offers-just-read-tools` | AS-R25, R26 (default App: no ask_user, delegate_run, page_publish; read tools only) |
| `an-app-that-denies-approvals-never-waits-for-one` | AS-R27, R28 |
| `app-memory-is-off-by-default-and-read-only-when-on` | AS-R29 |
| `an-app-key-cannot-send-raw-harness` | AS-R32 |
| `personal-runs-are-unchanged-by-app-switches` | AS-R33 |

AS-R20, R22, R23, R24 and R30 are proven by the unit tests named on them.

## Deploy note

The guest reads `surface_note` (`vam-runtime`), so the release needs the new vamd and a rebuilt
guest image. The release notes say that existing shared Apps run as the answer preset after
the upgrade, and that `vam apps surface set <app> --preset agent` restores today's behaviour (with `--memory read_write` for an App that saved Space memory)
(design answer 1).
