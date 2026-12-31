---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA8 (size M)
title: Proof, speed, real machines and a real model
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:50Z
spec_page: https://claude.ai/artifact/2J5Y1uqBvZDVWaMeiT69cn
design: "design/full-apps-small-app.md (approved 2026-12-29), its speed goals; design/full-apps-many-screens.md (approved 2026-12-30), sections 6 and 8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, Squrell-App]
new_routes: []
changed_routes: []
changed_internal_messages: []
new_dependencies: []
paid_test: "at most 3 USD, once, from the 10 USD for all paid tests of rc.12"
changed_requirements: []
id_range: FA8 uses FA-R420 to FA-R434 (FA-R435 to FA-R439 stay free)
depends_on_specs:
  - all other specs in full-apps, in both repos
locked_decisions_relied_on:
  - The core is started for each request. It is kept running only if this phase misses a goal.
  - CI runs for releases, or on Roshan's word (his message of 2026-12-30 19:08Z allows GitHub's machines for this).
---

# FA8: Proof

## Intent

Before rc.12, show on real small machines that apps with many screens are fast and safe, and that a real model can write one.

## Out of scope

- New features. Speed of anything but apps. Numbers from Roshan's own server: they come when he installs rc.12.

## Allowed routes

None.

## Requirements

### Speed

**FA-R420** THE SYSTEM SHALL measure with one script that a person can run again, on a node with real small machines, the example CRM with 5,000 people and 20,000 notes, each step 40 times, and write the middle value and the slow end (95 of 100 are faster) into `e2e/results/`:

| Step | Goal, middle | Slow end |
|---|---|---|
| Open the app while its machine is awake | 0.1 s | 0.2 s |
| Change the screen | 0.2 s | 0.4 s |
| A press with SQL, with JavaScript | 0.2 s | 0.4 s |
| First click after the machine slept | 0.5 s | 1 s |

Time counts in VAM, from the request to the answer. The time until the browser shows it is measured apart.
Proves: the results file; by hand
Status: pending

**FA-R421** WHEN a middle value misses its goal THE SYSTEM SHALL say where the time went (line, start of the machine, core, drawing, checking), and take these steps in this order, measuring after each. Before the release it takes them only until the value is under twice the goal; the rest is named in the release note and mended after. If all allowed steps leave it at twice the goal or more, the coordinator decides: the core in the ready-made start image; drawing and checks kept for a version that didn't change; the core kept running between requests while an app is open; ready-made machines. The third and fourth need the coordinator's yes first, because they change a decision.
Proves: the results file
Status: met

**FA-R422** THE SYSTEM SHALL also measure, without goals: four apps in use at once; a press while the machine wakes; a message to the agent and an upload while an app is open; publishing an app of 40 screens; the first start after the company's rules changed; the memory of a machine with an app open.
Proves: the results file
Status: met

**FA-R423** WHEN GitHub's machines give the numbers THE SYSTEM SHALL say so beside them, with their size, because the person's server may be faster or slower, and give one command that measures there.
Proves: the results file; the runbook in `docs/`
Status: pending (the numbers say so; the command has not been run with an installed kit)

### Real machines

**FA-R424** THE SYSTEM SHALL run the scenarios that need a real small machine and mark FA-R42, FA-R72, FA-R97, FA-R152 and FA-R156 as met or not: `an-app-made-of-files-works-on-a-microvm`, grown by an app with screens and JavaScript, and two new ones for FA9: the company's rules change between two messages, and while a run waits for a yes, with `VAMD_SUSPEND_BETWEEN_RUNS` on.
Proves: an-app-made-of-files-works-on-a-microvm; a-kept-machine-gets-the-new-rules; a-waiting-run-gets-the-new-rules
Status: met

**FA-R425** WHEN logic tries to leave the core on a real machine THE SYSTEM SHALL show that the locks hold: no file but the app's data, no network, no other process, for SQL, for JavaScript, and for a stand-in program in the core's place.
Proves: an-app-made-of-files-works-on-a-microvm; Unproven (guest tests of `core_run.rs` on the same machine)
Status: met

