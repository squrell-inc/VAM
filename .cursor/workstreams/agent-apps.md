# Workstream: Agents test and use apps

```yaml
status: shipped
slug: agent-apps
current_phase: DS9
design: design/agent-apps.md
spec: spec/features/agent-apps/
```

## Goal

An agent tests every button of an app it builds on a throwaway copy, then uses the real app like its owner,
with its own name on each press. Lane `feat/agent-apps` in VAM, Squrell-App and vam-marketplace.

## Out of scope

As in the design and each spec.

## Locked decisions

- A new app states `askFirst` on every button. A button with no mark, in an app published earlier, asks.
- VAM decides from the version pinned at publish, never from the live file or the app's logic.
- The `page.json` and press value checks live in `vam-spec`, outside the `blocks` feature, so the host and the
  agent's machine use the same code.

## Phases

`feat/always-allow` is merged in up to 8950b94 (AA2, 2026-12-25). A press by an agent still asks each time: neither
"Allow for this run" nor a saved choice stands in for its card (UA-R27).

### Phase UA1: Button settings

**Depends on:** `feat/always-allow`, `fix/app-repairs`, `fix/chat-order` (merged into the lane)
**Plan:** inside the approved spec; approved with it by the coordinator under Roshan's delegation, 2026-12-24
**Exit:** UA-R1 to UA-R17 `met`, the four scenarios active and green.

**Scenario delta**

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `an-app-with-unmarked-or-contradicting-buttons-is-not-published` | new | process | two apps, one unmarked and one against its own page | UA-R1, UA-R2 |
| `a-free-button-with-a-risky-name-is-published-with-a-warning` | new | process | an app with a free `delete_row` | UA-R5 |
| `a-press-with-many-rows-runs-once-or-names-the-bad-row` | new | process | an app whose action takes a `list` | UA-R9 to UA-R11 |
| `an-apps-logic-is-told-who-pressed` | new | process | an app that keeps `by` in its data | UA-R12, UA-R13 |

The mark was added to the given `page.json` of 36 scenarios and the counter fixture. No `then` changed.

**Items**

- [x] `UA-1.1` the four scenarios, `pending`, red for the right reason
- [x] `UA-1.2` the checks move into `vam-spec` (`app_manifest`, `app_input`); the time limit is an argument
- [x] `UA-1.3` lists, rows, whole numbers, reading a mark (UA-R6 to UA-R11)
- [x] `UA-1.4` `by` (`vam_spec::app_press`) (UA-R12, UA-R13)
- [x] `UA-1.5` the publish rules, the warnings, the test data (UA-R1 to UA-R5)
- [x] `UA-1.6` `apps.md`, `openapi.yaml`, SDK types (UA-R14 to UA-R16)
- [x] `UA-1.7` Squrell PA's guide in vam-marketplace (UA-R17)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | UA-1.2 | VAM | [x] | #523 |
| 2 | UA-1.1, UA-1.3 to UA-1.6 | VAM | [x] | #526 |
| 3 | UA-1.7 | vam-marketplace | [x] | vam-marketplace #40 |

Verified 2026-12-24: 37 process scenarios, the unit tests of `vam-spec` and of the app, page and skill code, and
the page API tests pass; the whole-phase review passed after one fix (buttons written through named statements).
Older gap left as it was, because fixing it could stop pages already published from opening: `check_action` does
not check an action or `values` that comes from a named statement against `page.json`.

CI: none on lanes; each wave runs its tests in the thread.

### Phase UA2: `use_app`

**Depends on:** UA1
**Plan:** inside the approved spec `2-use-app.md`; approved with it by the coordinator under Roshan's delegation, 2026-12-24
**Exit:** UA-R18 to UA-R40 `met`, the six scenarios active and green.

- [x] `UA-2.1` six scenarios, red first: `an-agent-finds-reads-and-presses-an-app`, `an-agent-press-asks-where-the-app-is-marked`, `an-agent-press-with-bad-values-shows-no-card`, `an-agent-press-asks-after-the-chat-reads-flagged-text`, `an-agent-sees-why-a-press-failed`, `a-shared-app-and-a-background-job-get-no-use-app`
- [x] `UA-2.2` the host tool: `use_app.rs` (who gets it, arguments, finding, checks, the kept check), `use_app/card.rs`, `use_app/answer.rs`, `use_app/press.rs`, the gate in `security.rs` (UA-R18 to UA-R37)
- [x] `UA-2.3` the record: `page_app_calls.pressed_by` and `run_id`, the receipt line (UA-R38, UA-R39)
- [x] `UA-2.4` the machine's side: the tool's text, the size check, no second cut (UA-R36, UA-R37, UA-R40)
- [x] `UA-2.5` `apps.md`, `runtime/tools.md`, `security/run-receipt.md` (UA-R40)
- [x] `UA-2.6` Squrell PA's rule and sentence in vam-marketplace (UA-R40)

**Verified** 2026-12-25: VAM #538, vam-marketplace #42. The 6 new and 141 neighbouring scenarios pass as host processes;
unit tests of `vam-orchestrator`, `vam-runtime`, `vam-spec` and `vam-security` pass. Not run: a microVM, a musl build, a
real model. Left as is: field names in `input_invalid` are not marked as data, and `yes_stands` compares the card's
first line, so two folders whose names differ only in invisible characters look the same to it.

### Phase UA3: Agents test apps on a copy

**Depends on:** UA1 (the shared `page.json` and value checks)
**Plan:** approved 2026-12-24 by the coordinator, under Roshan's delegation
**Exit:** UA-R41 to UA-R57 `met`, the five scenarios active and green. UA-R58 waits for the nodes.

**Scenario delta**

