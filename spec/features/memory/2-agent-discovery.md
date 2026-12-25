---
feature: memory
code: MD
lane: memory
phase: M2
title: Agent discovery
status: shipped
shipped_on: 2026-12-07 (release PR to main)
approved_by: orchestrator on Roshan's behalf (fast-track instruction, 2026-12-07)
approved_on: 2026-12-07
design: design/memory.md (sections 2, 3, 4, 5, 6, 7, 8 row M2, 9 D1 to D4)
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 15, layer rule: the agents kind is answered by vamd; the guest only forwards the call.
  - Agent-runtime 24, self-knowledge is served live: the catalog and access are read at answer time, no stored copy (D1).
  - Memory tracker 2, no new API route, proto change or card type.
  - Memory tracker 3, hidden agents look exactly like agents that do not exist.
  - Memory tracker 4, delegate_run accepts any usable agent (scope Q3, Roshan 2026-12-07); hint count is one constant, 20 until D2 is answered.
  - Agent access Hidden / Visible / Usable, read per agent with agent_access (agent-access tracker A1, A8; PA3 locked 6, 7).
  - PA-R204 as amended by DS-R1 decides which runs may hand off; PA-R205 to PA-R209 unchanged.
---

# M2: Agent discovery

Notes: line numbers are `feat/memory` at `111af33`. Builds on M1 (`1-context-contract.md`).
Error codes are typed tool-error prefixes, as in PA3.

## Intent

The model can find any agent the person may use, with its description, by calling `memory` with
`kind: agents`. `delegate_run` then takes any URN, the host checks decide as today, and the
approval card names a found agent by its display name.

## Out of scope

- A `request_access` tool (D3), host logic to pick among several fits (D4), remembered picks.
- Marketplace agents not yet installed, extra agent fields, a search index, meaning-based search.
- The Squrell PA listing, marketplace CI and developer docs (M3).
- Any change to the run-source rule, the delegation limits or the report path.
- New routes, tables, columns, proto messages or cards.

## Requirements

**MD-R1** WHEN a session starts THE SYSTEM SHALL show the `agents` kind (in the tool's `kind` values
and the map) only where `delegate_run`
is offered (PA-R201) and the run may hand off (PA-R204 as amended by DS-R1: a person's run or
exactly a schedule run, not a shared App's run).
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work, a-delegated-agent-cannot-discover-agents
Status: met

**MD-R2** WHEN `memory` is called with `kind: agents` in any other run (no opt-in rule, a child,
report or other trigger run, a shared App run) THE SYSTEM SHALL answer `memory_kind_unavailable:`
and read nothing, checked again by vamd from the leased run (this replaces MC-R15's "in M1, always").
Proves: a-delegated-agent-cannot-discover-agents; Unproven (unit test: vam-orchestrator::memory_tool::agents_kind_is_unavailable_where_the_run_may_not_hand_off)
Status: met

**MD-R3** WHEN vamd answers `kind: agents` THE SYSTEM SHALL take the person and the org-admin flag
from the leased run, never from the arguments, and read the catalog live: released agents and the
person's own agents, the run's own agent left out.
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work; Unproven (unit test: vam-orchestrator::memory_tool::agents_reads_released_and_own_and_leaves_out_the_caller)
Status: met

**MD-R4** WHEN vamd ranks agents for a query THE SYSTEM SHALL split the query and the fields into words
(case ignored, split on anything not a letter or digit), score 2 for each query word found in the
name or role and 1 for each found only in the description or a skill name, break ties by the person's most recent run (today's
`agent_list` order, `delegation.rs:368-374`), and return no agent that matches no query word.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::name_and_role_rank_above_description_and_skills)
Status: met

**MD-R5** WHEN vamd builds the answer THE SYSTEM SHALL read access per agent at answer time
(`agent_access`) and drop every Hidden agent before ranking, counting or `more`, so an answer with
only hidden matches equals `{"agents":[],"more":false}`, the answer for no match.
Proves: agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request; Unproven (unit test: vam-orchestrator::memory_tool::hidden_agents_are_never_counted)
Status: met

