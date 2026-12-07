---
feature: memory
code: MP
lane: memory
phase: M3
title: Squrell PA and descriptions
status: shipped
shipped_on: 2026-12-07 (release PR to main)
approved_by: orchestrator on Roshan's behalf (fast-track instruction, 2026-12-07)
approved_on: 2026-12-07
design: design/memory.md (sections 7, 8 row M3, 9 D6 and D7)
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 24, self-knowledge is served live: the PA finds agents with memory, not from a list in its instructions.
  - Memory tracker 2, no new API route, proto change or card type.
  - Memory tracker 3, hidden agents look exactly like agents that do not exist (nothing in the listing names them).
  - Memory tracker 4, delegate_run accepts any usable agent (M2).
  - Agent access A9: a marketplace manifest carries only access.default; M3 changes no access.
  - Daily-start DS2 rules stay: routines keep their pinned agents (design D6).
---

# M3: Squrell PA and descriptions

Notes: marketplace paths are vam-marketplace `main` at `247eb26`; VAM paths `feat/memory` at
`111af33`. Builds on M2 (`2-agent-discovery.md`).

## Intent

The Squrell PA is told to find agents with `memory` before it hands work off, and to ask when
several fit. Agent descriptions matter now, so marketplace CI warns on a missing or thin one and
the developer docs say so.

## Out of scope

- Any change to the `squrell-routines` skill or the agents its routines pin (D6).
- Any change to the PA's tool rules, skills, access default or other instruction lines.
- Failing CI on a thin description (D7 is a warning only), or a new agent field.
- Any VAM runtime or vamd change (M1, M2).

## Requirements

**MP-R1** WHEN the Squrell PA listing is next released THE SYSTEM SHALL add one principle line to
the PA's `systemInstructions` (`listings/squrell-pa/agents/pa/agent.json`) reading "For a job outside
your own skills, find the agent with memory (kind agents), then hand it off with delegate_run. If
more than one agent fits, ask the member which one."
Proves: Unproven (marketplace bun test: tests/squrell-pa/listing.test.ts "the instructions find agents with memory before a hand-off")
Status: met (vam-marketplace PR 31)

**MP-R2** WHEN that line is added THE SYSTEM SHALL keep every other instruction line, the existing tool
rules and the skill reference as they are (MP-R7 adds one rule), so the DS1 and DS2 listing tests stay green.
Proves: Unproven (marketplace bun test: tests/squrell-pa/listing.test.ts DS-R101, DS-R102, DS-R104, DS-R105, DS-R126, DS-R127, existing, stay green)
Status: met (vam-marketplace PR 31)

**MP-R3** WHEN a routine fires THE SYSTEM SHALL keep handing off to the agents the
`squrell-routines` skill pins by exact URN, unchanged (D6).
Proves: Unproven (marketplace bun test: tests/squrell-pa/listing.test.ts DS-R110, existing, stays green)
Status: met (vam-marketplace PR 31)

**MP-R4** WHEN marketplace CI (`.github/workflows/validate.yml`) runs on a listing whose agent has
no `description`, or one under 12 words (words split on whitespace), THE SYSTEM SHALL emit a GitHub warning naming the listing
and the agent, and not fail the job.
Proves: Unproven (marketplace bun test: tests/description-check "warns on a missing or thin description and passes")
Status: met (vam-marketplace PR 31)

**MP-R5** WHEN an agent's description has 12 words or more THE SYSTEM SHALL emit no warning for it.
Proves: Unproven (marketplace bun test: tests/description-check "a description of 12 words or more is quiet")
Status: met (vam-marketplace PR 31)

**MP-R6** WHEN M3 ships THE SYSTEM SHALL say in `docs/src/content/docs/authoring/agent-spec.md`
that the description is what the assistant reads to find an agent, so it should say plainly what
the agent does, in at least 12 words, and that marketplace CI warns below that.
Proves: Unproven (docs only; the docs build checks the page)
Status: met

**MP-R7** WHEN the Squrell PA listing is next released THE SYSTEM SHALL add the tool rule
`{ "target": "builtin:memory", "decision": "allow" }`, because its tools default is `deny` (MC-R2).
Proves: Unproven (marketplace bun test: tests/squrell-pa/listing.test.ts DS-R102, updated to eight rules); the amendment is recorded in vam-marketplace `spec/features/daily-start/2-routines.md` Spec changes
Status: met (vam-marketplace PR 31)

**MP-R8** WHEN the Squrell PA listing is next released THE SYSTEM SHALL give the PA a description
of at least 12 words that says plainly what it does, and a listing version with a higher minor than
the latest released one, keeping the DS listing tests green apart from DS-R102 (MP-R7).
Proves: Unproven (marketplace bun test: tests/description-check, the PA listing is quiet)
Status: met (vam-marketplace PR 31)

## Scenarios to add (pending)

None in VAM: M3 changes only marketplace files and one docs page. Proof is the marketplace bun
tests above and the VAM docs build.

## Release note (not a requirement)

The marketplace PR is held unmerged until the nodes that install the Squrell PA run M2. Before
that, a node offers no agents kind, and the PA's new line would point to a kind it cannot use.

## Build notes (no behaviour change)

- The `validate` job's `gate()` fails on any `vam catalog validate` finding but one
  (`validate.yml`, "Validate the repository"), so the description check must be its own step that
  prints `::warning::` lines, not a catalog finding.
- Today's listings with a description under 12 words include the Squrell PA itself (10 words).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | MP-R7, DS-R102 (vam-marketplace `tests/squrell-pa/listing.test.ts`) | A | orchestrator (fast-track) | spec | DS-R102's "exactly seven rules" becomes eight: the PA's `default: deny` needs an allow rule for `builtin:memory` (MC-R2). Additive, read-only. |
| 2026-12-07 | MP-R1, MP-R8 | A | orchestrator (fast-track) | spec | Settled the principle line wording, the PA description rewrite and the listing version. |
