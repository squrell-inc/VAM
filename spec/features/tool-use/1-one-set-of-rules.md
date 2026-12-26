---
feature: tool-use
code: TU
lane: tool-use (branch fix/tool-use)
phase: TU1
title: One set of rules
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: coordinator, under Roshan's message of 2026-12-24 19:31 UTC (approve recommendations overnight)
approved_at: 2026-12-24
design: design/tool-use-part-1.md (all of it; section 8 row TU1)
scope: https://claude.ai/artifact/Q7SKLvG8nSLiBrKmHgGfCU (Part 1)
tracker: .cursor/workstreams/tool-use.md (made at /build)
requirement_ids: TU-R100 to TU-R149
new_routes: []
changed_routes: []
proto_changes: []
locked_decisions_relied_on:
  - A new default needs a benchmark result first (harness decision 3). The test (TU4) runs before release.
  - HB-R15, HB-R24. The static system message keeps its bytes in a run. A resume or playbook start may break the cache once.
  - TS-R4. One line per held-back connection. ET-R1, ET-R3, ET-R10. The other-threads texts and the skills folder line.
  - The security check, approvals and hidden tools don't change.
---

# TU1: One set of rules

Notes: read against the lane at `929e4e1`. The text is built in `crates/vam-runtime/src/instruction.rs`. **[P1]** to
**[P9]** mark choices the design doesn't settle. All are
approved with this spec and listed near the end.

## Intent

VAM's own instructions send agents to the wrong tool, clash about blocked tools, name things that don't exist and repeat
each tool's description. This phase gives every agent one short, correct set of rules (v12).

## Out of scope

- Tool descriptions and the introduction to VAM (TU2). What tools answer back (TU3). The paid test (TU4).
- The small `PLAN.md` in a new workspace, and the summary and replay lines that point to it (`compaction.rs:63`,
  `vam_dir.rs:753`).
- Proof that a real model obeys. The scenarios use the mock model, so they prove what the model is told.

## Allowed routes

None. No route, proto field, table, event or permission is added or changed.

## The text

The build may polish the wording, but not the meaning. "Files" is any of `read_file`,
`write_file`, `edit_file`, `glob`, `grep` and `delete_file`. "Shell" is `run`. "Connected" is a tool of a connection
(adapter `mcp:`), offered or held back.

`## Choosing a tool`

| | Line | Shown with |
|---|---|---|
| C1 | **Something kept in a connected service** (mail, calendar, tickets, a file store): use that service's own tools. | files, shell or connected **[P1]** |
| C2 | (same line) Your file and shell tools reach only your workspace. They can't see or change what a service holds. | files or shell |
| C3 | **Something in the workspace**: use your file and shell tools. | files or shell |
| C4 | **The request doesn't say where**: go by what the conversation and your instructions are about. To find or read something, look in the service first. If you still can't tell where a new thing belongs, ask, or say where you put it. | files or shell |
| C5 | If a loaded skill explains a web API, you may write a script for what its tools lack. | shell and `load_skill` |
| C6 | (same line) Never write one to get around a missing or blocked tool. | shell |

C2 and C3 name only the kind the agent has: "file tools", "shell tool" or both.

`## When you can't do something`

| | Line | Shown with |
|---|---|---|
| W1 | Your tools are the ones sent with this request. Never invent a name. | always |
| W2 | (same line) If none fits, check the skills below and load the one that does. | `load_skill` |
| W3 | (same line) Look for held-back tools with `find_tools`. **[P2]** | held-back tools |
| W4 | **Still nothing fits**: say it isn't available here, and leave that part. Don't make a stand-in, such as a file in place of a sent message. Asking, handing over or proposing a change with a tool made for it is fine. Finish the parts you can. | always; the file example only with `write_file` or shell |
| W5 | **Blocked** (`denied by security policy`): say it is blocked, and pass on the suggested fix if there is one. Don't try another way round. | any tool |
| W6 | **Failed** (`tool_error:` or `invalid arguments`): read the message, correct the call and try again, unless it says the call may have gone through: then check first. If it fails the same way twice, say what failed. | any tool |

