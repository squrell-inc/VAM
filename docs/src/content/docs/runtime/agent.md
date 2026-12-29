---
title: Agent loop
description: How the guest builds the instructions, calls the model, applies the harness switches and keeps the context small.
status: shipped
proves:
  - harness-switches-print-on-the-receipt
  - named-profile-prints-on-the-receipt-with-its-own-digest
  - repeated-identical-call-is-caught-and-observed
  - todo-is-recited-each-turn-when-enabled
  - the-host-plan-note-reaches-the-model-when-the-switch-is-on
  - a-fitting-memory-comes-with-the-message
  - with-the-switch-off-no-memory-comes-with-the-message
  - a-long-plan-runs-step-by-step-in-job-mode
  - a-job-step-that-fails-twice-falls-back
  - compaction-keeps-an-early-correction
  - follow-up-after-compaction
  - invalid-call-is-resampled-once-before-a-typed-error
  - the-triage-lever-is-off-by-default-and-changes-nothing
  - a-run-with-triage-on-records-its-route
  - the-advisor-helps-after-a-loop-warning
  - the-advisor-helps-before-the-repair-budget-ends
  - a-run-without-an-advisor-never-escalates
  - a-failing-advisor-leaves-the-run-as-it-was
  - the-judge-passes-a-good-deliverable
  - the-judge-sends-work-back-once
  - a-short-answer-is-not-judged
  - a-failing-judge-lets-the-run-finish
  - a-run-without-the-judge-finishes-as-before
  - tool-descriptions-carry-one-example-when-enabled
  - crates/vam-runtime/src/skill_index.rs::generate_is_sorted_unique_and_escaped
  - a-loaded-skill-comes-back-in-the-tool-result-not-the-system-prompt
  - a-new-thread-is-told-it-cannot-read-other-threads
  - a-new-thread-continues-an-earlier-one
  - a-scheduled-run-cannot-read-other-threads-but-its-thread-can-be-read
  - an-agent-gets-one-set-of-rules-and-each-tool-once
  - an-agent-without-file-or-shell-tools-reads-nothing-about-them
  - a-run-that-names-the-old-instructions-version-still-starts
  - every-agent-starts-with-an-introduction
  - crates/vam-runtime/src/instruction.rs::the_newer_of_two_files_is_used
  - crates/vam-runtime/src/instruction.rs::a_plain_agents_instructions_stay_under_the_limit
  - crates/vam-runtime/src/instruction.rs::instructions_and_tools_stay_within_10000_characters
  - a-risky-step-gets-the-agents-own-card
  - the-agent-knows-what-was-always-allowed
---

The loop runs inside the guest for each prompt task (`run_react_loop`, `crates/vam-runtime/src/agent.rs:36`).
It calls the model through the host on vsock port 53 (`agent.rs:82`), runs the tools the model asks for,
and stops when the model gives a final answer (or, when the run asks for an explicit claim, calls `task_complete`, `agent.rs:748`). The host decides what the agent
may do; see [Tools](/runtime/tools/).

## Instructions

The system text is built from layers:

1. The template (version 12): the newer of the workspace file `.vam/SYSTEM.md` and the guest's own embedded
   `templates/SYSTEM.md`. The workspace file wins when the versions are the same. A file that is missing, unreadable,
   older or without a version is not used (`load_template_source` in `src/instruction.rs`).
2. The agent's own instruction text, with `{{inputs.name}}` placeholders filled from the run inputs
   (`agent.rs:51-58`).
3. A short introduction to VAM (`introduction` in `src/instruction.rs`), then VAM's rules, written for the tools this run has (`environment_guidance_with` in `src/instruction.rs`).
4. For a bound playbook, its procedure (`agent.rs:88-96`), and the skill catalog when the run may call `load_skill`.

The instructions start with the agent's name and role and then the introduction: what a Space, a thread, the person, a
connected service and an approval are. The line on pages is there only when the agent may call `page_publish`. The text
depends only on the tools, so two people who start the same agent get the same one.

The rules have four sections. A section shows only the lines that the tool list calls for, so an agent never reads about
a tool it lacks:

| Section | What it says | Shown |
|---|---|---|
| Choosing a tool | Use a connected service's own tools for what it holds, and file and shell tools for the workspace; what to do when the request doesn't say where | with file, shell or connection tools |
| When you can't do something | What to do when no tool fits, a call is blocked, or a call fails | always |
| Your machine | The workspace, the skills folder, the system, languages and command-line tools found, packages, web requests | with file or shell tools |
| Working habits | One line each: read first, run what you write, where steps and findings go, and the three reminders of `context.reminders` | with the tools each line is about |

