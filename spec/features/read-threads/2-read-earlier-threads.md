---
feature: read-threads
code: ET
lane: read-threads (branch feat/read-threads)
phase: ET2
title: Read earlier threads
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card, option "Approve with both additions")
approved_at: 2026-12-24
design: design/read-threads.md (sections 2 to 6 and 9, section 8 row ET2)
scope: https://claude.ai/artifact/XpugKz6yGyGUYQivCxXdxm (Part B)
tracker: .cursor/workstreams/read-threads.md
new_routes: []
changed_routes: []
proto_changes: []
locked_decisions_relied_on:
  - Every agent gets the tool, reading only, newest page first, no index (design section 9, answers 1, 2, 3 and 5).
  - A scheduled thread can be read, but a scheduled run can't read others (design section 9, answer 4).
  - Run recall never reaches another thread (RC-R6): unchanged. The limit is lifted by a separate tool.
  - HB-R15: the static system message is the same bytes for the same tool list.
  - MS-R8: `remember` asks first once a run has seen flagged text.
  - Builtin protected paths unchanged: .vam/workspace.json, .vam/SYSTEM.md, .vam/threads/ (primitives.rs).
---

# ET2: Read earlier threads

Notes: read against the lane tip `dd3c6b9` (VAM `main` at `51058d0` plus ET1). Paths are under `crates/`. The marks
**[P1]** and **[P2]** are choices the owner made with this spec, listed in "Changes to approved requirements and design".

## Intent

A new chat can't see the person's earlier threads. This phase adds one built-in tool, `read_threads`, that lists,
searches and opens the person's own threads in the same Space. vamd answers it from the thread logs it already
keeps. The agent then continues from the real words instead of asking for a recap.

## Out of scope

- The design's follow-ups: the saved summary before the newest page, the thread title in the app, a search index.
- Any change to `memory`, run recall, or what a thread route returns.
- Reading other Spaces, other people's threads, or tool results and files of an earlier thread.
- Shared Apps, and runs that a schedule, another agent or a colleague's request started.
- Steps of a plan job: they keep the tools they have today.
- Proof that a real model asks which thread, or names the one it used. The scenarios use the mock model.

## Allowed routes

None. The call uses the existing guest-to-vamd host tool call (`ExecuteHostTool`), as `memory` does. No route, proto
field, run input, table, event or receipt field is added or changed.

## How it is built

| Part | Where |
|---|---|
| Tool spec, argument check, 20 s wait, fence, instruction line | `vam-runtime`: `skills.rs`, `agent.rs`, `instruction.rs`, new `read_threads.rs` |
| Offered or not, decided once per run when vamd fills the session's tool catalog | `vam-orchestrator`: `manager.rs` and `outside_action_confirm.rs` (as `gate_triage`), `session_targets.rs`, `security.rs` (`OUTBOX_OVERLAY`) |
| The answer | `vam-orchestrator`: new `read_threads.rs`, called from `host_tools.rs` |
| Lists that name every built-in | `app_surface.rs` (`OWN_TOOLS`), `effect_path.rs` (`is_internal_adapter`) |

## Requirements

### When the tool is there

**ET-R7** WHEN a run was started by the person's own message (its `source` is empty), has a Space, is not a shared
App's, and is in a thread started by a person or a schedule, THE SYSTEM SHALL offer `read_threads`, also to an agent
whose policy is `default: deny`, `default: ask` or an old-format policy, and run it without an approval card.
Proves: a-new-thread-continues-an-earlier-one; Unproven for `default: ask` (unit test:
vam-orchestrator::session_targets::read_threads_is_kept_by_default_and_a_naming_rule_wins) and the old format (unit
test: vam-orchestrator::security::an_old_format_policy_permits_read_threads)
Status: met

**ET-R8** WHEN any condition of ET-R7 does not hold (a schedule, any other trigger, another agent, a report, a
colleague's request, a card refresh or a background job started the run, or it has no Space, is a shared App's, or is
in a request, sub-agent or background thread) THE SYSTEM SHALL leave `read_threads` out of the run's tool list.
Proves: a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read; Unproven for the other cases (unit test:
vam-orchestrator::read_threads::only_a_persons_run_in_a_plain_thread_is_offered_the_tool)
Status: met

**ET-R9** WHEN an agent has a rule that names `builtin:read_threads`, or an organisation or source block covers it,
THE SYSTEM SHALL follow that rule or block instead of ET-R7 from the next run on: `deny` leaves the tool out and `ask`
shows the normal approval card.
Proves: an-agent-that-may-not-read-threads-is-not-offered-the-tool; Unproven for `ask` and the blocks, because vamd
passes no organisation rules yet (unit test:
vam-orchestrator::session_targets::read_threads_is_kept_by_default_and_a_naming_rule_wins)
Status: met

