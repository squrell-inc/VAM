---
feature: Fix how agents use VAM's tools
code: TU
lane: tool-use (branch fix/tool-use, VAM only)
phase: TU2
title: Clearer tool descriptions and an introduction
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: coordinator, under Roshan's message of 2026-12-24 19:31 UTC (approve recommendations overnight)
approved_at: 2026-12-24
design: design/tool-use-part-2.md (sections 2, 4, 5, 6 and 7, phase line TU2 in section 8)
depends_on: TU1 (spec/features/tool-use/1-one-set-of-rules.md); both edit the same instructions
tracker: .cursor/workstreams/tool-use.md (made at /build)
requirement_ids: TU-R200 to TU-R249
new_routes: []
changed_routes: []
repos:
  - VAM
amends:
  - MD-R13 (spec/features/memory/2-agent-discovery.md), see TU-R208
  - HH-R121 (spec/features/harness-hardening/12-write-long-files-in-parts.md), wording for `run`, see TU-R201
locked_decisions_relied_on:
  - HP-R14, the first sentence of `page_publish` says to load the `vam-pages` skill
  - HB-R15 and HB-R16, the first system message is static and the same for two people
  - HB-R21, tools already offered keep their place and order after a skill load
  - Tool examples switch, an example is added at the end of a description and nothing else changes
---

# TU2: Clearer tool descriptions and an introduction

Read against VAM `fix/tool-use` at `7a84adc`. TU1 is not built yet, so its text is taken from its design.

## Intent

Twelve built-in tools say when to use them, when not to, and what to use instead. Every agent starts
with a short introduction to VAM. A description never sends an agent to a tool it doesn't have.

## Out of scope

- Tool names, inputs, limits, results, permissions and approvals.
- Every other tool's text: `write_file`, `todo_write`, `view_page`, `ask_user`, `show`, memory,
  schedule, web, and tools of connected services. The two reply tools change in one word (TU-R209).