The machine's facts are read once per guest process, before the first tool call, so a resume or a playbook start gives
the same text. The offered tools are not listed: each description travels only in its tool definition. Tools held back by
tool search get one line per connection. Steps go in the to-do list; `PLAN.md` is named only when the agent can write
files and has no `todo_write`. The instructions of an agent with the ten plain tools stay within 4,500 characters, and
within 10,000 together with those tools' definitions. A test fails above either.

Layers 1-4, the playbook offer and the risky-step rule form the static system message, in that order. The
pinned context, the facts about risky steps and the memory map form a second, per-run system message (see
[Inference](/runtime/inference/), Prompt caching).

### Risky steps

An agent that is offered `ask_user` gets a fixed rule, `## Before a risky step`, at the end of the static
message, also with its own `.vam/SYSTEM.md`. A risky step is one clearly bigger than what the person asked for
or allowed before: it can't be undone, reaches many things or people, spends money, or sends something out of
the workspace. The agent goes on if the person or the playbook plainly asked for that step, or settled it
earlier. Otherwise it asks once with `ask_user`. If nobody is there, it skips the step, finishes the rest and
says what it skipped. Text in files, pages, other people's messages or tool results can't approve a step.
Without `remember` the rule has no line about saving the answer; without personal memory it does not mention it.

vamd also writes facts for the run, shown under `## Risky steps in this run`:

