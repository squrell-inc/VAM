# Models screen with prices: design

**Approved by Roshan, 24 December 2026, 10:38 AM IST, with the recommended answers.** Read against VAM `51058d0` and Squrell App `b965ef4`. It covers all three parts of the [scope](https://claude.ai/artifact/WFL9A7fT5teMWGGDhqqCgH). Nothing is built yet.

## 1. What it solves

Models get a real screen: name, provider, prices, types and an Allowed switch. VAM takes every price from those records, and you set the money limit per run on the same screen.

## 2. How it works

```mermaid
flowchart TD
  A["Admin saves a model or the money limit"] --> V{"VAM checks it"}
  V -->|"not valid"| E["The form shows the reason, nothing is saved"]
  V -->|"valid"| S["Saved in VAM's database"]
  S --> R["A new run starts and takes a copy"]
  R --> P{"Record with this exact name?"}
  P -->|"yes"| X["Use its price"]
  P -->|"no"| M{"Record of the model's maker?"}
  M -->|"yes"| Y["Use the maker's price"]
  M -->|"no"| U["Unpriced"]
  X --> Z{"Is the price above zero?"}
  Y --> Z
  Z -->|"no"| U
  Z -->|"yes"| C["Add the cost to the run"]
  C --> L{"Limit reached?"}
  L -->|"no"| G["Run goes on"]
  L -->|"yes"| T["Next call is refused, the run stops with a clear message"]
```

**Example of the maker's record:** `anthropic/claude-haiku-5.5` on Vercel has no record of its own, so it uses the price of `claude-haiku-5-5`.

**Adding a model, step by step:**

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant VAM
  You->>App: Fill in the form, press Save
  App->>VAM: Save the record
  alt not valid
    VAM-->>App: 400 with the reason
    App-->>You: Reason shown, your text stays
  else valid
    VAM-->>App: The saved record
    App->>VAM: Add the name to the allowed list
    VAM-->>App: The new list
    App-->>You: New card, allowed
  end
```

**What a card can say:**

```mermaid
stateDiagram-v2
  [*] --> NoDetails: name is on the allowed list, no record
  NoDetails --> NoPrice: save without a price
  NoDetails --> Priced: save with a price
  NoPrice --> Priced: add a price
  Priced --> NoPrice: clear the price
  Priced --> [*]: remove your record
```

The Allowed switch is separate and works in every state.

## 3. The screen

```text
Models                                        [ Add model ]
Money limit per run   [ $ 5.00 ]  [ ] No limit     [ Save ]

ALLOWED  2
  Squrell Beast   vmc/squrl-beast   Vercel
    $4.00 in, $20.00 out    Text, Images, Tools    Allowed [on]
  vmc/squrl-lite
    No details yet          [ Add details ]        Allowed [on]

NOT ALLOWED  10
  GPT-4o          gpt-4o            OpenAI   built in
    No price set            Text, Tools            Allowed [off]
```

| Part | How it works |
|---|---|
| Form | Model name, display name, provider, five prices in dollars per million tokens, what it reads and makes, tools, structured answers, context size. "Copy from another model" fills all but the names |
| Name | Can't change after the first save, because runs and agents use it |
| Record id | Made by the app from the name, such as `vmc--squrl-beast`. You never see it |
| Allowed switch | Adds or removes the name on the allowed list. The app reads the list again just before saving |
| Empty allowed list | Means every model is allowed, and the screen says so. Turning one off saves a list of all the others |
| Switch that can't go off | The last allowed model, the default model and the document reader. The card says why, and Remove is blocked for a model you added in the same cases |
| Remove | Only for your own records. A model you added goes away and leaves the allowed list. A built-in model you changed goes back to its saved values |
| GLM-5, Qwen 3.6 and DeepSeek V4 Pro | VAM only reaches these built-in models through a gateway. Their card offers "Add through Vercel", with the name filled in |
| Test model | VAM's built-in `mock-model` is hidden |
| Not an admin | Everything is visible, nothing can be edited |

## 4. Data

| Where | Field | Type | Who writes it |
|---|---|---|---|
| `models` table | `price_cache_write_long_micro` | whole number, 0 = not set | Admin |
| `node_operator_settings` table | `run_cost_limit_micro` | whole number, empty = $5, 0 = no limit | Admin |

Amounts are in millionths of a dollar, like today's prices. At start VAM still refreshes its built-in models, but it no longer touches their price columns.

## 5. Interfaces

No new route. Three routes get one field each, and old apps keep working without them.

| Route | New field | Rule |
|---|---|---|
| `GET /v1/models`, `PUT /v1/node/models/{id}` | `prices.cacheWriteLongMicro` | 0 to $10,000, like other prices. 0 means the normal cache write price is used |
| `GET /v1/node/allowed-models` | `runCostLimitMicro` | Always there. Starts at `5000000` ($5) |
| `PUT /v1/node/allowed-models` | `runCostLimitMicro` | Left out: no change. 0: no limit. Otherwise $0.01 to $10,000, or a 400 that names the field and saves nothing |

- **Command line:** `vam node models add` and `set` get `--price-cache-write-long` (MS2, like the four other price flags).
- **Message when a run stops:** "Stopped: this run reached its money limit of $5.00." Today it reads "inference failed: Financial/token budget exceeded".
- **Tools for agents:** none added.

## 6. Permissions and safety

- Reading needs `node:read`. Every change needs `users:admin` (an organization admin) or `brokers:admin` (the operator), decided by Roshan 2026-12-24, and VAM refuses others with a 403. The app now checks the same permission before it shows edit buttons.
- An agent can't read or change the limit.
- Each run has its own limit. A run started by another agent gets its own too, so a chat that starts helpers can cost more than one limit.
- The token limit of 2 million per run still applies, also to unpriced models and with "No limit".
- The receipt keeps its cost fields. Calls without a price are counted as unpriced.

## 7. Failure paths

| What happens | Result |
|---|---|
| The record saves, the allowed list fails | The card appears as "Not allowed", with the error and "Try again" |
| Two admins save at once | The last save wins, as today |
| Price or limit changes during a run | The run keeps its copy. If it pauses and later resumes on a new session, it picks up the new values; an answer within the keep-warm window continues the same session, so it keeps its copy (MS2, MS-R24) |
| The limit can't be read from the database | VAM uses $5 |
| The server runs an older VAM | The screen works without the money limit and long cache price |
| A record breaks a rule after an upgrade | VAM skips it and logs it, as today |

## 8. Issues found while reading the code

| Problem | How the design handles it |
|---|---|
| **Your own Vercel record would lose the model's special settings.** DeepSeek fails on tool calls without them. | Price, context and types come from your record. Thinking settings still come from the maker's entry in the code. |
| **The answer that crosses the limit is thrown away,** although it was paid for. | It finishes, and the next call is refused. The token limit already works this way. See question 1. |
| **The Marketplace has a second text box** for the same allowed list. | It becomes a link to the new screen. See question 2. |
| **`openai/gpt-4o` on Vercel** has a built-in record without a price, so it stops using the price of `gpt-4o`. | It shows "No price set" until you add one. See question 3. |
| **The long cache price was never saved in the database,** only in code. | After the update, Claude costs read slightly low until you fill it in. |
| **The $0.50 limit is written in two places.** | Both read the setting. |

## 9. What it changes in existing designs

| Piece | Effect | Status |
|---|---|---|
| Model records: code fills in prices | Deviates | Approved 24 December |
| Model records: built-in record wins over yours | Deviates | Approved 24 December |
| Model records: a Vercel model is always priced from its maker | Deviates | Approved 24 December |
| Receipts and usage: what counts as unpriced | Deviates | Approved 24 December |
| The two new fields | Extends | Approved 24 December |
| Money limit: when the run stops | Deviates | Approved 24 December, question 1 |
| Marketplace models page | Extends, not in the scope | Approved 24 December, question 2 |
| Token limit, model picker, allowed list rules | Builds on, no change | |

## 10. Phases

1. **MS1, benchmark price file** (VAM, S): the benchmark reads Claude and GPT prices from its own file. Goes first, because it stops working once prices leave the code. It uses the same file format as the approved benchmark plan (BB4).
2. **MS2, prices only from records** (VAM, M): the price rules, both fields, the limit and the stop message. Needs MS1.
3. **MS3, the Models screen** (Squrell App, M): cards, form, switches and the limit box. Can be built beside MS2, and is tested against it at the end.

All three ship together: VAM release, server update, then the app.

## 11. Questions, all answered yes

1. **May the answer that crosses the limit finish?** Yes. A run can then go over by one call, but you keep the answer you paid for.
2. **Replace the Marketplace text box with a link to the new screen?** Yes. Otherwise there are two editors for one list.
3. **If a Vercel model has its own record without a price, show it as unpriced?** Yes. The card and the chat then always agree. The other way is to fall back to the maker's price.
4. **From the scope: may an admin choose "No limit"?** Yes.
5. **From the scope: keep unused built-in models under "Not allowed"?** Yes.

## 12. Status

Scope and design approved. Next: the spec for MS1.