`## Your machine` and `## Working habits` replace "Environment", "Durable vs ephemeral", "Durable work product",
"Machine facts & available runtimes", "The Write-Execute-Fix Iterative Loop", "Compose-On-Demand Capabilities" and
"How to act". One short line each, and nothing else:

| | What the line says | Shown with |
|---|---|---|
| M1 | The workspace is `/mnt/drive9/workspace`. Its files are there in later runs. `/work`, `/tmp` and system folders are not | files |
| M2 | Do **not** modify files under `/mnt/drive9/skills/`. (exact, ET-R3) | files |
| M3 | The machine facts: system, languages, command-line tools | shell |
| M4 | Packages can't be installed at run time | shell |
| M5 | Web requests go through `http://127.0.0.1:3128`. Shell commands already use it. `bun` and `node` send the request there with the full address in `X-Target-Url` | shell |
| H1 | Read a file before changing it, and change only what the task needs | `read_file` and a tool that writes |
| H2 | Run what you write. A failed command is normal: read the output, fix it, run it again | shell and a tool that writes |
| H3 | Where the plan and the findings go (TU-R110) | see TU-R110 |
| H4 | When asked for a file, write it before saying it is done | `write_file` |
| H5 | When a result says `artifact written to`, read that file | `read_file` |
| H6 to H8 | The three reminders (TU-R112) | see TU-R112 |

## Requirements

### The rules

**TU-R101** WHEN a run's tool list has a file or shell tool, or a connected tool offered or held back, THE SYSTEM SHALL
put "Choosing a tool" once in the static system message, with exactly the lines C1 to C6 that its tools call for, and
leave the section out for every other list.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once; Unproven for each list (unit test:
vam-runtime::instruction::choosing_a_tool_follows_the_tool_list)
Status: met

**TU-R102** WHEN the runtime builds the system text for any tool list, an empty one included, THE SYSTEM SHALL put "When
you can't do something" once in the static system message, with exactly the lines W1 to W6 that its tools call for.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once,
an-agent-without-file-or-shell-tools-reads-nothing-about-them; Unproven for each list (unit test:
vam-runtime::instruction::when_you_cant_is_in_every_prompt)
Status: met

**TU-R103** WHEN the tool list is empty, or holds only web, only file, only shell, only to-do or only connected tools,
THE SYSTEM SHALL name no tool, and not mention file, shell, to-do or web tools, that the list lacks. C1 and W4 may speak
of connected services and of asking or handing over in general, and the sections of TU-R113 and the introduction of TU2
keep their own words.
Proves: an-agent-without-file-or-shell-tools-reads-nothing-about-them; Unproven for the other lists (unit test:
vam-runtime::instruction::no_line_names_a_tool_the_agent_lacks)
Status: met

**TU-R104** WHEN the runtime builds the system text THE SYSTEM SHALL NOT say "Do not give up", "Compose your own
solution", `http_get`, "Only tell the user a capability is unavailable", "Never claim you lack filesystem access",
"machine facts above" or "tools listed below", nor use a heading that "The text" replaces.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once; Unproven for every phrase (unit test:
vam-runtime::instruction::the_old_wording_is_gone)
Status: met

### Each description once

**TU-R105** WHEN the runtime builds the system text THE SYSTEM SHALL NOT list the offered tools or repeat a tool's
description, which travels only in the tool definition.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once; Unproven for every tool (unit test:
vam-runtime::instruction::no_tool_description_is_in_the_system_text)
Status: met

**TU-R106** WHEN vamd writes the note for a broker's tools (web, schedule, memory or another) THE SYSTEM SHALL write one
line that says these tools are ready and to call them by name, with their names and without their descriptions, and keep
the descriptions in the manifest that the tool definitions come from.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once; Unproven for web and memory (unit test:
vam-orchestrator::hsp_store::a_broker_note_names_its_tools_without_descriptions)
Status: met

**TU-R107** WHEN tools are held back THE SYSTEM SHALL show the TS-R4 lines word for word with no tool list above them,
and show no heading for them when nothing is held back.
Proves: an-agent-finds-a-held-back-connection-tool; Unproven for the heading (unit test:
vam-runtime::instruction::held_back_lines_stand_alone)
Status: met

