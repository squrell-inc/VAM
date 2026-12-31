---
feature: agent-apps
code: UA
lane: feat/agent-apps
phase: UA3
title: Agents test apps on a copy
status: shipped   # 2026-12-24; UA-R58 waits for the nodes (vam-marketplace #41)
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: coordinator, under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T19:53Z
spec_page: https://claude.ai/artifact/Q3MsQ78ktzFkeojpqvRJkc
design: "https://claude.ai/artifact/QRVjNdymJnxpnSAWfaNnDo and design/agent-apps.md (sections 2 'One test', 4, 5, 6, 8)"
tracker: .cursor/workstreams/agent-apps.md
repos:
  - VAM               # the try_app tool in the guest, the page check in vam-doc, the agent's app guide
  - vam-marketplace   # Squrell PA's rule and guide (question 3), held until nodes are updated
new_routes: []
changed_routes: []
new_tools:
  - "`try_app` (approved in the design, section 4)"
id_range: UA3 uses UA-R41 to UA-R58 (UA2 has R18 to R40, UA4 has R61 to R77)
depends_on_specs:
  - agent-apps/1-button-settings.md (UA-R7 to UA-R13; the shared manifest and value checks)
  - page-apps/1-page-apps.md (AP-R10, AP-R11, AP-R15, AP-R27 to AP-R33, AP-R43)
  - page-protocol/3-blocks-compiler.md (the Blocks check and drawing)
  - read-anything/1-read-documents.md (RA-R10, the limits of the vam-doc child)
  - harness-pages/1-built-in-pages-skill.md (HP-R6, HP-R7, HP-R10)
  - harness-hardening/4-small-fixes.md (HH-R45, the `make` switch's answer)
locked_decisions_relied_on:
  - A page app's logic runs with no network and no secrets.
  - Permissions decide every tool call; the harness never loosens them.
  - An app may still be published untested (design question 5).
---

# UA3: Agents test apps on a copy

Notes: line numbers are VAM `fix/app-repairs` `3341220`. Handler run: `crates/vam-runtime/src/app_handler.rs`
`run_app_handler_in`, `spawn_and_capture`; folder rules: `landlock.rs` `for_roots`. Meaning of the logic's answer:
`crates/vam-orchestrator/src/app_call.rs` `interpret`; its input: `handler_stdin`. Check and drawing of an app page:
`page_publish.rs` `read_app_rendered`. Child process with limits: `docs.rs` `run_child`. Precedent for a built-in tool
that runs in the guest loop: `view_page` (`agent.rs:1590`). Guide: `crates/vam-orchestrator/skills/vam-pages/apps.md`.

"The copy" is a throwaway copy of the app folder. "A real press" is a call through `POST /v1/pages/{pageId}/calls`
or, from UA2, `use_app`. "Worked" means the logic answered `ok: true` in the agreed form.

## Intent

An agent presses the buttons of its app on a copy and sees what broke before it publishes. The app's real data is
never touched, and the guide no longer tells agents to delete it.

## Out of scope

- Pressing the real app (UA2). Anything in Squrell App (UA4). The ten-app test (UA5).
- Refusing to publish an untested app, or remembering between calls which buttons were tested (later).
- The publish-only rules on marks (UA-R1 to UA-R5) and the print style: `page_publish` stays their judge.
- A picture of the page, or clicks in a browser. "The page opens" means that it passes the check and can be drawn.
- Buttons for connected tools (`effects`). The data layer.

## Allowed routes

None. No new route, API field, vsock method or message between VAM and the machine.

## Requirements

### Who gets the tool

**UA-R41** WHEN a run's tools are put together THE SYSTEM SHALL offer the built-in tool `try_app` only if the agent's permissions allow it (`builtin:try_app`, decided like any built-in, class "changes only local files") and the run is also offered `page_publish` and `run`. So an agent for which `run` is denied, by a rule or by its default, never gets `try_app`, even with a rule that allows it, and VAM refuses such a call. Where `run` asks, `try_app` still follows its own rule and shows no card.
Proves: an-agent-that-may-not-publish-is-not-offered-the-app-test; an-agent-that-may-not-run-commands-tests-only-apps-made-of-files; Unproven (unit tests: vam-runtime offered with and without page_publish; vam-orchestrator allow, ask and deny of its own rule; `run` denied by a rule and by default, offer and call; `run` asks and `try_app` runs with no card)
Status: met

**UA-R42** WHEN a shared App has the switch `make` off, which today is always, THE SYSTEM SHALL refuse `try_app` with the answer `page_publish` gets (HH-R45).
Proves: Unproven (unit test: vam-orchestrator the `make` gate names both tools)
Status: met

**UA-R43** WHEN `try_app` is called THE SYSTEM SHALL check its `path` against the agent's file rules as a file read, as for `view_page`.
Proves: Unproven (unit test: vam-orchestrator a path rule that denies the read denies the test)
Status: met

### Input and the copy

**UA-R44** WHEN `try_app` is called THE SYSTEM SHALL take `path` (a `page.json` in a folder of the workspace, the same path rule as `page_publish` with kind `app`), `data` (`copy` or `empty`; left out means `copy`) and `presses` (0 to 40 of `{button, values}`; left out means none). A bad argument is a tool error that names it, and nothing runs.
Proves: Unproven (unit test: vam-runtime one case per argument)
Status: met

**UA-R45** WHEN the arguments are good THE SYSTEM SHALL copy the app folder as it is now in the machine, with files written in the same turn, to a new folder outside the workspace, and run everything there. With `data` `copy` the app's data folder and snapshot are copied too. With `empty` both are left out, as in a fresh copy of a template (AP-R43).
Proves: an-agent-tests-an-app-it-has-just-written; an-app-test-leaves-the-real-data-alone
Status: met

**UA-R46** WHEN VAM makes the copy THE SYSTEM SHALL copy only plain files and folders and never follow a link; the answer names up to 5 things it left out. It SHALL refuse before any press with `app_too_large` when the files without data are over 20 MiB, with `data_too_large` when the data is over 64 MiB (the text says to test with `empty`), and with `app_too_large` over 10,000 files.
Proves: Unproven (unit tests: vam-runtime a link to a file outside is not copied; each limit)
Status: met

**UA-R47** WHEN the logic of any app is running for a real press in the same machine THE SYSTEM SHALL wait for it before it copies, for at most 35 seconds, then answer `app_busy`. A real press that arrives during the copying waits for the copying only, never for the test. Copying takes at most 2 seconds, else it stops with `app_too_large`, so that the press stays inside the time VAM waits for it.
Proves: Unproven (unit tests: vam-runtime copy waits for a handler, a handler waits for a copy and not for the presses, both limits)
Status: met

### Each press

**UA-R48** WHEN `page.json` breaks a rule of the manifest check THE SYSTEM SHALL answer the same `manifest_invalid` text as `page_publish` and run nothing. One rule differs: the check and the drawing in a test accept a `timeoutSecs` up to 120, and the node's own limit is left to `page_publish`.
Proves: Unproven (unit test: vam-runtime same text as publish for a broken manifest; a `timeoutSecs` of 60 is checked and drawn)
Status: met

**UA-R49** WHEN a press is tested THE SYSTEM SHALL check and convert its values with the code a real press uses, and give one of these results: `worked` with the app's message; `value_refused` with the field and the message; `app_refused` with the app's code and message; `failed` with `handler_not_started` and the system's text (the command can't start), `handler_exit`, `handler_bad_output`, `output_too_large` or `input_too_large`; `timed_out`; `no_such_button` with the names that exist; `connected_tool` for a button in `effects`, which is not run. The next press always runs, on the data the last one left.
Proves: a-broken-button-shows-its-error-in-the-app-test; Unproven (unit test: vam-runtime one case per result, compared with `interpret`)
Status: met

