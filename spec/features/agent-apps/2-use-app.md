---
feature: agent-apps
code: UA
lane: feat/agent-apps
phase: UA2 (size M)
title: use_app, the agent lists, reads and presses
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator, under Roshan's delegation of 2026-12-24 19:31Z, with yes to all four questions
approved_at: 2026-12-24T19:49Z
spec_page: https://claude.ai/artifact/1NoToPtyB2FMKZonoFwFuk
design: "https://claude.ai/artifact/QRVjNdymJnxpnSAWfaNnDo and design/agent-apps.md (sections 2, 3, 4, 5, 6; choices 1 and 2 in section 9)"
tracker: .cursor/workstreams/agent-apps.md
repos:
  - VAM               # the tool, the card, the record
  - vam-marketplace   # one tool rule and one sentence for Squrell PA
new_routes: []
changed_routes: []
new_tools:
  - "`use_app` (approved in the design, section 4)"
new_columns:
  - "`page_app_calls.pressed_by` and `page_app_calls.run_id` (approved in the design, section 3)"
changed_receipt:
  - "`receipt.appCalls.lines[].by` takes a second value, `agent`; `note` gets a matching text (design section 5, Receipt)"
id_range: UA2 uses UA-R18 to UA-R40
depends_on: UA1 (marks, lists, whole numbers, `by`). Beside UA3
depends_on_specs:
  - agent-apps/1-button-settings.md (UA-R6, UA-R9 to UA-R13)
  - page-apps/1-page-apps.md (AP-R11 to AP-R20, AP-R24, AP-R31 to AP-R35)
  - always-allow/1-saved-choices.md (AA-R9, AA-R16 and the "whose words" check)
locked_decisions_relied_on:
  - An unmarked button, in an app published before UA1, asks (coordinator, 2026-12-24, for Roshan, who can change it).
  - Every agent press asks when someone else's words are in the chat (coordinator, 2026-12-24, for Roshan, who can change it).
  - One yes, one press. The card never offers "Always" (design section 5).
  - Only published logic runs, and VAM decides from the published version (page-apps, UA1).
---

# UA2: `use_app`

Notes: line numbers are VAM `feat/always-allow` `c407b50e`, in `crates/vam-orchestrator/src/` unless said otherwise.
Press path: `app_call.rs:123` `handle`, `gate`, `ensure_session_for`, `forward`, `interpret`. Data a page opens with:
`app_call_page.rs` `open_data`. Whose words: `whose_words.rs` `check_session`. Pattern for the card:
`security.rs:3053` `gate_background_start`, and the list at 1746 that keeps Cedar's own card away. Denied text:
`api/mod.rs:4525`. Receipt: `app_call.rs` `receipt_lines`. Pattern for a tool only some runs get:
`gate_read_threads` in `session.rs` on `feat/read-threads`. Guest tool text: `crates/vam-runtime/src/skills.rs`.

- **App**: a page of kind `app` in the run's own workspace, owned by the run's owner. **Button**: an entry of `actions`.
- **The run**: the run bound to the session on the host, never a run named by the machine or the arguments.
- **Press**: a call with `button`. **Asks first**: `askFirst` is not `false` in the published version (UA-R6).
- **Card**: VAM's approval card with "Allow once" and "Deny".

## Intent

The agent can see the apps in its workspace, read one, and press its buttons as you do. VAM checks each press,
asks you in the cases you chose, and records that the agent pressed.

## Out of scope

- `try_app`, and the test step in `apps.md` (UA3). Anything in Squrell App (UA4).
- Buttons that call a connected tool (`effects`). Apps of another workspace or person. Shared Apps.
- Questions about the data (data layer). Changing the marks on a screen. The new card layout (always-allow AA6).
- Drawing an open app page again on your screen after the agent's press: it shows the new data when opened again.

## Allowed routes

None new or changed. A press by the agent does not go through an API route.

## Requirements

### Who gets the tool

**UA-R18** WHEN a run works in a workspace of its own owner that is neither a shared App's nor a background job's copy THE SYSTEM SHALL offer `use_app`, decided like any built-in by the agent's rule on `builtin:use_app` or its default. Any other run is not offered it, and a call from one is refused with `app_not_here`. A run started by a schedule, a trigger, a colleague's request or another agent gets it too; UA-R25 decides if its presses ask.
Proves: a-shared-app-and-a-background-job-get-no-use-app; Unproven (unit test: vam-orchestrator each kind of run, and allow, ask, deny and the default)
Status: met

