# Clearer tool descriptions: design, Part 2

**Approved on 25 Dec 2026 by the coordinator, under Roshan's delegation of 24 Dec 19:31 UTC.** Spec code: TU. Lane: `fix/tool-use`. Specs: `spec/features/tool-use/`.

Part 2 of 3 for the tool fixes. It rewrites 12 tool descriptions and adds a short introduction to VAM. 25 December 2026. Read against lane `fix/tool-use`. [Scope](https://claude.ai/artifact/Q7SKLvG8nSLiBrKmHgGfCU) · [Part 1](https://claude.ai/artifact/Nu1QgDTVw1zisjGB96mjoc).

## 1. What it solves

Many descriptions say what a tool does, but not when to use it or which similar tool to pick. `edit_file` has one line. Nothing explains a Space, a page or an approval. After this, each of the 12 says when to use it, when not to, and what to use instead, and every agent starts with 151 words on what VAM is.

## 2. How it works

```mermaid
flowchart TD
  A["A run starts"] --> B["VAM lists the tools this run may use"]
  B --> C["Each tool brings its new description"]
  C --> D{"Does a sentence point to another tool?"}
  D -->|"this run has that tool"| E["Keep the sentence"]
  D -->|"this run doesn't"| F["Leave it out"]
  D -->|"no"| E
  E --> G["Introduction and rules, then the tools"]
  F --> G
  G --> H["Fixed for the whole run"]
```

```mermaid
flowchart TD
  J["A job the agent won't do itself right now"] --> K{"Why not?"}
  K -->|"another agent has the skills or connections"| L["delegate_run: the result comes back as a report"]
  K -->|"it is long, but its own tools can do it"| M["background_start: a hidden copy, applied after review"]
  K -->|"only a colleague knows or can decide"| N["ask_person: the answer comes later"]
  K -->|"only you can say"| O["ask_user: the task waits"]
```

```mermaid
sequenceDiagram
  participant H as vamd (host)
  participant G as Agent's machine
  participant M as Model
  H->>G: The names this run may use
  G->>G: Take each description, drop sentences about tools this run lacks
  G->>M: Introduction, rules and tool definitions
  M->>G: A call, with the same names and inputs as today
```

### The introduction

It goes at the top, before the rules from Part 1. The wording can be polished in the build, but not the meaning.

> VAM runs AI agents for people and their teams. You are one of them.
>
> - **Space**: the place this work belongs to. It keeps its own files, threads and memory for later. Other people in the Space may see what you save here.
> - **Thread**: one conversation in a Space. You are in this one.
> - **The person**: who you are working for. You act for them, within what they and this agent's owner allow.
> - **Connected service**: an outside app such as mail or tickets. You reach it only through its own tools.
> - **Page**: a card, document, deck or app you publish so the person can open it again. Only they can share it.
> - **Approval**: some calls wait for the person's yes. VAM asks them by itself, so make the call and don't ask for the same yes in chat. If they say no, don't try another way.

The line about pages is there only when the agent can publish one.

### The 12 descriptions

Names, inputs and limits stay the same. The numbers are characters, before and after.

| Tool | Length | New text |
|---|---|---|
| `read_file` | 390 → 369 | Read a file in the workspace, or a skill's file. For something kept in a connected service, use that service's tools. `offset` (first line, from 1) and `limit` read part of a text file. A PDF, Word, PowerPoint or spreadsheet file gives a short outline first; then `pages` ("7" or "3-9", at most 20) or `sheet` with `range` ("A1:H40", at most 50 rows) reads the content. |
| `edit_file` | 64 → 308 | Change part of a text file in the workspace: `old_string` is replaced by `new_string`. Read the file first and copy `old_string` exactly, spaces and line breaks included, with enough around it to match one place only. Set `replace_all` to change every match. For a new file or a full rewrite, use write_file. |
| `delete_file` | 39 → 157 | Delete one file in the workspace. It can't be undone, so delete only what the task needs gone. It doesn't delete folders, or anything in a connected service. |
| `glob` | 128 → 230 | Find files in the workspace by name, such as `**/*.md`, newest first, at most 200. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/. To search inside files, use grep. It doesn't look in connected services. |
| `grep` | 104 → 291 | Search the text inside workspace files with a regular expression. Answers `file:line:text`, at most 200 lines. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/. To find a file by name, use glob. It skips PDFs and Office files, and doesn't look in connected services. |
| `run` | 131 → 285 | Run a shell command (sh) in the workspace folder. Each call is a new shell, so `cd` and variables don't carry over. Use it to run scripts, tests and command-line tools. To write a file use write_file, not a heredoc or echo. It can't reach a connected service: use that service's tools. |
| `load_skill` | 134 → 183 | Load a skill from the list in your instructions, by its id. You get its instructions and its tools. Load it when the request matches what the skill is for, before you try another way. |
| `post_message` | 217 → 192 | Post a short progress note to the person's chat while you work on something long. Plain text, at most 4096 bytes. It isn't your final answer, doesn't end the task, and can't reach anyone else. |
| `page_publish` | 695 → 583 | Publish a page you wrote in the workspace, so the person can open it again: a `card` (a small summary), a `document`, a `deck` (slides) or an `app`. Use it for something to keep, look at or use. For a short answer, just reply. Load the `vam-pages` skill before you write one. Save the file in one step and publish in the next. `path` is the HTML file, or for an app its `page.json`. `size` (`s`, `m`, `l`) is for cards. `refresh` is a note on how to refresh it. `show` (default true) posts it in chat. The same path again adds a new version. Only the person can share it with others. |
| `delegate_run` | 430 → 472 | Hand a job to another agent. Use it when that agent has the skills or connections the job needs and you don't. For a long job you could do yourself, use background_start; to ask a colleague, use ask_person. It works in its own Space, as the person, and sees only your `message`, so put everything in it. Its result comes back here later as a report. The person may be asked to approve. For a step of your to-do list, pass its id as `step`. After it answers, end your turn. |
| `background_start` | 492 → 445 | Start a long or side job in the background while you carry on here. It runs on a hidden copy of this Space's saved files and sees only your `message`. Nothing changes here until the person reviews the result and applies it. For a job that needs another agent's skills or connections, use delegate_run. The person approves the start. Don't wait for it. For a step of your to-do list, pass its id as `step`. It can't start or hand over other jobs. |
| `ask_person` | 440 → 445 | Ask a colleague the person tagged in this task. Use it when only that colleague knows or can decide. To ask the person you work for, use ask_user. Only tagged people can be asked: their user id is in the `[vam: mentioned ...]` line. The person approves the exact text first, then the colleague gets it in their own assistant. The answer comes later, not now. For a step of your to-do list, pass its id as `step`. After it answers, end your turn. |

`delegate_run` and `ask_person` still end with the agents or people they can reach, as today.

**One small correction beside these:** `request_reply` and `request_decline` call every colleague "her". They will say "them".

### Size

| Plain agent, 10 tools | Today | After Part 1 | After Part 2 | Limit |
|---|---|---|---|---|
| Instructions | 8,944 | about 3,300 | about 3,900 | 4,500 |
| Tool definitions | 4,367 | 4,367 | about 5,200 | |
| **Together** | **13,311** | about 7,700 | **about 9,100** | **10,000** |

So a plain agent still sends about 1,000 tokens less on every call. Part 1 set the first limit at 4,000 characters. The introduction needs a little room, so it becomes 4,500. The limit for both together stays at 10,000, and a test fails above either.

## 3. Data

Nothing is stored. The texts live in the code, next to each tool.

## 4. Interfaces

| Tool | Inputs, outputs, side effects |
|---|---|
| All 12 | No change |

No new route, field or tool.

## 5. Permissions and safety

- What a tool may do, and whether it asks first, doesn't change. The words only describe it.
- A description never names a tool this run doesn't have, so an agent isn't pushed to call something that is hidden from it.
- Text from connected services is not touched. Their own descriptions stay marked as outside text.
- "Make the call and don't ask for the same yes in chat" only removes a double question. The approval card still comes.

## 6. Failure paths

| What happens | Result |
|---|---|
| Node updated, but the agent's machine image is old | Old descriptions. Everything works as today |
| A new tool is added later without a "when to use" line | Not checked by a test. The spec review looks for it |
| A tool is taken away during a run | Its call is refused, as today. The text stays fixed until the next run |
| A run waits for approval during the update | It goes on with the new descriptions. The model's cache misses once |

## 7. What it changes in existing designs

| Design | Effect | |
|---|---|---|
| Part 1, size limit | Instructions limit goes from 4,000 to 4,500 characters | extends |
| Tool examples switch | Still adds its example at the end | builds on |
| Task board (step link), agent list, tagged people | Same facts, shorter words | builds on |
| Pages skill | How to write a page stays in the skill. The description only says when to publish | builds on |
| Memory, schedule and web tools | Not touched. They already say when to use them | builds on |

**Beyond the scope, by name:**

1. A sentence that points to another tool is left out when the run lacks that tool.
2. The "her" correction in two more tools.

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| TU2. Descriptions and introduction | 12 clear descriptions and a 151-word introduction, within the size limit | S | TU1, because both edit the same instructions |

## 9. Answers

Picked by the coordinator on 25 December 2026, under Roshan's message of 24 December 19:31 UTC asking it to approve recommendations overnight.

1. **The 12 tools:** these are the right ones. `ask_user` was rewritten this week in the Always allow lane, so it stays.
2. **Beyond the scope:** both items are in, and so is the 4,500-character limit.

**For the merge:** the lane `feat/agent-apps` is building two new tools, `use_app` and `try_app`. They are not part of this lane. When both lanes meet, `page_publish` needs a line that says when to use those instead, and the size limits are measured again.
