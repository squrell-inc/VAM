# Tool search: load rarely used tools only when needed

Lane 12 of the Better VAM harness programme. Branch `feat/tool-search`. Spec code `TS`.
Scope: approved by Roshan 2026-12-09 20:04Z (scope page "Better VAM harness: scope", lane 12,
built-in tool `find_tools`, size M). Research: project files
`resourceful-harness/research/2-context-tokens.md` §3.3 and item 5. Read against VAM main
`0117f335`.

## 1. What it solves

Every connected MCP server is preloaded, so each of its tools (often 20 to 40 per server, with
long schemas) goes to the model on every turn, used or not. That costs tokens on every request
and makes the model worse at picking the right tool. This lane keeps those tools out of the
request until the model asks for them with `find_tools`.

Anthropic's numbers for the same idea: about 85% fewer tool-definition tokens, and better tool
choice once a run has 10 or more tools.

## 2. How it works

```mermaid
flowchart TD
  S["Run starts"] --> A["Guest gets the Cedar-allowed tool list (as today)"]
  A --> Q{"tools.deferred on AND find_tools allowed AND 10+ deferrable tools?"}
  Q -->|"no"| ALL["Offer every tool, as today"]
  Q -->|"yes"| SPLIT["Split: core tools offered; MCP connection tools held back"]
  SPLIT --> SYS["System prompt (static, set once): one line per held-back connection,<br/>name + tool count + 'find them with find_tools'"]
  SYS --> LOOP["Model turn"]
  LOOP -->|"find_tools {query}"| FT["Guest BM25 search over held-back tools<br/>(name, description, argument names)"]
  FT --> ADD["Top matches (max 5) join the offered list, appended at the end"]
  ADD --> LOOP
  LOOP -->|"calls a held-back tool by name directly"| DIRECT["Validated and run as normal (Cedar gates it), then appended"]
  DIRECT --> LOOP
  LOOP -->|"any tool call"| PEP["Host PEP / Cedar check on every call (unchanged)"]
```

```mermaid
sequenceDiagram
  participant M as Model
  participant G as Guest loop
  participant H as vamd (PEP)
  G->>H: list advertised tools (Cedar filtered)
  H-->>G: names incl. find_tools and 34 Jira tools
  G->>M: tools = core + find_tools (Jira held back)
  M->>G: find_tools {query: "jira create issue"}
  G->>H: authorize find_tools (read-only)
  H-->>G: allow
  G-->>M: "Loaded: jira_create_issue, jira_add_comment ..."
  Note over G: next request carries the 2 new tools at the end
  M->>G: jira_create_issue {...}
  G->>H: authorize jira_create_issue (Cedar, as today)
```

What is held back (first cut): tools of preloaded MCP connections only (`host_exec` adapter
`mcp:`). Never held back: built-ins, `task_complete`, playbook tools, host tools (memory, show,
delegate, pages, background), and tools the model loaded with `load_skill`.

**Cache.** The system prompt is built once, so it stays the same. A `find_tools` load appends
tools at the end of the list, the same way `load_skill` does since harness basics (HB-R21). On
Claude that re-bills the cached prefix once per load. Phase TS2 removes that re-bill on Claude by
sending the held-back tools marked `defer_loading` and answering `find_tools` with
`tool_reference` blocks, so the tool list never changes during a run.

## 3. Data

No new tables or fields in TS1. The loaded set lives in the guest loop for the run. On resume the
guest replays recorded tool results, and a replayed `find_tools` (or direct call) appends the same
tools in the same order, so the tool list matches the one the model saw.

TS2 adds two internal fields on the guest-to-host inference message (not a route, not public):
`ToolSpec.deferred` (bool) and, on a tool result message, `tool_references` (list of tool names).
Written by the guest, read by the Anthropic provider in vamd.

## 4. Interfaces

No new API routes. No change to public run inputs other than one harness switch becoming
settable.

**Harness switch `tools.deferred`** (exists today, accepts only `false`). Becomes a free switch:
`false` or `true`, default `false` in every profile, recorded on the run and printed on the
receipt like the other switches. Set through `inputs.harness` or a profile.

**Built-in tool `find_tools`.** Side-effect class: read-only. Offered only when the run holds back
at least one tool.

| | |
|---|---|
| Input | `query` (string, 1 to 500 chars, required): words, or `select:name1,name2` for exact names. `limit` (int 1 to 10, default 5). |
| Output | Text: one line per loaded tool (`name: first line of description`), then "Now available. Call them directly." Already-loaded matches are named as such. |
| No match | "No held-back tool matches '...'. Held-back connections: Jira (34), Monday (21)." Not an error. |
| Errors | `invalid_arguments` (empty or too-long query, bad limit), as other built-ins. |

**Calling a held-back tool directly** (model guessed its name from the connection line): the guest
validates the arguments against the tool's schema, the PEP checks it as usual, it runs, and the
tool is appended. Invalid arguments get the usual typed `invalid_arguments` error naming the field,
and the tool is appended so the model now sees its schema.

