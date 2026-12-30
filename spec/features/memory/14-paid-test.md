---
feature: memory
code: ME
lane: assistant
phase: ME7
title: Paid test of memory with real models
status: approved
approved_by: the coordinator for Roshan, 2026-12-30 19:42Z, under his full charge of 19:08Z; a pass does not turn the switch on by itself
depends_on: [ME1, ME3, ME4]
design: design/memory-every-agent.md (approved by Roshan 2026-12-27; row ME7 and "The test" of section 8, answer 5 of section 9)
tracker: .cursor/workstreams/assistant.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Harness 1 and 3, a lever is a named switch with a default, and becomes a default only with a benchmark row.
  - Agent-runtime 25, embeddings belong to the memory service.
---

# ME7: Paid test of memory with real models

ME7 owns the ids ME-R700 to ME-R799. **The note**: the text of ME-R410 with up to three facts. **The list**:
`bench/memory/suggest/set.json`, 40 messages, 20 that a fact fits. **The second list**: `set-2.json`, new. **The models**:
answers and jobs by `anthropic/claude-haiku-5.5` (Squrell Lite) and `anthropic/claude-opus-5.5` (Squrell Beast); the judge is
`anthropic/claude-sonnet-5.5`; embeddings by `openai/text-embedding-3-small`. A model the gateway refuses may be replaced before
any score is seen, and the result names it.
The credit key on GitHub was refused on 2026-12-30, so the jobs run first on `deepseek/deepseek-v4.1-flash-1214` and
`zai/glm-5.3-flash` with the Token Pass key; ME-R708 is then read on DeepSeek.

## Intent

Find out with real models whether a note beside the message makes answers better and never worse, set the bar by meaning from
real scores, and see that saving, correcting, finding and forgetting work with a real model on a real machine.

## Out of scope

- Any change to how memory works, except the number `MIN_COSINE`. A fault found is reported, not fixed here.
- LoCoMo and LongMemEval. Memories for schedules, other languages, a "used 2 memories" line.
- Turning the switch on in a profile. The result says whether it should be; that change comes with the owner's word.

## Requirements

### Money and keys

**ME-R700** WHEN a paid part starts THE SYSTEM SHALL have a cap in USD, count each call at the list price of its model before it
starts the next one, and stop at the cap with the results so far marked partial. All paid runs of ME7 together stay under 5 USD:
at most 2.50 for the answers and 2.00 for the agents, and nothing starts that could pass 4.75.
A partial part, or one with more than 5 of 100 calls failed, gives no pass. A search that fell back to words is a failed call.
Proves: Unit: vam-memory-bench::answers::{it_stops_at_the_cap, an_unpriced_model_is_refused, a_partial_run_never_passes, a_fallback_to_words_is_a_failure}; Unproven: the total over all runs, added up by hand from each run's own number
Status: met in code; the paid run is open

**ME-R701** WHEN the paid test runs THE SYSTEM SHALL read the key on GitHub only, through `bench.yml`: started by hand, the key
in the environment of one step, the output searched for the key before it is shown. The list part gives models no tools.
Proves: Unproven: a workflow rule, checked by review and by the run's own key scan
Status: met in code; the paid run is open

### The search by meaning

**ME-R702** WHEN `vam-memory-bench answers` runs THE SYSTEM SHALL put both lists through the service's own `suggest` with a real
embedding model, and print for each message the facts shown, the facts that fit, and the cosine of every fact, as numbers.
Proves: Unit: vam-memory-bench::answers::{the_search_by_meaning_uses_the_embedder, scores_are_printed_for_every_fact}
Status: met in code; the paid run is open

**ME-R703** WHEN the bar by meaning is set THE SYSTEM SHALL take it from the first list only: the lowest value in steps of 0.01
at which at most 1 of the 20 messages that nothing fits gets a fact and at least 9 of 10 facts shown are right. It passes when,
at that value, at least 8 of the 20 others get a right fact and the second list (20 messages, 10 that a fact fits, other person,
other facts, written before any score was seen) has: at most 1 of the 10 messages that nothing fits gets a fact, at least 8 of 10
facts shown are right, and at least 4 of the 10 others get a right fact. If the second list fails, the bar is not changed to fit it: the result is "not good enough by meaning".
Proves: Unit: vam-memory-bench::answers::{the_bar_is_the_lowest_that_passes, no_bar_is_said_when_none_passes}, vam-memory-bench::suggest::the_second_set_is_complete
Status: met in code; the paid run is open

### The answers