| Scenario | Change | Layer | Why |
|---|---|---|---|
| `an-agent-tests-an-app-it-has-just-written` | new | process | UA-R45, UA-R53 |
| `an-app-test-leaves-the-real-data-alone` | new | process | UA-R45, UA-R50, UA-R55 |
| `a-broken-button-shows-its-error-in-the-app-test` | new | process | UA-R49, UA-R51, UA-R53 |
| `an-agent-that-may-not-publish-is-not-offered-the-app-test` | new | process | UA-R41 |
| `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` | new | process | UA-R41 |

**Items**

- [x] `UA-3.1` `vam_spec::app_output`: one reading of the logic's answer, for a real press and a test. (UA-R49)
- [x] `UA-3.2` `vam_spec::blocks::app` and `vam-doc app-page`: one check and drawing of an app page. (UA-R51)
- [x] `UA-3.3` who gets the tool: `advertise.rs`, `security.rs`, `app_surface.rs`. (UA-R41 to UA-R43)
- [x] `UA-3.4` `vam-runtime` `try_app/`: the copy, the presses, the answer; folder rules and a start hook for
  `app_handler.rs`. (UA-R44 to UA-R55, UA-R57)
- [x] `UA-3.5` the app guide, step 2. (UA-R56)
- [ ] `UA-3.6` vam-marketplace #41, held until every node runs this VAM. (UA-R58)

**Verified** 2026-12-24: VAM #531 (merge 729ceed4). The 5 new and 36 neighbouring app scenarios pass as host
processes. Not run: a microVM, a linked musl build, the full workspace tests, a real model.

### Phase UA4: "Fix this" and the app tag

Squrell App only; spec `4-fix-this.md` in the Squrell-App repository, `verified`, UA-R61 to UA-R77 met.

- [x] `UA-4` Squrell-App PR #133, merge a7d72e1 on `feat/agent-apps`

### Phase DS9: Ask the data

**Depends on:** UA2
**Plan:** inside the approved spec `6-ask-the-data.md`; approved with it by the coordinator under Roshan's delegation, 2026-12-24
**Exit:** UA-R80 to UA-R99 `met`, the five scenarios active and green.

- [x] `DS-9.1` five scenarios, red first: `an-agent-asks-an-apps-data-and-nothing-changes`, `a-query-that-would-change-data-is-refused`, `an-agent-reads-an-apps-tables-and-notes`, `an-agent-corrects-a-query-from-sqlites-message`, `an-ask-rule-shows-the-query-on-the-card`
- [x] `DS-9.2` `crates/vam-ask`: the read-only door; `vam_spec::app_ask`; `database` in `page.json` (UA-R86 to UA-R92, UA-R94, UA-R95, UA-R97)
- [x] `DS-9.3` the machine's side: `AskAppData`, `vam-runtime` `app_ask.rs` (UA-R82, UA-R85, UA-R87, UA-R90)
- [x] `DS-9.4` the host's side: `use_app/ask.rs`, the card, the tables of a reading, the log (UA-R80 to UA-R85, UA-R91 to UA-R96)
- [x] `DS-9.5` the tool's text, `apps.md`, `runtime/tools.md` (UA-R98)
- [x] `DS-9.6` the bundle, the image, `vam node init` and `vam node check` (UA-R99)
- [x] `DS-9.7` the notes in Squrell PA's guide, vam-marketplace #43

**Verified** 2026-12-25: VAM #544. The 5 new and 105 neighbouring scenarios pass as host processes; the unit tests of
the parts touched and the release script tests pass; `vam-ask` and `vam-runtime` build as static programs. Not run: a
microVM with a rebuilt image, an image build with Docker, `release-build.yml`, the full workspace tests, a real model.
Left as is after the review: a query
stopped by its time, or a reader that ran out of memory, is not tried again (UA-R89), and the log still prints the agent's
own reply, which may repeat the query. `apps.md` is 8,184 of 8,192 bytes. For the merge with `fix/tool-use`: `use_app`'s description is 775 characters, so
measure all descriptions together again.

## Team checklist (before the release to main)

- [ ] UA1: run the three scenarios that need a microVM (`an-app-call-in-a-live-run-cannot-dial-the-guest-proxy`, `an-app-handler-cannot-reach-the-network-or-secrets`, `app-data-survives-a-guest-crash-from-its-last-checkpoint`)
- [ ] UA1: with a real model, ask for an app that deletes rows, and check that the agent marks each button sensibly and says in its reply which buttons ask first
- [ ] UA3: rebuild the machine image (`vam-runtime`, `vam-doc`) and test an app in a real microVM: it was built and tested as host processes only. Check there that a test cannot `chmod` a real workspace file (the read-only mount comes from the init, so no process test covers it end to end), and at the page check (`page` must not be `not_checked`)
- [ ] UA3: with a real model, ask for an app and check that the agent tests every button with `try_app` before it publishes
- [ ] UA3: merge vam-marketplace #41 only when every node runs this VAM
- [ ] UA4: phone size, the desktop app, and a real node (break a button, press Fix this, send, check that the agent sees the app line)
- [ ] Already broken on the lane, not from UA4: chat-steer-stop "keyboard enter submission", citations-sources "playbook activation", and `spaces-threads-schedule.spec.ts` cannot load
- [ ] UA2: on a node with a rebuilt machine image and a real model, ask Squrell PA to use an app: it reads first, presses a free button with no card, and asks on a card for a marked one
- [ ] DS9: rebuild the machine image with `vam-ask` and ask an app's data in a real microVM, also after killing a press while it writes; `vam node check` shows `app questions` as working
- [ ] DS9: with a real model, ask for a total from an app: the agent reads the app first, lets the query add, and puts the query at the end of its answer