**UA-R19** WHEN the agent calls `use_app` THE SYSTEM SHALL take only `app`, `button` and `values`, and refuse with `app_bad_request`, naming the fault, an unknown argument, `button` or `values` without `app`, and `values` without `button`. No `values` counts as empty. Owner, workspace and run come from the run. A skill cannot take the tool's name or its adapter.
Proves: Unproven (unit tests: vam-orchestrator arguments; vam-spec the adapter belongs to the tool)
Status: met

### Looking

**UA-R20** WHEN no `app` is given THE SYSTEM SHALL list the workspace's apps, newest first, at most 50, each with `app` (its folder, such as `apps/petty-cash`) and `title`, and say when there are more or none.
Proves: an-agent-finds-reads-and-presses-an-app; Unproven (unit test: vam-orchestrator none, over 50, another workspace's and another owner's apps left out)
Status: met

**UA-R21** WHEN `app` is given THE SYSTEM SHALL find the app by its folder, the path of its `page.json`, its page id, or its exact title in any letter case, in that order. No match answers `app_not_found`; two apps with that title answer `app_unclear` with their folders. An app of another workspace or person reads as not found.
Proves: Unproven (unit test: vam-orchestrator each way to name an app, two with one title, one of another workspace)
Status: met

**UA-R22** WHEN `app` is given without `button` THE SYSTEM SHALL answer with the title, each button (`button`, `description`, `values` as in `page.json`, `asksFirst`) and `data`, the data the page would open with at that moment (AP-R35). It starts no app logic and writes no row. Buttons that call a connected tool are listed apart, with a line that says to call that tool itself. If the button list is over 24 KiB, only the names are given, with the path of `page.json`.
Proves: an-agent-finds-reads-and-presses-an-app; Unproven (unit test: vam-orchestrator unmarked reads as asks first, effects listed apart, an oversized list, no row written)
Status: met

**UA-R23** WHEN the data in an answer is over 16 KiB of JSON THE SYSTEM SHALL give its first 16 KiB as text, say that it is cut, and name the snapshot file that holds the rest, or say that there is none.
Proves: Unproven (unit test: vam-orchestrator at the limit, over it, with and without a snapshot file, a cut inside a character)
Status: met

### When you must decide

**UA-R24** WHEN the agent presses THE SYSTEM SHALL first check, against the published version, that the app and the button exist, the values fit (UA-R9 to UA-R11) and they are within the 64 KiB cap (AP-R15). A fault is refused at once, with no card, no row and nothing run, and names the value or row. A button that calls a connected tool is refused with `button_needs_tool`.
Proves: an-agent-press-with-bad-values-shows-no-card; Unproven (unit test: vam-orchestrator each fault gives its text and no card)
Status: met

