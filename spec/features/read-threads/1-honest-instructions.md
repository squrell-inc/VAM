---
feature: read-threads
code: ET
lane: read-threads (branch feat/read-threads)
phase: ET1
title: Honest instructions about earlier threads
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card, option "Approve with the extra sentence")
approved_at: 2026-12-24
design: design/read-threads.md (section 4 "Instruction text (Part A)", section 8 row ET1)
scope: https://claude.ai/artifact/XpugKz6yGyGUYQivCxXdxm (Part A)
tracker: .cursor/workstreams/read-threads.md
new_routes: []
changed_routes: []
proto_changes: []
locked_decisions_relied_on:
  - Run recall, "never another thread" (RC-R6): unchanged in this phase; the model is now told about it.
  - HB-R15: the static system message is the same bytes for the same tool list. The new text is fixed and lives there.
  - Builtin protected paths unchanged: .vam/workspace.json, .vam/SYSTEM.md, .vam/threads/ (primitives.rs).
---

# ET1: Honest instructions about earlier threads

Notes: read against VAM `main` at `51058d0`. The guidance text is built in
`crates/vam-runtime/src/instruction.rs` (`environment_guidance_with`, line 231). The memory answers are in
`crates/vam-runtime/src/memory.rs` (`recall_answer`, line 478).

## Intent

The system text points agents at `.vam/threads/`, a folder that is not on their machine, and nothing says that
other threads are out of reach. Asked to continue an earlier thread, an agent can search for minutes. This phase
removes the pointer and tells every agent to say so at once and ask for a recap.

## Out of scope

- The `read_threads` tool, and the instruction line for runs that have it (ET2). In ET1 no run has it.
- What `memory` can reach, its kinds, its tool description and the memory map section.
- vamd's own answer to a forwarded `kind: run` query (RC-R7). The note is added in the guest.
- Workspaces whose own `.vam/SYSTEM.md` has no `{{environment.guidance}}` slot. They get no guidance today either.
- Proof that a real model obeys the text. The scenarios use the mock model, so they prove what the model is told.

## Allowed routes

None. No route, proto field, table, event or permission is added or changed.

## Requirements

**ET-R1** WHEN the runtime builds the system text for a run THE SYSTEM SHALL include, once and in the static
system message, exactly: "You can't read other threads. Say so at once and ask for a short recap. Don't search
the disk for them. What you saved in files or memory is still yours to use."
Proves: a-new-thread-is-told-it-cannot-read-other-threads; Unproven for "once" (the ET-R2 unit test counts it)
Status: met

**ET-R2** WHEN the run's tool list has no file, shell or todo tool (web tools only, playbook control tools only,
or no tools) THE SYSTEM SHALL still include the ET-R1 text.
Proves: Unproven (unit test: vam-runtime::instruction::every_tool_list_gets_the_other_threads_line)
Status: met

**ET-R3** WHEN the runtime builds the system text THE SYSTEM SHALL NOT name `.vam/threads/` or say that
conversation history can be found on disk; it SHALL still say not to modify files under `/mnt/drive9/skills/`
where it says so today.
Proves: a-new-thread-is-told-it-cannot-read-other-threads; Unproven for the skills line (unit test:
vam-runtime::instruction::the_guidance_names_no_thread_folder)
Status: met

**ET-R4** WHEN a file tool tries to write under `.vam/threads/` THE SYSTEM SHALL refuse it as today, although the
system text no longer mentions the folder.
Proves: Unproven (existing unit test: vam-runtime::primitives::test_path_jail_rejects_thread_writes)
Status: met

**ET-R5** WHEN a `memory` call with `kind: run` and `query` ends with no results from the VM or vamd, vamd's
answer (if asked) was a readable list, and the lever `context.recallFromLog` is on, THE SYSTEM SHALL answer
`{"results": [], "note": "Covers this conversation only, not other threads."}`, unfenced as an empty list is today.
Proves: an-empty-memory-search-says-it-covers-this-conversation-only
Status: met

**ET-R6** WHEN a `kind: run` call returns at least one result, opens a call, is refused, fails or gets an
unreadable answer from vamd, or the lever is off (RC-R12) THE SYSTEM SHALL answer as today, with no `note`.
Proves: Unproven (unit test: vam-runtime::memory::only_an_empty_search_gets_the_note)
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model:

| Scenario | What happens | Proves |
|---|---|---|
| `a-new-thread-is-told-it-cannot-read-other-threads` | The person chats, then starts a new thread in the same Space and asks to continue the first. The first system message holds the ET-R1 text and lacks `.vam/threads`. The mock replies "ask for a recap" only when both are true. | ET-R1, ET-R3 |
| `an-empty-memory-search-says-it-covers-this-conversation-only` | In a new thread the agent searches `memory` for words that appear only in a tool result of the first thread. The tool result is empty and holds the note. | ET-R5 |

The existing unit test `prompt_is_unchanged_without_choose_route` compares the full guidance with its base part.
The build updates it to allow the ET-R1 text; it must still prove that nothing about `choose_route` appears.

## Docs

`docs/src/content/docs/runtime/tools.md` (Memory, run recall) gains the note. `docs/src/content/docs/runtime/agent.md`
(Instructions) says that every agent is told other threads can't be read.

## Changes to approved requirements and design

| Item | Change | Approval |
|---|---|---|
| Design section 4, text without the tool | Gains the sentence "What you saved in files or memory is still yours to use." | Roshan 2026-12-24, with this spec |
| MC-R8, RC-R4 | An empty run query answer gains a `note` field when the lever is on. Lists with results keep their shape | Design section 4, Roshan 2026-12-24 |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | ET-R1, ET-R2 | B | Roshan (design section 4, with the ET2 spec) | none | Narrowed by ET-R10: the text goes to runs whose tool list lacks `read_threads`. The text is unchanged |
