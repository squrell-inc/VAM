---
feature: Harness basics
code: HB
lane: harness-basics (branch fix/harness-basics)
phase: HB2
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-09 20:27Z, under Roshan's 2026-12-09 delegation for the harness lanes
approved_by: (pending)
design: design/harness-basics.md (§2 logic item 3, §4 "Guest to host" bullet, §5, §6 row "History edited", §7 rows host cache plan, progressive skill loading and N0 brief, §8 HB2 and Later, §9 answers 3 and 4)
tracker: .cursor/workstreams/harness-basics.md
new_routes: []
locked_decisions_relied_on:
  - Harness decision 6 (the harness never loosens security): tools added after a skill load still pass the advertised-tools filter, and Cedar still gates every call
  - Harness decision 7 (model-specific handling lives in the catalog): cache mode and TTLs come from the catalog entry
  - Harness decision 9, choice N0 (the pinned brief is the one push, frozen for the run, in the per-run system block)
  - Host cache plan: built on the host from the catalog entry (`CachePlan::for_entry`, `cache.rs:98`), never from guest input
---

# HB2: Cache stays warm

Notes:
- `load_skill` already returns the skill's text: `Loaded skill '<id>'.\n\n<body>` (`skills.rs:1008`). Today the same text also goes into the system prompt (`agent.rs:1182-1203`). HB2 only stops the rewrite; the tool result is unchanged.
- Loaded skill tools are sorted by name and placed before `step_complete`, `run_step` or `start_playbook`, and `task_complete` is last (`skills.rs:937-1007`, `agent.rs:3373-3399`). So today a skill load moves tools that were already offered. HB-R21 replaces that order after a load. Run start and resume keep today's order.
- Several places assume exactly one system message at `messages[0]`: guest compaction (`compaction.rs:141, 239`), the checkpoint (`hitl_checkpoint.rs:167, 215`), resume restore (`agent.rs:483`) and the host thread recorder and its system digest (`thread_recorder.rs:1007-1011, 1100`). HB-R23 keeps their behaviour for two messages. The design does not list them.
- Static block + per-run block is byte-equal to today's single prompt, so the recorder's digest over both is the same as today's digest, and no `prompt_change` is recorded on upgrade.
- Tool lists in block 1 (`delegate_run`, `ask_person`, per-person Cedar rules) can differ per person. HB-R16 limits the two-person claim to agents without `delegate_run` and `ask_person`, so no change is needed.
- Block 1 repeats the tools inventory as it was at run start and never changes. Tools added by a skill load are known to the model from the tool definitions and the `load_skill` result.
- A guest may send more than two system messages. Each becomes its own block in order, marks sit only on the first and the last (HB-R17), and the host does not refuse them.
- With thinking replay (HB3), any system rewrite drops the stored thinking. HB2 removes the `load_skill` rewrite. The `start_playbook` rewrite stays (Later).
- The paid check depends on the static prefix (tools + first block) being at least Haiku's minimum cacheable length. If it is shorter, the check reports 0 reads, and that tells us nothing about HB2. HB-R25 makes this a precondition.

## Intent

Two people running the same agent share one cached prefix, and a run's cache survives skill loads and the todo note. The guest sends the system prompt as two system messages: static first, then per run (pinned brief, memory map). The Anthropic provider sends each one as its own system block with its own cache mark. The moving mark goes on the last stored message, so it is never on the recitation note. `load_skill` no longer rewrites the system prompt: the skill's text is in the tool result, and new tools are added after the ones already offered.

## Out of scope

- `start_playbook`'s system rewrite (an accepted miss, `agent.rs:1335-1358`), a mark after the base tools, tool descriptions sent twice, inline tool definitions: design §8 Later.
- Thinking replay and effort (HB3). Template placeholders and `SYSTEM.md` (no change).
- OpenRouter and gateway cache fields, and the OpenAI cache key. OpenRouter and OpenAI-compatible cache marks stay unchanged (OpenRouter keeps one static mark on the last system message, and the OpenAI cache key is per owner and thread, so two people never share an OpenAI cache).
- The tools inventory in block 1 stays frozen at run start; it does not name tools added by a skill load.

## Allowed routes

None. No new route, tool, event kind or proto field. The guest sends two `system` messages in the existing list.

## Requirements

### Two system blocks

