---
feature: gap-notes
code: GN
lane: feat/gap-notes
phase: GN3
title: Capability map
status: shipped
shipped: 2026-12-11
approved_by: coordinator for Roshan (Roshan 2026-12-10 03:53Z allows the coordinator to approve), 2026-12-10 23:37Z; questions 1-4 yes; GN3b tracked as follow-up
approved_at: 2026-12-10
design: design/gap-notes.md (section 4 "Capability map (GN3)", 5, 6 row "Capability map over 1.5 KB", 8 row GN3, 9 question 5)
tracker: .cursor/workstreams/gap-notes.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Harness decision 3: a lever ships off and a profile turns it on only after a benchmark row. GN3 ships `context.capabilityMap` off and changes no profile.
  - Harness decision 6, the harness never loosens security: the map is presentation only; Cedar, the tool catalog and every gate stay as they are, and a line in the map grants nothing.
  - Harness decision 9, ledger and memory rule (N0): the map is host truth built by vamd, never memory facts and never model text.
  - HB2 / HB-R15: the system prompt has a fixed part and a per-run part; per-run sections go in the per-run part so the fixed part stays cacheable.
  - Host-only run inputs are the host's alone: a caller's value is dropped before anything reads it (MPB-R18 for `hook_context`, AS-R16 and AS-R30 for `surface` and `surface_note`).
  - App runs may not send `inputs.harness` (`app_runs::plan_surface`); an App run gets levers only from its profile.
---

# GN3: Capability map

Notes: line numbers are VAM `feat/gap-notes` at `2d67357f`.

## Intent

With the lever `context.capabilityMap` on, vamd builds a short, true list of what the agent can
make, hand over or get fixed in this task, and what is not here, from host facts it already holds
at run start. The guest shows it under `## What you can do here` in the per-run system block. The
map is frozen for the run, holds no person data and no model text, and grants nothing. With the
lever off (the default, until a paid benchmark row) nothing changes: no input, no section, the
same prompt byte for byte.

## Facts on hand at run start

vamd stamps host-only inputs in `api/run_start.rs::start_run`. The map is built after the memory
kinds and tags are stamped (about line 806 to 810) and before `spec_json` is taken and the spec is
persisted (about line 818). At that point:

| Fact | On hand? | Where |
|---|---|---|
| The resolved harness, so the lever and `human.proposeChange` | yes | `run_context::resolve_harness` (about line 744), on `spec.inputs.harness` |
| The App switches of a shared-App run (`delegate`, `ask_person`, `make`, `approvals`, `memory`) | yes | `surface_plan` from `app_runs::plan_surface` (about line 421) |
| `delegate_run` offered, and whether the run may hand off | yes | `delegation::offers(agent.permissions)`, `delegation::may_hand_off` (about lines 774, 787) |
| The agents the person may hand work to (at most `MAX_AGENTS` = 5, URN and label) | yes | `delegation::agent_list`, input `delegate_agents` (about line 784) |
| The memory kinds offered (`run`, `agents`, `personal`, `space`) | yes | `memory_tool::offer`, input `memory_kinds` (about line 806) |
| `ask_person` offered (an exact `ask` rule on `builtin:ask_person`) | yes | `ask_person::offers(agent.permissions)` |
| An explicit allow or ask rule on `builtin:page_publish` | yes | the agent's permissions (same check shape as `delegation::offers`) |
| Web on or off for the agent | yes | `web_admission::agent_web_enabled(&agent)` |
| The people tagged in the message | yes, not used | `mentions::people_for` (person data, kept out of the map) |
| The run's offered tool catalog and advertised tool names | **no** | built at session boot in `manager.rs` (about lines 1414 to 1496), then narrowed by the session's policy |
| Whether `page_publish` is offered under a default (no explicit rule) or a legacy policy | **no** | decided with the catalog at session boot |
| Run code, files, image-gated tools, a web broker's tools | **no** | `session::gate_image_tools` and hosted entries, at session boot |
| The skills' declared connectors and whether this person connected them | **no** | skill cards are seeded at session boot (`skill_cards::seed_session`) |
| Missing **optional** secrets | **no** | admission (`api/mod.rs::admit_run_secret_requirements`, about line 2576) works out the statuses but keeps only the refusal |
| Missing **required** secrets | never true | admission refuses the run, so a started run never lacks one |

The first cut uses only the "yes" rows. A line whose fact is not on hand is left out; under-claiming
is safe, over-claiming is not.

## Out of scope

- "Can do with a fix" lines for connectors the run's skills name that the person has not connected,
  and for missing optional secrets (tracked follow-up, GN3b: needs the skill cards or the secret
  statuses at run start, or the map built at session boot).