**TU-R108** WHEN the tool list holds `load_skill` THE SYSTEM SHALL show the skills list, in today's line format, with the
line that says to call `load_skill` first, and otherwise show neither, and in both cases introduce the text of skills
that are already loaded without naming `load_skill` **[P3]**.
Proves: an-agent-that-may-publish-is-offered-the-pages-skill; Unproven for a list without it (unit test:
vam-runtime::instruction::the_skills_list_follows_load_skill)
Status: met

### Machine and habits

**TU-R109** WHEN the tool list holds the shell tool THE SYSTEM SHALL show the real facts of this machine under "Your
machine" (system name, the languages found and the command-line tools found), and show none of them otherwise.
Proves: an-agent-gets-one-set-of-rules-and-each-tool-once; Unproven for the values and a missing program (unit test:
vam-runtime::instruction::the_facts_of_this_machine_are_in_the_text)
Status: met

**TU-R110** WHEN the tool list holds `todo_write` THE SYSTEM SHALL say that steps go in the to-do list and never name
`PLAN.md`, WHEN it lacks `todo_write` but can write files it SHALL name `PLAN.md` as the place for the plan, and in both
cases it SHALL name `notes/` for findings only when it can write files.
Proves: Unproven (unit test: vam-runtime::instruction::the_plan_has_one_place)
Status: met

**TU-R111** WHEN the runtime builds "Your machine" and "Working habits" THE SYSTEM SHALL show exactly the lines M1 to M5
and H1 to H8 that the tool list calls for, and leave out a section that has no line.
Proves: Unproven (unit test: vam-runtime::instruction::machine_and_habits_follow_the_tool_list)
Status: met

**TU-R112** WHEN `context.reminders` is on THE SYSTEM SHALL show the three reminders in shorter words under today's
conditions (H6 search a skill's `INDEX.md` first, with `grep`; H7 read the exact path of a cut-off result, with
`read_file`; H8 put work in the workspace and never in the skills folder, with `write_file`), and when it is off leave
out exactly those three.
Proves: Unproven (unit test: vam-runtime::instruction::reminders_off_drops_exactly_the_three_reminders, updated)
Status: met

**TU-R113** WHEN the runtime builds the system text THE SYSTEM SHALL keep word for word the other-threads, playbook,
memory map, pinned context, route, web research, progress, chat and "What you can do here" sections **[P4]**, in
today's order, except that the playbook procedure now comes after the guidance **[P8]**, with other threads last in the
guidance.
Proves: a-new-thread-is-told-it-cannot-read-other-threads, a-run-with-triage-on-records-its-route,
the-pinned-brief-rides-in-the-second-system-message; Unproven for the rest (unit test:
vam-runtime::instruction::the_other_sections_are_unchanged)
Status: met

**TU-R114** WHEN the tool list has no file, shell, to-do or web tool THE SYSTEM SHALL keep only the sentence "Do not write
tool calls as text." of today's "This session has no file, shell or web tools" paragraph **[P5]**.
Proves: an-agent-without-file-or-shell-tools-reads-nothing-about-them
Status: met

### Size

"The plain agent" has 10 tools (`read_file`, `write_file`, `edit_file`, `delete_file`, `glob`, `grep`, `load_skill`,
`run`, `todo_write`, `view_page`), no run inputs (no name, role or own
instructions), no skills, nothing held back, reminders on, and the machine facts of the standard base. Its instructions
are both system messages joined, counted in characters. Today that is 8,944.

**TU-R115** WHEN the system text is built for the plain agent THE SYSTEM SHALL keep it under 4,000 characters, and a test
SHALL fail at 4,000 or more. (TU2 raises this to 4,500 for its introduction, and adds the test of 10,000 for
instructions and tool definitions together, TU-R210.)
Proves: Unproven (unit test: vam-runtime::instruction::a_plain_agents_instructions_stay_under_the_limit)
Status: met

### Versions

**TU-R116** WHEN a run builds its system text again (a playbook start or a resume) with the same tools, loaded skills,
inputs, instructions file and image THE SYSTEM SHALL produce the same static bytes, and it SHALL read the machine facts
once per guest process, before the first tool call **[P6]**.
Proves: Unproven (unit tests: vam-runtime::agent::two_system_prompt_and_tool_builds_are_identical, extended;
vam-runtime::instruction::the_facts_are_read_once, which changes the machine after the first build)
Status: met