**HB-R15.** WHEN the guest builds its system prompt at run start, follow-up or resume, THE SYSTEM SHALL send it as two `system` messages at the head of the list. The first (static) holds the rendered template and the playbook offer section, in today's order. The second (per run) holds the pinned context section and then the memory map section (`instruction.rs:652-686`). The two texts joined with nothing SHALL equal today's single prompt. When the per-run text is empty, only the first message is sent.
Scenario: `the-pinned-brief-rides-in-the-second-system-message` (new); unit test `system_prompt_splits_into_static_and_per_run` (new)
Status: pending

**HB-R16.** WHEN two different people each run the same agent version, with the same tools and image, and the agent offers neither `delegate_run` nor `ask_person`, THE SYSTEM SHALL send byte-identical first system blocks and different second blocks when their pinned briefs differ.
Unproven in CI: request bodies are not visible to a scenario. Unit test on recorded Anthropic bodies `two_people_send_the_same_static_block` (new). Real check: `two-people-share-the-static-block-on-haiku` (HB-R25).
Status: pending

**HB-R17.** WHEN the Anthropic provider builds a body, THE SYSTEM SHALL send each non-empty `system` message as its own text block, in order, instead of joining them (`provider.rs:1264-1270`). Under explicit breakpoints, the first and the last system blocks each SHALL carry a mark with the plan's `static_ttl`; the per-run block is frozen for the run, so it gets the long TTL when the entry has one. Any blocks between them carry no mark. With no system message, the static mark stays on the last tool, as today. With more than two system messages, each is its own block in order and only the first and last carry marks; the host does not refuse them. A body never carries more than 4 marks, and the downgrade retry carries none, as today.
Unproven: provider wire; unit tests `anthropic_body_sends_each_system_message_as_a_marked_block`, `anthropic_body_never_carries_more_than_four_marks` (new)
Status: pending

**HB-R18.** WHEN the Anthropic provider places the moving mark, THE SYSTEM SHALL put it on the last block that may carry a mark (text, tool use or tool result; never a thinking or redacted thinking block) of the last stored message. WHEN the request's context hint lane is `Note` and its last message is a recitation note (`vam_spec::compaction::is_recitation_note`), the note is not stored: THE SYSTEM SHALL put the mark on the last markable block built from the message before it (which may be in the same API message, since consecutive user content is merged) and SHALL leave the note's block unmarked, so a note always sits after the mark.
Unproven: marks are not visible to scenarios; unit tests `moving_mark_sits_before_the_recitation_note` and `moving_mark_skips_thinking_blocks` (new). `todo-is-recited-each-turn-when-enabled` (existing) is a no-regression check only.
Status: pending

**HB-R19.** WHEN the OpenAI-compatible provider builds a body, THE SYSTEM SHALL send both `system` messages as they are, in order, with today's marking rule.
Unproven: provider wire; unit test `openai_body_keeps_both_system_messages` (new)
Status: pending

### Skill loads append

**HB-R20.** WHEN `load_skill` succeeds, THE SYSTEM SHALL leave both system messages unchanged and return today's result text, `Loaded skill '<id>'.` followed by the skill's text.
Scenario: `a-loaded-skill-comes-back-in-the-tool-result-not-the-system-prompt` (new); unit test `load_skill_does_not_rewrite_the_system_messages` (new)
Status: pending

**HB-R21.** WHEN `load_skill` succeeds, THE SYSTEM SHALL keep every tool already offered in the same position and order, including `start_playbook`, `step_complete`, `run_step` and `task_complete`. It SHALL then append the newly loaded skill's tools that pass the advertised-tools filter after every tool already offered, `task_complete` included, sorted by name among themselves. So `task_complete` is no longer last after a load (the `agent.rs` ~3390 invariant changes). A repeat load or a failed load leaves the list unchanged.
Scenario: `a-loaded-skill-comes-back-in-the-tool-result-not-the-system-prompt` (new; `offersTool`), `host-tool-output-fits-frame` (existing, still passes); unit test `skill_tools_append_after_offered_tools` (new)
Status: pending

**HB-R22.** WHEN a loaded skill declares a tool the host did not advertise, THE SYSTEM SHALL not add it to the list, and Cedar SHALL still decide every call to an added tool.
Scenario: `denied-tool-tells-the-model-who-can-allow-it` (existing, still passes); unit test `appended_skill_tools_still_pass_the_advertised_filter` (new)
Status: pending

### Resume and history

