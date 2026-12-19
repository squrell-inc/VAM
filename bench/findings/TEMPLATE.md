# Findings: <round> (<YYYY-MM-DD>)

Card: `bench/baselines/<card name>.md`. Written once by the run-and-review owner, never edited
(`scripts/ci/check-bench-cards.sh`). Copy this file to `bench/findings/YYYY-MM-DD-<round>.md`.

## Headline

Pass rate per model over agent cases, with bench and infra faults left out and counted.

| Model | Pass rate | Agent cases | Bench faults | Infra faults |
|---|---|---|---|---|

## Top patterns

At most five. For each: name, how many cases, one real example (the question, the expected call,
what VAM did), and where it lives: bench, tool, prompt, harness or model.

## Ranked tweaks

| Rank | What to change | Where | Failing cases it should fix | Confidence |
|---|---|---|---|---|

## Bench fixes

Faults found in our own bench (bridge, slice, runner) and whether they were fixed before counting.

## Spend

| Model | USD | Ledger total | Cap |
|---|---|---|---|
