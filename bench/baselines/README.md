# Bench cards

A card is the dated, read-only record of one bench round: what ran (commit, models, jobs, caps)
and what came out (pass rates, faults, tool-choice facts, tokens and USD). Cards are written by
`vam-e2e bench-card` from the job logs, never by hand, and never edited once committed
(`scripts/ci/check-bench-cards.sh` fails a change that edits, renames or deletes one). Slice results
are never merged into `bench/results/`.

## Files

| File | What it holds |
|---|---|
| `<name>.md` | The card: run table, headline per model, shared cases, categories, tool choice, top BFCL errors |
| `<name>.json` | `{card, slice, sliceVersion, bfclVersion, sha, jobs}`: each job's `BENCH-META` fields plus its `results` |
| `<name>-cases.jsonl` | Every case line of every job, as printed |

Names: cards `YYYY-MM-DD-rc<n>-<round>` (for example `2026-12-19-rc9-check1`); the round's
findings note `bench/findings/YYYY-MM-DD-<round>.md`, from `bench/findings/TEMPLATE.md`.

## Two pass rates (from BB4 on)

- **Pass rate**: single-turn cases are scored on the model's first step, as BFCL does. A later repeat
  of the call does not count against it.
- **Pass rate, all calls**: every recorded call of the case counts. This was the only rate before BB4,
  so compare the pass rate of an older card (2026-12-19) with this one, not with the first. `-` means
  the log has no such score.

Multi-turn, relevance and irrelevance cases have one rule, so both rates agree there.

## Making one (BFCL slice, Check 1 as the example)

1. Free mock run first: `mock=true`, `slices=bfcl`, `cases=3`.
2. Probe, then Lite, then Beast, one dispatch each (paid: within the owner's cap only):

```sh
d() { gh api -X POST repos/squrell-inc/VAM/actions/workflows/bench.yml/dispatches -f ref=main \
  -f "inputs[slices]=bfcl" -f "inputs[models]=$1" -f "inputs[cases]=$2" -f "inputs[max_usd_per_job]=$3"; }
d anthropic/claude-haiku-5.5 3 0.10     # probe
d anthropic/claude-haiku-5.5 all 1.00   # Lite (Squrell Lite)
d anthropic/claude-opus-5.5 100 5.00    # Beast (Squrell Beast)
```

   The four Token Pass models (`deepseek/deepseek-v4.1-flash-1214`, `zai/glm-5.3-flash`, `zai/glm-5.3`,
   `moonshotai/kimi-k3.1-pro`) run only with `-f "inputs[key]=token-pass"`, and only they do. The default,
   `key=credits`, is the paid key. A run never swaps one key for the other. The card labels their
   spend "list price, covered by Token Pass".

   Every model's spend and cap use the list prices in [`bench/prices.json`](../prices.json). A model
   without an entry there is refused, so add its entry first (prices, source link, date read).

3. Fetch each job's log (artifacts are not readable from threads):
   `gh api repos/squrell-inc/VAM/actions/runs/<run>/jobs --jq '.jobs[] | "\(.id) \(.name)"'`, then
   `gh api repos/squrell-inc/VAM/actions/jobs/<id>/logs > lite.log`.
4. Make the card from the jobs that belong to the round (not the probe):
   `cargo run -q -p vam-e2e -- bench-card --name 2026-12-19-rc9-check1 --log lite.log --log beast.log --out bench/baselines`.
   It writes nothing and exits 2 on a broken or cut log, mixed commits, a repeated model, a mock
   log (unless `--allow-mock`, for a local look only), a key-shaped string or an existing card.
5. Write the findings note from the template and commit both.