**ET-R10** WHEN the runtime builds the system text THE SYSTEM SHALL include under `## Other threads`, once and in the
static system message, exactly "Earlier threads in this Space: use read_threads. If more than one fits, ask which. Say
which thread you used." when the run's tool list holds `read_threads`, and the ET-R1 text when it doesn't, for any
reason (an old vamd included), and never both.
Proves: a-new-thread-continues-an-earlier-one, a-new-thread-is-told-it-cannot-read-other-threads,
a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read; Unproven for "once" and an old vamd, because the
e2e runner can't mix versions (unit test: vam-runtime::instruction::the_other_threads_line_follows_the_tool_list)
Status: met

### Which threads

**ET-R11** WHEN vamd gets a `read_threads` call THE SYSTEM SHALL check the ET-R7 conditions again from the run itself,
never from the arguments, and answer `threads_unavailable_here:` when one no longer holds.
Proves: Unproven (the tool isn't offered to such a run, so the mock can't reach it; unit test:
vam-orchestrator::read_threads::a_run_that_may_not_read_is_refused_on_each_call)
Status: met

**ET-R12** WHEN vamd answers a call THE SYSTEM SHALL read only threads that have the run's owner and Space, were
started by a person or by a run whose `source` is exactly `broker:vam.schedule`, are not the current thread and hold
at least one message to show, and give the same `threads_not_found:` text for an `open` of any other id, whether
missing, foreign or excluded, and for a deleted Space.
Proves: only-your-own-threads-in-this-space-are-found,
a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read; Unproven for the excluded kinds, other triggers
and the same words (unit test: vam-orchestrator::read_threads::every_unreadable_thread_gets_the_same_words)
Status: met

### List, search and open

**ET-R13** WHEN the call has no `open` THE SYSTEM SHALL answer `{"threads": [...]}` with up to `limit` threads (1 to
10, default 5), latest message first, each with `thread`, `title`, `started`, `lastMessage` (RFC 3339, UTC) and
`messages` (the number shown), and with a `query` only those whose title and shown messages together contain every
word of it as a piece of text in any letter case, each with a `snippet` of at most 200 characters around the first
match in a message, or from the start of the newest message when only the title matches.
Proves: a-new-thread-continues-an-earlier-one; Unproven for order, limit and the word rule (unit tests:
vam-orchestrator::read_threads::the_list_is_newest_first_and_keeps_to_the_limit,
vam-orchestrator::read_threads::a_search_needs_every_word_in_shown_text)
Status: met

**ET-R14** WHEN the call has `open` THE SYSTEM SHALL answer with the title, the dates and one page of the shown text,
cut by the paging rules below.
Proves: a-long-earlier-thread-opens-at-its-newest-page; Unproven for joining pages without a gap (unit test:
vam-orchestrator::read_threads::the_pages_join_to_the_whole_thread)
Status: met

Paging rules (part of ET-R14):

- The shown text is every shown message in order, oldest first. An `offset` is a byte position in it.
- A page holds at most 16,384 bytes of shown text (`PAGE_BYTES`, as in run recall). The title, dates, markers and
  fence are extra. A page never cuts a character.
- Without `offset`, the page ends at the end of the text. It starts at the first message start that lets it fit, or
  inside the last message when that alone is larger than a page.
- With `offset: N`, the page starts at N and ends after at most 16,384 bytes.
- `[earlier: offset N]` comes first when text precedes the page. N opens the page before it. `[more: offset M]` comes
  last when text follows the page. M is where the page ends. Passing back either value leaves no gap; two pages may
  overlap.
- When ET-R18 stopped the reading, the first line is "[more: true, older messages were not read]" and offsets count
  from the oldest message that was read.

### What a thread shows

**ET-R15** WHEN a thread is listed, searched or opened THE SYSTEM SHALL use only the person's messages ("You"), the
agent's written answers ("Agent", including the `summary` of a `task_complete` call **[P1]**), sub-agent reports and
colleague replies (with who wrote them), and a line `tools used: ...` with tool names only (without `task_complete`),
and never tool arguments or results, cards, form answers, images, reasoning, automatic summaries, removed text or
messages that VAM itself wrote to the model.
Proves: a-new-thread-continues-an-earlier-one (words, the tools line, no tool result); Unproven for the rest (unit
test: vam-orchestrator::read_threads::a_thread_shows_only_what_people_and_agents_wrote)
Status: met

Who wrote a record with the role `user`:

- The first one of a run belongs to whoever started the run: "You", "Schedule", or the agent or colleague by name.
- A later one is the person's only when it matches a delivered message of that run in `run_inbox`. vamd clears the
  text there on delivery, so from this phase it keeps the length and sha256 of the delivered text in the row's
  existing, unused `log_record_id` column, and matches on that (messages joined as `steers_in_log` joins them).
  Messages delivered before this phase have no such mark and are left out.
- Every other one is VAM's own (nudges, loop warnings, review and resume notes) and is left out.
- The person's messages are shown as typed, without the lines VAM adds.

**ET-R16** WHEN the log holds a turn more than once because VAM saved it again THE SYSTEM SHALL show it once, at its
first place, still show a turn that was set aside and never saved again, and never show a discarded retry.
Proves: Unproven (the e2e format can't count a text inside one tool result; unit test:
vam-orchestrator::read_threads::a_turn_saved_again_is_shown_once_at_its_first_place)
Status: met

A turn is a copy when it follows a set-aside point (a rollback, or a `compaction` record with the reason `rebase`) and
matches the set-aside turns side by side: same content, or same tool call id. Matching stops at the first difference.
The same words sent twice by the person are not a copy. A record with the run-names field `origin` is always a copy;
this phase works without that field.

**ET-R17** WHEN a thread is from before the log existed, or its log is broken partway, THE SYSTEM SHALL show the saved
timeline's messages and answers, or the part that checks out followed by the line "[the rest of this thread can't be
read]".
Proves: Unproven (needs hand-made files; unit test:
vam-orchestrator::read_threads::an_old_timeline_and_a_broken_log_show_what_can_be_read)
Status: met

### Limits and errors

**ET-R18** WHEN a call has read 64 MB of logs, or has been reading for 15 seconds, THE SYSTEM SHALL stop, having
read the newest threads and the newest part of each first, and answer with what it has and `more: true`, which a list
or search also says when more threads fit than `limit` allows or one thread could not be read.
Proves: Unproven (64 MB and 15 s are too large for a scenario; unit test:
vam-orchestrator::read_threads::a_call_stops_at_its_limits_and_says_more)
Status: met

**ET-R19** WHEN the arguments have an unknown field, a wrong type, an empty `query` or `open`, a `limit` outside 1 to
10, an `open` together with `query` or `limit`, an `offset` without `open`, or an `offset` past the end, THE SYSTEM
SHALL answer `threads_bad_request:` with what is wrong, and vamd SHALL repeat the check that the guest makes.
Proves: Unproven (unit tests: vam-runtime::read_threads::wrong_fields_are_refused_before_the_host_call,
vam-orchestrator::read_threads::wrong_fields_and_an_offset_past_the_end_are_refused)
Status: met

**ET-R20** WHEN the guest has no answer within 20 seconds, vamd restarts during the call, or nothing of the thread to
open can be read THE SYSTEM SHALL answer `threads_unavailable:` and let the run go on.
Proves: Unproven (needs a slow or stopped vamd; unit test:
vam-runtime::read_threads::a_failed_or_late_host_call_reads_as_unavailable)
Status: met

### Safety and record

**ET-R21** WHEN a call succeeds THE SYSTEM SHALL give the model the whole answer inside the existing data fence with
the source `vam:threads`, with any fence-like text in it made harmless and no cut by `calls.resultCap`, and scan it
as other outside text is scanned, so that a hit writes the existing `vam.v1.vendor_text.flagged` event and
`remember` asks first in that run **[P2]**.
Proves: a-new-thread-continues-an-earlier-one (the fence); Unproven for the rest (unit tests:
vam-runtime::read_threads::a_full_page_stays_whole_inside_its_fence,
vam-orchestrator::read_threads::a_trap_in_an_old_thread_flags_the_run)
Status: met

**ET-R22** WHEN a `read_threads` call ends THE SYSTEM SHALL keep the call and the opened thread's id in the run's log,
and no words from the answer in the receipt or the effect journal.
Proves: a-new-thread-continues-an-earlier-one; Unproven for the journal (unit test:
vam-orchestrator::effect_path::read_threads_is_never_journaled)
Status: met

**ET-R23** WHEN a skill or connector tool is also named `read_threads` and the run is offered the built-in THE SYSTEM
SHALL refuse the session with the existing name collision error.
Proves: Unproven (existing behaviour; unit test: vam-orchestrator::session::a_skill_named_read_threads_is_refused)
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model. No change to the e2e runner is needed.