- "Not here" for run code and files, and "Make" for agents that get `page_publish` from a default
  rule (tracked follow-up with GN3b: needs the session's catalog).
- Turning the lever on in any profile, or changing a profile's digest. One paid benchmark row on
  Haiku 5.5, run by Roshan on his Mac, decides the default later (design question 5).
- Any new route, proto message, table, event or receipt field. Any Cedar, catalog or gate change.
- `note_gap` (GN4) and task-only public sites (GN5).
- Rewriting the map mid-run after a fix is approved.

## Allowed routes

None new. Existing: `POST /v1/runs` (the map is stamped inside it), `GET /v1/runs/{id}/receipt`
(the existing `harness` block shows the lever when a caller turned it on).

## Requirements

**GN-R26.** WHEN the harness is resolved THE SYSTEM SHALL accept a lever `context.capabilityMap`
(bool, default `false`, settable like `context.recallFromLog`), and SHALL leave it out of the
harness record while it is `false`, so the base digest does not move and a guest built before GN3
(whose `Context` denies unknown fields) still reads the record during a vamd-first rollout.
Proves: unit tests in `crates/vam-spec/src/harness.rs`: `capability_map_is_recorded_only_when_on` (new) and `base_digest_is_the_published_one` (unchanged digest).
Status: met

**GN-R27.** WHEN the lever is off THE SYSTEM SHALL put no `capability_map` input on the run, drop
any caller value of it, and render no `## What you can do here` section, so the per-run block is
byte for byte what it is today.
Proves: with-the-lever-off-there-is-no-capability-map (new); unit test `no_map_input_leaves_the_per_run_block_unchanged` (new) in `crates/vam-runtime/src/instruction.rs`.
Status: met

**GN-R28.** WHEN a run request carries `inputs.capability_map` THE SYSTEM SHALL remove it at the
start of `start_run`, before anything reads the inputs (as `hook_context::remove_caller_value`), and
`capability_map` SHALL be in `run_context::HOST_INPUT_FIELDS` so a strict playbook input schema does
not reject the run for it; a steer cannot carry it (`inbox::foreign_input` already refuses it).
Proves: with-the-lever-off-there-is-no-capability-map (caller value with lever off); the-capability-map-rides-in-the-per-run-block (caller text absent with lever on).
Status: met

**GN-R29.** WHEN the lever is on THE SYSTEM SHALL build the map once in `start_run`, after the
memory kinds and tags are stamped and before the spec is persisted, only from the facts marked
"yes" in "Facts on hand at run start", and write it as the string input `capability_map` on the
stored run spec; WHEN no line is true THE SYSTEM SHALL write no input.
Proves: the-capability-map-rides-in-the-per-run-block (new); unit tests in the vamd builder module `crates/vam-orchestrator/src/capability_map.rs` (new): `an_empty_map_writes_no_input`.
Status: met

**GN-R30.** WHEN the agent's permissions name `builtin:page_publish` with allow or ask and the App's
`make` switch is not off THE SYSTEM SHALL add the line "Make: cards, documents, decks and apps with
page_publish."; otherwise no Make line.
Proves: unit test `make_needs_an_explicit_rule_and_make_on` (new) in `capability_map.rs`.
Status: met

**GN-R31.** WHEN `delegate_run` is offered, the run may hand off and the App's `delegate` switch is
not off THE SYSTEM SHALL add "Hand over: Agents you can hand work to: N." with N the number of
agents in `delegate_agents`, followed by " Ask memory kind agents for the list." only when the
`agents` memory kind is offered; WHEN `ask_person` is offered and the App's `ask_person` switch is
not off THE SYSTEM SHALL add "Hand over: You can ask a person in your organisation with ask_person."
Proves: the-capability-map-rides-in-the-per-run-block (one agent that delegates, one that asks colleagues); unit test `hand_over_lines_follow_the_offers` (new).
Status: met

**GN-R32.** WHEN `human.proposeChange` is on in the resolved harness and the App does not set
`approvals: deny` THE SYSTEM SHALL add "Can do with a fix: propose_change asks for a change."; the
first cut adds no connector or secret lines (see Out of scope).
Proves: unit test `fix_line_only_with_propose_change` (new).
Status: met

**GN-R33.** THE SYSTEM SHALL add one "Not here:" line listing, in this fixed order, only the families
whose absence is certain at run start: `web` (web off for the agent), `pages` (App `make` off),
`hand-over` (no `delegate_run` offer, no hand-off allowed, or App `delegate` off), `ask a person`
(no `ask_person` offer or App `ask_person` off); with none of them, no line.
Proves: a-plain-agents-capability-map-says-what-is-not-here (new); unit test `not_here_lists_only_certain_families` (new).
Status: met

**GN-R34.** WHEN a shared App's switches are stamped THE SYSTEM SHALL build the map from the
narrowed switches, so a switch that is off removes its positive line and adds its family to "Not
here", and SHALL not repeat the sentences of `surface_note` (`## This chat`).
Proves: unit test `app_switches_narrow_the_map` (new). Unproven in e2e: App runs cannot send `inputs.harness`, and no profile turns the lever on.
Status: met

**GN-R35.** WHEN the map would be over 1,536 bytes THE SYSTEM SHALL drop whole lines from the end
("Not here" first, then "Can do with a fix", then the hand-over lines), never cutting a line, until
it fits.
Proves: unit test `an_oversized_map_drops_whole_lines_from_the_end` (new).
Status: met

**GN-R36.** THE SYSTEM SHALL build every line from fixed sentences, a count and fixed family names
only: no agent label or URN, no person's name, id or email (tags included), no skill, tool or
broker text, and no model or guest text.
Proves: the-capability-map-rides-in-the-per-run-block (map lacks the delegate agent's label); unit test `the_map_holds_no_names_or_free_text` (new).
Status: met

**GN-R37.** WHEN a task resumes (after an approval, a gate or a crash) THE SYSTEM SHALL give it the
`capability_map` from the stored run spec and SHALL not build the map again, so a fix approved
mid-run does not rewrite it.
Proves: the-capability-map-stays-the-same-after-an-approval (new); unit test `a_resumed_task_keeps_the_stored_map` (new).
Status: met

**GN-R38.** WHEN the guest's inputs carry a non-empty `capability_map` THE SYSTEM SHALL render, in
the per-run part only, "\n\n## What you can do here\nHost facts for this task. They grant nothing;
every call is still checked.\n" followed by the map text, after `## Pinned context` and `## This
chat` and before `## Memory`.
Proves: the-capability-map-rides-in-the-per-run-block (second system message has it, first lacks it); unit test `capability_map_section_sits_before_the_memory_map` (new) in `instruction.rs`.
Status: met

**GN-R39.** WHILE a map is on the run THE SYSTEM SHALL leave the tool catalog, Cedar policy and
gates unchanged: the same tools are offered with the lever on and off, and no host code but the
builder and the guest section reads `capability_map`.
Proves: the-capability-map-rides-in-the-per-run-block (mock `offersTool` delegate_run in both runs); with-the-lever-off-there-is-no-capability-map.
Status: met

**GN-R40.** WHEN a caller turned the lever on THE SYSTEM SHALL show it on the receipt only through
the existing `harness.overrides` (`context.capabilityMap: true`), with the map itself on the stored
run spec's inputs; no new receipt field.
Proves: the-capability-map-rides-in-the-per-run-block (receipt `harness.overrides.context.capabilityMap` true); with-the-lever-off-there-is-no-capability-map (`harness.overrides` absent).
Status: met

## Scenarios (new, `e2e/scenarios/`, all `needs: process`, `status: pending`)

The mock cannot read the prompt, so these use the mock rules `systemAt` (index 0 static, index 1
per-run), `systemContains` and `offersTool`, as `the-pinned-brief-rides-in-the-second-system-message`
does. The lever is turned on with `chat: { harness: { context: { capabilityMap: true } } }`.

| Scenario | Shape |
|---|---|
| `the-capability-map-rides-in-the-per-run-block` | `agent-that-delegates` with the lever on and a caller `inputs.capability_map: "FORGED"`: system index 1 contains "## What you can do here" and "Agents you can hand work to:", index 0 lacks them, neither has "FORGED" or the other agent's label; `offersTool: delegate_run`; receipt `harness.overrides.context.capabilityMap` true. Second chat with `agent-that-asks-colleagues`: index 1 contains "You can ask a person in your organisation". |
| `with-the-lever-off-there-is-no-capability-map` | Same agent, no lever, caller sends `inputs.capability_map`: no system message contains "## What you can do here"; `offersTool: delegate_run` still holds; receipt `harness.overrides` absent. |
| `a-plain-agents-capability-map-says-what-is-not-here` | `agent-with-builtins` (no web, no delegate, no ask_person) with the lever on: index 1 contains "Not here: web" and "hand-over" and lacks "Hand over:". |
| `the-capability-map-stays-the-same-after-an-approval` | `agent-that-delegates` (ask rule), lever on: first step calls `delegate_run`, `approve: latest`; the resumed step's index 1 still contains the same "Agents you can hand work to:" line. |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | GN-R30, R32, R33 | A | coordinator 2026-12-10 23:37Z | spec | Design section 4 lists "Can do with a fix" for missing connectors and secrets, "Make" when `page_publish` is offered, and "Not here" for run code and files. Those facts are not on hand at run start (catalog and skill cards are built at session boot; required secrets refuse the run). The first cut keeps only lines from facts on hand; the rest is follow-up GN3b. |
| 2026-12-29 | GN-R30 | B | coordinator 2026-12-29 12:18Z | | The "Make" line also without a rule, as "Make: apps with page_publish." where only apps give the tool; the full "Make" line also shows without a rule when the default or an old policy allows or asks (FA-R131) |