**TU-R117** WHEN vamd prepares a workspace whose `.vam/SYSTEM.md` is missing, unreadable, has no version it can parse or
has one below 12 THE SYSTEM SHALL replace it with v12, as a new file and not by writing into the old one **[P7]**, and
leave a file at 12 or above alone, edited or not.
Proves: Unproven (unit tests: vam-storage::instruction_template::seed_refreshes_v11_to_v12,
vam-storage::instruction_template::a_refresh_leaves_the_cached_copy_alone, and the existing seed_skips_when_version_current)
Status: met

**TU-R118** WHEN the v12 file is written THE SYSTEM SHALL use only slots that a v11 image fills, put
`{{environment.guidance}}` first after the name, role and the line under them, keep
`{{tools.inventory}}`, `{{skills.catalog}}` and `{{playbook.procedure}}`, and name no tool in its fixed text, so an
old image shows no raw slot. The fixed parts "Error handling", "Available tools", and the `load_skill` lines leave the
file: the guest writes what replaces them **[P9]**.
Proves: Unproven, the e2e runner can't mix versions (unit test:
vam-storage::instruction_template::the_v12_file_uses_only_slots_v11_knows)
Status: met

**TU-R119** WHEN the guest reads its instructions THE SYSTEM SHALL use the workspace's file if its version is the same as
or above the guest's own, and its own text if that file is missing, unreadable, has no version it can parse or is older.
Proves: Unproven (unit test: vam-runtime::instruction::the_newer_of_two_files_is_used)
Status: met

**TU-R120** WHEN a run is created THE SYSTEM SHALL record `context.promptVariant` `v12` in its switches, `base` as 0.1.4
and `open-strong` and `open-small` as 0.1.3, so every digest changes and the receipt's
profile version and digest tell v12 from v11.
Proves: harness-switches-print-on-the-receipt (the line is there); Unproven for the values (unit tests:
vam-spec::harness::base_digest_is_the_published_one, a_named_profile_is_recorded_with_its_own_digest, both updated;
vam-runtime::agent::the_variant_names_the_template_version)
Status: met

**TU-R121** WHEN a run's `harness` input sets `context.promptVariant` to `v11` THE SYSTEM SHALL start the run, record
`v12` and no override, and give it the same digest as a run that names `v12` or nothing.
Proves: a-run-that-names-the-old-instructions-version-still-starts; Unproven for the digest (unit test:
vam-spec::harness::v11_is_read_as_v12)
Status: met

**TU-R122** WHEN a run's `harness` input sets `context.promptVariant` to any other text THE SYSTEM SHALL refuse the run
with today's error, now naming v12: "harness switch 'context.promptVariant' accepts only 'v12' on this version".
Proves: a-run-that-names-the-old-instructions-version-still-starts
Status: met

**TU-R123** WHEN a run whose stored record says `v11` resumes on an updated machine THE SYSTEM SHALL go on with the v12
text and leave the stored record and its digest as they were.
Proves: Unproven (unit tests: vam-orchestrator::run_context::a_stored_v11_record_survives_a_resume_unchanged,
vam-spec::harness::a_v11_record_is_still_read,
vam-runtime::agent::a_run_stored_with_v11_goes_on_with_the_v12_text)
Status: met

## Mixed versions

| Case | What the model gets |
|---|---|
| Node new, image old | The v12 file filled in by the old image: the old guidance and one tool list, but no error-handling lines **[P9]**. The guest reads `v12` in the record and ignores it |
| Node old, image new | The image's own v12 text. Broker notes still hold descriptions. The record says `v11` |
| Both new, a run parked before the update | The v12 text, on a new machine (TU-R123). A saved machine is reused only if its image didn't change (SU-R6) |
| Node rolled back | As the first row, but a run that names `v12` in its input is refused |

## Scenarios

New, written first as `pending`, `needs: process` with the mock model. No change to the e2e runner is needed.