**UA-R50** WHEN the logic runs in a test THE SYSTEM SHALL start it as for a real press (same command, input, user, limits, no internet, no secrets, and a snapshot written after a press that worked), with three differences: of the folders that a real press may write to, only `/dev` stays, and the workspace, `/work` and `/tmp` are replaced by the copy and a temp folder beside it, which `TMPDIR` names; `by` is `{"kind": "agent", "name": "<agent name>"}`; `callId` starts with `try_`. If the machine can't enforce the no-internet rule, the answer is `machine_unavailable` and nothing runs.
Proves: an-app-test-leaves-the-real-data-alone; Unproven (unit tests: vam-runtime a write by absolute path to the real data file, to the workspace and to /work is refused; no socket; the input's `by` and `callId`)
Status: met

**UA-R51** WHEN a test starts, and again after each press that worked and gave new data, THE SYSTEM SHALL check and draw the page with the data at that point, with the code VAM uses to open an app, and report `page` as `ok` or with the fault's text. A page fault doesn't stop the presses. The work runs in the limited `vam-doc` child, never inside the runtime. The child gets the program, the manifest and the data on its input and the copy's path, and may read from the copy only the files a publish would pin. A drawing over 5 seconds is a page fault. If the machine has no `vam-doc`, `page` is `not_checked`.
Proves: a-broken-button-shows-its-error-in-the-app-test; Unproven (unit tests: vam-doc the subcommand gives the same result as `read_app_rendered` for a good page, a missing field, a bad image and an image inside the data folder; vam-runtime no `vam-doc`)
Status: met

**UA-R52** WHEN 120 seconds have passed since the call started, or 10 seconds before the round's remaining step time ends if that is sooner, THE SYSTEM SHALL stop, whatever it is doing (waiting, copying, pressing or drawing), and still answer: the running press is `timed_out`, presses left over are `not_run` and drawings left over are `not_checked`. With less than 15 seconds left in the round it answers `no_time_left` and copies nothing. A press also keeps the app's own `timeoutSecs`.
Proves: Unproven (unit tests: vam-runtime total limit, step limit with earlier tools in the round, limit during a drawing, `timeoutSecs`)
Status: met

### The answer and what is left behind

**UA-R53** WHEN a test ends THE SYSTEM SHALL answer one JSON object: `page` for the first drawing; `presses` in order with button, result, message or error, and `page`; `notPressed`, the buttons in `actions` whose logic did not run in this call; and `state`, the data after the last press that worked, else the starting snapshot. A failed or timed-out press carries the last 1 KiB of the logic's error output.
Proves: a-broken-button-shows-its-error-in-the-app-test; an-agent-tests-an-app-it-has-just-written
Status: met

**UA-R54** WHEN the data is over 16 KiB as JSON THE SYSTEM SHALL give its first 16 KiB as text in `stateStart` with its full size, in place of `state`, and say that the copy is gone. The rest of the answer is at most 16 KiB: each app message is cut to 200 characters and each page fault to 1,000, a press repeats no `page` that equals the one before, and if that isn't enough, error output and then texts are dropped, from the last press back, and the answer says so.
Proves: Unproven (unit test: vam-runtime both limits; the answer stays valid JSON)
Status: met

**UA-R55** WHEN a test ends in any way, with an error, a stopped run or a timeout included, THE SYSTEM SHALL kill the process group of each press and delete the copy; the next test deletes what a crash left. A process that left its group keeps the limits of UA-R50. A test SHALL NOT write a `page_app_calls` row, an `appCalls` line on the receipt, a data checkpoint or a workspace file. The receipt lists the tool call like any other.
Proves: an-app-test-leaves-the-real-data-alone; Unproven (unit tests: vam-runtime copy gone after success, error, timeout and cancel; a left-over folder is removed; no checkpoint asked)
Status: met

### The guide

**UA-R56** WHEN an agent reads `apps.md` THE SYSTEM SHALL give, as step 2, testing with `try_app`: press every button with `data` `copy` (the starting data of a new app, today's data of an app in use), and with `empty` too if the app may start with no data; fix what failed or is in `notPressed`, and test again before publishing. If the agent has no `try_app`, it copies the app folder to `/tmp` and tests the handler there with `run`; with neither tool, it tells the person that the app is untested. The text that deletes `data/app.db` goes away, and no step deletes or rewrites data in the app folder. The new step takes no more bytes than the one it replaces.
Proves: Unproven (unit tests: `vam_pages_app_example_passes_the_checks`, extended: names `try_app`, holds no `rm`, step 2 is no longer than before; `vam_pages_stays_within_its_size` (existing))
Status: met

**UA-R57** WHEN `try_app` is offered THE SYSTEM SHALL describe it in at most 600 characters, with what it does, that real data is safe, and when to use it, and give it a worked example like the other built-ins.
Proves: Unproven (unit test: vam-runtime description length; `tool_examples` covers every built-in)
Status: met

### Squrell PA (only if question 3 is a yes)

**UA-R58** WHEN the nodes run a VAM with `try_app` THE SYSTEM SHALL ship a Squrell PA listing with the rule `builtin:try_app` allow, and a `squrell-pages` guide that tests with `try_app` in place of `run` and deletes no data. Until then the change waits unmerged: on an older node the guide would name a tool that isn't there.
Proves: Unproven (unit tests: vam-marketplace `tests/squrell-pa/listing.test.ts` the rule; `pages.test.ts` the guide)
Status: pending

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `an-agent-tests-an-app-it-has-just-written`: an app that was never published. In one turn the agent writes the
  files and calls `try_app` with `empty`, pressing one of two buttons. The answer has `worked`, the new data and the other button in `notPressed`. No app is in the list.
- `an-app-test-leaves-the-real-data-alone`: the owner presses Add in a published app (count 1). The agent tests Add on
  a copy (answer: count 2), and a second button that writes to the real data file by its full path (answer: refused). The owner presses again and gets count 2, not 3. The receipt has no `appCalls` line.
- `a-broken-button-shows-its-error-in-the-app-test`: four presses: one whose logic crashes (`failed`, with its error
  output), one with a bad value (`value_refused`), one that worked but dropped a field the page needs (`page` has the
  fault; the app has no `schema`, because with one a missing field is still drawn), and a good one.
- `an-agent-that-may-not-publish-is-not-offered-the-app-test`: the tools offered hold neither tool.
- `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` (replaced, FA-R126): `page_publish` and `try_app` are allowed and `run`
  is denied. The tools offered hold `page_publish` and not `try_app`.

## Delivery

- One pull request into VAM `feat/agent-apps`, after UA1 is merged there, and one into `vam-marketplace`
  `feat/agent-apps` that stays unmerged until nodes are updated (UA-R58). No CI on lanes: the thread runs the tests.
- It changes the guest: nodes need the new vamd **and** a rebuilt machine image (`vam-runtime`, `vam-doc`).
- The guest build leaves out the Blocks check on purpose. It goes into `vam-doc` as a new subcommand, so there is no
  new program to package. Tried here: the check and drawing build for the guest's target, add about 3.6 MB to a
  binary, and draw a 400-row to-do app in about 10 ms within the child's 256 MiB. Keep a large stack, as
  `page_clean::guarded` does. Not tried: a real microVM.
- First step, with no change in behaviour: move `interpret`'s reading of the logic's output and `handler_stdin` into
  `vam-spec`, beside the checks UA1 moves there, so a test and a real press can't drift apart.
- The test agent `agent-that-builds-apps` denies by default and has no rule for `run`. The new scenarios need an agent
  with rules for `run` (ask) and `try_app` (allow).
- A new built-in name touches: `reserved_builtin_tool_names`, `advertise.rs` (policy and list), `app_surface.rs`
  (`OWN_TOOLS`, `make`), `security.rs` (read rule), `tool_examples.rs`, and the lists in `thread_context.rs` and
  `bench_slice.rs`. A skill tool already named `try_app` would clash; none is in our marketplace.
- UA2 also edits `apps.md` (about 400 bytes). Whichever merges second checks the 8 KiB limit again.
- The drawing repeats the manifest check with the node's `timeoutSecs` limit (30 unless set), so the shared check must
  take the limit as an argument (UA-R48). `RunAppHandler` builds its fixed folder rules itself: a test needs its own.
- Stop kills only processes registered under the run's lease; handlers are not registered today (UA-R55).
- If the data layer lane is released first, it makes the one-line guide fix itself.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | HP-R6 (harness-pages) | A | coordinator 2026-12-24 19:53Z | | The guide tests with `try_app` on a copy; `run` is only the fallback (UA-R56). Same row to add there. |
| 2026-12-24 | RA-R10, RA-R16 (read-anything) | B | coordinator 2026-12-24 19:53Z (question 1) | | `vam-doc` gains a subcommand that checks and draws an app page (UA-R51). Same row to add there. |
| 2026-12-24 | HH-R45 (harness-hardening) | B | coordinator 2026-12-24 19:53Z | | `make` off also refuses `try_app` (UA-R42; design section 5). Same row to add there. |
| 2026-12-24 | UA-R13 (agent-apps) | A | coordinator 2026-12-24 19:53Z | | `by` with kind `agent` is also sent by a test (UA-R50), so by UA2 or UA3, whichever comes first. |
| 2026-12-29 | UA-R44 | A | coordinator 2026-12-29 11:36Z | #623 | `try_app` takes only `page.json` until FA4; an app made of files is refused (FA-R49). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | UA-R44, UA-R46 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | `path` may be `app.blocks`, `data` may be `sample`; of a small app's data only `app.db` and its helper files are copied (FA-R90, FA-R93) |
| 2026-12-29 | UA-R45, UA-R48, UA-R50 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | For small apps: the files are read, not copied; `page_refused:` in place of `manifest_invalid`; the core under its own locks, with no `by` or `callId` (FA-R90, FA-R91, FA-R97) |
| 2026-12-29 | UA-R49, UA-R51, UA-R53, UA-R54 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | For small apps: the core's codes, with up to 1,000 characters; all faults of FA-R34, for which `vam-doc` gets names, lines and columns; `changes` in the answer (FA-R92, FA-R95, FA-R96) |
| 2026-12-29 | UA-R56 | A | coordinator 2026-12-29 12:03Z | | Its text for `apps.md` now stands in `old-apps.md`. What holds for small apps too is also in the new `apps.md` (FA-R104, FA-R105, `full-apps/4-agents-test-and-use.md`) |
| 2026-12-29 | UA-R41 | B | coordinator 2026-12-29 12:18Z | | `try_app` needs `run` only for an app with `page.json` (FA-R126). `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` is replaced by `an-agent-that-may-not-run-commands-tests-only-apps-made-of-files` |
| 2026-12-30 | UA-R45 | B | coordinator for Roshan | | No `copy` of data for a linked folder (team-apps TA-R134) |

## Questions to the owner

Answered by the coordinator under Roshan's delegation, 2026-12-24 19:53Z: yes to all six, with one limit on 2: where
`run` is denied, `try_app` isn't offered either, because it also runs code (UA-R41).

1. May the page check go into `vam-doc`, the document reader already in every machine? The design says that the test
   draws the page inside the machine, but the page check is not in the machine today. **Recommended: yes.** It adds
   about 3.6 MB and needs a rebuilt machine image. If no, a test presses the buttons but can't say if the page opens.
2. May an agent whose `run` tool needs approval test apps without asking? The logic it wrote then runs without a yes,
   but with no internet, no secrets and no way to write to the workspace. **Recommended: yes.** A separate rule
   on `try_app` can still deny it or make it ask. If no, `try_app` follows the rule for `run`.
3. May this phase change Squrell PA's listing: allow `try_app`, and test with it in its guide? Its list of tools is
   closed, so without a rule it never gets the new tool, and today you approve each of its test commands.
   **Recommended: yes**, held until the nodes are updated.
4. The design says that a cut answer names the file with the rest. After a test the copy is gone, so there is no such
   file. May a test only say how big the data was? **Recommended: yes.** The agent can test with `empty`.
5. The design scans text from an app like text from connected apps. May a test skip that? It runs inside the machine,
   where the agent can read the same files unscanned today. **Recommended: yes.** `use_app` (UA2) still scans.
6. May a test refuse in three cases the design doesn't name: an app over 20 MiB without its data (the publish limit) or
   over 10,000 files, a real press still running after 35 seconds (`app_busy`), and too little time left in the
   agent's step (`no_time_left`)? **Recommended: yes.** Without them a test could end the agent's whole run.
