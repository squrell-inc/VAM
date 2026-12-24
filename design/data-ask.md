# Ask the data: design

Part 3 of the [data layer scope](https://claude.ai/artifact/EYaJ99MsUxWMw3BsYrTra7). It adds one option to `use_app`, the tool from the [apps design](https://claude.ai/artifact/QRVjNdymJnxpnSAWfaNnDo) and [its spec](https://claude.ai/artifact/1NoToPtyB2FMKZonoFwFuk). VAM's code was read, not run. The reading part was tested as a small program outside VAM (section 3). Nothing is built yet.

**Approved on 24 December 2026 by the coordinator, under Roshan's delegation of the same evening,** with yes to every recommendation. The choices in section 9 were made by the coordinator, not by Roshan, so he can still change them.

> **For Roshan to look at:** a read-only question is not a press. So it doesn't ask you first, even when someone else's words are in the chat (choice 5).

## 1. What it solves

"How much did we spend on taxis in November?" Today your agent sees only what the app's page shows, or it writes its own script against the file, which could also change it. After this part, the agent asks the app's data directly. It gets an exact answer, and nothing can change.

## 2. How it works

```mermaid
flowchart TD
  Q["You ask: taxis in November?"] --> READ["use_app: the agent reads the app"]
  READ --> T["It gets the tables, their columns,<br/>and the builder's notes"]
  T --> W["The agent writes one query"]
  W --> R{"VAM: is it your app,<br/>in this workspace?"}
  R -->|"no"| NO["Refused, with the reason"]
  R -->|"yes"| LINE["Waits its turn, like a press"]
  LINE --> DOOR{"Read-only door in the agent's machine:<br/>does it only read?"}
  DOOR -->|"no"| NO
  DOOR -->|"yes"| RUN["Runs for at most 5 seconds"]
  RUN -->|"too slow, or a mistake"| FIX["The agent sees why, and corrects the query"]
  FIX --> W
  RUN -->|"rows"| ANS["The agent answers, and shows the query it used"]
```

```mermaid
sequenceDiagram
  participant You
  participant Agent
  participant VAM
  participant D as Read-only door in the machine
  You->>Agent: How much did we spend on taxis in November?
  Agent->>VAM: use_app, Petty cash
  VAM->>D: Which tables are there?
  D-->>VAM: claim: who, cat, amount, at
  VAM-->>Agent: Buttons, data, tables and notes
  Agent->>VAM: use_app, Petty cash, query: SELECT sum(amount) ...
  VAM->>D: Run it, read only
  D-->>VAM: 1 row
  VAM-->>Agent: 12,430, marked as data
  Agent-->>You: 12,430 rupees, with the query below
```

**VAM itself still never opens an app's data.** The door is a small VAM program inside the machine, started for one question and gone after it.

## 3. Data

**No new table, and nothing is stored.** A question makes no new version in the app's history, because nothing changed.

**One new part in the app's `page.json`,** written by the agent that builds the app:

```json
"database": {
  "file": "data/app.db",
  "tables": {
    "claim": {
      "note": "One row per expense",
      "columns": {
        "amount": "Indian rupees",
        "cat": "taxi, food or hotel",
        "at": "Date, YYYY-MM-DD"
      }
    }
  }
}
```

- Notes are up to 200 characters each, and 16 KB together.
- The part is optional. Without it, VAM uses the only SQLite file in the data folder, and the agent sees the tables without notes. So today's apps work at once.
- With several SQLite files and no `file`, the agent is told to publish the app again with `file` set.

**Why notes matter.** In one study, GPT-4 answered 16% of business questions correctly on a bare database, and [54% when it also got the business meaning](https://arxiv.org/abs/2311.07509). Newer models do better. We will test ours (DS10).

**Measured with the test program** (100,000 rows, unless it says otherwise):

| Test | Result |
|---|---|
| 28 ways to change, attach, load or overload something | 28 of 28 stopped, and the file was unchanged |
| An endless query | Stopped after 5 seconds |
| Total of one month, compared with a direct query | Same number, 10 ms |
| Totals by category in 2.6 million rows (111 MB) | 0.3 s |
| The app's logic was killed while it wrote, 80 times | 80 of 80 right answers, with the file left as it was |
| Another program writes during the question, 100 times | 54 right, 46 said "changed while reading", 0 wrong |

Not tested: how well Beast and Lite write the queries, and a real VAM machine.

## 4. Interfaces

**No new route, no new tool, no new API field.** `use_app` gets one new input, and its reading answer gets one new part.

| Call | New | Answer |
|---|---|---|
| `use_app` with `app` | `tables` in the answer | Each table with its columns, their types and the notes. At most 30 tables, with 8 KB in all |
| `use_app` with `app` and `query` | **New input:** one SQL query, up to 8 KB | `columns`, `rows`, `cut` (true if there was more), and the query |

| Error | When |
|---|---|
| `query_not_allowed` | It isn't one query that only reads |
| `query_failed` | SQLite's own message, such as "no such column: amout" |
| `query_too_slow` | Over 5 seconds |
| `query_busy` | The data kept changing during three tries, or the app was busy |
| `app_no_database` | The app keeps no SQLite file, or has several and names none |
| `app_bad_request` | `query` together with `button`, or without `app` |

**Limits:** 200 rows and 16 KB per answer. The agent is told to let the query count and add up, not to fetch every row.

**Between VAM and the machine:** one new kind of request, "ask". The request for a press can't be used, because a press may write and is followed by a save.

*Changed with the DS9 spec, 24 December 2026 (coordinator, for Roshan): the door is a separate small program, `vam-ask`, not a job of `vam-doc`, because `vam-doc` may hold only Rust code. The notes of one app are at most 6 KB together, not 16 KB.*

**New building block:** VAM's document reader in the machine (`vam-doc`) gets one more job, with the SQLite library that VAM already uses. An older machine image doesn't have it. Then the agent sees no tables, and a query says that the image must be updated.

**In Squrell App:** nothing to build. The chat already shows a tool's input, so the query is visible there too.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Who may ask | Settled in the scope: anyone who may view the app. Today only the owner can view an app, so only the owner's agent can ask. Colleagues follow with team apps |
| Which app | Only an app in the workspace the agent is working in, as for a press |
| Asking you first | No card, because nothing changes. **A question is not a press,** so the rule "every press asks when someone else's words are in the chat" doesn't cover it. Such words could make the agent read your app's data, but not change it. If the agent's own rule for `use_app` is "ask", a card shows the query |
| Only reading | Four locks: the file is opened read-only, SQLite may only read, a list allows only reading steps, and other files can't be attached |
| No overload | 5 seconds, 64 MB of memory, 1 MB per value, 30 questions a minute. These don't use up your presses |
| Text in the data | Someone may have typed "ignore your instructions" into a row. Rows are marked as data and scanned, like all answers of `use_app` |
| Shared agents and background jobs | They don't get `use_app`, so they can't ask either |
| Record | The run keeps the call with its query. The receipt lists it like any other tool call |

**The honest limit.** In your own workspace, the agent can still open the file with its own script. The door gives it a safe and easy way. It becomes a real lock in team apps, which get their own workspace.

## 6. Failure paths

| What happens | Result |
|---|---|
| Someone presses a button at the same moment | One at a time. A question waits, and holds up a press for a few seconds at most |
| The agent's own script writes at the same moment | VAM notices that the file changed and tries again, up to three times. In the test it never gave a wrong answer |
| A press was cut off and left half-written files | The door reads a private copy that SQLite repairs. The app's own files stay as they are |
| The file is damaged, or isn't SQLite | A clear error. The page still opens as before |
| A note names a column that is gone | The note is left out. A column without a note is shown without one |
| The run is stopped | The question stops too |
| The answer is too long | Cut, and the agent is told so. It must not add up a cut list |

**Showing the query.** The tool tells the agent to put the query at the end of its answer when it gives a number from the data. This is an instruction, not a lock. The run's steps always show it.

## 7. What it changes in existing designs

| Existing piece | Change | |
|---|---|---|
| `use_app` | Extends: one input, one part in the answer | In the scope |
| `page.json` | Extends: the notes. The scope planned a separate file. This is simpler, because `page.json` is already checked and published with the app | In the scope, other place: choice 1, made by the coordinator |
| "Reading an app starts nothing in the machine" (UA2 spec, UA-R22) | **Deviates a little:** the door now lists the tables. The app's own logic still doesn't run | Choice 2, made by the coordinator |
| "Every press asks when someone else's words are in the chat" (apps design) | No change. It covers presses, not questions | Choice 5, made by the coordinator |
| Messages between VAM and the machine | Extends: one new kind | Choice 3, made by the coordinator |
| "VAM never opens an app's data" | Used as is | |
| The app guide | Extends: how to write the notes, up to 400 bytes | In the scope |

## 8. Phases

1. **DS9, ask the data:** the door, the `query` input, the tables and the notes. Size M. After UA2.
2. **DS10, the 20 questions:** Beast and Lite answer 20 questions about an app's data, with and without notes. Size S. After DS9. It needs a model key, so it runs together with the ten-app test (UA5), inside the 5 USD that Roshan approved.

DS9 doesn't need Part 1 or 2 of the data layer. It needs only `use_app`, so it is built in the lane `feat/agent-apps` (choice 4). The change to UA-R22 comes with DS9's own spec. UA2 is built as its spec says today.

**Later, tracked:** asking an older version ("what was it last week?"), one question across several apps, asking by colleagues with team apps, a question box on the app page, and a warning when an app is published without notes.

## 9. Decided by the coordinator, Roshan can change it

1. **May the notes live in `page.json` and not in a separate file?** Decided: yes. One file less, and VAM already checks and keeps it with each published version.
2. **May reading an app also list its tables?** Decided: yes. Otherwise the agent needs one more call, or guesses the column names.
3. **May VAM and the machine get one new kind of request?** Decided: yes. It is internal, and it keeps questions apart from presses.
4. **Should DS9 be built in `feat/agent-apps`?** Decided: yes, after UA2. Otherwise the data lane must take in the whole apps lane first. The design stays here, and the phase keeps its DS number.
5. **Should a question show a card?** Decided: no, because it can't change anything. This also holds when someone else's words are in the chat, where every press does ask. The agent's own rule can still say "ask".

## 10. Next

The design is on the lane `feat/data-sets` as `design/data-ask.md`. The spec for DS9 comes next.