**HB-R23.** WHEN the guest compacts, checkpoints or resumes, THE SYSTEM SHALL treat the leading system messages (one or two) as the prompt: compaction keeps both and never summarises them, the checkpoint stores neither, and resume replaces both with freshly built ones. WHEN the host records an exchange, THE SYSTEM SHALL take all leading system messages as the system part, digest their text joined with nothing, and never record them as thread turns.
Scenario: `follow-up-after-compaction`, `compaction-keeps-an-early-correction`, `a-pinned-fact-is-in-the-next-threads-prompt` (existing, still pass); unit tests `compaction_keeps_both_system_messages`, `checkpoint_drops_both_system_messages`, `recorder_digests_all_leading_system_messages` (new)
Status: pending

**HB-R24.** WHEN a run starts or resumes with skills already loaded, or `start_playbook` succeeds, THE SYSTEM SHALL build both system messages and the tool list as today: loaded skills' text in the first block (`skill_extensions`) and tools in boot order (resume rebuilds in boot order, so its list differs from the live run's only by the appended tools). A resume or a playbook start may therefore break the cached prefix once.
Unproven: an accepted, unchanged behaviour; unit tests `resume_rebuilds_both_system_messages_with_loaded_skills`, `resume_tool_order_differs_only_by_appended_tools` (new)
Status: pending

### Proof and docs

**HB-R25.** WHEN the static block is longer than `claude-haiku-5-5`'s minimum cacheable prompt length (confirm the value at build) and two different people each run a one-call chat with the same agent on `claude-haiku-5-5`, one after the other within the cache TTL, THE SYSTEM SHALL report on the second run's receipt `metering.cacheReadTokens` above 0. The first person's `cacheWriteTokens` SHALL also be above 0. Their second blocks differ, so the read can only come from the tools and the static block.
Scenario: `two-people-share-the-static-block-on-haiku` (new, real model, manual, run once at phase end; paid check approved by Roshan on a decision card 2026-12-09 20:13Z, "Yes, one check per phase")
Status: pending

**HB-R26.** WHEN HB2 ships, THE SYSTEM SHALL document the two system blocks, the marks and the note rule in `docs/src/content/docs/runtime/inference.md` (Prompt caching), and that skill text comes back in the `load_skill` result in `docs/src/content/docs/runtime/agent.md`.
Unproven: docs; checked by the docs build (`vam-e2e check`) and the spec review.
Status: pending

## Scenarios

| Scenario | Kind | Proves |
|---|---|---|
| `the-pinned-brief-rides-in-the-second-system-message` | new, `needs: process`, mock | HB-R15: the first person pins a fact (pieces as in `a-pinned-fact-is-in-the-next-threads-prompt`). In their next thread, system message 1 holds `## Pinned context` and the fact, and message 0 holds neither. A second person's run has no `## Pinned context` in any system message. |
| `a-loaded-skill-comes-back-in-the-tool-result-not-the-system-prompt` | new, `needs: process`, mock | HB-R20, R21: pieces `skill-host-fixtures`, `agent-with-host-fixtures`. After `load_skill`, a rule with `systemContains: "# skill-host-fixtures-<scenario id>"` (the skill body's heading, which is not in the catalog line) replies `rewritten`. Otherwise, with `offersTool: host_echo`, it calls `host_echo`. The thread's tool result holds the heading, and the reply is `kept`. |
| `two-people-share-the-static-block-on-haiku` | new, `model:` block, real model, manual | HB-R25: run once with `--firecracker --bench --real --model claude-haiku-5-5 -k 1`. Two identities, the same agent without `delegate_run` or `ask_person`, one greeting each, no tools called. Reads both receipts. Not in CI. |

Wave 0 deliverable: a mock rule `systemAt: { index, contains }` that holds when the system message at that position (counted from 0 among system messages) contains every given text, and `lacks` for the opposite. If the bench runner can't run two identities in one trial, the manual check runs as two `vam` chats on a bench node, and the result is recorded in the tracker.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-09 | HB-R23 | A | coordinator for Roshan | (spec approval) | Beyond design: compaction, the checkpoint, resume and the host recorder assumed one system message. |
| 2026-12-09 | HB-R16 | A | coordinator for Roshan | (spec approval) | Two-person result limited to agents without `delegate_run` and `ask_person` (their per-person text is in tools and the first block). |
| 2026-12-09 | HB-R17 | A | coordinator for Roshan | (spec approval) | The per-run block gets the same long TTL as the static block. |
| 2026-12-09 | HB-R21 | A | coordinator for Roshan | (spec approval) | `task_complete` is no longer last after a skill load; new tools append after it. |
| 2026-12-09 | HB-R23 | A | coordinator for Roshan | (spec approval) | The named unit tests for compaction, the checkpoint and the recorder are added beyond the design. |