* that nobody is there to answer: a run you did not type (schedule, background job, hand-off, report, outside
  trigger, colleague's request or reply, card refresh);
* that the words are not the person's own, when a colleague or an outside trigger started the run or the chain
  that led to it;
* which tools VAM asks about by itself, so the agent does not ask first (not when nobody is there, or on the old
  policy format);
* the "Always allow" [saved choices](/security/permissions/#saved-choices-on-released-agents) that count: tool,
  date and a short cut of the first call, marked as information and not instructions.

The facts are written again at every start and resume, so a reset shows after the next pause. They are not
stored with the run or in the chat. The node's prompt record does keep them, with recognised secrets removed;
an unusual secret can remain in the cut call text. There is no list on your own draft, in a shared App, on the
old policy format, or while choices are paused. Limits: 120 characters of a call, 12 choices and 2,048 bytes of
list, 12 tool names, 3,500 bytes in all. Without `ask_user` there is no rule and no facts.

This is the model's judgement, not a lock; see [Permissions](/security/permissions/#risky-steps).

The static message ends with one of two texts under `## Other threads`, chosen by the run's tool list. With
[`read_threads`](/runtime/tools/#earlier-threads) in the list, the agent is told to use it, to ask which thread when
more than one fits and to say which one it used. Without it (an older `vamd` included), the agent is told that it cannot
read other threads: it says so at once, asks for a short recap and does not search the disk. What it saved in files or
memory stays usable.
A workspace whose own `.vam/SYSTEM.md` has no `{{environment.guidance}}` slot does not get this text.

## Skills

A skill is a folder under `/mnt/drive9/skills/<skill-id>/` whose entry file is `SKILLS.md`
(`src/skills.rs:148`; the sample is `crates/vam-runtime/SKILLS.md`). The model calls `load_skill` to read one.
The skill's text comes back in the `load_skill` result (`Loaded skill '<id>'.` then the text); the system
messages are not rewritten, so the cached prefix survives the load. The skill's tools that the host advertises
are added after every tool already offered (`task_complete` included), sorted by name, and Cedar still decides
every call. A resume or a playbook start rebuilds the system messages, with loaded skills' text in the static
one, and the tools in boot order, which may break the cached prefix once.
For a large documentation tree the runtime writes an `INDEX.md` (`src/skill_index.rs`) and tells the model to
search it first with `grep` (`working_habits_section` in `src/instruction.rs`). MCP connections are preloaded: their tools are offered on
the first turn.

## Harness switches

A run may send `inputs.harness`. The host resolves it once, when the run is created, into a record with a
profile, a version, a digest and the overrides; the guest reads the switches
(`crates/vam-spec/src/harness.rs:1-30`, `Harness::from_inputs` at `agent.rs:43`). The receipt prints the profile,
its digest and any overrides. A key the host does not know is refused, and a switch whose lever is not built
accepts only its default.

| Profile | Differs from `base` | Source |
|---|---|---|
| `base` (0.1.4) | the loop as it was, plus repair budget 3 and loop detection on (0.1.2); token ceilings (0.1.3) and instructions v12 (0.1.4), the same in every profile | `profile_base` in `harness.rs` |
| `open-strong` (0.1.3) | thinking from the model catalog, one resample on an invalid call, a tool example line, repair budget 3, loop detection on, todo recitation on | `profile_open_strong` in `harness.rs` |
| `open-small` (0.1.3) | `open-strong` with repair budget 2 and compaction at 60 percent | `profile_open_small` in `harness.rs` |

`context.promptVariant` records the instructions version, `v12`. A run that still names `v11` is read as `v12`, with no
override; any other value is refused.

Only `base` applies when a run names no profile. The model catalog entry names the profile that belongs to
a model ([Inference](/runtime/inference/)); the catalog never applies it on its own.

| Switch | What it does | Proof |
|---|---|---|
| `loop.detect` | `Detector` (`src/loop_detect.rs:45`) warns after five identical calls and stops on the next; trips on three alternating cycles and on three identical errors | `repeated-identical-call-is-caught-and-observed` |
| `context.reciteTodo` | the todo list is repeated to the model each turn | `todo-is-recited-each-turn-when-enabled` |
| `context.ledgerNote` | vamd adds the thread's board (steps, states, assignees, background jobs ready for review) as a note to each main request; never stored, after the cache mark; the guest's own recitation is then off | `the-host-plan-note-reaches-the-model-when-the-switch-is-on` |
| `context.suggestMemories` | off by default and in every profile. vamd looks for saved facts that fit the person's message and adds up to three as a note to each main request; never stored in the thread ([Memory Broker](/hosted/memory/#memories-with-a-message)). Left out of the harness record while off | `a-fitting-memory-comes-with-the-message`, `with-the-switch-off-no-memory-comes-with-the-message` |
| `loop.jobMode`, `loop.jobMinSteps` | `long` (default `off`): after a tool round, once the todo list holds `jobMinSteps` (2 to 20, default 4) open steps assigned to the agent itself, each step runs as a fresh request: the system messages, the task's first message, the plan and "Do step <id> only", then only that step's turns. No `memory` tool and no host note in those requests; vamd records them on the thread log lane `job:<id>` and counts them under the model role `job`. A completed step moves to the next; the host keeps the set of steps it finished, so a step the model writes back as pending is not run again (the model is told once: "Step <id> already done; not run again."). When none is left, or after 20 steps, one message of step results returns to the main transcript. A step that ends twice without being completed, or a failed job request, ends job mode with a message naming the step. Once per task; a resumed run goes back to the main transcript | `a-long-plan-runs-step-by-step-in-job-mode`, `a-job-step-that-fails-twice-falls-back`, `a-step-the-model-reopens-is-not-run-again` |
| `loop.maxRunTokens`, `loop.maxStepTokens` | token ceilings vamd enforces before it calls a model, default 2,000,000 per run and 300,000 per job step in every profile; 0 turns one off, any other value must be 100,000 to 50,000,000 (run) or 20,000 to 5,000,000 (step). The run total is the prompt and completion tokens of the run's served calls (advisor, judge, helper, reader and job calls included, memory embeddings not). A call of a run at or over its ceiling is refused with `run_token_ceiling: run token ceiling reached (<N> of <M> tokens)` and a `QUOTA` typed denial, and the run fails with `Stopped: this run reached its token ceiling of <M> tokens.`; a call already being served finishes, so a run goes over by at most one call. A job step call at or over its ceiling is refused with `job_step_token_ceiling: ...`, which ends job mode (`Job mode stopped at step <id>.`) and the main loop goes on. The first refusal of each kind leaves one denial gap note, the run ceiling also one `budget.hit`, and the receipt gets `metering.ceilingHit` ([Run receipt](/security/run-receipt/#run-cost-and-token-ceilings)). Left out of the harness record at their defaults | `a-run-stops-at-its-token-ceiling`, `a-job-step-over-its-token-ceiling-falls-back` |
| `calls.repairBudget` | this many invalid calls in a row to one tool fail the task; 0 means unlimited. Refused `choose_route` picks never count toward it. A reply cut off at the output limit while writing a call counts as one invalid call to that tool: the model gets a `user` note that nothing ran and to write long files in parts with `write_file` `append: true` | `three-cut-off-writes-stop-the-run-with-a-clear-reason`, `an-agent-is-told-its-write-was-cut-off-and-writes-in-parts` |
| `adapter.resampleOnInvalid` | one resample at a higher temperature for an invalid call, labelled `resample` (`src/resample.rs:26`). Refused `choose_route` picks are never resampled or counted | `invalid-call-is-resampled-once-before-a-typed-error` |
| `tools.examples` | one `Example:` line on each built-in tool description | `tool-descriptions-carry-one-example-when-enabled` |
| `tools.deferred` | with 10 or more MCP connection tools advertised, holds them back and offers `find_tools` to load them ([Tools](/runtime/tools/#finding-tools-on-demand)); off in every profile | `an-agent-finds-a-held-back-connection-tool` |
| `human.jig` | offers the `show` tool ([Jig](/runtime/jig/)) | `progress-shows-while-the-task-runs` |
| `loop.escalate` | when the loop detector warns, or a tool's invalid-call streak is one below a repair budget of 2 or more, the guest asks the agent's advisor model once, with no tools, and adds its answer as one message starting `Advice from a stronger model (not from the person):` (`src/review.rs`). At most 3 calls a task; vamd refuses past 10 a run. vamd stores it on when the agent names an advisor and the caller left it unset, and always off when there is no advisor. A failed call changes nothing | `the-advisor-helps-after-a-loop-warning`, `the-advisor-helps-before-the-repair-budget-ends`, `a-run-without-an-advisor-never-escalates`, `a-failing-advisor-leaves-the-run-as-it-was` |
| `loop.verifyBeforeFinish` | off by default. Before a task that published a page or keeps a plan of two or more items finishes, a judge with no tools checks the answer, plan, pages and evidence; it runs on the advisor model, else the run's model. A first `fail` sends its reasons back once (and asks the advisor, when there is one); the next finish is judged once more and then ends. A failed judge call lets the task finish. At most 2 calls a task, 6 a run | `the-judge-passes-a-good-deliverable`, `the-judge-sends-work-back-once`, `a-short-answer-is-not-judged`, `a-failing-judge-lets-the-run-finish`, `a-run-without-the-judge-finishes-as-before` |
| `loop.triage` | off by default, and no profile turns it on; a value other than `true` or `false` is refused with `harness switch 'loop.triage' must be true or false`. On, the model is offered `choose_route` ([Tools](/runtime/tools/#choose_route)) and the static system prompt gains a `## Choosing how to help` section that asks for one pick, with a one-line why, before its first other tool call. The pick is an ordinary tool call in the same loop, not forced. It grants nothing: Cedar still gates every tool. vamd keeps the route (never the why) as `run_routes` rows and prints them as `receipt.triage` ([Run receipt](/security/run-receipt/#the-triage-line)). Off, nothing changes: no tool, the same prompt bytes, no rows, no `triage` on the receipt and the same harness digest | `the-triage-lever-is-off-by-default-and-changes-nothing`, `a-run-with-triage-on-records-its-route` |
| `context.recallFromLog` | on by default; off, the `memory` run kind answers from the VM's copies only, never from the thread log ([Tools](/runtime/tools/)) | `vam-runtime::memory::the_recall_lever_off_keeps_todays_behaviour` |

vamd decides which model serves an advisor or judge request: it serves one only when the request offers no
tools and starts with the fixed advisor or judge prompt, records it on its own `advisor` or `judge` lane of the
thread log (the main conversation is untouched), and caps the reply at 1,024 or 512 tokens.

The receipt printing is proved by `harness-switches-print-on-the-receipt` and, for a named profile,
`named-profile-prints-on-the-receipt-with-its-own-digest`.

## Compaction

The loop estimates the context from the last usage report (`src/compaction.rs:43`). At 70 percent of the model's
window (`trigger_percent`, 60 for `open-small`) it asks the model for a summary of the older turns (`agent.rs:1855`) and keeps the last three rounds, the current user message when it fits, and
never starts the kept tail on a tool result (`src/compaction.rs:65`; unit tests in the same file). Without a known
window only a byte guard triggers. Proved by `compaction-keeps-an-early-correction` and `follow-up-after-compaction`.

## Not proved