| Scenario | What happens | Proves |
|---|---|---|
| `a-new-thread-continues-an-earlier-one` | With `agent-with-builtins` (`default: deny`) the person plans something and the agent writes a file. In a new thread the mock checks the with-tool line, lists, searches two words, then opens `{{last:th_}}`. The opened page is fenced and holds the old message, the old answer and `tools used: write_file`, and not the words written to the file. No card is shown. The run's thread record holds the opened id, and the receipt lacks the old words. | ET-R7, R10, R13, R15, R21, R22 |
| `a-long-earlier-thread-opens-at-its-newest-page` | The first thread has a start marker, an answer of over 16 KB (`fillerBytes`) and an end marker. `open` shows the end marker and `[earlier: offset`, and not the start marker. `offset: 0` shows the start marker and `[more: offset`. | ET-R14 |
| `only-your-own-threads-in-this-space-are-found` | The admin has a thread with agent A. A member asks their agent to open that id, and the admin asks agent B (another Space) to open it. Both tool results start with `threads_not_found:` and lack the words of that thread. The admin then opens it from a new thread with agent A. | ET-R12 |
| `a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read` | A schedule fires in a new thread. The mock sees no `read_threads` and the ET1 text. The person then starts a new thread and names the scheduled thread's id in the message, and the agent opens it. | ET-R8, R10, R12 |
| `an-agent-that-may-not-read-threads-is-not-offered-the-tool` | Two agents, one with a deny rule on `builtin:read_threads`. Only the other is offered the tool. | ET-R9 |

New world piece: `agent-that-may-not-read-threads` (a copy of `agent-with-builtins` plus the deny rule).

Changed scenario: `a-new-thread-is-told-it-cannot-read-other-threads` (ET1) uses `agent-with-builtins`, which gets the
tool in this phase, so it would fail. It moves to the new piece; its steps and checks stay the same.

`offset` values from an answer can't be passed on by the mock (it inserts text only), so the scenario uses the literal
`0` and the unit test follows the real offsets.

## Docs

- `docs/src/content/docs/runtime/tools.md`: a new section "Earlier threads" after Memory, with calls, limits and errors.
- `docs/src/content/docs/runtime/agent.md` (Instructions): which of the two texts a run gets.
- `docs/src/content/docs/security/permissions.md`: `read_threads` joins the tools kept under `default: deny`, and how to
  turn it off.
- `e2e/docs-features.yaml`: the new section and its scenarios.

## Changes to approved requirements and design

The owner chose P1 and P2 with this spec. The other rows fill in details inside the approved design.

| Item | Change | Approval |
|---|---|---|
| ET-R1, ET-R2 | Narrowed from every run to runs whose tool list lacks `read_threads` (ET-R10). The text is unchanged | Design section 4, Roshan 2026-12-24 |
| Permissions, "default deny blocks unlisted tools" | `read_threads` joins the tools kept anyway. Old-format policies need a permit in `OUTBOX_OVERLAY`, as `show` has | Design section 7, Roshan 2026-12-24 |
| RC-R6 | None. Run recall still never reads another thread | Design section 7, Roshan 2026-12-24 |
| **P1.** Closing summary | The design hides tool calls. An agent that ends with `task_complete` puts its last answer in that call's `summary`, so it would be hidden. Shown as "Agent" | Roshan 2026-12-24, with this spec |
| **P2.** Trap scan | The design names the fence only. The answer is also scanned like other outside text, so a hit makes `remember` ask first in that run | Roshan 2026-12-24, with this spec |
| Detail: pages | `[more: offset M]` is added, as in run recall, so an earlier page says where the next one starts | Roshan 2026-12-24, with this spec |
| Detail: time | vamd stops reading at 15 s, so that it can still answer within the design's 20 s | Roshan 2026-12-24, with this spec |
| Detail: result path | The general host tool path cuts a result at 16 KB, fence included. `read_threads` uses the path of `memory`, which doesn't cut | Roshan 2026-12-24, with this spec |
| Detail: old agent image | An image without the tool drops the unknown name (`filter_tools_by_advertised`), so today's behaviour stays. Not testable in this repo | Design section 6 |
| Detail: stored copy | Like any tool result, the answer is saved in the current thread's own log. Nothing else keeps it. A later `read_threads` call never shows it (ET-R15) | Roshan 2026-12-24, with this spec |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | ET-R15 | B | Roshan (decision card, "Build, keep a fingerprint") | none, committed to the lane before the build | Messages typed during a run are matched by a fingerprint kept on delivery, because the inbox text is cleared then. No schema change |
| 2026-12-24 | ET-R15 | A | none needed, reported to Roshan | ET2 wave PR | Found in review. A line inside a message that looks like a speaker label or a marker is shown with "> " in front, so old text can't pass as the person. A report or reply shows only the sender's own words, as "From <name>", and is left out when there are none |
