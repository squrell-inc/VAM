# Harness hardening HH12: write long files in parts (design)

Status: APPROVED by Roshan 15 Dec 2026 12:59Z (decision card, all recommended answers). Lane `harness-hardening`, branch `fix/harness-hardening`. Read against the lane at `9885011` (same code as `main` `920b09d`). Scope: the findings page [Why Beast and Lite send broken write_file and run calls](https://claude.ai/artifact/9KpJNngL8r888UZdu5GwME), approved by Roshan on the card at 12:56Z with all recommended answers.

## 1. What it solves

On Beast and Lite, a long `write_file` or a `run` with a big heredoc is cut off at the output limit, reaches the guest as "not valid JSON", and the model retries the same huge call for 20+ minutes. HH12 tells the model it was cut off, lets it write a file in parts, stops the endless retries, and removes the 4,096 output limit that causes most cut-offs.

## 2. How it works

```mermaid
flowchart TD
  A["Model writes a long file"] --> B{"Description says: about 150 lines per call"}
  B -->|"follows it"| P["write_file path, first part"] --> Q["write_file append: true, next part"] --> Q2{"More parts?"}
  Q2 -->|"yes"| Q
  Q2 -->|"no"| DONE["File complete"]
  B -->|"one big call anyway"| C{"Reply hits the output limit?"}
  C -->|"no"| DONE
  C -->|"yes: finish_reason length / stop_reason max_tokens"| D["Provider drops the reply's tool calls, nothing runs"]
  D --> E["Error chunk: output_truncated: ... while writing a call to write_file"]
  E --> F["Guest adds the note: your reply was cut off, nothing was written, write in parts with append"]
  F --> G{"3 cut-offs or bad calls in a row to one tool?"}
  G -->|"no"| A
  G -->|"yes"| STOP["Run stops: repair_budget_exhausted, clear reason on the receipt"]
```

How the output limit is chosen for an OpenAI-style model (gateway, open models, OpenAI):

```mermaid
flowchart LR
  R["Request"] --> M{"Model record has max_output_tokens?"}
  M -->|"yes, e.g. Beast/Lite 32,000"| S1["Send that cap"]
  M -->|"no"| K{"This model refused a request with no max_tokens before?"}
  K -->|"no"| S2["Send no max_tokens: the provider uses the model's own limit"]
  K -->|"yes"| S3["Send max_tokens 16,000"]
  S2 --> X{"Provider answers 400/422 naming max_tokens?"}
  X -->|"yes"| S3b["Remember for this model, resend once with 16,000"]
  X -->|"no"| OK["Stream as today"]
```

```mermaid
sequenceDiagram
  participant M as Model provider
  participant P as vamd provider code
  participant B as Broker (vamd)
  participant G as Guest agent loop
  G->>B: infer (tools, messages)
  B->>P: request (cap from the rule above)
  P->>M: HTTPS stream
  M-->>P: deltas, then finish_reason length mid tool call
  P-->>B: usage chunk (tokens still charged)
  P-->>B: error chunk output_truncated (calls dropped)
  B-->>G: same chunks (no fallback model, exchange not stored)
  G->>G: note to model + count one bad call to that tool
  G->>B: next infer with the note
```

The other fix: the OpenAI-style stream today decodes each network piece on its own and drops a piece that ends inside a character such as ₹ or an em dash (`provider.rs:936`). It will keep raw bytes and decode whole lines, as the Claude path already does (`provider.rs:2383`).

## 3. Data

No new tables, fields or proto messages.

| Item | Kind | Who writes it |
|---|---|---|
| `output_truncated:` message prefix on the existing `ErrorStatus` of `InferenceResponseChunk` (code `OUT_OF_RANGE`, `retryable: true`) | text convention, like today's `context_too_long:` | provider code in vamd |
| "Refused a request with no max_tokens" per provider + model | in memory, for vamd's uptime (like today's cache downgrade note) | provider code in vamd |
| Beast and Lite model records with `max_output_tokens` 32,000 | existing model record field | Roshan, through the existing model records admin (setup step, no code) |
| `base` profile: `calls.repairBudget` 3, `loop.detect` on; version 0.1.1 to 0.1.2 | existing switches | code default in `vam-spec/src/harness.rs` |
| Mock script `stop: "length"` on a reply | test-only field in mock scripts | scenarios |

## 4. Interfaces

No new or changed routes. Two built-in tools change.

| Tool | Change | Inputs | Output | Side effect |
|---|---|---|---|---|
| `write_file` | new optional `append` (boolean, default false). With `append: true` the content is added to the end; a missing file is created. Works with `content` or `content_base64`. Old calls behave as today. | `path`, one of `content` / `content_base64`, `append?` | `Wrote N bytes to path` or `Appended N bytes to path (now M bytes)` | mutable local (unchanged) |
| `write_file` description | adds: "For long files, write about 150 lines per call: the first call creates the file, later calls add parts with append: true." | | | |
| `run` description | adds: "Don't write files with run (no heredocs or echo into files); use write_file." | | | |

