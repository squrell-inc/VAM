# Bench card 2026-12-19-rc9-check1-lite

Read-only: written by vam-e2e bench-card, never edited.

VAM `7c2a8f99dd3cfb57f8d60d70786890c6e7a323b9`, slice bfcl-2026.3.23-s1 (bfcl-eval 2026.3.23), slice `bfcl`.

## Runs

| Model | Profile | Cases asked | Cases run | Cap USD | Spend USD | Stopped | Job |
|---|---|---|---|---|---|---|---|
| anthropic/claude-haiku-5.5 | base | all | 200 | 1 | 0.9611 | no | [run 50459009884](https://github.com/squrell-inc/VAM/actions/runs/50459009884/job/155694076487) |

## Headline

Pass rate is over agent cases; bench and infra faults are counted apart, never against the model.

| Model | Pass rate | Passes / agent cases | Bench faults | Infra faults | USD total | USD per case | Tokens in / cached / out per case |
|---|---|---|---|---|---|---|---|
| anthropic/claude-haiku-5.5 | 54.0% | 107/198 | 2 | 0 | 0.9611 | 0.0048 | 82968.2 / 53394.4 / 1155.0 |

## Categories

| Model | Category | Cases | Pass rate | Passes / agent cases | Bench faults | Infra faults | USD per case |
|---|---|---|---|---|---|---|---|
| anthropic/claude-haiku-5.5 | simple_python | 25 | 48.0% | 12/25 | 0 | 0 | 0.0015 |
| anthropic/claude-haiku-5.5 | multiple | 20 | 60.0% | 12/20 | 0 | 0 | 0.0018 |
| anthropic/claude-haiku-5.5 | parallel | 15 | 66.7% | 10/15 | 0 | 0 | 0.0019 |
| anthropic/claude-haiku-5.5 | parallel_multiple | 15 | 40.0% | 6/15 | 0 | 0 | 0.0022 |
| anthropic/claude-haiku-5.5 | live_simple | 15 | 46.7% | 7/15 | 0 | 0 | 0.0014 |
| anthropic/claude-haiku-5.5 | live_multiple | 20 | 40.0% | 8/20 | 0 | 0 | 0.0020 |
| anthropic/claude-haiku-5.5 | live_parallel | 5 | 60.0% | 3/5 | 0 | 0 | 0.0018 |
| anthropic/claude-haiku-5.5 | live_parallel_multiple | 5 | 40.0% | 2/5 | 0 | 0 | 0.0020 |
| anthropic/claude-haiku-5.5 | irrelevance | 15 | 73.3% | 11/15 | 0 | 0 | 0.0015 |
| anthropic/claude-haiku-5.5 | live_irrelevance | 15 | 80.0% | 12/15 | 0 | 0 | 0.0017 |
| anthropic/claude-haiku-5.5 | live_relevance | 5 | 100.0% | 5/5 | 0 | 0 | 0.0026 |
| anthropic/claude-haiku-5.5 | multi_turn_base | 20 | 42.1% | 8/19 | 1 | 0 | 0.0115 |
| anthropic/claude-haiku-5.5 | multi_turn_miss_func | 10 | 40.0% | 4/10 | 0 | 0 | 0.0173 |
| anthropic/claude-haiku-5.5 | multi_turn_miss_param | 10 | 22.2% | 2/9 | 1 | 0 | 0.0159 |
| anthropic/claude-haiku-5.5 | multi_turn_long_context | 5 | 100.0% | 5/5 | 0 | 0 | 0.0244 |

## Tool choice

Counts over agent cases.

| Model | firstCallRight | wrongTool | noCall | irrelevantCall | timedOut | detourCases | extraCalls |
|---|---|---|---|---|---|---|---|
| anthropic/claude-haiku-5.5 | 138 | 40 | 27 | 21 | 0 | 17 | 288 |

## Top BFCL errors

The ten most common checker errors per model, over failed agent cases (ties by name).

| Model | BFCL error | Cases |
|---|---|---|
| anthropic/claude-haiku-5.5 | multiple_function_checker:wrong_count | 19 |
| anthropic/claude-haiku-5.5 | parallel_function_checker_no_order:wrong_count | 19 |
| anthropic/claude-haiku-5.5 | simple_function_checker:wrong_count | 16 |
| anthropic/claude-haiku-5.5 | multi_turn:empty_turn_model_response | 14 |
| anthropic/claude-haiku-5.5 | irrelevance_error:decoder_success | 7 |
| anthropic/claude-haiku-5.5 | multi_turn:instance_state_mismatch | 7 |
| anthropic/claude-haiku-5.5 | multi_turn:execution_response_mismatch | 3 |
| anthropic/claude-haiku-5.5 | ast_decoder:decoder_failed | 2 |
| anthropic/claude-haiku-5.5 | value_error:others | 2 |
| anthropic/claude-haiku-5.5 | simple_function_checker:wrong_func_name | 1 |