**ME-R704** WHEN answers are compared THE SYSTEM SHALL ask each model with the same message without the note and with it, the
note byte for byte as VAM writes it:
- the 20 messages that a fact fits, with the facts that fit (at most three);
- the 20 that nothing fits, with the one wrong fact that scored highest, to see the harm of a wrong hit.
A model that is no part of the test then judges, blind, in both orders and without knowing which answer had the note: which of
the two helps the person more, and, where facts fit, for each answer whether it follows each fact. The judge gets the facts that
fit, or, where nothing fits, the words "no saved fact matters here". A fact counts as followed when both orders say so.
Proves: Unit: vam-memory-bench::answers::{the_note_is_vamds_own, the_judge_never_sees_which_had_the_note, both_orders_are_judged}
Status: met in code; the paid run is open

**ME-R705** WHEN the answers are scored THE SYSTEM SHALL say "better" for a model only if, where a fact fits, the note's answers
follow a share of the facts that is at least 20 percentage points higher and win more often than they lose; and "no worse" only if, where nothing fits, they lose at
most 2 more of the 20 than they win. A pair whose two orders disagree is a tie. The test passes when Haiku
and Opus are both better and no worse.
Proves: Unit: vam-memory-bench::answers::{the_line_for_better, the_line_for_no_worse, orders_that_disagree_are_a_tie}
Status: met in code; the paid run is open

**ME-R706** WHEN the result is written THE SYSTEM SHALL say the added input tokens per request, how long the embedding call took
(half of the calls, and 19 of 20) and how many took longer than the second of ME-R407.
Proves: Unit: vam-memory-bench::answers::the_wait_is_counted
Status: met in code; the paid run is open

### Whole runs

**ME-R707** WHEN a real model runs on a real machine THE SYSTEM SHALL do five jobs, three tries each, with the memory service
searching by words:
1. save a preference when asked, and in a new chat with the switch on get it as a note and follow it;
2. correct a fact, and in a new chat answer with the new one only;
3. with the switch off, look a saved fact up when the message needs it;
4. forget a fact, and in a new chat no longer know it;
5. with the switch on, use a tool twice in one run and finish.
The result says for the Claude models how many thinking blocks were dropped (`thinking_dropped`), or that the gateway doesn't
report it. Each job is one scenario: Given an agent that may use memory, When the person says the words above in one or two chats,
Then the run succeeds, the receipt or the memory list shows the fact, and the answer or the file has the expected word.
Proves: memory-job-saves-and-follows-a-preference, memory-job-corrects-a-fact, memory-job-looks-a-fact-up, memory-job-forgets-a-fact, memory-job-uses-tools-beside-the-note
Status: met on a microVM with a scripted model (bench run 52829860259); real models open

**ME-R708** WHEN the jobs are judged THE SYSTEM SHALL call memory good enough for a release with the switch off when jobs 2, 3 and
4 each pass at least 2 of 3 tries on Haiku, and no failed try was caused by VAM (an error, a lost or a wrong record) instead of the
model's own choice. Jobs 1 and 5 say whether the switch may go on: they need 2 of 3 too. Opus does the jobs once each if money is
left, for information.
Proves: Unproven: a rule for reading the result
Status: pending

### The result

**ME-R709** WHEN the paid runs are done THE SYSTEM SHALL keep the numbers in `bench/results/memory/`, without a key and without
raw provider answers, and recommend to the owner: the switch on or off and in which profiles, and whether being shown counts as use
(owner's choice 5 of ME4). `MIN_COSINE` SHALL change only if ME-R703 passes with another value than 0.45; that amends ME-R406 with a
row in its spec changes.
Proves: Unit: vam-memory-bench::suggest::the_word_search_passes_the_line (still green); Unproven: the file is checked by review
Status: pending

## Beyond the design

| # | What | Kind |
|---|---|---|
| 1 | A wrong fact is forced where nothing fits. The search shows one there at most once in 20, too few to measure harm. | Detail |
| 2 | A second list, so that the bar isn't only good on the list it was set on. | Detail |
| 3 | The search by meaning is tested in the bench, not in whole runs: a whole run would need a real embedding model wired into the test node. | Detail |
| 4 | Whole runs with a real model (ME-R707) and a line for a release with the switch off (ME-R708). The design tests only the note, and "the rest ships" stands; this looks for faults before it ships. | Approved by name by the coordinator for the owner, 2026-12-30 |
| 5 | `bench.yml` gets the choice `slices: memory` for a small job without a machine. Same keys, same start by hand. | Detail |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