**MD-R6** WHEN an agent is Usable for the person THE SYSTEM SHALL give it `access: "usable"`; when
it is Visible with a Pending live request, `"requested"`; when it is otherwise Visible, `"request"`.
Proves: agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request
Status: met

**MD-R7** WHEN vamd returns agents THE SYSTEM SHALL answer `{"agents": [{"urn", "name", "role",
"description", "access"}], "more": true | false}`, at most `limit` items (default 5), each
`description` the first 300 chars, and `more` true only when further non-hidden matches were left out.
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work; Unproven (unit test: vam-orchestrator::memory_tool::descriptions_are_cut_at_300_chars)
Status: met

**MD-R8** WHEN the answer would pass 4 KB THE SYSTEM SHALL drop whole agents from the end until it
fits and set `more` to true.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::the_answer_drops_whole_agents_to_fit_4_kb)
Status: met

**MD-R9** WHEN the agents answer reaches the model THE SYSTEM SHALL fence it as data, as MCP results
are fenced (AR-0.6).
Proves: Unproven (unit test: vam-runtime::agent::memory_agents_result_is_fenced)
Status: met

**MD-R10** WHEN the host tool call for `kind: agents` fails for any reason, a timeout included, THE SYSTEM SHALL answer
`memory_unavailable:` and the run kind keeps working.
Proves: Unproven (unit test: vam-runtime::memory::host_failure_is_unavailable_and_run_kind_still_works)
Status: met

**MD-R11** WHEN vamd issues a receipt for a run that called `kind: agents` THE SYSTEM SHALL add to
the `memory` block an `agents` array of the URNs the agents kind returned, each once, in the order
first returned, beside `reads` (MC-R13), and never the query; both are taken from what vamd itself
answered, never from text the guest wrote.
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work; Unproven (unit test: vam-orchestrator::receipt::the_memory_block_lists_the_returned_agent_urns)
Status: met

**MD-R12** WHEN `delegate_run` is offered THE SYSTEM SHALL drop the `enum` on `agentUrn`
(`skills.rs:606-607`) and accept any URN, leaving PA-R205 to PA-R209 to decide it unchanged.
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work, a-delegation-to-an-agent-the-member-may-not-use-is-refused (existing, stays green)
Status: met

**MD-R13** WHEN `delegate_run` is offered THE SYSTEM SHALL list in its description the hint agents
(recently used, at most `delegation::MAX_AGENTS`, which is 5 (D2, Roshan 2026-12-07)) and, when
`memory` can look up agents in the run, say "find others with memory" (tool-use TU-R208).
Proves: Unproven (unit test: vam-runtime::skills::delegate_run_lists_hints_and_points_to_memory, vam-orchestrator::delegation::agent_list_leaves_out_the_caller_and_stops_at_max_agents, existing, stays green)
Status: met

**MD-R14** WHEN the approval card for `delegate_run` names an agent that is not in the hint list
THE SYSTEM SHALL show the display name from an access-checked read when the agent is Usable for
the person, and only the URN otherwise (Visible, Hidden or missing; the call is then refused by
PA-R206 or PA-R207).
Proves: the-assistant-finds-a-new-agent-with-memory-and-hands-it-work; Unproven (unit test: vam-orchestrator::delegation::approval_label_comes_from_an_access_checked_read)
Status: met

**MD-R15** WHEN the agents kind is offered THE SYSTEM SHALL add to the map section, after the run
lines, the agents lines of design §2:

```text
- agents: the agents of your organisation. usable = you may hand work to it
  with delegate_run. request = the person cannot use it yet: tell them to open
  it in Squrell and press Request access. requested = their request waits.
  If more than one agent fits, ask the person which one. Never guess.
```

Proves: Unproven (unit test: vam-runtime::instruction::memory_map_section_follows_the_offered_kinds)
Status: met

