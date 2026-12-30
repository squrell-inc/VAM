---
feature: Better agents
code: BA
lane: better-agents (branch feat/better-agents)
phase: BA1
title: Five repairs in VAM
status: approved
approved_by: Roshan, with the recommended answer to Q1
approved_at: 2026-12-30
design: design/better-agents-repairs-and-test.md (section 3)
depends_on: feat/full-apps, merged into the lane 2026-12-30 (both edit how paths are read); ships with it in rc.12
tracker: .cursor/workstreams/better-agents.md (made at /build)
requirement_ids: BA-R100 to BA-R149
new_routes: none
changed_routes: none
new_protocol: none
locked_decisions_relied_on:
  - design/harness.md decision 5, errors are honest
  - Tool use Part 1, the agent instructions stay within their size limit (TU1)
  - The workspace jail and the path rules stay as strict as they are today
---

# BA1: Five repairs in VAM

Notes: read against VAM `main` at `b13bb8b1`. Found in the first score of 29 December 2026; the code was read, nothing here is built.

## Intent

An agent no longer loses calls to VAM's own mistakes: the workspace address it is told works, only tools it may use are called ready, a missing tool leads to a proposal, a plan keeps its order, and reading a folder says so.

Words used below. The **long address** is `/mnt/drive9/workspace`, alone or followed by `/` and a path. The **file tools** are `read_file`, `view_page`, `write_file`, `edit_file`, `delete_file`, `glob`, `grep` and `try_app`. The **node** is vamd, which decides a call. The **machine** is the guest, which runs it. A **root form** is an address of the workspace itself or of the skills folder itself.

## Out of scope

- What an agent does before a risky step or after a skipped question (BA3, BA4).
- The benchmark (BA2). Whether the repairs raise the score is measured there.
- Any address outside the workspace and the skills folder: it stays refused.
- `run`: commands already see the long address.
- The `propose_change` text of a person's own assistant (chores), which already covers a missing thing.
- New path rules, or a change to who may set one.
- The arguments of a call: they are never rewritten. Approvals, digests, receipts and the journal keep what the agent sent, and a playbook rule that compares an argument compares it as sent.

## Questions

1. `page_publish` refuses the long address too (`page_publish.rs:270`), though the design names only the file tools. *Answer:* yes, let it accept the long address by the same rule (BA-R106).

## Requirements

### A. The workspace address

**BA-R100** WHEN a file tool gets a path THE SYSTEM SHALL turn it into a workspace path by one shared rule, used by the node and by the machine: the long address stands for the workspace, `path` and `filepath` are read alike, and `.` parts, doubled slashes and a trailing slash are dropped. The machine applies it before every use of the path, also where it hands new files to the agent's user. `try_app` keeps its own short forms (`workspace/x`, `/workspace/x`), read first as today.
Proves: `vam-spec` unit test `workspace_path::one_rule_for_every_spelling` (new); `primitives::tests::a_new_file_is_handed_over_by_either_address` (new). Unproven on a real machine until BA2
Status: pending

**BA-R101** WHEN a file tool is called with the long address of a file or folder THE SYSTEM SHALL do exactly what it does for the short one.
Proves: a-file-tool-accepts-the-workspace-address (new); an-agent-looks-at-a-picture and an-agent-tests-an-app-it-has-just-written (each gets one call with the long address)
Status: pending

**BA-R102** WHEN a path rule allows or denies a path THE SYSTEM SHALL decide the same for every spelling of it: short, long, with `.` parts or with doubled slashes. This holds for both checks of a file tool's call, the one on the tool and the one on the file: both see the full address. Other tools' `path` arguments are left as they are.
Proves: `security::tests::a_path_rule_holds_for_every_spelling` (new, one case per check)
Status: pending

**BA-R103** WHEN a path holds `..` or a null byte, or is an absolute path that is neither the long address nor in the skills folder (in the machine, the folder it was given as its skills folder), such as `/mnt/drive9/workspace-old/a` or `/mnt/drive9`, THE SYSTEM SHALL refuse it on the node and in the machine.
Proves: `vam-spec` unit test `workspace_path::everything_else_stays_refused` (new); a-file-tool-accepts-the-workspace-address (new, one refused path)
Status: pending

**BA-R104** WHEN a write by the long address names a protected file or a parsed document copy, or any call by it follows a link out of the workspace, THE SYSTEM SHALL refuse it as it refuses the short one.
Proves: `primitives::tests::the_long_address_opens_nothing_protected` (new)
Status: pending

**BA-R105** WHEN `glob` or `grep` gets the bare long address as its folder THE SYSTEM SHALL search the whole workspace and answer with short paths. The node reads a root form as the folder with its trailing slash, so that the rules that allow its files allow it.
Proves: a-file-tool-accepts-the-workspace-address (new)
Status: pending

**BA-R106** (Q1) WHEN `page_publish` gets the long address of a workspace file THE SYSTEM SHALL publish that file as if it had the short one.
Proves: `page_publish::tests::the_long_address_names_the_same_file` (new)
Status: pending

### B. Only allowed tools are named

**BA-R110** WHEN the agent's instructions name the tools of a connected service THE SYSTEM SHALL name only those this agent is offered when the run starts, or that are held back for `find_tools`. The answer of `load_skill` for such a service names the same ones. The machine filters, because it knows the agent's list; the file that the node writes stays as it is. This replaces "with their names" in TU-R106; the rest of TU-R106 stands.
Proves: an-agent-is-told-only-of-tools-it-may-use (new, one service partly allowed and one wholly denied); `skills::tests::load_skill_names_only_offered_tools` (new)
Status: pending

**BA-R111** WHEN none of a service's tools may be used THE SYSTEM SHALL leave that service's note out.
Proves: an-agent-is-told-only-of-tools-it-may-use (new)
Status: pending

### C. A missing tool

**BA-R120** WHEN `propose_change` is offered THE SYSTEM SHALL describe it as the tool for a tool, site, secret or connection that the agent needs and doesn't have, or that a refusal named, once per target, and SHALL NOT say that only a refusal allows it.
Proves: `outbox::tests::propose_change_covers_a_missing_tool` (new). Unproven: that models then propose it (scored in BA2)
Status: pending

### D. The order of a plan

**BA-R130** WHEN `todo_write` adds steps THE SYSTEM SHALL keep them in the order they were written, after the steps already there, and SHALL leave a step in its place when it is updated.
Proves: a-plan-keeps-the-order-it-was-written-in (new, reads the plan file in the workspace, because the node's board already keeps the order)
Status: pending

### E. Reading a folder

**BA-R140** WHEN `read_file` names a folder in the workspace, the workspace itself or the skills folder, by any spelling, THE SYSTEM SHALL answer `'<path>' is a folder, not a file. Use glob to list its files.` and SHALL NOT call it denied. For the skills folder it says `Use glob with this path to list its files.` A path that a rule denies stays denied.
Proves: reading-a-folder-says-how-to-list-it (new, a folder, `.` and the bare long address); `security::tests::a_root_form_may_be_read_as_a_folder` (new, the skills folder too)
Status: pending

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