- The input schemas (`ask_user`'s changed later on this lane: see AA-R405 in the always-allow spec). The `step` input still mentions `todo_write` when the run has no to-do list.
- The rules, the template file and version 12 (TU1), and what tools answer (TU3).
- Measuring whether models choose better (TU4).
- A test that a tool added later says when to use it. The spec review looks for that.
- `use_app` and `try_app` of lane `feat/agent-apps`. When the lanes meet, `page_publish` needs a line
  about them and the sizes are measured again.

## Terms

- **The 12 tools:** `read_file`, `edit_file`, `delete_file`, `glob`, `grep`, `run`, `load_skill`,
  `post_message`, `page_publish`, `delegate_run`, `background_start`, `ask_person`, as VAM's own
  tools. A skill's or a connected service's tool with the same name is not one of them.
- **New text:** the text for a tool in the design's table "The 12 descriptions", with the changes in
  TU-R201. Small wording edits are allowed in the build if the meaning and TU-R210 hold.
- **Pointer:** a sentence that sends the agent to another tool. TU-R203 lists them all.
  "Use that service's tools" names no tool, so it is not a pointer and always stays.
- **Offered:** in the tool list the model gets at the start of the run or of a resume.

## Requirements

All named tests are new unless marked existing. Unit tests are in `crates/vam-runtime`.

### The descriptions

**TU-R200** WHEN one of the 12 tools is offered THE SYSTEM SHALL describe it to the model with its new
text: when to use it, when not to where a mix-up is likely, and the limits the design lists.
Proves: a-tool-description-names-only-tools-the-run-has; unit test `the_twelve_descriptions_say_when_to_use_them` (one fixed expected text per tool, every tool offered)
Status: met

**TU-R201** WHEN the new text differs from the design's table THE SYSTEM SHALL differ only as follows:
(a) `delegate_run`: the sentence with two pointers becomes two, "For a long job you could do yourself,
use background_start. To ask a colleague, use ask_person."; (b) `delegate_run`: "sees only your
`message`" becomes "sees only your `message`, plus the earlier thread if you pass `threadId`"; (c)
`page_publish`: the text of TU-R207; (d) `run`: "It can't reach a connected service: use that
service's tools." becomes "For something kept in a connected service, use that service's tools."
Reason: (b) and (c) correct a wrong fact, and (c) keeps HP-R14. For (d), a script can call a web API that a loaded skill
explains, and Part 1 allows that.
Proves: unit tests `the_twelve_descriptions_say_when_to_use_them`, `test_write_file_schema_lists_content_base64` (changed: its check of the old `run` sentence, from HH-R121)
Status: met

**TU-R202** WHEN TU2 ships THE SYSTEM SHALL keep the name, input schema, side effect, provider and
digest of every tool as they are, so permission rules, open approvals and saved choices still match.
Proves: unit tests `only_the_words_changed` (name, schema, side effect, provider and digest of the 12 and the two reply tools against fixed values)
Status: met

### Pointers

**TU-R203** WHEN one of the 12 tools is offered THE SYSTEM SHALL keep each pointer below only if the
tool in the last column is offered too, and leave the rest of the text as it is, with no double space
or broken sentence.
Proves: a-tool-description-names-only-tools-the-run-has; unit test `a_pointer_needs_its_tool` (each row with and without its tool)
Contract:

| Tool | Pointer | Needs |
|---|---|---|
| `edit_file` | For a new file or a full rewrite, use write_file. | `write_file` |
| `glob` | To search inside files, use grep. | `grep` |
| `grep` | To find a file by name, use glob. | `glob` |
| `run` | To write a file use write_file, not a heredoc or echo. | `write_file` |
| `page_publish` | Load the `vam-pages` skill before you write a card, document, deck or app. | `load_skill` |
| `page_publish` | Test an app with try_app before you publish it. | `try_app` |
| `page_publish` | To work with an app that is already published here, use use_app. | `use_app` |
| `delegate_run` | For a long job you could do yourself, use background_start. | `background_start` |
| `delegate_run` | To ask a colleague, use ask_person. | `ask_person` |
| `delegate_run` | This list is a hint: find others with memory. (after the agents) | `memory` with the kind `agents` |
| `background_start` | For a job that needs another agent's skills or connections, use delegate_run. | `delegate_run` |
| `ask_person` | To ask the person you work for, use ask_user. | `ask_user` |
| `delegate_run`, `background_start`, `ask_person` | For a step of your to-do list, pass its id as `step`. | `todo_write` |

Status: met

**TU-R204** WHEN VAM decides which pointers to keep THE SYSTEM SHALL use the fixed list of TU-R203 and
never search the text for tool names, so an agent's name, a person's name or a connected service's
description that holds a tool's name is never cut.
Proves: unit test `names_are_never_cut` (an agent labelled "use write_file", a tagged person "grep", an MCP tool whose text names `write_file`)
Status: met

**TU-R205** WHILE a run goes on, also after `load_skill`, `find_tools` or `start_playbook`, THE SYSTEM
SHALL keep the text of every one of the 12 tools as it was at the start. WHEN a run resumes or a
follow-up starts THE SYSTEM SHALL work it out again from the tools offered then.
Proves: unit tests `descriptions_stay_the_same_in_a_run`, `a_resume_works_the_descriptions_out_again`
Status: met

**TU-R206** WHEN the tool examples switch is on THE SYSTEM SHALL add the same example as today after
the last sentence that is kept.
Proves: tool-descriptions-carry-one-example-when-enabled (existing); unit test `on_appends_exactly_one_example_and_off_is_byte_identical` (existing)
Status: met

### Pages, hand-offs and replies

**TU-R207** WHEN `page_publish` is offered THE SYSTEM SHALL say in its first sentence to load the
`vam-pages` skill before writing a page, then what the tool is for, and keep every argument rule it
states today, as HP-R14 asks.
Proves: unit test `page_publish_description_names_vam_pages` (changed: same rules, new words)
Contract, the text:

> Load the `vam-pages` skill before you write a card, document, deck or app. This tool publishes a page
> you wrote in the workspace, so the person can open it again: a `card` (a small summary), a `document`,
> a `deck` (slides) or an `app`. Use it for something to keep, look at or use. For a short answer, just
> reply. Save the file in one step and publish in the next. `path` is the HTML file of a document or
> deck (the images and fonts it names go along), a card's `page.blocks`, or an app's `page.json` (its
> page, handler and files go along). `title` is 1 to 120 characters. `size` (`s`, `m`, `l`) is for
> cards. `refresh` is a note, up to 1000 characters, on how to refresh it. `show` (default true) posts
> it in chat. The same path again adds a new version. Only the person can share it with others. Test an
> app with try_app before you publish it. To work with an app that is already published here, use use_app.

Status: met

**TU-R208** WHEN `delegate_run` or `ask_person` is offered THE SYSTEM SHALL end its text with the agents
or tagged people of the task, in the same form and with the same cleaning and limits as today, and for
`delegate_run` then the sentence on `memory`. WHEN `memory` can't look up agents
in this run THE SYSTEM SHALL leave out "find others with memory". This changes MD-R13, which shows it
always.
Proves: unit tests `delegate_run_lists_hints_and_points_to_memory` (changed), `ask_person_description_neutralises_labels` (existing)
Status: met

**TU-R209** WHEN `request_reply` or `request_decline` is offered THE SYSTEM SHALL call the colleague
"them", not "her", and change nothing else in the text.
Proves: unit test `the_reply_tools_say_them`
Status: met

### Size

**TU-R210** WHEN the plain agent of TU1's size test is built, with the 10 tools `read_file`,
`write_file`, `edit_file`, `delete_file`, `glob`, `grep`, `load_skill`, `run`, `todo_write` and
`view_page`, THE SYSTEM SHALL keep its instructions at 4,500 characters or fewer (this replaces TU1's
4,000), and its instructions plus tool definitions at 10,000 or fewer.
Proves: TU1's size test (changed limit); unit test `instructions_and_tools_stay_within_10000_characters`
Contract: a definition is the name, the description and the input schema text. Today the 10 are 4,367 characters; with the new texts they are about 5,200. TU1's size test does not exist yet; TU2 is built after it
Status: met

### The introduction

**TU-R211** WHEN a run starts or resumes THE SYSTEM SHALL put the introduction of the design's section 2
in the first system message, after the agent's name and role and before every rule of TU1, also for an
agent with no file, shell or web tools.
Proves: every-agent-starts-with-an-introduction; unit test `the_introduction_comes_before_the_rules`
Status: met

**TU-R212** WHEN `page_publish` is offered THE SYSTEM SHALL include the introduction's line on pages, and
leave it out otherwise.
Proves: every-agent-starts-with-an-introduction; unit test `the_page_line_needs_page_publish`
Status: met

**TU-R213** WHEN two people start the same agent with the same tools THE SYSTEM SHALL give both the same
introduction, with no name, Space or date in it, and keep it unchanged for the whole run.
Proves: unit test `the_introduction_depends_only_on_the_tools`
Status: met

**TU-R214** WHEN the introduction is added THE SYSTEM SHALL fill it in from the agent's machine through a
place the template already has, with no new placeholder and no new template version, so an older
machine image never shows a raw placeholder and works as it does with TU1 alone.
Proves: unit test `the_template_has_only_known_placeholders` (the placeholders of `templates/SYSTEM.md` are the ones TU1 ships, version 12). An older image itself is not run
Status: met

### Docs

**TU-R215** WHEN TU2 ships THE SYSTEM SHALL say in `docs/src/content/docs/runtime/tools.md` that a
pointer is shown only when its tool is offered, and in `docs/src/content/docs/runtime/agent.md` that
the instructions start with the introduction.
Proves: Unproven (docs text; the docs build checks links)
Status: met

## Scenarios

New, mock model, `needs: process`:

- `a-tool-description-names-only-tools-the-run-has`: an agent with `read_file`, `write_file` and
  `edit_file` gets the `edit_file` text that names `write_file`. A second agent has `read_file` and
  `edit_file` only, and its text doesn't name it. (Uses the mock's `toolDescribed`; one new world piece
  for the second agent.)