**MD-R16** WHEN M2 ships THE SYSTEM SHALL describe the agents kind in
`docs/src/content/docs/runtime/tools.md` and that `delegate_run` takes any URN (Delegating to
another agent), and record the PA-R201 amendment in the spec changes table of
`spec/features/primary-agent/3-delegation.md`.
Proves: Unproven (docs only; the docs build checks the page)
Status: met

## Scenarios to add (pending)

- `the-assistant-finds-a-new-agent-with-memory-and-hands-it-work`: given a member, an assistant
  with `builtin:delegate_run: ask` and more than `MAX_AGENTS` usable agents, the target released
  last and never run by the member (so not in the hint list); when the mock model calls `memory`
  `{kind: agents, query}` naming the target's role, then `delegate_run` with the returned URN;
  then the answer lists the target as `usable` with its description, the card names it by display
  name, the child starts, and the receipt's `memory` block counts one agents read and the URN.
- `agent-discovery-hides-restricted-agents-and-marks-the-ones-to-request`: a restricted agent, an
  `(org, approval)` agent and the same with a pending request, all matching the query; the answer
  holds `request` and `requested` rows and no hidden row, and a query matching only the hidden
  agent answers `{"agents":[],"more":false}`.
- `a-delegated-agent-cannot-discover-agents`: in a child run of an agent that also opts in, a
  `kind: agents` call answers `memory_kind_unavailable:`.

## Build notes (no behaviour change)

- Same read-only host tool shape as `notifications_tool.rs`; the run kind stays in the VM (M1).
- Ranking reuses `agent_list`'s candidate query for the tie order; access through
  `agent_access::agent_access`, so Pending maps from `LiveState::Pending` (`agent_access.rs:193`).
- `get_agent_record_visible` admits Usable agents only (`catalog.rs:989`, `require_usable`), so the
  hint list stays usable agents. The card label read for a found agent needs the Hidden / Visible
  split from `agent_access`; `approval_message` (`delegation.rs:446`) today reads only the hint list.
- Hint count: keep `MAX_AGENTS` (`delegation.rs:41`) the one constant both the list and its test read.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | PA-R201 | B | Roshan | design | Amended by memory M2 (MD-R12, MD-R13): `agentUrn` has no `enum`; any URN is accepted and PA-R205 to PA-R207 decide. The at most 20 agents become a hint list in the description, which also says "find others with memory" (scope Q3, Roshan 2026-12-07). To record in `spec/features/primary-agent/3-delegation.md` at build (MD-R16). |
| 2026-12-07 | PA-R202 | B | Roshan | design | Extended by MD-R14: the card label also comes from an access-checked read, not only the hint list (design §7). |
| 2026-12-07 | MD-R13 (PA-R201 count) | B | Roshan | D2 PR | D2 approved by Roshan 2026-12-07 16:39Z ("lets go with your recommendation before release"): `delegation::MAX_AGENTS` is 5, was 20. |
| 2026-12-07 | MD-R4, MD-R11, MD-R14 | A | orchestrator (fast-track) | spec | Settled details the design left open: word split and weights, receipt field `memory.agents`, card name only for Usable agents. |
| 2026-12-07 | MD-R1, MD-R15 | A | orchestrator (fast-track) | spec | Kinds reach the guest through the host-written run input `memory_kinds` (`run` or `run,agents`, written beside `delegate_agents`, a caller value dropped first); the catalog `entrypoint` value from M1 is not read by the guest. |
| 2026-12-07 | MD-R10, MD-R11 | A | Roshan ("merge, fix receipt next") | memory follow-up PR | Release review (#320): the receipt's agents facts come from vamd's own `vam.v1.memory.agents_answered` event, never the guest-written log; a storage error in the eligibility reads answers `memory_unavailable:` (an ineligible run still answers `memory_kind_unavailable:`). |
| 2026-12-24 | MD-R13 | B | coordinator for Roshan | tool-use TU2 | "find others with memory" only when the run can look up agents (TU-R208, `spec/features/tool-use/2-clearer-tool-descriptions.md`) |