## 5. Permissions and safety

- Deferral is presentation only (harness locked decision 6). Cedar still checks every call; a
  held-back tool that Cedar denies is never in the list to begin with, so `find_tools` cannot
  reveal or unlock a denied tool.
- `find_tools` is a built-in (`builtin:find_tools`), read-only, in the built-in fallback policy
  next to `load_skill`. vamd leaves it out of the session's catalog unless the run's
  `tools.deferred` is on (same pattern as `view_page` for text-only models).
- Fail closed to today's behaviour: if `find_tools` is not advertised (switch off, or an agent
  policy denies it), the guest holds nothing back and offers every allowed tool.
- Limits: at most 5 tools per call by default, 10 max; query at most 500 chars.
- Receipt: the `tools.deferred` switch (existing switch line), and `find_tools` calls appear as tool
  calls like any other. Cache and input tokens are already on the receipt (HB1), which is how the
  saving is measured.

## 6. Failure paths

| Case | What happens |
|---|---|
| Guest crash or resume | Recorded `find_tools` results are replayed and re-append the same tools; list order matches. |
| Connection revoked mid-run | Cedar denies the call as today; `find_tools` only searches the list taken at run start. |
| `find_tools` result cleared by compaction | Loaded tools stay loaded (the tool list is separate from the messages). |
| Model never calls `find_tools` and gives up | Same as a missing tool today; the connection line in the system prompt is the hint. Measured by the bench row. |
| TS2: endpoint rejects `defer_loading` or `tool_reference` (gateway, older model) | One retry with TS1 behaviour (append), remembered per model, like the cache downgrade (`cache.rs`). |
| OpenAI-compatible models | Always TS1 behaviour (append); no provider-side search. |

## 7. What it changes in existing designs

| Item | Effect |
|---|---|
| `harness.md` L2 "Ranking and search" row, switch `tools.deferred` | Builds on: the switch becomes built. `tools.rank` and `tools.mask` stay not built. |
| `harness.md` locked decision 3 (a lever is default only with a row) | Builds on: off by default everywhere until a benchmark row. |
| `harness.md` locked decision 6 (presentation only, Cedar gates) | Builds on. |
| Harness basics HB-R21 (append, never rewrite) | Builds on: `find_tools` appends the same way. |
| MCP tools preloaded on turn 1 (`mcp_registry.rs`, manifest `preloaded: true`) | Extends: still preloaded in the guest, but held back from the request when the switch is on. |
| Reserved built-in names (`validation.rs`), built-in policy (`advertise.rs`) | Extends: one new built-in, `find_tools`, already approved in the scope. |
| Guest-to-host inference proto (`ToolSpec`, `ChatMessage`) | Extends (TS2 only): two fields on the guest-host wire. **Your choice** (Roshan), asked before the TS2 spec. |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| TS1 Find on demand | `tools.deferred` switch built; MCP connection tools held back; `find_tools` BM25 search appends matches; direct calls work; all providers | M | Harness basics (on main) |
| TS2 Keep the cache on Claude | Anthropic provider sends held-back tools with `defer_loading` and `find_tools` answers as `tool_reference`, so the tool list never changes in a run; fallback to TS1 per model | S–M | TS1 |

Turning the switch on by default for a profile is not a phase: it needs a benchmark row (paid,
Roshan's Mac setup).

### Later, tracked

- Hold back host tools and skill tools too; keep the most-used tools always loaded by usage stats.
- Hold back by token size instead of a fixed count of 10.
- `tools.rank` (show the few that fit) and `tools.mask`.
- Embedding search instead of BM25 (only if a row shows a gain).
- Built-in tool descriptions sent twice in the system prompt (`instruction.rs:73-94`).

## 9. Questions

1. Keep `tools.deferred` off by default until a benchmark row? **Recommended: yes** (locked
   decision 3). It is turned on per run or per profile. A default-on profile later needs Roshan's
   paid bench run.
2. Hold back only MCP connection tools in the first cut? **Recommended: yes.** They are the large,
   growing set; built-ins and host tools are few and used often.
3. Threshold for holding back? **Recommended: 10 or more deferrable tools**, Anthropic's guidance.
   Below that, nothing is held back and `find_tools` is not offered.
4. Let the model call a held-back tool by name without searching first? **Recommended: yes**,
   it saves a turn and Cedar still checks it.
5. TS2 adds two fields to the guest-host proto (like RA2's `ChatMessage.images`). That is a
   protocol change: **needs Roshan's answer by name** before the TS2 spec. Recommended: approve.

## 10. Please confirm

Confirm the two phases and answers 1 to 5 as recommended.

**Approved** by the coordinator for Roshan on 2026-12-10 (answers 1 to 4 as recommended; answer 5
goes to Roshan before TS2).
