# Harness basics: thinking, output room, cache

Lane 1 of the Better VAM harness programme. Branch `fix/harness-basics`. Spec code `HB`.
Scope: approved by Roshan 2026-12-10 01:34 IST (scope page "Better VAM harness: scope",
lane 1; choice N7). Read against VAM main `0ae71a9` (rc.6).

## 1. What it solves

The strongest models VAM calls work below their ability and cost more than they should.
Claude's reasoning between tool calls is thrown away, every reply is squeezed into 4,096
tokens, and two habits of the loop break the prompt cache. Nobody can see the cache hit
ratio, so none of this is measured. This lane fixes the basics before any other harness lane
builds on them.

**Correction to the scope.** The scope says "Claude runs with no thinking". On main today
the request sends no `thinking` field, and on the Claude 5.5 models (`claude-sonnet-5-5`,
`claude-haiku-5-5`, VAM's Claude catalog) the API's default is adaptive thinking. So Claude
*does* think, then VAM drops the thinking (`provider.rs:1555`) and never sends it back. The
thinking also counts against the 4,096 cap, so long replies and tool calls can be cut short.
The fix is the same as planned (keep and return thinking, raise the cap); only the wording
of the problem changes.

## 2. How it works

```mermaid
flowchart TD
  G["Guest loop builds request"] -->|"system block 1: static"| B
  G -->|"system block 2: per run (brief, memory map)"| B
  G -->|"turns + tool results, append only"| B
  G -->|"max output 0 = model's cap"| B
  B["Inference broker (host)"] -->|"cap from catalog entry"| P["Anthropic provider"]
  B -->|"stored reply blocks re-attached"| P
  P -->|"4 cache marks: block 1, block 2, last stored message; note after it"| API["Claude API"]
  API -->|"stream: text, thinking + signature, tool_use, usage"| P
  P -->|"reply blocks in order"| ST[("Reply store, per session, host only")]
  P -->|"text + tool calls only"| G
  P -->|"cache read / write tokens"| RF[("run_models")]
  RF --> RC["Receipt: cache read, write, hit ratio"]
```

```mermaid
sequenceDiagram
  participant Guest
  participant Broker as Broker (vamd)
  participant API as Claude API
  Guest->>Broker: request (messages, tools, max 0)
  Broker->>Broker: find stored blocks for earlier assistant turns
  Broker->>API: body with replayed thinking, max_tokens = entry cap, drop_block
  API-->>Broker: thinking (signature), text, tool_use, usage
  Broker->>Broker: store reply blocks, add cache tokens to run_models
  Broker-->>Guest: text and tool calls (no thinking)
```

Logic, in order:

1. **Measure (HB1).** The Anthropic and OpenAI usage already carry cache read and write
   tokens (`events.rs:384-386`). vamd adds them to `run_models` and prints them on the
   receipt with a hit ratio.
2. **Output room (HB1).** Each catalog entry gets a code-only harness field
   `max_output_tokens`. The guest sends `0` ("the model's cap"); the broker sends the entry's
   cap. A non-zero guest value (an older guest image) is kept, never above the entry's cap.
3. **Cache stays warm (HB2).**
   - The system prompt goes as two system messages: block 1 static (template, role,
     instructions, tool inventory, skills catalog, machine facts, guidance, playbook offer),
     block 2 per run (pinned brief, memory map). The Anthropic provider sends each as its own
     system block with its own cache mark, instead of joining them (`provider.rs:1264-1270`).
   - The moving cache mark goes on the last *stored* message. When the request carries a
     recitation note (context hint lane `Note`), the note sits after the mark
     (`provider.rs:1380-1389`, `agent.rs:2064-2085`).
   - `load_skill` stops rewriting the system prompt (`agent.rs:1182-1203`). The skill's text
     comes back in the tool result; tools already offered keep their place and new ones are
     appended. One cache rewrite per skill load remains (tools come first in the prefix).
4. **Claude keeps its thinking (HB3).** The Anthropic stream parser keeps `thinking` and
   `redacted_thinking` blocks with their signatures. The broker stores the whole reply as
   ordered blocks, keyed like today's `keep` store (`wire.rs` `ReasoningStore`: digest of
   text and calls, and each call id). On the next request it sends the stored blocks for each
   matching assistant turn, unchanged. Every Claude request carries
   `thinking: {type: adaptive, block_binding: {prefix_mismatch_behavior: drop_block}}` with
   the `thinking-binding-controls-2026-08-01` beta header, so VAM's own history edits
   (compaction, clearing old results, a skill load) drop stale thinking instead of failing.
   `adapter.effort`, when a run sets it, goes in `output_config.effort`. Thinking text stays
   omitted (API default) and never reaches the guest.

## 3. Data

| Where | Field | Type | Written by |
|---|---|---|---|
| `run_models` (vamd SQLite) | `cache_read_tokens`, `cache_write_tokens` | INTEGER NOT NULL DEFAULT 0, added by `ALTER TABLE` | vamd, on each `inference.completed` |
| `ModelCatalogEntry` (code) | `max_output_tokens` | u32; 0 = provider default | code; built-in entries only (operator records get 0) |
| Reply store (broker memory, per session) | ordered reply blocks | JSON values, at most 32 replies, 64 KiB each | broker; never written to disk, never sent to the guest |
| Harness `sampling.maxOutputTokens` | default `4096` → `0` ("model's cap") | u32 | recorded as fixed, as today; base profile version bump |

