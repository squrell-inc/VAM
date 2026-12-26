# Clearer instructions for agents: design, Part 1

**Approved on 25 Dec 2026 by the coordinator, under Roshan's delegation of 24 Dec 19:31 UTC.** Spec code: TU. Lane: `fix/tool-use`. Specs: `spec/features/tool-use/`.

Part 1 of 3 for the tool fixes. It rewrites the instructions VAM gives every agent. 25 December 2026. Read against lane `fix/tool-use` (VAM main `51058d0` plus Read earlier threads, Always allow and the benchmark). [Scope](https://claude.ai/artifact/Q7SKLvG8nSLiBrKmHgGfCU).

## 1. What it solves

Our own instructions send agents to the wrong tool, give two clashing rules about blocked tools, name things that don't exist, and repeat every tool's description. After this, an agent gets one short, correct set of rules, about 60% shorter than today's.

## 2. How it works

```mermaid
flowchart TD
  S["A run starts"] --> V["Compare two copies of the rules: the workspace's and the machine's own"]
  V --> T["Use the newer one"]
  T --> B["VAM fills it in from this run's tools and this machine's facts"]
  B --> R["Rules: choosing a tool, when you can't, your machine, working habits"]
  R --> M["Sent to the model once. Each tool's description travels only with the tool"]
  M --> Q{"The request"}
  Q -->|"about a connected service"| C["That service's own tools"]
  Q -->|"about the workspace"| W["File and shell tools"]
  Q -->|"doesn't say"| U["Look in the service first. Ask, or say where a new thing went"]
  C --> F{"Does a tool fit?"}
  W --> F
  U --> F
  F -->|"yes"| D["Use it"]
  F -->|"no"| K["Check the skills list, then say it isn't available. No stand-in"]
```

```mermaid
sequenceDiagram
  participant H as vamd (host)
  participant W as Workspace
  participant G as Agent's machine
  participant M as Model
  H->>W: Refresh the instructions file to v12 if it is older
  H->>W: Write web, schedule and memory notes without descriptions
  H->>G: Start the run with its tools and settings (promptVariant v12)
  G->>W: Read the instructions file
  G->>G: Fill in the rules for the tools this run has
  G->>M: Rules once, plus the tool definitions
```

### The new rules

These two sections are new. The wording can be polished in the build, but not the meaning.

> **Choosing a tool**
>
> - **Something kept in a connected service** (mail, calendar, tickets, a file store): use that service's own tools. Your file and shell tools reach only your workspace. They can't see or change what a service holds.
> - **Something in the workspace**: use your file and shell tools.
> - **The request doesn't say where**: go by what the conversation and your instructions are about. To find or read something, look in the service first. If you still can't tell where a new thing belongs, ask, or say where you put it.
> - If a loaded skill explains a web API, you may write a script for what its tools lack. Never write one to get around a missing or blocked tool.

> **When you can't do something**
>
> - Your tools are the ones sent with this request. Never invent a name. If none fits, check the skills below and load the one that does.
> - **Still nothing fits**: say it isn't available here, and leave that part. Don't make a stand-in, such as a file in place of a sent message. Asking, handing over or proposing a change with a tool made for it is fine. Finish the parts you can.
> - **Blocked** (`denied by security policy`): say it is blocked, and pass on the suggested fix if there is one. Don't try another way round.
> - **Failed** (`tool_error:` or `invalid arguments`): read the message, correct the call and try again, unless it says the call may have gone through: then check first. If it fails the same way twice, say what failed.

### What happens to today's text

| Today | After |
|---|---|
| "Do not give up. Compose your own solution", which also names the missing tool `http_get` | Removed. The skill API line above replaces it |
| "Only tell the user a capability is unavailable when the error contains `denied by security policy`" | Removed. It clashes with the rule for missing tools |
| "Never claim you lack filesystem access" | Removed |
| Every tool listed again with its full description | Removed. Lines about held-back tools (tool search) stay |
| Web, schedule and memory notes that list the descriptions a third time | One line: these tools are ready, call them by name |
| "Machine facts above" that are never shown | The real facts of this machine: system, languages, command-line tools |
| Two places for a plan: `PLAN.md` and the to-do list | Steps go in the to-do list, findings in `notes/`. `PLAN.md` is named only when the agent has no to-do list |
| "How to act", "Write-Execute-Fix" and "Durable" sections | About ten short lines under "Your machine" and "Working habits" |
| Other threads, playbooks, memory map, pinned context, routes, web research | Unchanged |

An agent only gets lines about tools it has. One without file or shell tools never reads about them.

### Size

| Agent | Instructions today | After Part 1 |
|---|---|---|
| Plain, 10 built-in tools | 8,944 characters | about 3,300 |
| Saved on every model call | | about 1,400 tokens |
| Also saved with web, schedules and memory on | | roughly 1,800 tokens |

Today's number is measured. The rest comes from a draft of the new text, at 4 characters a token. **The limit:** a plain agent's instructions stay under 4,000 characters, and a test fails above that. Together with its tool definitions they stay under 10,000 after Part 2 (13,300 today), so Part 2 can't eat the saving.

## 3. Data

| Where | Change | Who writes it |
|---|---|---|
| Workspace file `.vam/SYSTEM.md` | `template_version` 11 becomes 12 | vamd, when it prepares the workspace |
| Run record and receipt, `context.promptVariant` | `v11` becomes `v12` | vamd, at run start |
| Settings profile versions on the record | `base` 0.1.3 becomes 0.1.4, `open-strong` and `open-small` 0.1.2 become 0.1.3 | fixed in code |

No new table and no new field.

## 4. Interfaces

No new route, field or tool. One existing input changes: an agent may set `promptVariant` in its settings, and today only `v11` is accepted. After this `v12` is accepted. `v11` is also still accepted, and read as `v12`, so an agent that wrote it down keeps starting. Anything else is refused with today's error.

## 5. Permissions and safety

- The security check, approvals and hidden tools don't change. The model is not told the names of blocked tools.
- Text from a connected service stays marked as data, as today.
- The receipt shows `v12`, so any run can be traced to the text it had.

## 6. Failure paths

| What happens | Result |
|---|---|
| Node updated, but the agent's machine image is old | The old image still fills in the new file. It lists the tools twice, as today |
| Image updated, but the node is old | The workspace holds v11. The machine sees that its own text is newer and uses that |
| Someone edited `.vam/SYSTEM.md` by hand | It is replaced once, as at every version change. Agents can't write this file |
| A run waits for approval during the update | It goes on with the new text. Its record still says `v11`, and the model's cache misses once |
| Update rolled back | The v12 file stays and still works with the old image |
| The new text scores worse | We don't release |

## 7. What it changes in existing designs

| Design | Effect | |
|---|---|---|
| Harness, decision 3: no new default without a benchmark result | Kept. The before-and-after test runs before release | builds on |
| Cache stays warm (HB) | The fixed part no longer repeats the tool list. It still never changes during a run | extends |
| Tool search (TS-R4) | Same held-back lines, without a list above them | extends |
| Read earlier threads (ET) | Its section stays last, word for word | builds on |
| Reminders switch | Still turns the same three reminders off. They are shorter | builds on |

**Beyond the scope, by name:**

1. The profile version numbers go up by one. Our rule is that a changed profile gets a new number.
2. `v11` written in an agent's settings is read as `v12`, not refused.
3. The agent's machine uses the newer of two instruction files, not always the workspace's.

**Later, tracked:** VAM still puts a small `PLAN.md` in every new workspace, and the summary of a long chat still points to it. Both are harmless and stay for now.

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| TU1. One set of rules | Every agent gets the v12 text, each tool described once, within the size limit | M | the lane branch, ready now |

Part 2 is TU2, Part 3 is TU3 and the test is TU4.

## 9. Answers

Both picked by the coordinator on 25 December 2026, under Roshan's message of 24 December 19:31 UTC asking it to approve recommendations overnight.

1. **A request that doesn't say where:** look in the connected service first to find or read. Something new goes by the conversation, then the agent asks or says where it put it. A stricter "always the service" rule might score better on the benchmark, but it would put your notes in someone's Drive.
2. **The three items beyond the scope:** all three are in.