**UA-R25** WHEN a press passes UA-R24 THE SYSTEM SHALL show a card if any of these is true, and otherwise let it run with no card: the button asks first; the "whose words" check of the run does not come back clear (someone else's words, flagged text, or it could not be checked); or the rule for `use_app` is "ask". If the rule is "ask", listing and reading show a card too, which names the app or says "list the apps", with no "Always", and one yes is for one call.
Proves: an-agent-press-asks-where-the-app-is-marked, an-agent-press-asks-after-the-chat-reads-flagged-text; Unproven (unit test: vam-orchestrator each cause alone, and every outcome of the check)
Status: met

**UA-R26** WHEN the card is shown THE SYSTEM SHALL name the app, the button, its description and the values, and say every reason that applies: the app asks before this button; this app was published before its buttons were marked; the reason the "whose words" check gives, or, when it gives none, "could not check whose words are in this chat"; the agent's rule asks. Names and values are shown as plain text on one line each, a value cut to 200 characters. A list shows its number of rows and the first 5. The full values are in the card's details. Nothing on the card can be edited, and it says why "Always" is not offered.
Proves: an-agent-press-asks-where-the-app-is-marked; Unproven (unit test: vam-orchestrator the text for each reason, long values, line breaks, a list)
Contract: the approval's existing fields `message`, `requestedArgs`, `alwaysOffered` (false), `lockedReason`
Status: met

**UA-R27** WHEN you press "Allow once" THE SYSTEM SHALL let exactly that call through and use up the yes, whether the press then works or not. The same button with the same values asks again. No saved choice, "Allow for this run" or earlier yes stands in for it.
Proves: an-agent-press-asks-where-the-app-is-marked; Unproven (unit test: vam-orchestrator the yes is gone after a success, a failure and a refusal; a saved choice for the tool changes nothing)
Status: met

**UA-R28** WHEN you deny the card THE SYSTEM SHALL press nothing and tell the agent so. WHEN nobody answers THE SYSTEM SHALL let the card expire like any approval, with nothing pressed.
Proves: an-agent-press-asks-where-the-app-is-marked; Unproven (unit test: vam-orchestrator an expired card leaves no row)
Status: met

**UA-R29** WHEN the app that the call leads to was published after the card was made THE SYSTEM SHALL not use that yes, and show a new card, also when the button in that version does not ask first; the card then says "this is not the version that you were asked about". VAM compares the two times it already stores, so this needs no new column; the same second counts as after. (Beyond the design, approved: question 2.)
Proves: Unproven (unit test: vam-orchestrator published again while the card waits, and a second app that took the title)
Status: met

### The press

**UA-R30** WHEN a press goes ahead THE SYSTEM SHALL run it as a press by you: same published version, checks, one-at-a-time line per workspace, time limit and saving of data. The logic gets `by: {"kind": "agent", "name": "<name>"}` (UA-R13) with the name of the run's agent, or "" when it cannot be read.
The version that runs is the one that UA-R24 and UA-R25 looked at, which VAM keeps in memory from the check to the press. If the app was published again in between, or VAM no longer has it, nothing is pressed and the agent is told to call again (`app_changed`).
Proves: an-agent-finds-reads-and-presses-an-app; Unproven (unit test: vam-orchestrator the name of a handed-off run's agent; published again while the press waits in line)
Status: met

**UA-R31** WHEN a press goes ahead THE SYSTEM SHALL run it only on the machine of the agent's own run. If that run was stopped or has ended before the logic starts, it is refused with `run_ended`, and no other machine is started for it. (Beyond the design, approved: question 3.)
Proves: Unproven (unit test: vam-orchestrator a stop while the press waits in line presses nothing and starts no session)
Status: met

**UA-R32** WHEN the agent has pressed one app 30 times within a minute (10 at once) THE SYSTEM SHALL refuse the next with `rate_limited`, the seconds to wait and the advice to send many rows in one press if the button takes a list. This count is per owner and app, for all of the owner's agents together, and apart from your own presses.
Proves: Unproven (unit test: vam-orchestrator the agent's count and the person's do not touch each other)
Status: met

**UA-R33** WHEN the same call arrives twice (same run and same call id) THE SYSTEM SHALL return the first answer, with no second card and no second press, also after the machine or VAM restarted. It looks for the earlier press by run and call id before any other check, whichever app the name leads to now. If that answer is no longer kept (24 hours), it says that the press was already made. The same call id with other values, and a call with no id, are refused.
Proves: Unproven (unit tests: vam-orchestrator a repeat after a used-up yes, a repeat while the first still runs, an answer no longer kept, a name that now leads to another app, other values, no id)
Status: met

### The answer

**UA-R34** WHEN a press works THE SYSTEM SHALL answer with the button, the app's `result` with its message, and the new `data` when the app returned it. `result` is cut at 4 KiB and `data` as in UA-R23. The page is not drawn for the agent.
Proves: an-agent-finds-reads-and-presses-an-app; Unproven (unit test: vam-orchestrator no data returned, a long result)
Status: met

**UA-R35** WHEN a press does not work THE SYSTEM SHALL answer as a tool result that starts with the code a person's press gives (`app_error` with the app's own code and message, `handler_exit`, `handler_bad_output`, `output_too_large`, `handler_timeout`, `app_busy`, `machine_unavailable`, `storage_unavailable`, `agent_not_runnable`), or `rate_limited`, `run_ended` or `app_changed` from above, and then the reason, with the end of what the logic printed as error when there is any. It says "nothing was pressed" when VAM had not yet sent the press to the machine. When it had, except for `app_error`, it says "it may have saved something: read the app before you press again". VAM never tries again by itself.
Proves: an-agent-sees-why-a-press-failed; Unproven (unit test: vam-orchestrator each code with its line, and a row cut short by a restart)
Status: met

**UA-R36** WHEN an answer holds text from an app (titles, descriptions, data, results, errors) THE SYSTEM SHALL mark it as data and scan it as it does text from connected apps, with the source `vam:app`. A match pauses saved choices for the chat (always-allow), so later presses in it ask. The answer is not cut again by the agent's result limit (`calls.resultCap`), also when it is returned a second time (question 4).
Proves: an-agent-press-asks-after-the-chat-reads-flagged-text; Unproven (unit test: vam-orchestrator the marker, the match and the pause; vam-runtime the full answer reaches the model)
Status: met

**UA-R37** WHEN a press waits behind four others at the default limits THE SYSTEM SHALL still give the agent VAM's answer, not a timeout. WHEN a call is too big for one message from the machine to VAM (64 KiB with its wrapping, so the values must stay a little under that) THE SYSTEM SHALL tell the agent to send fewer rows, before it asks VAM for anything, with nothing pressed.
Proves: Unproven (unit tests: vam-orchestrator the longest wait against the guest's limit; vam-runtime an oversized call)
Status: met

### The record

**UA-R38** WHEN a press by the agent reaches the press path THE SYSTEM SHALL write its row in `page_app_calls` with `pressed_by` `agent` and the run's id in `run_id`. A press by a person writes `person` and no run id. Rows from before the change read as `person`. Only VAM writes both, and no route shows or takes them.
Proves: Unproven (unit tests: vam-orchestrator an old table is upgraded twice without loss; both kinds of row)
Status: met

**UA-R39** WHEN a run's receipt is made THE SYSTEM SHALL list every press by its agent that VAM handed to the run's machine, also one made on an earlier machine of the same run, with the button and the status, `by` `agent` and `note` "pressed by the agent, reported by the guest". Your own presses keep today's line. The values are never listed.
Proves: an-agent-finds-reads-and-presses-an-app; Unproven (unit test: vam-orchestrator a run that moved to a second machine, and both kinds of press in one run)
Status: met

### Guide

**UA-R40** WHEN an agent has `use_app` THE SYSTEM SHALL tell it, in the tool's description (at most 700 characters): to use this tool when the person asks for something an app in this workspace does, to read the app first, that a press is real, and to send many rows in one press if the button takes a list. `apps.md` gets at most 400 bytes: never change an app's data by running its handler or editing its files when a button does it. `docs/src/content/docs/runtime/tools.md` and `security/run-receipt.md` describe the tool and the receipt line. Squrell PA's listing gets the rule `builtin:use_app: allow`, and its pages guide one sentence that starts with "If you have `use_app`". The rule only offers the tool: every card of UA-R25 still shows.
Proves: Unproven (unit tests: vam-runtime the description and its size; `vam_pages_stays_within_its_size` (existing); vam-marketplace `tests/squrell-pa/listing.test.ts`)
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process). The app is a small petty cash app: `add` is free, `delete_row` asks first.

- `an-agent-finds-reads-and-presses-an-app`: the agent lists, reads and presses `add`. No card. The app's data has the
  new row, and its logic was told `agent` and the agent's name. The receipt line says `agent`.
- `an-agent-press-asks-where-the-app-is-marked`: the agent presses `delete_row` on row 1. The card names the app, the button and the
  row, and offers no "Always". Allowed: the row is gone. The same press again shows a new card. Denied: the data is unchanged.
- `an-agent-press-with-bad-values-shows-no-card`: `delete_row` with the text "abc" as its row. No card, the answer names
  the value, and the data is unchanged.
- `an-agent-press-asks-after-the-chat-reads-flagged-text`: `add` runs free, then the agent reads text that the scan
  flags, then `add` shows a card that says so.
- `an-agent-sees-why-a-press-failed`: a button whose logic crashes. The agent gets `handler_exit`, the printed error
  and the line "read the app before you press again".
- `a-shared-app-and-a-background-job-get-no-use-app`: neither run is offered the tool.

## Safety

- "Asks first" protects against mistakes in your own workspace. The same agent can still edit the app's files and
  data directly (design section 5, "The honest limit").

## Delivery

- One pull request into `feat/agent-apps` in VAM, and one in `vam-marketplace` for the rule. No CI on lanes: the
  thread runs the tests itself.
- It needs a node update and a rebuilt guest image. On an older image, the agent does not see the tool.
- The `vam-marketplace` change need not wait for node updates. A node that does not know `use_app` accepts the rule and
  ignores it: `rc.6`, `rc.7` and `rc.9` check only how a `builtin:` name is written (`vam-spec/src/permissions.rs`
  `parse_builtin`, the same code in all three), and a rule counts only for a tool the run has. Read in the code, not run.
  The build adds a unit test: a rule for an unknown built-in is accepted and changes no other tool.
- `use_app` counts as VAM's own tool in the effect journal (`is_internal_adapter`), because `page_app_calls` is its record.
  Without this, a cut-off press would also raise the journal's own card.
- `feat/read-threads` and `fix/tool-use` change the same lists of built-in tools. Expect small conflicts at the release.
- Going back to an older VAM: both columns are ignored, and the tool is gone.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AP-R12 (page-apps) | B | coordinator 2026-12-24 19:49Z | #538 | The owner's agent may press too, through `use_app` only (approved in the scope). Same row to add there. |
| 2026-12-24 | AP-R16 (page-apps) | B | coordinator 2026-12-24 19:49Z | #538 | Presses by the agent have their own count (UA-R32). Same row to add there. |
| 2026-12-24 | AP-R18 (page-apps) | A | coordinator 2026-12-24 19:49Z | #538 | An agent's repeat is found by run and call id; a person's stays by key (UA-R33). |
| 2026-12-24 | AP-R24 (page-apps) | B | coordinator 2026-12-24 19:49Z | #538 | A receipt line can say `agent`, and is found by the run too (UA-R39). Same row to add there. |
| 2026-12-25 | UA-R29 | A | wave review | #538 | Said in words what "not use that yes" means for a version whose button no longer asks: it still asks once, and the card says why. |
| 2026-12-24 | UA-R19 | B | coordinator 2026-12-24 20:05Z | #544 | `use_app` also takes `query` (UA-R80; design section 4). From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-24 | UA-R22 | B | coordinator 2026-12-24 20:05Z | #544 | Reading an app also asks the machine for its tables (UA-R94 to UA-R96; design choice 2). The app's logic still does not run. From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-24 | UA-R25 | B | coordinator 2026-12-24 20:05Z | #544 | Where the rule is "ask", the card for a question shows the query (UA-R83). From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-24 | UA-R40 | A | coordinator 2026-12-24 20:05Z | #544 | The description may have 1,000 characters, not 700, and `apps.md` gets 400 more bytes (UA-R98). From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-29 | UA-R40 | A | coordinator 2026-12-29 12:03Z | | Its text for `apps.md` now stands in `old-apps.md`. What holds for small apps too is also in the new `apps.md` (FA-R104, FA-R105, `full-apps/4-agents-test-and-use.md`) |
| 2026-12-29 | UA-R18 | B | coordinator 2026-12-29 12:18Z | | `use_app` is offered whatever the default says (FA-R120) |
| 2026-12-29 | UA-R25 | B | coordinator 2026-12-29 12:18Z | | A default `ask` no longer shows a card for `use_app`; a rule that names it still does (FA-R127) |
| 2026-12-30 | UA-R25 | B | coordinator for Roshan | | An approvers-only button is refused to every agent, in private apps too (team-apps TA-R173) |
| 2026-12-31 | UA-R20, UA-R21, UA-R25, UA-R31, UA-R32, UA-R39 | B | coordinator for Roshan | | `use_app` also reaches shared apps: the list and names, the free button, the app's own machine, the shared count and the receipt (team-apps TA-R100 to TA-R111) |
| 2026-12-30 | UA-R19 | B | coordinator for Roshan | | `use_app` also takes `copy` (team-apps TA-R130) |

## Questions to the owner

Answered by the coordinator under Roshan's delegation, 2026-12-24 19:49Z: yes to all four.

1. May this lane add one tool rule to Squrell PA's listing in `vam-marketplace`: `builtin:use_app`, allow? Squrell PA
   denies every tool that its list does not name, so without the rule it never gets `use_app`. "Allow" still shows the card in the cases of
   UA-R25. **Recommended: yes.**
2. If the app is published again while your card waits, should VAM ask you again? The design does not say. Otherwise your
   yes could press a button that now does something else. **Recommended: yes.**
3. If you stop the agent while its press still waits in line, should the press be dropped? A press by you would start a
   new machine and run. For the agent, that would be a press after you said stop. **Recommended: yes, drop it.**
4. May an answer of `use_app` be longer than the agent's result limit, which is 16 KiB at most? The design gives the data alone
   16 KiB, and the buttons come on top. `read_threads` already works this way. **Recommended: yes.** VAM's own cuts
   (UA-R22, UA-R23, UA-R34) and the 60 KiB limit of one message still hold.