## 4. Interfaces

No new route, tool, event kind or proto field.

- **Receipt (additive):** each `model[]` entry gains `cacheReadTokens`, `cacheWriteTokens`;
  `metering` gains `cacheReadTokens`, `cacheWriteTokens`, `cacheHitPermille`
  (read ÷ prompt × 1000, integer; absent when the provider reports no cache fields).
  `vam run receipt` prints one line: `cache 82% (read 151,200 / written 12,300)`.
- **Guest to host:** two `system` messages instead of one, in the existing message list. The
  OpenAI-compatible path sends both as they are.
- **Claude wire (provider only):** `thinking.block_binding`, the beta header,
  `output_config.effort`, `max_tokens` from the entry, replayed thinking blocks.

## 5. Permissions and safety

- Thinking blocks stay on the host, as reasoning does today (`broker.rs` keep path). The guest
  never sees them, so a compromised guest can't forge or read them.
- Nothing changes in Cedar, egress or secrets. The cap comes from the host catalog, not the
  guest (a guest value can only lower it).
- The receipt reports token counts only, no content.

## 6. Failure paths

| Case | What happens |
|---|---|
| Store misses a turn (guest resumed, vamd restarted, store full) | That turn goes without thinking, as today; note `reasoning_missing:n` on `inference.completed`. |
| History edited (compaction, clearing, skill load, recitation note) | API drops the stale thinking and every block after it, reports it in `input_transformations`; run goes on. Count recorded as note `thinking_dropped:n`. |
| Model fallback to another model | API drops blocks the new model can't read; run goes on. |
| Endpoint rejects the beta header or `block_binding` (gateway, partner cloud) | One retry without thinking replay and without the field; remembered per model, like the cache downgrade (`cache.rs:141-166`). |
| Reply hits `max_tokens` | As today (stop reason handled by the loop); with the larger cap it should be rare. |
| Provider gives no cache fields | Receipt omits `cacheHitPermille`; tokens show 0. |

## 7. What it changes in existing designs

| Item | Effect |
|---|---|
| `harness.md` L1 thinking and effort rows ("only the OpenAI-compatible provider acts") | Extends: the Anthropic provider acts on effort and keeps thinking. |
| `harness.md` Q9 "sampling fixed: 4096 output tokens" | Extends: still fixed and recorded; the value becomes "model's cap" (0). Base profile version bump. |
| `harness.md` locked decision 7 (model handling in the catalog) | Builds on: the cap is a catalog field. |
| Model records design ("harness-only fields stay in code") | Builds on: `max_output_tokens` is one of them. |
| Host cache plan (`cache.rs`, static + moving marks) | Extends: a third mark for the per-run block; moving mark skips the note. |
| Progressive skill loading (`load_skill` text in the system prompt) | Deviates slightly: skill text moves to the tool result. Coordinator can approve; not a locked decision. |
| Run receipt design | Extends: additive cache fields. |
| Memory "brief frozen per run, the only push" (N0) | Builds on: the brief now lives in the per-run block. |
| `harness.md` "Today" columns, lines 59-64 and 114 | Updated at design commit (stale), and the ledger and memory rule (N0) is locked there. |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| HB1 Measure and room | Receipt shows cache read, write and hit ratio; replies get the model's output cap | S | — |
| HB2 Cache stays warm | Static and per-run system blocks; moving mark skips the note; `load_skill` appends, no system rewrite; two-person cache test | S | HB1 (to measure) |
| HB3 Claude keeps its thinking | Thinking blocks stored on the host and returned unchanged; drop_block; effort passed | S–M | HB2 (stable prefix keeps more thinking) |

Docs (harness.md refresh and N0 lock) ship with this design commit, not as a phase.

### Later, tracked

- Mark after the base tools (4th cache mark) if HB1 numbers show skill loads cost much.
- `start_playbook` system rewrite (today an accepted miss, `agent.rs:1335-1358`).
- Built-in tool descriptions sent twice (`instruction.rs:73-94`).
- Show progress-update thinking (`display: "updates"`) in the app: lane 3 (task board).
- Recitation note as a turn-scoped system message so thinking survives it: lane 3, before
  T4 turns recitation on.
- Inline tool definitions (Anthropic beta) so a skill load keeps the whole cache.
- Default effort per model class: only with a benchmark row (decision 3).
- Retired `claude-3-5-sonnet-latest` catalog entry and the 200K context windows on 5.5
  entries (API says 1M): model records follow-up.

## 9. Questions

1. Output cap for the Claude 5.5 entries? **Recommended: 64,000** (the API allows 128K;
   64K leaves room in the 200K window VAM assumes, and is Anthropic's suggested start for
   agentic turns). Unknown Claude models keep today's 16,000.
2. Set an effort default now? **Recommended: no.** Keep the API default; a run or the bench
   can set `adapter.effort`. A default needs a benchmark row.
3. Move `load_skill`'s text from the system prompt into the tool result? **Recommended: yes**
   (append-only history; also what keeps thinking valid).
4. Paid check: one real two-person cache run and one thinking run on Haiku 5.5 at the end of
   HB2 and HB3 (a few cents). **Needs Roshan's word**; CI tests use recorded bodies only.

## 10. Please confirm

Confirm the three phases and answers 1 to 3 as recommended, and say yes or no to the paid
check in 4.
