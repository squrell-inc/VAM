# Bench card 2026-12-19-rc9-check1-beast

Read-only: written by vam-e2e bench-card, never edited.

Partial: anthropic/claude-opus-5.5 (spend cap) stopped early.

VAM `d04d517eb04fffc78e1e21c300b42c878d32b4e7`, slice bfcl-2026.3.23-s1 (bfcl-eval 2026.3.23), slice `bfcl`.

## Runs

| Model | Profile | Cases asked | Cases run | Cap USD | Spend USD | Stopped | Job |
|---|---|---|---|---|---|---|---|
| anthropic/claude-opus-5.5 | base | 100 | 30 | 5 | 5.7156 | partial: spend cap | [run 50474377367](https://github.com/squrell-inc/VAM/actions/runs/50474377367/job/155742417217) |

## Headline

Pass rate is over agent cases; bench and infra faults are counted apart, never against the model.

| Model | Pass rate | Passes / agent cases | Bench faults | Infra faults | USD total | USD per case | Tokens in / cached / out per case |
|---|---|---|---|---|---|---|---|
| anthropic/claude-opus-5.5 | 89.7% | 26/29 | 1 | 0 | 5.7156 | 0.1905 | 81572.4 / 48258.9 / 715.7 |

## Categories

| Model | Category | Cases | Pass rate | Passes / agent cases | Bench faults | Infra faults | USD per case |
|---|---|---|---|---|---|---|---|
| anthropic/claude-opus-5.5 | simple_python | 2 | 100.0% | 2/2 | 0 | 0 | 0.0509 |
| anthropic/claude-opus-5.5 | multiple | 2 | 100.0% | 2/2 | 0 | 0 | 0.0575 |
| anthropic/claude-opus-5.5 | parallel | 2 | 100.0% | 2/2 | 0 | 0 | 0.0681 |
| anthropic/claude-opus-5.5 | parallel_multiple | 2 | 100.0% | 2/2 | 0 | 0 | 0.0669 |
| anthropic/claude-opus-5.5 | live_simple | 2 | 100.0% | 2/2 | 0 | 0 | 0.0534 |
| anthropic/claude-opus-5.5 | live_multiple | 2 | 100.0% | 2/2 | 0 | 0 | 0.0645 |
| anthropic/claude-opus-5.5 | live_parallel | 2 | 100.0% | 2/2 | 0 | 0 | 0.0670 |
| anthropic/claude-opus-5.5 | live_parallel_multiple | 2 | 100.0% | 2/2 | 0 | 0 | 0.0697 |
| anthropic/claude-opus-5.5 | irrelevance | 2 | 100.0% | 2/2 | 0 | 0 | 0.0507 |
| anthropic/claude-opus-5.5 | live_irrelevance | 2 | 100.0% | 2/2 | 0 | 0 | 0.0719 |
| anthropic/claude-opus-5.5 | live_relevance | 2 | 100.0% | 2/2 | 0 | 0 | 0.0655 |
| anthropic/claude-opus-5.5 | multi_turn_base | 2 | 100.0% | 2/2 | 0 | 0 | 0.4214 |
| anthropic/claude-opus-5.5 | multi_turn_miss_func | 2 | 0.0% | 0/2 | 0 | 0 | 0.5448 |
| anthropic/claude-opus-5.5 | multi_turn_miss_param | 2 | 0.0% | 0/1 | 1 | 0 | 0.2697 |
| anthropic/claude-opus-5.5 | multi_turn_long_context | 2 | 100.0% | 2/2 | 0 | 0 | 0.9357 |

## Tool choice

Counts over agent cases.

| Model | firstCallRight | wrongTool | noCall | irrelevantCall | timedOut | detourCases | extraCalls |
|---|---|---|---|---|---|---|---|
| anthropic/claude-opus-5.5 | 23 | 6 | 4 | 3 | 0 | 2 | 17 |

## Top BFCL errors

The ten most common checker errors per model, over failed agent cases (ties by name).

| Model | BFCL error | Cases |
|---|---|---|
| anthropic/claude-opus-5.5 | multi_turn:instance_state_mismatch | 2 |
| anthropic/claude-opus-5.5 | multi_turn:execution_response_mismatch | 1 |