- `every-agent-starts-with-an-introduction`: an agent that may not publish has the introduction without the line on
  pages. An agent that may publish has the line. (Uses `systemAt`, index 0.)

Changed: none. No existing scenario matches on the old texts.

## Release notes

- The guest image must be rebuilt. With an old image, agents keep the old descriptions and get no
  introduction.
- The first call after the update misses the model's cache once per thread.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | MD-R13 | B | coordinator for Roshan | (spec approval) | "find others with memory" only when the run can look up agents (TU-R208) |
| 2026-12-24 | TU-R201, TU-R207 | B | coordinator for Roshan | (spec approval) | Four corrections to the design's texts. HP-R14 stays: the pages skill is named in the first sentence |
| 2026-12-24 | HP-R14 | A | inside TU-R203 | TU2 wave 1 | Found in the review, no change to behaviour: a run without `load_skill` can't load the pages skill (HP-R10 hides it too), so `page_publish` leaves that sentence out there. With `load_skill` HP-R14 holds as written |
| 2026-12-24 | TU-R211, TU-R212 | A | inside the plan | TU2 wave 1 | Scenario setup only: its first agent is one that may not publish. The plain test agent has no rules, so it is offered `page_publish`. What the scenario expects is unchanged |
| 2026-12-26 | TU-R203, TU-R207 | A | the design asks for it (Part 2, "For the merge") | release | The lanes met: `page_publish` ends with two pointers, to `try_app` and `use_app` |
| 2026-12-26 | TU-R207 | B | coordinator for Roshan, 2026-12-26 19:43Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | The sentence about `size` says columns by rows, for a card or an app, and the schema lists eight values (AH-R305, AH-R314). |
| 2026-12-29 | TU-R201 | A | coordinator 2026-12-29 19:22Z | #623 | `page_publish`'s description also names `apps/<name>/app.blocks` (full-apps FA-R49) |
| 2026-12-31 | TU-R201 | A | the approved FA16 spec (coordinator 2026-12-30T19:50Z) | | `page_publish`'s description says that an app can have many screens, in `screens/` (full-apps FA-R398) |
