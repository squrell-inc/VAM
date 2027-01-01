# vam-memory-bench

The benchmark harness for the `vam.memory` broker: LoCoMo and LongMemEval-S, `vam-keyword` (the broker
library, in process) against mem0 OSS, one answer prompt and one judge per dataset for both. Never part
of a release. Spec: `spec/features/memory/7-benchmark.md`.

## The free test of `suggest`

```bash
cargo run -p vam-memory-bench -- suggest
```

It puts `bench/memory/suggest/set.json` through the broker's own `suggest`, by words only: no key, no network, no cost. `--set <file>` takes another list. The list has one invented person, with facts in both lists and 40 messages: 20 that a fact fits and 20 that none fits.

For each message it prints what was shown, what should be, and the best word score of a right and of a wrong fact. The line to pass:

* at most 1 of the 20 that nothing fits gets a fact;
* at least 9 of 10 facts shown are right;
* at least 8 of the 20 others get a right fact.

It prints `pass` or `fail`, and a fail ends with an error. It says nothing about the match by meaning or about better answers.

## The paid test (`answers`)

```bash
cargo run -p vam-memory-bench -- answers   # the planned calls and an upper cost; no call, no key
```

Spec: `spec/features/memory/14-paid-test.md` (ME7). It puts `suggest/set.json` and `suggest/set-2.json` through the broker's own `suggest` with `openai/text-embedding-3-small`, finds the bar by meaning on the first list, then asks each message of the first list with and without VAM's note and has a judge compare the two, blind, in both orders.

To run it: `--base-url https://<host>/v1 --yes`, with the key in `VAM_BENCH_API_KEY` (`--key-env`). Embeddings always go to the Vercel gateway, so the key is a gateway key. `--answer-model <m>` or `<m>=<samples>` repeats (default Haiku with `--samples` 3 and Opus with 1); `--judge-model`, `--out <json>`. `--max-usd` (default 2, at most 2.5) is checked before every call with the worst case of that call; a stopped run says `partial: true` and passes nothing. More than 5 failed calls in 100 passes nothing either; a search that fell back to words is a failed call. The output ends with one `ME7-RESULT-JSON ` line, and each answer pair is on an `ME7-PAIR ` line.

On GitHub: start `bench.yml` by hand with `slices: memory`. It builds only this crate, without a microVM. It reads `key` (`credits` only), `models` (the answer models; left at its default it means the two above), `max_usd_per_job` and `mock` (the unit tests and the plan, no key).

## Operator note

No model call happens until the owner approves a paid run. Every step before `run` is free and offline.

1. **Pin the dataset hashes (first fetch only).** `datasets.toml` holds all-zero SHA-256 values and `fetch`
   refuses them. Download each file once yourself, run `sha256sum` on it, write that value into
   `datasets.toml` for that dataset, and commit the change with the first result file. After that,
   `cargo run -p vam-memory-bench -- fetch` downloads into `$VAM_BENCH_DATA` (default `target/bench-data`)
   and deletes a file whose hash differs.
2. **Adapt and retrieve (no model).**
   `vam-memory-bench adapt --dataset locomo --out work/locomo`, then
   `vam-memory-bench retrieve --turns work/locomo/turns.jsonl --questions work/locomo/questions.jsonl --state-dir work/locomo/state --out work/locomo/vam.jsonl`.
   For mem0, in a venv with `pip install -r bench/memory/mem0/requirements.txt` and a copy of
   `mem0/config.example.yaml`: `python bench/memory/mem0/run.py --turns ... --questions ... --config ... --out work/locomo/mem0.jsonl`
   (this one calls the config's LLM and embedder, so it also waits for approval).
3. **Run, once approved.** Export the key in an environment variable (default `VAM_BENCH_API_KEY`; it is
   never written to a file or log), then
   `vam-memory-bench run --dataset locomo --questions work/locomo/questions.jsonl --retrieved work/locomo/vam.jsonl --retrieved work/locomo/mem0.jsonl --base-url https://<host>/v1 --answer-model <m> --judge-model <m>`.
   Without `--yes` it prints the planned call count (questions x systems x runs x 2) and stops. Add `--yes`
   to make the calls. There is no default endpoint. A stopped run resumes from `--cache` and calls only for
   what is missing.
4. **Results.** `bench/results/memory/<date>-<dataset>.json` holds models, hashes, the commit and the
   numbers, no dataset text; `bench/results/memory/README.md` is the table, regenerated from every file
   (`vam-memory-bench report`). Per-question answers and verdicts stay in the cache dir.

CI tests the whole pipeline on the fixtures in `tests/fixtures/` with a scripted mock model: no network,
no key.