**FA-R426** THE SYSTEM SHALL run once on the finished lane what no phase ran: `vam-orchestrator`'s integration tests, all process scenarios, the static build of the core for both processors, and Squrell App's tests in the browser.
Proves: the run's log, named in the release pull request
Status: pending

**FA-R427** THE SYSTEM SHALL run Squrell App's `e2e/full-apps.live.spec.ts` and `e2e/full-apps-screens.live.spec.ts` once against a real node.
Proves: the run's log
Status: met

### A real model

**FA-R428** WHEN the paid test runs THE SYSTEM SHALL give a real agent on a real node this one message, with no help after it: "Build me a small CRM: people with their companies and notes, deals that go from Lead to Offer to Won or Lost, a report of won deals by month, and a search. Make it look good." It runs at most three times, twice with Claude Sonnet 5.6 and once with a cheaper model.
Proves: the results file, with the files that the model wrote
Status: pending

**FA-R429** THE SYSTEM SHALL judge each run by a fixed list that a script checks: published; at least four screens and all reached; search finds a person; a note is added; a deal moves and a forbidden step is refused; a report with months; own design without a fault; every delete asks first; at most three publishes. A person or a model looks at pictures of all screens in light and dark. Passed: at least two of three runs meet everything but one point each.
Proves: the results file
Status: pending

**FA-R430** THE SYSTEM SHALL spend at most 3 USD on it, all runs together, from the 10 USD that all paid tests of rc.12 share. The runs go one after another. The script reads the cost from VAM's own records every 10 seconds and stops the run at 0.90 USD, so that a call that is still out can't pass 1 USD by much. It starts the next one only if what is left covers 1 USD. `--max-usd` of today's bench is not enough, because it looks only after a run has ended. A free run with a scripted model goes first, so that no money is spent on a broken setup.
Proves: the results file, with the cost that VAM's own records give
Status: pending

**FA-R434** WHILE the repository's key for paid credits is refused THE SYSTEM SHALL run what the Token Pass key allows, which `bench.yml` takes only for its four models:

| Part | Key | Now |
|---|---|---|
| The free run with a scripted model | None | Can run |
| The run with the cheaper model, here GLM 5.3 | Token Pass | Can run |
| The two runs with Claude Sonnet 5.6 | Paid credits | Wait until Roshan renews the key |

The pass's use is shown apart, and its price in VAM's records still counts towards the 3 USD. No other model takes the place of Sonnet. If the key isn't renewed before rc.12, FA-R428 and FA-R429 stay open, with the result of the one run beside them.
Proves: the results file
Status: pending

**FA-R431** WHEN a run fails because the guide or a fault text misled the model THE SYSTEM SHALL mend that text and say so. Another paid run follows only if the 3 USD allow it. Else the result is reported as it is.
Proves: the results file
Status: pending

### Before the release

**FA-R432** THE SYSTEM SHALL go through every line under "Follow-ups" in the tracker that says "decide before", "for FA8" or "for the release", and give each an answer or an owner, and the text for the release note.
Proves: the tracker
Status: met

**FA-R433** WHEN something can't be run THE SYSTEM SHALL say so in the results and in the release note, and never write a requirement as met.
Proves: the tracker and the spec files
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| an-app-made-of-files-works-on-a-microvm | FA-R424, FA-R425 |
| a-kept-machine-gets-the-new-rules | FA-R424 |
| a-waiting-run-gets-the-new-rules | FA-R424 |

## Safety

- The paid run uses the way of `bench.yml`: started by hand, the key only in one step, results searched for keys before they are kept.
- The test data is made up.

## Delivery

- The script and the task can be written as soon as FA16 is in the lane, the speed part already after FA11.
- The paid task needs a new version of the set in `e2e/task-sets.yaml`, and the script that stops a running run.
- GitHub's machines have what small machines need (KVM), as `bench.yml` uses today.
- Runs on GitHub: one for speed and scenarios, one more after a fix, one for the paid test. More only after a new thought about the cause.

## Hand-offs

- **The release**: the results, the release note's text, and what is still open.
- **Roshan**: one command for his own server.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
