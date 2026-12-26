# Clearer tool answers: design, Part 3

**Approved on 25 Dec 2026 by the coordinator, under Roshan's delegation of 24 Dec 19:31 UTC.** Spec code: TU. Lane: `fix/tool-use`. Specs: `spec/features/tool-use/`.

Part 3 of 3 for the tool fixes. It corrects what tools answer back. 25 December 2026. Read against lane `fix/tool-use`. [Scope](https://claude.ai/artifact/Q7SKLvG8nSLiBrKmHgGfCU) · [Part 1](https://claude.ai/artifact/Nu1QgDTVw1zisjGB96mjoc) · [Part 2](https://claude.ai/artifact/HSzHtT41CXuR7qQL7QjBEQ).

## 1. What it solves

VAM blames your security policy for its own faults, cuts results without saying how to read on, sends 5 as 5.0, and can take a JSON answer for a tool call. After this, an agent knows what really happened and what to do next.

## 2. How it works

```mermaid
flowchart TD
  A["The agent calls a tool"] --> B["Security check, as today"]
  B -->|"refused by a rule or a person"| C["Denied by security policy, and who can allow it"]
  B -->|"no such tool here"| D["Not available here"]
  B -->|"VAM couldn't check"| E["VAM failed. Nothing was sent. Not a permission problem"]
  B -->|"allowed"| F{"Did it run?"}
  F -->|"VAM failed, and knows nothing was sent"| E
  F -->|"VAM failed after sending, can't tell, or lost contact"| G["It may have gone through. Check before trying again"]
  F -->|"the service refused or failed"| H["The service's own error, as today"]
  F -->|"yes"| I{"Does the result fit?"}
  I -->|"yes"| J["Result"]
  I -->|"cut off"| K["Result, plus how to read the rest"]
```

```mermaid
sequenceDiagram
  participant M as Model
  participant G as Agent's machine
  participant H as vamd (host)
  participant S as Connected service
  M->>G: create_ticket with priority 5
  G->>H: May I? (arguments and their fingerprint)
  H-->>G: Yes, with a one-time token
  G->>H: Run it
  alt VAM fails before the call leaves
    H-->>G: Error with code FAILED_PRECONDITION
    G-->>M: VAM could not run it. Nothing was sent
  else VAM fails after sending, or can't tell
    H-->>G: Error with code INTERNAL
    G-->>M: It may have gone through. Check first
  else fine
    H->>S: priority 5, not 5.0
    S-->>H: Result
    H-->>G: Result
    G-->>M: Result
  end
```

### True reasons

Every refusal from vamd already carries an error code, but the agent's machine ignores it and says "denied by security policy" each time. Now the code decides the words. In the step that runs the tool, vamd also puts the same "permission denied" code on every error, so those are sorted too.

| What happened | Code | What the agent reads |
|---|---|---|
| A rule, a person or a limit said no | `PERMISSION_DENIED` | As today: `Error: Tool 'x' was denied by security policy: …`, plus the suggested fix |
| No such tool | `NOT_FOUND` | `Error: Tool 'x' isn't available here.` |
| The arguments can't be read | `INVALID_ARGUMENT` | `tool_error: invalid arguments for x: …` |
| VAM failed in the security check, so the call never ran | `INTERNAL`, `UNAVAILABLE`, `FAILED_PRECONDITION` | `tool_error: VAM could not run 'x'. Nothing was sent. This is not a permission problem. Try once more, then say VAM failed.` |
| VAM failed in the run step, and vamd knows the call never left: storage, a missing part, a token that doesn't match | `FAILED_PRECONDITION`, or today's "not sent" answer | The same "Nothing was sent" text |
| VAM failed in the run step after sending, or vamd can't tell | `INTERNAL`, `UNAVAILABLE` or a code not listed above | `tool_error: VAM failed while running 'x'. It may have gone through. Check before you try again.` |
| Contact with vamd was lost while the tool ran | none | `tool_error: VAM lost contact while running 'x'. It may have gone through. Check before you try again.` |

**"Nothing was sent" is a promise.** In the run step it appears only where vamd knows the call never left: before the point where vamd marks the call as sent. Every other failure there reads "It may have gone through", because a wrong promise could make an agent send twice.

Waiting for your approval is not a failure and keeps its own path. The model no longer sees raw storage errors. They go to the host log. An unknown code reads as "VAM could not run it" in the security check, and as "It may have gone through" in the run step.

### How to read on

| Cut-off result | What is added |
|---|---|
| `read_file` with a limit | `[Truncated: showing lines 1-200 of 950 total. Read on with offset 201.]` |
| `read_file`, over 256 KB | It ends at a whole line and names the next `offset`. If one line is longer than that: use `grep` or `run` |
| `glob` and `grep` at 200 | `Narrow the pattern, or set path.` |
| `run` output | `Send the output to a file, then read the part you need.` |
| A service's result that was saved as a file | As today: the path. Nothing added |
| A service's result with no file | `Ask for less, such as a filter or a smaller page.` |
| Several big results in one step | As today, plus `for a file, use offset and limit` |

### Whole numbers

A number like 5.0 is sent as 5 at the last step, when vamd writes the message to a connected service or to a skill's web call. Numbers with a real fraction stay as they are, and so do numbers over 9,000,000,000,000,000. **The fingerprint** that ties your approval to the exact arguments is made earlier and doesn't change, so approvals and "Always allow" keep working.

### JSON answers

| The model writes | Today | After |
|---|---|---|
| `{"name": "Asha", "age": 30}` | A call to a tool "Asha" | An answer |
| `{"name": "read_threads"}`, a real tool | A call | A call |
| `{"name": "creat_ticket", "arguments": {…}}`, mistyped | A call, then an error and a retry | The same |
| `{"tool": …}` or `{"cmd": […]}` | A call | The same |

"Real tool" means a tool sent with that same request. The agent's machine and vamd use one shared check with the same list, so the saved conversation matches what the agent did.

## 3. Data

Nothing new is stored. A plain JSON answer is now saved as an answer, not as a tool call.

## 4. Interfaces

| Interface | Change |
|---|---|
| vamd to agent's machine, `ErrorStatus.code` | Existing field, existing values. In the run step vamd now sets the right one |
| Tool answers the model reads | New wording, as above |
| Tool inputs, routes, public API | No change |

## 5. Permissions and safety

- Every failure still stops the call. Only the words change, never the decision.
- A real refusal keeps today's words, so Part 1's rule for blocked tools fits it.
- Only vamd's code picks the wording. Text from a service can't make an answer look like a refusal, or a refusal look like a fault.
- Receipts, approvals and the record of decisions stay as they are.

## 6. Failure paths

| What happens | Result |
|---|---|
| vamd is new, the agent's machine is old | The old words, as today |
| The agent's machine is new, vamd is old | Same as today where vamd sends "permission denied". Correct where it already sends the right code |
| One side is old and the model answers in JSON with a `name` | The two disagree on that one message. The log corrects itself on the next step, as it already does for other mismatches |
| vamd fails after a call was sent | "It may have gone through". Never "Nothing was sent" |
| VAM fails twice in a row | The agent is told to stop and say so. The loop detector stops it if it doesn't |
| A service really wants 5.0 | 5 and 5.0 are the same number in JSON |

## 7. What it changes in existing designs

| Design | Effect | |
|---|---|---|
| Harness, decision 5: errors are honest | Applied to VAM's own faults | builds on |
| Typed refusals with a suggested fix (S1) | Same line, only on real refusals | builds on |
| Effect journal: never send a call twice | No change. The new "may have gone through" text supports it | builds on |
| Tool calls written as text | Needs a real tool name or tool inputs when the key is `name` | extends |
| Memory use counts on the receipt | It reads "Error: Tool" and `tool_error:` texts, so the spec checks that it still counts the same | builds on |

**Beyond the scope, by name:**

1. Skills that run as scripts inside the machine also get 5, not 5.0.
2. The "may have gone through" text. Today that case reads like a plain error, so an agent may send twice.
3. A crash fix. `read_file` cuts a file at exactly 256 KB, and the code stops the agent's machine if that lands inside a letter such as é or अ. Found by reading the code, not by a failure.

**Later, tracked:** very large whole numbers, such as 18-digit ids, already lose their last digits on the way. That needs a protocol change.

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| TU3. Honest answers | True reasons, a next step on every cut, whole numbers, JSON answers | M | the lane branch. It can be built beside TU1, and merges after TU2 because both edit `primitives.rs` |

TU4, the before-and-after test, needs no design. It uses the benchmark as it is, and waits for Roshan's yes to 3 USD.

## 9. Answers

Picked by the coordinator on 25 December 2026, under Roshan's message of 24 December 19:31 UTC asking it to approve recommendations overnight.

1. **VAM's own failures:** one more try, then say VAM failed. Condition, added above: "Nothing was sent" appears only where vamd knows the call never left.
2. **Beyond the scope:** all three items are in.