| Scenario | What happens | Proves |
|---|---|---|
| `an-agent-gets-one-set-of-rules-and-each-tool-once` | `agent-with-schedule-tools` with `schedule-broker`. The mock answers "rules read" only when system message 0 holds both new headings and `**Operating System:**`, and lacks `http_get`, "Do not give up", "Only tell the user a capability", `- **read_file**:` and the words of the `schedule_list` description. | TU-R101, R102, R104, R105, R106, R109 |
| `an-agent-without-file-or-shell-tools-reads-nothing-about-them` | `agent-that-remembers` with its memory broker: no file, shell, to-do or web tool. Message 0 holds "When you can't do something" and "Do not write tool calls as text.", and lacks "Choosing a tool", `/mnt/drive9/workspace`, "shell" and `PLAN.md`. | TU-R102, R103, R114 |
| `a-run-that-names-the-old-instructions-version-still-starts` | A run with `promptVariant: v11` and one with `v12` both succeed, and their receipts have no overrides. A run with `v13` is refused (400) with the TU-R122 text. | TU-R121, R122 |

Changed: none. Every scenario that matches on system text looks for a section this phase keeps, and stays as it is. The
compaction, clearing and token-ceiling scenarios run again too, because the prompt gets shorter.

## Docs

Under `docs/src/content/docs/`:

- `runtime/agent.md`: Instructions (which file is used, the four rule sections, facts, size) and the profile versions.
- `authoring/agent-package.md`: version 12, and the guest uses the newer file.
- `runtime/inference.md`: the static message holds no tool inventory; profile versions.
- `security/run-receipt.md`: the `base v0.1.3` example.
- `getting-started/platform-tour.md` (section 5) and `project-status.md`: to-do list, `PLAN.md`, template version.

And `e2e/docs-features.yaml`: `instruction-layers-template` gets its scenarios.

## Changes to approved requirements and design

| Item | Change | Approval |
|---|---|---|
| HB-R15, TS-R4, HH-R71, HH-R130 | The text is v12, still split in two. The inventory above the held-back lines goes. Profile versions go up by one | Design section 7 |
| **P1.** Agents with no connection | With file or shell tools they get C1 to C4 too. The text is fixed at run start, and a skill can add a service later | Coordinator, 2026-12-24 |
| **P2.** Held-back tools | W1 alone would make a held-back tool look missing. W3 points to `find_tools` | Coordinator, 2026-12-24 |
| **P3.** Skills lines | Lines about `load_skill` show only with it. "Loaded skill instructions appear here" is wrong since HB-R20 | Coordinator, 2026-12-24 |
| **P4.** Sections the design doesn't name | Progress, the chat note and "What you can do here" stay. Unchanged sections may still mention files or `web_fetch` | Coordinator, 2026-12-24 |
| **P5.** "No file, shell or web tools" | Such agents should not read about them. One useful sentence stays | Coordinator, 2026-12-24 |
| **P6.** Facts read once | The bytes hold even if the machine changes under the run | Coordinator, 2026-12-24 |
| **P7.** A new file on refresh | Writing in place can change a hard-linked cached copy (`workspace.rs:779`) | Coordinator, 2026-12-24 |
| **P8.** Rules before the playbook | Today the procedure comes first. TU2 puts its introduction at the start of the guidance (TU-R211), so the guidance moves up | Coordinator, 2026-12-24 |
| **P9.** Old image, new file | The rules for errors and made-up tool names now come from the image, so an old image shows none until it is rebuilt. Update node and image together | Coordinator, 2026-12-24 |
| Design 3 to 6, corrected facts | The receipt has no `promptVariant`; its profile version and digest show it (TU-R120). `promptVariant` is a run input, not an agent setting. An old image also fills in the old rules | Coordinator, 2026-12-24 |

## Release notes

- Update the node and the guest image together. With a new node and an old image, agents keep the old guidance and
  lose the short error-handling lines until the image is rebuilt.
- The first model call after the update misses the cache once per thread.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | TU-R116, TU-R123 | A | Coordinator delegation, inside the plan | TU1 wave 1 | Proof only: one more unit test for TU-R123, and TU-R116's test also checks the guest's own facts. No behaviour change |
| 2026-12-25 | TU-R102 (W6) | B | Coordinator, under Roshan's message of 2026-12-24 19:31 UTC | #543 | W6 no longer tells an agent to try again after an answer that says the call may have gone through (TU3's texts): it checks first, so nothing is sent twice |