The error chunk text the guest receives (stable prefix, rest is plain English):
`output_truncated: the reply stopped at the output limit while writing a call to write_file; nothing ran`

The note the guest gives the model (as the result of the dropped call, so the conversation stays valid):
`Your last reply was cut off at the output limit while writing the arguments for write_file. Nothing ran and nothing was written. Write long files in parts of about 150 lines: write_file for the first part, then write_file with append: true for each next part.`

## 5. Permissions and safety

- `append` uses the same workspace jail, path checks and owner hand-over as today's `write_file`. The 10 MiB base64 cap stays per call.
- A cut-off reply never runs any of its tool calls, complete or not, so half a command can never run.
- The tokens of a cut-off reply are still charged to the run's budget and show on the receipt as today.
- A cut-off counts as one invalid call to that tool. With `repairBudget` 3, three in a row stop the run with `repair_budget_exhausted: 3 invalid calls in a row to write_file`, which the receipt and gap notes already show.
- No `max_tokens` means a model can write up to its own limit. HH7's run token ceiling (Part 3) caps the total cost; until then the existing run budget pre-flight still applies.

## 6. Failure paths

| What happens | Result |
|---|---|
| Cut off with no tool call (plain text answer) | Unchanged: the text is kept. Tracked as a later item. |
| Cut off while several calls were in the reply | All calls dropped, one note naming the last (unfinished) call. |
| Provider rejects a request with no `max_tokens` | One resend with 16,000; remembered for that model until vamd restarts. A second failure goes to the guest as today. |
| Provider sends no `finish_reason` / `stop_reason` | Treated as a normal end, as today; the guest's JSON check still catches a broken call. |
| Older guest image (no HH12) gets an `output_truncated` chunk | It treats it like any provider error and fails the step, as today. The node rollout ships the new guest with the new vamd. |
| Model ignores the note and repeats the big call | After 3 in a row the run stops with a clear reason (minutes, not 20+). |
| Crash, timeout, revoked agent, deleted Space | Unchanged; nothing new is stored. |

## 7. What it changes in existing designs

| Item | Kind |
|---|---|
| Broker error prefixes (`context_too_long:`, `image_rejected:`): adds `output_truncated:` | extends |
| Guest repair budget and loop detector: a cut-off counts as an invalid call | extends |
| `write_file` tool shape: optional `append` | deviates (built-in tool shape). **Your choice, approved 12:56Z** |
| Stop reason: carried as an error chunk, no `stop_reason` proto field | builds on (no protocol change), approved 12:56Z |
| HB-R11 (gateway and open models keep 4,096 when the entry has no cap): replaced by "send no cap, resend once at 16,000 if refused" | deviates from an approved requirement. **Your choice, approved 12:56Z**; the HH12 spec carries the HB-R11 change |
| Harness locked decision 3 ("a lever becomes a default only with a benchmark row") and 2 ("changing a profile is a release with a benchmark delta"): `base` turns on `repairBudget` 3 and `loop.detect` without a row | deviates from a locked decision. **Your choice, approved 12:56Z**; `base` becomes 0.1.2 and its pinned digest test is updated |
| HH11 (`standard` default, Part 5) | unaffected; `standard` will start from the new `base` |
| HH5, HH6 (being built) | no overlap: they touch node check and `read_file`/`view_page` answers only |

## 8. Phases

1. **HH12, write long files in parts** (M): append + descriptions, cut-off signal on both provider paths with the guest note, UTF-8 fix, no default cap with the 16,000 retry, `base` switches on. Depends on nothing; builds after HH5 and HH6 merge to keep the lane calm. Waves at /build: host provider changes, then guest changes, then scenarios.

Later, tracked (not in HH12): a note for plain-text answers that are cut off; Ollama's own small default output limit check in `vam node check`; a "write in parts" example in the open-model tool examples.

## 9. Questions

1. **When a cut-off reply had several calls, drop all of them?** Recommended: yes, none run; the note names the unfinished one.
2. **Does a cut-off count toward the repair budget for that tool?** Recommended: yes, so 3 in a row stop the run.
3. **Remember "this model needs max_tokens" until vamd restarts?** Recommended: yes, in memory only, like the cache downgrade note; no new storage.
4. **Plain-text cut-offs (no tool call)?** Recommended: leave as today in HH12; tracked for later.
5. **Beast and Lite records at 32,000:** Roshan adds them in the model records admin (setup step, needs your hands). Recommended: yes, before the HH12 live check.

None of these adds a route, protocol or new locked-decision change beyond the three approved at 12:56Z.

## 10. Please confirm

Reply "yes" or pick on the card to take the recommended answers, and the design is committed to `fix/harness-hardening` as `design/harness-hardening-hh12.md`, ready for /spec HH12.
