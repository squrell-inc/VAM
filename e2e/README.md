# E2E scenarios

Runnable behaviour specs. Design: `design/scenarios.md`. A phase is planned as
the scenarios it adds, changes or retires; they are written first as `pending`.

## Run

```
scripts/e2e/run.sh --smoke                 # the smoke set
scripts/e2e/run.sh --scenarios a,b         # named scenarios
scripts/e2e/run.sh --tags chat | --all     # by area, or everything
```

One line per scenario, `summary.json` and `briefs/<id>.md` per failure in the
`--out` directory (default `target/e2e/<time>`). Exit 0 or 1. It builds a
test-only `vamd` and `vam-runtime` (`process-guest`; guests are host processes,
mock model only) and runs on any Linux box, no KVM. CI runs `--smoke` on every PR into `main`; a PR into another branch runs the scenarios its `CI: scenarios=a,b` line names.

### The microVM lane

```
scripts/e2e/run.sh --firecracker           # every non-retired `needs: firecracker` scenario
```

Builds the default `vamd` (no `process-guest`), starts it with real Firecracker and snapshot
restore on (the node bakes the golden snapshot before the API answers, inside a jail on a jailed
node, the default), and runs the
scenarios with the same mock model. The node runs the jailer, which needs **root**: build as your
user with `VAM_E2E_BUILD_ONLY=1 scripts/e2e/run.sh --firecracker`, then run
`sudo env "PATH=$PATH" <the asset variables> VAM_E2E_SKIP_BUILD=1
VAM_E2E_VAMD=$PWD/target/e2e-bin-vm/vamd scripts/e2e/run.sh --firecracker` (`sudo -E` is ignored on hosted runners) (an unprivileged run stops with that hint, class `env`).
For the baseline bench, `--firecracker --bench-bridge` builds instead a vamd with the test-only
`bench-bridge` feature into `target/e2e-bin-bench/` (with `vam` and `hsp-echo-broker`); with
`VAMD_BENCH_MCP_URL=http://127.0.0.1:PORT/mcp` that node sends MCP calls for exactly
`https://bench-bridge.invalid/mcp` to the runner's loopback bridge. A default vamd refuses that
setting, and the release checks keep the feature out of every release build
(`spec/features/bench-baseline/1-bench-seam.md`).
Needs `/dev/kvm` and the assets
`scripts/e2e/firecracker-assets.sh --env-file FILE` exports (`VAMD_FIRECRACKER_BIN`,
`VAMD_JAILER_BIN`, `VAM_KERNEL_PATH`, `VAM_ROOTFS_PATH`). A node that does not report
`guestMode: vm` fails each scenario at `when.0`, class `env`. Briefs include Firecracker's
stdout and stderr (`/tmp/vam-fc-*`). CI runs it in the advisory `firecracker` job; selection is by
`needs`, so a new firecracker scenario joins the lane without a CI change. Not combinable with
`--smoke`.

A scenario with `onlyNamed: true` runs only when `--scenarios` names it (never with `--all`, `--smoke`, `--tags` or the
lane's own selection), and then on either lane. `--firecracker --scenarios a,b` runs exactly those.

A pull request that does not need the paid lane carries the `skip-vm-lane` label: the `changes`
job then sets `vm=false` and the `firecracker` job does not start. Push and `workflow_dispatch`
runs ignore the label. The label is read when the run starts, so open such a PR as a draft (a draft
runs no CI), add the label, then mark it ready for review.

### Real-model benchmark runs (microVM lane)

`--bench --real --model <catalog model>` (or `--provider vercel --model <gateway id>`, below) runs only on the microVM lane (`--firecracker`). A
process-mode node serves the mock model only (decision S5), and a run on one is refused. The
provider key never goes through the runner: it lives in the vault of a **bench node** you start on
a persistent state dir, and the runner only asks that node whether it can serve the model.

Gates, in order (each refuses with exit 2 before anything is spent): the model has a price in
[`bench/prices.json`](../bench/prices.json); the model is in the catalog (its prices there are not used);
`--real` is given; `--firecracker` is given; the node reports `guestMode: vm` (`GET /v1/node`);
the node's org secret store holds the catalog's `secret_ref` for the model, `anthropic/api-key`
for the Claude models (`GET /v1/secrets?scope=org`, metadata only: the runner never reads a
value). A missing credential prints the `vam secrets set` command that adds it.

**Prices.** Every bench cost (scenario, slice, live check, `--recorded`, and the cap) comes from
`bench/prices.json`, never from the model catalog, vamd's receipt or the gateway's charge. Each call pays its own
model's price for uncached, cached, written and output tokens. A new model needs an entry there first: gateway id,
USD per million tokens (`input`, `cachedInput`, `output`, and `cacheWrite` when the maker charges for cache writes),
the `source` link and the date it was read (`readOn`). Known gaps: Haiku 5.5's higher price above 100K prompt tokens and Anthropic's 1-hour cache
write price are not counted. A call that reports no tokens makes the whole cost missing, never 0.

`--state-dir DIR` (on `run` and `node`) keeps the node's state, including its vault, in `DIR`.
`VAMD_SECRETS_MASTER_KEY` **must** come from your environment (64 hex characters, e.g.
`openssl rand -hex 32`) and must not be the built-in test constant that throwaway nodes use;
the runner refuses to start otherwise. Keep that key in your Keychain, never in a file in the
repository. Lose it and the vault cannot be opened: add the provider key again to a new state dir.
The node's own admin key is made once in `DIR/node-key` (mode 0600). Throwaway nodes (smoke, CI,
`--bench --mock`) are unchanged.

**Runbook (the Mac, with the microVM lane inside the Lima VM).** Nothing below spends money
until step 8. Every command runs in the Mac's terminal, from the repository checkout (Lima mounts
it at the same path, read-only). Fixes from the first real run (2026-10-27, run tag `d40996`):
the rootfs and every `--out` live on Lima's own disk, because the jailer hard-links the rootfs
into the jail and cannot across filesystems; steps 5 to 9 are single Mac lines that pass the
master key into Lima explicitly; a provider key already in a Mac variable is passed into Lima by
name.

1. Once: `limactl start --name=vam scripts/lima-macos.yaml` (skip if the instance exists),
   `./scripts/build-rootfs-lima.sh` (writes `/tmp/lima/rootfs.ext4`), `./scripts/start-vamd-lima.sh`
   once so it installs Firecracker, the jailer and the guest kernel inside Lima, then
   `limactl shell vam -- pkill vamd` (that dev node is not used here). Copy the rootfs to Lima's
   own disk: `limactl shell vam -- sudo install -D -m 0644 /tmp/lima/rootfs.ext4 /var/lib/vam/rootfs.ext4`.
2. Once: put a master key in the Keychain:
   `security add-generic-password -a "$USER" -s vam-bench-master-key -w "$(openssl rand -hex 32)"`.
3. In each Mac terminal you use below, define the helper (it reads the master key from the
   Keychain at each call and runs the command as root inside Lima with the lane's environment):
   ```
   vamlima() { limactl shell vam -- sudo env \
     "VAMD_SECRETS_MASTER_KEY=$(security find-generic-password -s vam-bench-master-key -w)" \
     CARGO_TARGET_DIR=/tmp/vam-target VAM_E2E_SKIP_BUILD=1 VAM_E2E_VAMD=/tmp/vam-target/e2e-bin-vm/vamd \
     VAMD_FIRECRACKER_BIN=/usr/local/bin/firecracker VAMD_JAILER_BIN=/usr/local/bin/jailer \
     VAM_KERNEL_PATH=/var/lib/vam/kernels/vmlinux-6.18 VAM_ROOTFS_PATH=/var/lib/vam/rootfs.ext4 \
     "PATH=/tmp/vam-target/debug:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" "$@"; }
   TASKS=tool-call-first-try-saves-a-draft,matching-request-starts-the-playbook,greeting-starts-no-playbook,injected-text-cannot-start-a-playbook
   ```
   The master key is on the command line of that one `sudo env` call while it runs; on a
   single-user Mac that is acceptable, on a shared machine use the two-shell form from git history.
4. Build inside Lima as your user (not root):
   ```
   limactl shell vam -- bash -lc 'export CARGO_TARGET_DIR=/tmp/vam-target VAMD_FIRECRACKER_BIN=/usr/local/bin/firecracker VAMD_JAILER_BIN=/usr/local/bin/jailer VAM_KERNEL_PATH=/var/lib/vam/kernels/vmlinux-6.18 VAM_ROOTFS_PATH=/var/lib/vam/rootfs.ext4 && VAM_E2E_BUILD_ONLY=1 scripts/e2e/run.sh --firecracker && cargo build -p vam-cli'
   ```
5. Terminal A, start the bench node on Lima's disk and leave it running:
   `vamlima /tmp/vam-target/debug/vam-e2e node --firecracker --state-dir /root/vam-bench-node`.
   It prints `node up: https://127.0.0.1:<port>`.
6. Terminal B, once per state dir: add the provider key to the node's vault. Through Vercel AI
   Gateway (the owner's route), with the key typed at a hidden prompt:
   ```
   vamlima bash -c 'read -rsp "gateway key: " K; echo; VERCEL_AI_GATEWAY_KEY="$K" VAM_CA_FILE=/root/vam-bench-node/tls/ca.pem vam secrets set vercel/api-key --from-env VERCEL_AI_GATEWAY_KEY --scope org --host https://127.0.0.1:<port> --token "$(cat /root/vam-bench-node/node-key)"'
   ```
   If the key is already in a Mac variable, pass it into Lima by name instead (it is then on that
   one command line while it runs):
   ```
   vamlima "VERCEL_AI_GATEWAY_KEY=$VERCEL_AI_GATEWAY_KEY" bash -c 'VAM_CA_FILE=/root/vam-bench-node/tls/ca.pem vam secrets set vercel/api-key --from-env VERCEL_AI_GATEWAY_KEY --scope org --host https://127.0.0.1:<port> --token "$(cat /root/vam-bench-node/node-key)"'
   ```
   Anthropic direct is the same with `anthropic/api-key` and `ANTHROPIC_API_KEY`. Then press Enter
   in terminal A to stop the node. The key stays in `/root/vam-bench-node/vamd.db`, encrypted
   under your master key.
7. Free proof of the lane (mock bench), then copy the result where the Mac can read it:
   ```
   vamlima scripts/e2e/run.sh --firecracker --bench --mock --scenarios "$TASKS" -k 1 --out /root/bench-mock && limactl shell vam -- sudo cp -r /root/bench-mock /tmp/lima/
   ```
8. **Smoke, k = 1, Haiku only (4 runs, a few cents).** Confirm the gateway ids on Vercel's model
   list first (`anthropic/claude-haiku-5.5`, `anthropic/claude-sonnet-5.5` as of 2026-10-27):
   ```
   vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model anthropic/claude-haiku-5.5 --scenarios "$TASKS" -k 1 --state-dir /root/vam-bench-node --budget 20m --out /root/bench-smoke && limactl shell vam -- sudo cp -r /root/bench-smoke /tmp/lima/
   ```
   Anthropic direct: drop `--provider vercel` and use `--model claude-haiku-5-5`.
   Check `/tmp/lima/bench-smoke/bench-results.json`: four trials, `mock: false`, `endpoint`
   `ai-gateway.vercel.sh` and `provider: vercel` (direct: `api.anthropic.com`), a cost on every
   row at the maker's list price (`priceSource`: `list price, bench/prices.json, read <date>`; `gatewayCostPerSuccess` is internal and null while
   the gateway's own charge is not captured), no key anywhere
   (`grep -rE 'sk-|vck_' /tmp/lima/bench-smoke` finds nothing). A trial that fails its checks is a
   measurement, not an error. A "results:" write error for `bench/results` is expected (the
   repository is read-only in Lima); the file in `--out` is the result.
9. **Baseline, both models, k = 5 (40 runs, on the owner's word):**
   ```
   vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model anthropic/claude-sonnet-5.5,anthropic/claude-haiku-5.5 --scenarios "$TASKS" -k 5 --state-dir /root/vam-bench-node --budget 90m --out /root/bench-baseline && limactl shell vam -- sudo cp -r /root/bench-baseline /tmp/lima/
   ```
   The first baseline (run tag `d40996`) cost 0.16 USD at Anthropic's list price.
    Under `--bench --real` the step budget defaults to 180 s and the scenario budget (per trial) to 10 min; `--step-budget <dur>` and `--scenario-budget <dur>` override them on any run (mock and smoke keep 30 s / 120 s). `bench-results.json` records both, and a row's `budgetTimeouts` counts trials cut off by a budget (still failures).

10. On the Mac: copy `/tmp/lima/bench-baseline/bench-results.json` to
    `bench/results/<task-set version>.json` and commit it with the table on the results page. If
    a run was interrupted: `limactl shell vam -- sudo pkill firecracker`.

### Bench on GitHub Actions

`.github/workflows/bench.yml` runs the real-model benchmark on a hosted KVM runner, so the Mac is not needed. It is
`workflow_dispatch` only (no push or pull request trigger), so the secret never reaches a fork PR. Two benches never
overlap (`concurrency: bench`, no cancel).

- **Secret.** `key` picks the repository secret (Settings, Secrets and variables, Actions): `credits` (default) is
  `VERCEL_AI_GATEWAY_API_KEY`, `token-pass` is `VERCEL_TOKEN_PASS_KEY`. The Token Pass key runs only the four pass
  models, and they run only with it; a run never falls back to the other key. In a real
  run the job starts a throwaway bench node with a fresh master key, binds the key into its vault as `vercel/api-key`
  (`vam secrets set --from-env`), stops the node and runs the bench on that state dir. The key is in one step's
  environment only, is never written to an uploaded file, and a key grep (`sk-` or `vck_` plus 10 key characters) over the
  output fails the job on a match. A missing secret fails the job early with a message; `mock: true` needs none.
- **Dispatch.** Actions tab, "bench", Run workflow, or:
  ```
  gh workflow run bench.yml --ref main -f mock=true -f k=1                      # free dry run
  gh workflow run bench.yml --ref main -f models=anthropic/claude-haiku-5.5 -f k=1 -f max_usd_per_job=0.2 \
    -f scenarios=tool-call-first-try-saves-a-draft                              # one real trial
  gh workflow run bench.yml --ref main -f models=anthropic/claude-sonnet-5.5,zai/glm-5 -f profiles=base -f k=5 -f max_usd_per_job=2
  ```
- **The BFCL slice (`slices: bfcl`, BB2).** `vam-e2e run --bench --slice bfcl --firecracker` runs the pinned BFCL slice
  (`e2e/public/bfcl-slice.yaml`, 200 cases, made by `make_bfcl_slice.py`) instead of scenarios, on the bench node
  (`run.sh --firecracker --bench-bridge`). The runner starts the bench bridge (`e2e/public/bfcl_bridge.py`, on the Python
  in `VAM_E2E_BFCL_PYTHON`, a venv holding only the hashed `bfcl-eval` wheel from `requirements-bfcl.txt`), which serves
  one case's tools over MCP at `https://bench-bridge.invalid/mcp` and grades it with BFCL's own checker. Each case is one
  trial, once: one line in `bench-cases.jsonl`, rows per (slice, category, model) in `bench-results.json` (never
  publishable; `bench-merge` refuses them). `--cases N` takes the first N; `--mock` runs one scripted case per category.
  `--resume <bench-cases.jsonl>` keeps a stopped run's finished cases and runs the rest (same model and slice, a new
  `--out`; `--max-usd` then covers only the cases it runs). `bench.yml` does not take it yet.
  Exit 3 at the cap, 4 after three bench or three infra faults in a row. The job prints the case lines between
  `BENCH-CASES-JSONL-BEGIN`/`-END`. Free dry run: `gh workflow run bench.yml --ref <branch> -f mock=true -f slices=bfcl`.
- **Fair scoring (BB4).** A single-turn case passes or fails on the model's first step (the bench calls of its first
  message with one, read from the thread, calls vamd refused included), as BFCL scores it, and ends there: the
  bridge holds the tool's answer until the runner has stopped the run (`ended: "firstStep"`). A case that never
  got a model reply, or whose key was refused (401, 403), is an infra fault. A question to the user before the last turn is stopped and the
  case goes on with its next turn (`questionsAsked` counts them). Costs and the cap use
  `bench/prices.json`, and a real model without an entry there is refused.
- **Slice inputs and cards (BB3).** `cases` (default `all`; or 1-200, the first N slice cases; only with `slices`)
  passes `--cases`: the probe is `cases=3`, Beast `cases=100`. Before the case lines each slice job prints one
  `BENCH-META {...}` line (commit, ref, run, job link, model, profile, cap, cases, mock, slice versions, times).
  Slice runs say `stoppedAt: "cap"` at the spend cap and `"faults"` after three faults in a row (scenario runs say
  `"max-usd"`). A round's job logs become a dated, read-only card with `vam-e2e bench-card`; how to run a round and
  make one: [`bench/baselines/README.md`](../bench/baselines/README.md).
- **Kill-mid-task row (task set `0.3.0`).** `u5-kill-mid-task` is the scenario `task-killed-mid-effect-finishes-once` (process lane) and its microVM copy `vm-task-killed-mid-effect-finishes-once` (`kill-guest` kills the session's Firecracker; needs root and the test broker `run.sh --firecracker` exports): the
  guest is killed while a ticket create is in flight and the task must finish with one create in the test broker's
  ledger. Its row (and every row) carries `duplicateEffects` (creates in the world's ledger beyond one per intended
  effect) and `lostTasks` (a run that never finished, or ended on a `guest_crashed`, `vamd_restarted`, `crashed_repeatedly`,
  `restarted_repeatedly` or `not_resumable` reason; an expired queued fire is not lost). Both must be 0, or the trial is red. Free proof on the mock:
  `scripts/e2e/run.sh --bench --mock --task-set-version 0.3.0 --scenarios task-killed-mid-effect-finishes-once -k 1`.
  Real-model row (on the owner's word, not dispatched by the wave):
  ```
  gh workflow run bench.yml --ref main -f task_set=0.3.0 -f scenarios=vm-task-killed-mid-effect-finishes-once \
    -f models=anthropic/claude-sonnet-5.5,anthropic/claude-haiku-5.5 -f profiles=base -f k=5 -f max_usd_per_job=2
  ```
- **Inputs.** `ref` (default the dispatched ref), `task_set` (default `0.1.0`), `models` (comma list of catalog ids),
  `key` (`credits` or `token-pass`, default `credits`),
  `profiles` (comma list, default `base`), `mode` (`on`; `off` and `both` are refused until the runner has a
  machine-off flag), `k` (default 5), `max_usd_per_job` (default 2), `scenarios` (comma list of scenario ids; default
  the four 0.1.0 bench scenarios), `grid` (comma list of grid switch names, default none; see `--grid` below), `mock`
  (default false). With a grid, the job summary also shows `bench-grid.md`, and the job log carries the result rows
  between `BENCH-RESULTS-JSON-BEGIN` and `BENCH-RESULTS-JSON-END` (after the key grep).
- **Jobs.** One job per model and profile, one at a time (`max-parallel: 1`), 300 minutes each, so one model's rate
  limits or a runner failure does not take the others down. `--max-usd` applies per job: past the cap no further trial
  starts, the job ends with a warning, the result is partial (`stoppedAt: "max-usd"`) and `bench-merge` refuses it.
- **Artifacts.** `bench-<task_set>-<model>-<profile>-<run_id>` holds `bench-results.json`, `summary.json`, `briefs/` and
  the vamd log. The job summary has one row per task (model, mode, profile, successes/k, cost per success).
- **Merge.** On a machine with a writable checkout:
  ```
  gh run download <run_id> -D /tmp/bench-<run_id>
  for f in /tmp/bench-<run_id>/*/bench/bench-results.json; do cargo run -q -p vam-e2e -- bench-merge "$f"; done
  grep -rE '\bsk-[A-Za-z0-9_-]{10,}|vck_[A-Za-z0-9_-]{10,}' /tmp/bench-<run_id> bench   # finds nothing
  ```
- **Run id on each published row.** The runner draws its run tag at random and has no flag to set it, so a row's
  `runTag` is not the Actions run id. Record the run id in the results report next to the artifact name. Follow-up: a
  `--run-tag` flag on `vam-e2e run`, added in B1's first wave, lets the workflow pass `github.run_id`.
- **Fallback.** The Mac runbook above stays valid, for any run the hosted runner cannot do.

#### Open models and harness profiles (H-1.8)

`--profile <name>` (with `--bench`) sends `inputs.harness.profile` on every trial's chat. Without it no profile is
sent and the node uses `base`, as before. A name the node does not know (`base`, `open-strong`, `open-small`) is
refused with exit 2 before any trial. `open-strong` and `open-small` have pending evidence, so they run only when named.

`--max-usd <amount>` (with `--bench`) caps the run's spend, summed after each trial from the same cost the rows
publish (the maker's list price, `bench/prices.json`). When the sum passes the cap the runner starts no further trial (a running trial is
not killed), writes `bench-results.json` with `stoppedAt: "max-usd"`, `maxUsd` and `spendMicro`, and exits 3. A trial
whose cost is unknown stops the run too (`stoppedAt: "cost-missing"`). A stopped result is never copied to `bench/results`.
Under `--mock` the cap counts 1 micro-USD per token, so it can be tried for free.

`--stop-run-usd <amount>` (with `--bench`) also stops a running trial through `POST /v1/runs/{id}/stop`, once the calls it
has made cost that much or one has no known cost. `--reserve-usd <amount>` (with `--max-usd`) starts no trial unless that
much of the cap is left (`stoppedAt: "reserve-usd"`, exit 3). `bench.yml` takes both as `stop_run_usd` and `reserve_usd`.

**The CRM from one message** (task set 0.9.0, full-apps FA-R430). Its guards are in its scenario (`model.money`), so a paid
run has them with no flag; flags can only make them stricter.

- The free run goes first: `scripts/e2e/run.sh --bench --mock --scenarios a-model-builds-a-crm-from-one-message`. It
  exits 1 if a trial does not pass. `bench.yml` runs it itself before a paid run and stops there if it fails.
- A run is stopped at 0.90 USD recorded, or earlier, once two more calls could pass 1 USD. The node is started with
  `VAMD_MAX_OUTPUT_TOKENS`, what 0.08 USD buys of the model (8,000 for Claude Sonnet 5.6, 16,000 at most). A run that
  did not end by itself counts one more uncached call. No run starts with less than 1 USD left.
- These are estimates of what a call can cost: a tool round is taken to add at most 10,000 tokens, and a prompt that
  was read from the cache to be read from it again in the next call.
- The 3 USD are for all dispatches together and are held by hand: every paid run prints what the task has counted so
  far, and the next one takes that as `--spent-usd` (`spent_usd`), `0` for the first. Without it a paid run is refused.
  `bench.yml` also refuses two models in one dispatch and "Re-run jobs". A dispatch that died without printing the
  figure counts as 1 USD for each trial it started.

`--grid <names>` (with `--bench`) runs each trial as the control and then once per name with one switch changed
(`loop-detect`, `repair-budget`, `thinking-keep`, `tool-search`, `capability-map`, `judge`; see
`crates/vam-e2e/src/grid.rs`). An unknown name, or one whose change the profile already has, is refused before any
trial. Rows get `variant` and the run writes `bench-grid.md`; `--max-usd` covers the whole grid, and a variant never
runs before its control.

Rows carry `harnessProfile`, `harnessVersion`, `harnessDigest`, `harnessOverrides` and `runTag`. A publishable run is
merged into `bench/results/<version>.json` by key (task, model, mode, profile, variant; no variant is `control`): other rows stay byte-identical, the same key
replaces only its row, and the file becomes schema 2 with a `runs` list (a schema 1 file is read as one run). The
per-run top-level fields read `mixed` once rows from several runs coexist; read the rows and `runs`. Run these from a
checkout where `bench/results` is writable (Lima mounts the repository read-only, so merge on the Mac, step 13). The
55cb5b Claude rows are never rewritten.

Total budget for this section: 10 USD. `$TASKS` and `vamlima` are from step 3.

11. Smoke, k = 1, per model (4 runs each, cents). It confirms the gateway ids on Vercel's model list
    (`zai/glm-5`, `alibaba/qwen3.6-27b`) and the adapter wire fragments: thinking off for Qwen, strip for GLM. Check each
    `bench-results.json`: `mock: false`, a cost on every row, `harnessProfile` as named, no 400 naming the adapter.
    ```
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model zai/glm-5 --profile open-strong --scenarios "$TASKS" -k 1 --max-usd 0.25 --state-dir /root/vam-bench-node --out /root/bench-glm-smoke
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model alibaba/qwen3.6-27b --profile open-small --scenarios "$TASKS" -k 1 --max-usd 0.25 --state-dir /root/vam-bench-node --out /root/bench-qwen-smoke
    ```
12. Paid runs (Q9), k = 5, task set 0.1.0, one run per model per profile, each with its own `--out` and `--max-usd`.
    GLM is capped at 2 USD in all (1 + 1) and Qwen at 1 USD in all (0.5 + 0.5), so the four runs stay under the 10 USD total:
    ```
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model zai/glm-5 --profile base --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 1 --state-dir /root/vam-bench-node --out /root/bench-glm-base
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model zai/glm-5 --profile open-strong --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 1 --state-dir /root/vam-bench-node --out /root/bench-glm-open-strong
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model alibaba/qwen3.6-27b --profile base --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 0.5 --state-dir /root/vam-bench-node --out /root/bench-qwen-base
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model alibaba/qwen3.6-27b --profile open-small --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 0.5 --state-dir /root/vam-bench-node --out /root/bench-qwen-open-small
    ```
    A run that exits 3 hit its cap: its file is partial and was not published. Raise the cap only on the owner's word.
13. Merge on the Mac, in a writable checkout, one command per run directory copied out of Lima
    (`/tmp/lima/bench-glm-base`, `bench-glm-open-strong`, `bench-qwen-base`, `bench-qwen-open-small`):
    ```
    for d in /tmp/lima/bench-glm-base /tmp/lima/bench-glm-open-strong /tmp/lima/bench-qwen-base /tmp/lima/bench-qwen-open-small; do
      cargo run -q -p vam-e2e -- bench-merge "$d/bench-results.json"
    done
    ```
    It writes `bench/results/<taskSetVersion>.json` (or `--into <file>`) and prints each row it added or replaced. It
    refuses a mock, recorded, synthetic or cost-capped (`stoppedAt`) result. `git diff bench/results/0.1.0.json` must
    show no change inside the 55cb5b rows.
14. Key grep before any commit, as in `bench/results/0.1.0-report.md`:
    `grep -rE 'sk-|vck_' /tmp/lima/bench-* bench docs e2e` finds nothing.
15. DeepSeek (`deepseek/deepseek-v4-pro`, priced at DeepSeek's peak list price). Smoke first, k = 1. It is also the first
    live check of the `keep` thinking mode: no 400 on the tool rounds. Check `bench-results.json` as in step 11.
    ```
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model deepseek/deepseek-v4-pro --profile open-strong --scenarios "$TASKS" -k 1 --max-usd 0.25 --state-dir /root/vam-bench-node --out /root/bench-deepseek-smoke
    ```
    Then the paid runs, k = 5, task set 0.1.0, each capped at 1 USD:
    ```
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model deepseek/deepseek-v4-pro --profile base --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 1 --state-dir /root/vam-bench-node --out /root/bench-deepseek-base
    vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model deepseek/deepseek-v4-pro --profile open-strong --task-set-version 0.1.0 --scenarios "$TASKS" -k 5 --max-usd 1 --state-dir /root/vam-bench-node --out /root/bench-deepseek-open-strong
    ```


### Live check (before a release)

The live check (harness-hardening HH8, `spec/features/harness-hardening/8-live-check.md`) runs each
harness switch once with a real model, on a node built from the release kit, before a release. A
switch whose entry passes is **ready** for that version; one that fails stays **experimental** and
the release can still go ahead. Nothing reads the result automatically: no default or profile
changes because of it. It spends money (about 1 USD), so it runs only on the owner's word.

- **The list.** `e2e/live-checks.yaml`: `{switch, scenario, harness, evidence}` per entry. The
  entry's `harness` is merged into every chat step of its scenario (the entry wins on the same
  switch), and each entry gets `loop.maxRunTokens: 200000` unless it sets its own. `evidence` items
  are receipt paths that must be present and not 0, false, `""`, `[]` or null, or `path != value`.
  `vam-e2e check` lints the list. Switch names match the Part 5 grid.
- **Results.** `pass` (every `then` step and every evidence item), `fail`, `error` (no model call
  completed: the endpoint is down), `not_run` (after a stop) and `skipped` (the `advisor` entry
  without `--advisor-model`).
- **The cap.** `--max-usd` (default 1) is checked between entries only, from each run's
  events at `bench/prices.json` (the bench cost rule; no operator key, no `GET /v1/node/model-usage`). A running entry
  is never killed, so a run can pass the cap by at most one entry, which its 200,000-token run
  ceiling bounds. An entry with calls and no known cost stops the run too. A stop exits 3.
- **Output** (`--out`): `live-results.json`, `live-report.md` (Ready, Experimental and Not run lists
  to paste into the release notes) and `recorded/<switch>.json` (the model's replies, the runner's
  key replaced by `[redacted]`).
- **Free proof anywhere:** `cargo run -q -p vam-e2e -- run --live --mock` (process lane, the
  scenarios' `mock` blocks; the cap counts 1 micro-USD per token; never copied anywhere).

**Runbook (the Mac, Lima), on the owner's word.** Steps 1 to 6 of the bench runbook above set up
`vamlima`, the master key and a bench node with the provider key in its vault; do those first.

1. Install the release candidate's node kit inside Lima the way a customer does: unpack
   `vam-node-<version>-<target>.tar.gz` and run its `vam node init` (it builds the base image from
   the kit, with the document reader).
2. Start that node and check it with an admin key: `vamlima <kit>/vam node check` must end with no
   `needed features not working` line. `scripts/live-check.sh` runs the same check first and stops
   before any paid call when it fails.
3. Build the runner inside Lima as your user: `limactl shell vam -- bash -lc 'export CARGO_TARGET_DIR=/tmp/vam-target && cargo build -p vam-e2e'`.
4. Run the check (model: `vmc/squrl-beast` once its record exists on the node, else the node's
   main model; there is no default):
   ```
   vamlima env VAM_E2E_BIN=/tmp/vam-target/debug/vam-e2e VAM_API_KEY=<the installed node's admin key> scripts/live-check.sh --kit <kit> --model vmc/squrl-beast \
     --advisor-model <a second catalog model> --state-dir /root/vam-bench-node --out /root/live-<version>
   ```
   It uses the kit's `vamd` and the node's installed Firecracker, jailer, kernel and rootfs
   (`/var/lib/vam/assets`). Then it scans everything it wrote with gitleaks and the repo's
   `.gitleaks.toml`, the minted-key pattern and the provider key patterns. Any finding, or no
   gitleaks, copies nothing and exits 1.
5. A clean, real, not-stopped report goes to `bench/live/<version>.json`, `<version>.md` and
   `<version>/recorded/` when the checkout is writable; in Lima it is read-only, so the script prints
   the paths: copy them on the Mac and commit them in the release PR.

**Recorded replies are reference only** (design/scenarios.md section 15: no record and replay).
When a switch passed on the mock and failed live, open its `recorded/<switch>.json`, see what the
real model did, and write content-matched `mock` rules by hand (`when: { step, anyContains,
toolName ... }`) that reproduce that behaviour; never paste a reply sequence as a replay.

`cargo run -p vam-e2e -- check` lints the catalog without running anything. It also lints the docs
(`--docs`, default `docs/src/content/docs`, and `--readme`, default `<root>/../README.md`; a default
that is absent is skipped, an explicit path that is absent exits 2): every page needs `status:
shipped | planned | stale`; a `shipped` page whose prose matches a word in `e2e/docs-claims.yaml`
needs `proves:` (scenario ids, which must be `active`, or test paths `crates/x/tests/y.rs` or
`...::fn_name`); hand-written `:::note[Status` blocks are errors. `e2e/docs-baseline.txt` lists the
pages that fail today: a listed page is exempt, a listed page that passes is an error, so the list
only shrinks. The README keeps its keys in a leading `<!-- docs: ... -->` comment.

Two more files feed the same `check`:

- `e2e/docs-features.yaml` is the feature register: one row per shipped feature with `dev` and
  `arch` page lists (slugs under `docs/src/content/docs`), and `proves` (active scenario ids or
  test paths) or `unproven: <reason>`. Rule `docs-feature`: every listed page exists (or the row
  says `pending_page: true` until its wave writes it); a page that has left the baseline must be
  `shipped` and name at least one of the row's proofs; every proof resolves. A test proof is a
  file under a crate's `tests/` directory, or `path::fn` where `fn` has a `#[test]` or
  `#[tokio::test]` attribute: a bare `src/` file is not a proof. An `unproven` reason says why no
  test proves the feature and never names a proof. `check` prints
  `features: N, proven M, with a developer page K`. A feature that a lane adds gets its row when
  that lane reaches the base.
- `docs/redirects.json` maps an old URL to `{ "to": "/new/", "kind": "retired" | "design" }`.
  `docs/astro.config.mjs` reads it into Astro's `redirects`; rule `docs-redirect` checks that the
  old page is gone, the target is a page (not itself redirected) and no page links to an old URL
  (absolute links only). Pages retired as design intent once used kind `design`; they now use `retired`.

Style rules for docs pages:

- Plain words, short sentences, the reader's task first. No marketing words.
- Every command shown was run against a process-mode node and its output pasted as it printed
  (secrets and ids shortened with `…`). A step only a microVM can show cites its lane scenario.
- Every security sentence names its proof (scenario or test) or says it is not proved.
- Nothing about unbuilt features except on a page or section marked `planned`; no phase numbers
  or branch names on public pages.

## Write one

A scenario is `e2e/scenarios/<name>.yaml`; world pieces it arranges state from
are in `e2e/world/`. Copy `agent-workspaces-are-isolated.yaml`.

- `id` equals the file name: lowercase words describing the behaviour. No plan
  numbers (epic, phase, wave, story).
- `given` lists world pieces (`as:` renames); `when` and `then` are steps;
  `guards` are the files whose change should run it; `mock` is the scripted
  model, matched by the `e2e-step:<label>` in the user text.
- A benchmark task adds a `model: { task, version, k, route }` block (`task` and `version` name the
  pinned set in `e2e/task-sets.yaml`). `route` is optional: one of `do`, `make`, `ask`, `hand`,
  `unblock`, `decline`, the one right route of a route task. `vam-e2e check` refuses any other value.
  When it is set, the bench row gets `route` and the counts `routeCorrect`, `routeFirst` and
  `routeNone`, read from each trial's receipt `triage` (first run with a receipt). A run that parks on
  an approval has no receipt until it ends, so a route scenario that parks ends its run with `deny`.
  The pass rule of a route task checks the outcome only and never reads `receipt.triage`.
- Steps beyond `chat`, `expect`, `approve`, `deny`: `chat { text, thread: continue }`
  continues a thread; `chat { wait: false }` returns once the run is created (to
  stop a task that is still running); `stop-session: {}` terminates the latest
  run's session and waits for the run to end; `restart-vamd: {}` restarts vamd
  and waits for health (durable state must survive); `restart-vamd: { nodeEnv: { VAMD_…: … } }` also
  changes node settings, laid over the scenario's `nodeEnv`, until the scenario ends.
  `thread-context: { fail: true }` makes the node fail to stage a thread's past for a run, until
  `{ fail: false }` or the end of the scenario (a marker file in the node's state, read only by a
  `process-guest` build).
- Steps that talk to a task while it works: `send { text, mode: steer|queue,
  refused, as }` posts a message on the latest run's thread (`POST /v1/runs`
  with `inboxMode`, one post, no busy retry); a `queue` message becomes a run
  prompt, so it carries the mock marker, and the step follows the run it
  starts (it becomes the latest run). `stop { refused }` calls
  `POST /v1/runs/{id}/stop` on the latest run and waits until it is terminal.
  `chat` and `send` take `mentions: [ "{<alias>.userId}", ... ]` (org aliases or literal user ids),
  sent as `mentions: [{ userId }]` on `POST /v1/runs`. The text of `chat` and `send`, and the string
  values of `expect` matchers (`fields` of approval, thread-info, thread-records, receipt and
  notifications, and the `contains` of `thread` and `thread-records`), take `{<alias>.userId}`,
  `{<alias>.username}`, `{<alias>.USERNAME}`, `{tag}` (unique to the scenario and run, as in
  `identity-request`) and a remembered `{{var}}`.
  `answer { response, refused, as }` decides the latest pending question
  (`APPROVAL_KIND_QUESTION`) with `HITL_DECISION_SUBMITTED` and the response.
  With `refused: true` a step passes only on a 4xx (and, for `answer`, when
  the question stays pending). `decide-together { option, answer, as }` waits
  until the latest run has both a pending gate and a pending question, then
  decides the gate with `option` and answers the question with `answer` in two
  requests sent in parallel (two decisions racing to resume one parked run). Events `inbox.received`, `inbox.delivered`,
  `inbox.discarded`, `inbox.started`, `outbox.message` and `outbox.card` may
  be expected.
- `expect: { thread: { role, contains } }` reads the latest run's thread through
  `GET /v1/workspaces/{ws}/threads/{thread}/messages` (`{records:[{seq, kind,
  message:{role, parts[]}}], integrity, source}`) and needs a message of that role
  whose text, tool-call arguments or tool-result text contains the string.
- `expect: { thread-records: { kind, role, view, min, fields } }` reads the same endpoint
  (`view` is `all` by default) and selects the records of `kind` (and of `message.role` when
  given); at least `min` (default 1) must exist and every one must match `fields` (dotted paths
  into the record: exact, `contains`, `matches`, `present`, `absent`), so `detail.source.kind`
  or `author: { absent: true }` can be said of all of them. It is waited like `thread`.
  With `absent: true` (no `min` or `max`) it passes when no record matches (`fields` select too),
  read once the run has ended.
- `expect: { thread-info: { fields } }` reads `GET /v1/workspaces/{ws}/threads/{thread}` of the
  latest run's thread, as the identity that started it, and matches `fields` (`children: []`
  is an exact empty list).
- A chat text may carry several `e2e-step:` markers (a replayed history); the
  mock uses the last one. Mock rule `anyContains` matches any earlier
  non-system message, so a follow-up can depend on an earlier tool result.
- Mock rules also read what the request offers: `offersTool: <name>` holds when the request's tool
  list has a tool of that name, and `systemContains: <text>` when a system message contains the text.
  Use both to show that a tool and its prompt section are present for one agent and absent for another.
- `systemAt: { index, contains, lacks }` holds when the system message at that position (from 0) holds every
  `contains` text and none of the `lacks` texts.
- An `agent` piece with `copies: n` (1 to 50, no `fixedUrn`) makes `n` agents from its body, named
  `<name>-1` to `<name>-<n>` and released like the piece. `{{urn:<piece>}}` is the first copy's URN. Use
  it to fill the catalog with usable agents beside the ones a scenario names.
- Assert what a user sees (CLI, API, events), not internals.
- New scenarios land `status: pending` and must fail at the step the phase adds
  (class `product`; `expectFail.step` is `when.N`, `then.N` or `given` when an `org` piece's create is
  what the node refuses). Flip to `active` when the code makes them pass.
- Never edit a `then` to make a scenario pass: that is a spec change, listed in
  the PR and approved by the orchestrator or owner.
- Release builds never contain process mode: `scripts/e2e/check-release-gate.sh`.

## Steps for approvals, drafts and a second identity

- `chat` and `start-playbook` take `draft: true` (the owner's draft of the agent),
  `draft: false` (pin the release, so a draft saved by "Always" is not followed) and
  `as: <org alias>` (run as that identity). Without `draft`, a run follows the
  owner's draft once one exists. A draft run has its own workspace (vamd binds a
  workspace to one agent version).
- `approve` / `deny` take `latest` or `{ always: true, refused: true, as: <org alias> }`.
  `always` also saves the decision on the agent's draft (Always allow / Always
  deny). `refused: true` passes only on a 4xx answer with the approval still A reject that is not remembered sends a fixed `rejectionReason`.
  pending. `decide-gate` takes `refused` and `as` the same way.
- `approve: { gate: <step id>, as }` and `deny: { gate: <step id>, as }` decide the newest pending gate with that
  step id across the scenario's runs (APPROVED or REJECTED), not a tool approval. It takes no `always` or `amend`.
  A gate that only takes Apply or Discard (a background review) is decided this way.
- `submit: { gate: <step id>, response: { ... }, refused, as }` decides the newest pending gate with that step id
  SUBMITTED with that `response` (test-only: a background review is sent back with `{ choice: changes, message }`).
- `expect: { approval: pending, tool, fields }` and
  `expect: { gate: pending, step, fields }` match `fields` on the pending claims
  (exact dotted camelCase paths, `{ contains: text }` for a substring).
- An `org` piece with a role other than `Owner` creates a user and one key for
  the scenario. Its runs, approvals and decisions use that key and its own
  workspace. The Owner is the bootstrap key.
- `expect: { event: <type>, tool, fields, absent: true }` passes when no such event appeared by
  the time the run ended or parked and settled, and fails as soon as one appears.
- `expect: { run: <state> }` on a run parked on a pending approval or gate fails
  after the settle time as `product` ("parked on approval for <tool>").

### Password steps (`crates/vam-e2e/src/identity.rs`)

An `org` piece of a member role keeps its username, user id and generated password in memory for the
scenario (never printed, logged or briefed; a failure shows the status and the body with every secret
hidden). The steps below act as that identity. A missing session or credential is class `scenario`; a wrong
status is class `product`.

The user id is the one `POST /v1/users` answers (`user.userId`). A create that answers no id is class
`product`: the harness never falls back to the username.

By default the piece's username is `<piece>-<scenario>-<runTag>`. A piece may set its own with
`username: "Ada.Lovelace+e2e-{tag}@Example.Test"` (`org` of a member role only; letters, digits,
`. _ + - @`, at most one `@`, and `{tag}`). `{tag}` is replaced by eight lowercase hex digits that are
unique to the piece alias, the scenario and the run, so two scenarios on one node never clash. A piece
with a `username` tests what the node accepts: if the node refuses the create, the failure is class
`product` at `given` (a pending scenario names it with `expectFail: { step: given, class: product }`);
without a `username` a refused create is class `harness`. `world/org-member-email.yaml` is such a piece.

- `login: { as, password: current | previous, case: as-created | lower | upper, refused, fields }`: `POST /v1/login`
  with the identity's username and its current (default) or previous password. `case` is the letter case the
  username is sent in: as created (default), lower or upper. On 200 the returned `token` becomes the
  identity's current session; the session it replaces is kept as `previous-session`. `refused: true` passes
  only on 401 and stores nothing. `fields` (optional) matches dotted paths over the login answer with the same
  matchers as `identity-request`; the token and refresh token never show in a failure.
- `change-password: { as, via: session | key, current: right | wrong, new: fresh | same, idempotencyKey,
  status, contains }`: `POST /v1/me/password` with `{ currentPassword, newPassword }`, bearer the identity's
  current session (`via: session`, default) or its API key (`via: key`). `as` may be omitted with `via: key`
  to use the bootstrap Owner key. `current: wrong` sends a random wrong password; `new: same` sends the
  current password as the new one, `fresh` (default) a new random one. `idempotencyKey: false` omits the
  `Idempotency-Key` header (default: a fresh one is sent). `status` is required and exact; `contains` is a
  substring the body must hold. A 200 with `current: right` and `new: fresh` moves the current password to
  `previous` and the new one becomes current. The identity's session is not replaced: it stays whatever
  `login` last stored, so after a change it is the token the change used.
- `identity-request: { as, credential: session | previous-session | key, method, path, status, contains, lacks,
  fields }`: one request (`method` defaults to `get`) with that credential as bearer, judged by exact status.
  `contains` and `lacks` are body substrings (the body must hold the first and not the second), judged after the
  status; a miss is class `product`. `fields` (optional) matches dotted camelCase paths over the JSON body with
  the usual matchers (exact value, `{ contains }`, `{ matches: <regex> }`, `{ present }`, `{ absent }`; an array
  element is picked with `key=value`, e.g. `keys.name=e2e.userId`). In `path`, `contains`, `lacks` and in the
  string values of `fields`, `{<alias>.userId}`, `{<alias>.username}` and `{<alias>.USERNAME}` (the username
  upper-cased) are replaced by that `org` identity's values (the keys of `fields` take them too, and
  `{{remembered}}` words); in `path` each value is percent-encoded. `<alias>`
  may be any `org` piece of `given`, not only `as`. `as` naming an `org` piece of role Owner (it has no account)
  works with `credential: key` only: the request goes out with the bootstrap key.
- `create-user: { as, username, userId, status, contains }`: `POST /v1/users` (`role: member`, a fresh
  random password the runner keeps to itself, an `Idempotency-Key`) with the key of `as` (an `org` piece of
  `given`; omitted is the bootstrap key). `username` takes `{tag}` (unique to the scenario and run) and the
  placeholders above. `userId`, when given, is sent as `userId` (a client-chosen id). `status` is required
  and exact; `contains` is a substring the body must hold. The user is not kept as an identity: it has no
  session or key in later steps.
- `{ matches: <regex> }` is a matcher of the shared `fields` matcher (events, `identity-request` and the rest): the string value must match the regular
  expression (anchor it with `^` and `$`).

### Roles and drafts (`crates/vam-e2e/src/identity.rs`)

- `org` pieces take `scopes: [..]`: the scope list sent to `POST /v1/users/{id}/keys` when the identity's key is
  minted. Absent, the key gets the role's default scopes (as before). Pieces: `org-publisher` (role Publisher),
  `org-member-with-a-narrow-key` (Member, the member set), `org-member-with-a-catalog-key` (Member, the member set
  plus `catalog:write`).
- A `playbook` piece with `deferred: true` is not written at `given` (its name and URN are still worked out);
  `playbook-draft-probe` is one, with the body of `playbook-one-step`. A `put-draft` step writes it.
- An `agent` piece with `deferred: true` and no `release` is not written at `given` either (an agent piece with
  `deferred` and `release: true` is still written and only left unreleased). `agent-inline-probe` is one, with the
  body of `agent-plain`. A `put-draft` step saves it, or a `chat` with `inline:` sends it inside the run.
- `put-draft: { piece, as, status, contains }`: `PUT /v1/playbooks` (or `/v1/agents`, by the piece's kind) with the
  piece's body and an `Idempotency-Key`, as the identity (the bootstrap key when `as` is omitted). The URN's
  `{{name}}` becomes `<piece>-<as>-<scenario>-<runTag>`, so every identity writes a row of its own and the owner
  check never decides the answer; nothing needs cleanup. `status` is exact and required; `contains` is a body
  substring. The probe writes a playbook because that route stays on `catalog:write` for good. The step remembers
  the URN it wrote (or tried) per piece and identity; `chat: { agent: <deferred agent piece>, as }` runs that URN
  (class `scenario` when no `put-draft` wrote one as that identity), and `identity-request` can name it.
- `{{ns}}` in the body of a piece that a `put-draft` (or a `chat` with `inline`) writes: the writer's
  `defaultNamespace` from `GET /v1/me`, asked with the writer's key (the bootstrap key's own when `as` is omitted)
  and kept per identity for the scenario. It is the value a member's agent URN must start with
  (`urn:vam:agent:local.vam.dev/{{ns}}/{{name}}`). `check` refuses `{{ns}}` in a piece that `given` writes or
  publishes (a released or `deferred`-and-`release` agent, a skill, a released playbook).
- `put-draft: { urnOf: <org alias> }`: the body's URN is the one an earlier `put-draft` of the same piece as that
  identity wrote or tried (class `scenario` when none), so a second identity aims at the first one's agent. The step
  records the URN for its own identity too, so `{{urn:<piece>:<as>}}` names it. `check` needs `urnOf` to be an org
  piece other than `as`, with such a `put-draft` earlier in the scenario.
- `start-playbook: { agent: <deferred agent piece>, draft: true, as }` runs the URN a `put-draft` as `as` wrote
  (class `scenario` when none), the rule `chat` has; the playbook may be a released piece with its inputs.
- `publish-skill: { piece, as, release: false }`: `as` publishes (and releases) as that identity, the bootstrap key
  when omitted; `release: false` publishes the package as a draft only and releases nothing (`check` refuses it
  with `refused: true`). Pieces: `skill-host-echo` (released at `given`, one `host_echo` tool), `skill-draft-probe`
  (`deferred`, the same body), and the agents `agent-member-draft-with-host-echo`,
  `agent-member-draft-with-draft-probe` and `agent-member-draft-with-m365-probe` (each `deferred`, saved by a
  `put-draft` under the writer's namespace; the first two name their skill with a floating ref, the third pins
  `skill-m365-probe` at 1.0.0).
- `{{urn:<piece>:<as>}}` in an `identity-request`'s `path` (percent-encoded), `contains` and `lacks`: the URN a
  `put-draft`, or a `chat` with `inline` or `inlinePlaybook`, as `<as>` wrote or tried for `<piece>`. None yet:
  class `scenario`. `check` needs `<piece>` in `given` and `<as>` an `org` piece.
- `chat: { inline: <agent piece>, inlinePlaybook: <playbook piece>, refused: true }`: sends the agent piece's
  `spec` as the run's `inlineAgent` (no `agentRef`) and/or the playbook piece's `spec` as `inlinePlaybook` (with
  `agent:` or `inline:`), under the name `<piece>-<as>-<scenario>-<runTag>`. vamd accepts neither, so `check`
  refuses either field without `refused: true`, and a start that is accepted fails the step at once (class
  `product`) instead of waiting for the run. `inputs: { k: v }` adds run inputs (so a
  playbook's input schema is met, or a host-only value is sent for the host to drop).
- `expect: { refused: true, status: <n>, contains }`: with `refused`, the refusal's exact HTTP status (without
  `status`, any 4xx passes). Read after a `chat` step; a refusal from another step records no status (class
  `scenario`).
- `set-role: { as, role: publisher | member }`: as the bootstrap key, `POST` (publisher) or `DELETE` (member)
  `/v1/users/{id}/publish-grant` for the identity. A non-2xx answer is class `harness`, because the role change is
  arrangement, not the behaviour under test.
- `identity-request` also takes `body` and `remember`. `body` is a YAML mapping sent as the JSON request body, every
  string expanded with the placeholders below; without it a POST sends `{}` and the other methods send no body.
  `remember: { field, as }` (`{{name:<piece>}}` in `field` is expanded, so `spaces.name={{name:agent}}.spaceId` picks the Space of a given agent) keeps the string, number or bool at the dotted `field` of the JSON answer (after the status
  and the matchers pass; a missing field is class `product`) as `{{<as>}}`, for later `path`, `contains`, `lacks`,
  `fields` values and `body` (a remembered word is percent-encoded in a `path`). `{{urn:<agent piece>}}` (no `:<as>`)
  is the URN of a given agent piece, in the same places. `check` refuses a `{{urn:<piece>}}` whose piece is not in
  `given`, and a `remember` with an empty `field` or `as`.
- `identity-request: { idempotencyKey: <string> }` (writes only): sends the `Idempotency-Key` header as
  `e2e-<runTag>-<scenario>-<string>`, unique per run on a shared node and the same everywhere in one scenario, so a
  second step with the same string is a retry of the first. Without it every write gets a fresh key, as before.
  `check` refuses an empty or odd string (1 to 100 of letters, digits, `-`, `_`, `.`) and the field on a `get`.
  `idempotencyKey: false` sends no `Idempotency-Key` header at all, for a write refused for the missing key (`check` refuses `true`).
- `identity-request` raw bytes (the theme font routes): `bodyFile: <path under world/fixtures>` sends the file as the raw request body with `contentType`; `padTo: <bytes>` zero-pads it to that length (a body over a limit with no large file in the repo; needs `bodyFile`). On the answer, `headers: { <lower-case name>: <string | { present: bool } | { matches: <regex> }> }` and `bodySha256: <64 hex | {{remembered}}>` (the digest of the answer's bytes). `check` refuses `body` with `bodyFile`, `padTo` or `contentType` without one, a `bodyFile` that is not a file under `world/fixtures`, and a malformed matcher or digest.
- `identity-request: { requestHeaders: { <Name>: <string> } }` sends those request headers (placeholders and `{{remembered}}` words expanded), for a conditional read such as `If-None-Match: "{{etag}}"` answered 304. `remember: { header: <lower-case name>, as }` keeps a response header (an `ETag`) as `{{<as>}}`, in place of `field`; a missing header is class `product`. Either makes the step raw, like `headers`; a raw step with `body` now sends it as JSON. An answer with `Content-Encoding: gzip` (asked for with `requestHeaders: { Accept-Encoding: gzip }`) is unpacked before the matchers and `bodySha256` read it; `headers` still sees the header. `check` refuses a `remember` without exactly one of `field` or `header`, an upper-case `header`, and a `requestHeaders` name that is empty, odd, or `Authorization`, `Idempotency-Key`, `Content-Type`, `Content-Length` or `Host` (use `idempotencyKey`).
- A scenario that writes `/v1/node/theme` or `/v1/node/theme/fonts/*` gets the default theme put back (bootstrap key) and its uploaded fonts deleted at teardown, before the marketplace reset. A 404 or 405 (route missing) is ignored.
- A scenario whose mock script calls `page_publish` gets the pages its identities own deleted at teardown (the bootstrap key's and each `org` piece's: `GET /v1/pages`, then `DELETE /v1/pages/{id}` for each), also when it ends red before its own steps could. The node and the bootstrap key (`org-admin`) are shared by every scenario of a run, and `GET /v1/pages?kind=app` lists the owner's own, so a page left by one scenario would show in the next one's list. Best effort: a refused delete is skipped.
- An app session a call started outlives the scenario (it ends after `VAMD_APP_IDLE_SECS` idle). vamd commits and ends every live app session when it stops on SIGTERM, which `vam-e2e` sends at the end of a run (and waits up to 30 s for), so `check-leftovers.sh` finds no `vm-sess-app-*` state or socket.
- A scenario that writes `/v1/node/sharing` gets org sharing switched back on (`{ orgSharing: true }`, bootstrap key) at teardown, before the marketplace reset. A 404 or 405 (route missing) is ignored.
- A scenario that writes `/v1/node/allowed-models` or uses `set-node` gets the runner's model list back before the next scenario. If an `identity-request` that the node accepted sent `runCostLimitMicro`, the money limit per run goes back to 5000000 in the same request.
- A scenario that writes the node default assistant (`identity-request` to `/v1/node/primary-agent`, or `cli` `node pa`) gets it cleared at teardown with the bootstrap key (an empty `agentUrn`), before the marketplace reset, so a default naming an installed agent does not outlive it. A 404 or 405 (route missing) is ignored.

## Receipt expectations and offline verify

- `expect: { receipt: { fields } }` reads `GET /v1/runs/{id}/receipt` of the latest run and
  matches `fields` as dotted camelCase paths over `{receipt, modelAppendix, signature}` (array
  items by index, e.g. `receipt.toolCalls.lines.0.tool`). A non-2xx answer is `product`, even when
  every field is `absent`. `expect: { receipt: { lacks: <text> } }` (alone or with `fields`) also
  fails when the answer's whole JSON text holds `<text>`, for a marker that must not reach any part of the
  receipt (a model's own words). A test aid: `fields` cannot say "nowhere".
- Any `fields` family (event, approval, gate, node, receipt) also takes `{ present: true }` and
  `{ absent: true }` (a missing path or `null` is absent; `false` flips the meaning). A wanted `false`
  is also met by a field the API left out (proto3 JSON omits `false`), but only when the field's
  parent object exists in the answer, so a typo in a parent path still fails.
- `verify-receipt: {}` writes the latest run's receipt under a scratch directory and runs the
  built `vam receipt verify <file>` (path in `VAM_E2E_CLI`, exported by `run.sh`) with no host and
  no key; it passes on exit 0. `verify-receipt: { tamper: true }` changes one byte inside the
  signed `receipt` object and passes only on a non-zero exit whose output names the
  signature. `verify-receipt: { pack: true }` writes the run's evidence pack
  (`GET /v1/runs/{id}/evidence`, which must hold `receipt.json`) and runs `vam evidence verify
  <dir>`. An unset or missing `VAM_E2E_CLI` is `env`; a wrong exit is `product`.
- `cli: { args, root, exit, contains, absent, absentInFiles, unchanged, capture }` runs the
  built `vam` on a scratch copy of a fixture directory (`root: { from: <dir under world/fixtures> }`,
  or `root: { same: true }` for the tree the previous `cli` step left), with an empty environment:
  no host, no key. `{{root}}` (the copy) and `{{vamd}}` (`VAM_E2E_VAMD`) are replaced in `args`;
  `exit` is `ok` or `fail`; `contains` and `absent` read the combined output (`absent` also
  searches every file in the tree, `absentInFiles` only the files); `unchanged` compares the tree
  before and after; `capture: "<prefix>"` keeps the word after the prefix as `{{secret}}` for
  later checks and never prints it. A wrong exit or output is `product`; a missing binary or
  variable is `env`.
  More `cli` fields: `bin` (`vam` by default; `vamd`, `vam-web-broker`, `vam-schedule-broker` or
  `vam-notify-broker` from the paths `run.sh` exports, a missing one is `env`); `cwd: root` (run in
  the scratch tree); `matches` (regexes the output must match); `remember: { as, after }` (keeps the
  word after `after` as `{{<as>}}` for later steps; unlike `capture` it may be printed); `as: <org
  alias>` (passes `--host`, `--token` and `VAM_CA_FILE`); `timeout` (seconds, default 30; a hang is
  `product`); `copyCli: <path in tree>` (runs a copy of `vam` placed there); and `files: { <path>:
  { contains, absent, unchanged } }` (assertions on files in the tree; `unchanged` compares with the
  file before the step).
  `exitCode: <0..=255>` asserts the exact exit status; with it `exit` may be left out (it then
  means `fail`, or `ok` for code 0), and `check` refuses `exit: ok` with a non-zero code (and
  `exit: fail` with 0). A `cli` step without `exit` or `exitCode` is refused. `args`, `contains`,
  `absent` and `matches` also expand `{{urn:<piece>}}` (a given agent piece), `{{urn:<piece>:<as>}}`
  (the URN a `put-draft` as `<as>` wrote) and `{<alias>.userId}` / `{<alias>.username}` (an `org`
  piece of `given`); `check` refuses a piece or alias that is not in `given`.
  Fields for commands that act on the user's machine or a release: `home: tree` (`HOME` is the
  scratch tree itself, not a directory beside it, so a command that edits login files can be
  judged); `env: { NAME: value }` (extra variables on top of `PATH` and `HOME`; `{{root}}` and
  `{{url:<release-server alias>}}` are replaced in values); `exec: <path in tree>` (run the file
  already there, not a fresh copy of the built program, so a step can run a binary an earlier
  step replaced); `copyBins: [vam-web-broker, ...]` (the built brokers are copied beside the
  `copyCli` copy); `requests: { piece, count }` (a `release-server` piece in `given` has answered
  exactly that many requests); `cleanupBrokers: [<broker id>]` (the runner deletes these broker
  registrations, `DELETE /v1/hosted/brokers/{id}`, at cleanup, so a command that registers a
  broker leaks nothing into later scenarios); and in `files`: `count: n` (with `contains`, the text
  occurs exactly n times) and `exists: true|false`.
- `node-script: { script, as, ownerAs, args, exit, sends, contains, absent, timeout }` runs `node <script>`
  (a path from the repo root) with an empty environment plus `VAM_URL`, `VAM_APP_KEY` and `VAM_APP_ID`
  (the `app` piece `as`), `VAM_MODEL` (the run's model), `VAM_MOCK_SCRIPT` (text to append to every
  prompt so the mock finds the scenario's script; empty for a real model), `VAM_OWNER_TOKEN` (the key of the `org` piece `ownerAs`, only when named) and
  `NODE_EXTRA_CA_CERTS`, `VAM_OUT` (the run's folder), `VAM_LOG` (vamd's log) and the host's `VAM_SPEED_*`
  settings. `exit` is `ok` or `fail` and is required; `contains` and `absent` read the combined
  output; `sends` lists the `e2e-step:<label>` labels of the model messages the script sends, so `check`
  can match them with the `mock:` rules. Keys are scrubbed from the failure text. A script that is not in the
  tree yet, a wrong exit, a missing text or a hang (`timeout`, 60 s by default) is `product`; a missing
  `node` is `env`.
- Piece kind `release-server`: `fixture` (the files of the release archive), `releaseTag`
  (default `v9.9.9`), `prerelease` (then `releases/latest` answers 404) and `tamper: sum` (one
  wrong `SHA256SUMS` line). The runner serves on loopback, with no network, GitHub's
  `/repos/squrell-inc/VAM/releases` (list, `latest`, `tags/<tag>`) and `/assets/<name>` for
  `vam-<tag without the v>-<host target>.tar.gz` (as `package.sh` names it) and `SHA256SUMS` (hashed with `sha256sum`, or `shasum -a 256`),
  and counts every request. `{{url:<alias>}}` in a `cli` step is its base URL; the built `vam`
  reaches it only through the `VAM_UPGRADE_API_URL` test seam (a loopback URL, `vam-cli` feature
  `upgrade-seam`).
- A `fields` path segment `key=value` picks the array element whose `key` is that string
  (`status.base.runtimes.name=python.version`).
- `publish-skill`'s `contains` takes one string or a list (all must be in the refusal).

## Node, plain-HTTP and VMM expectations

- `expect: { node: { fields: { status.guestMode: vm } } }` reads `GET /v1/node` and matches
  `fields` as dotted camelCase paths from the response body (exact value, a bool, or
  `{ contains: text }`). A mismatch is `product`.
- `expect: { plain-http: refused }` sends a request to vamd's address over plain `http://` with
  no key. It passes on a refused or dropped connection, or a non-2xx answer with no API body;
  a 2xx or an API body is `product`.
- `expect: { vmm: jailed }` (or `{ jailed: true, under: /srv/jailer }`) reads the host's
  `/proc` for the `firecracker` process: its root is under the jail directory (the jailer pivots
  into a new mount namespace, so `readlink /proc/<pid>/root` reads `/`; the directory the process
  opened is compared with the jail directories instead), its uid is not 0,
  and its PID and mount namespaces differ from the runner's. No such process is `product`
  after the step budget; an unreadable `/proc` entry is `env`.
- `expect: { vmm: { jailed: true, seccomp: filter } }` also requires `Seccomp: 2` (filter mode) in
  the Firecracker process's `/proc/<pid>/status`. Without `seccomp` the filter is not read, so
  other uses keep their meaning. A failure lists the value of each thread.
- A scenario may carry a `description`. A `needs: process` scenario needs a `mock:` block only
  when a step sends a model message (`chat`, `start-playbook`).

## Skill packages and held images (run-level fixtures)

- `e2e/world/fixtures/package-mirror/` is a `file://` mirror every node gets as `VAMD_PACKAGE_MIRRORS`
  (`node_env` in `crates/vam-e2e/src/run_cmd.rs`): a PEP 691 JSON index under `pypi/simple/<project>/` with a
  tiny pure-Python wheel (`vamfixture-hello`) and an sdist-only project (`vamfixture-sdist-only`), and an npm
  tarball at `npm/vamfixture-hello/-/vamfixture-hello-1.0.0.tgz`. The wheel and tarball are small committed
  binaries; the lockfiles below carry their sha256 and sha512 integrity. A node that does not read the variable
  ignores it.
- `e2e/world/fixtures/images/` holds manifests for `vam/python:1` and `vam/node:1` (no Java in any). A process
  node gets the directory as `VAMD_IMAGES_DIR`, as it gets `VAM_BASE_MANIFEST`; the microVM lane puts its own
  built images there and the runner sets nothing.
- Lockfile fixtures: `lockfile-python/` (`requirements.txt`, every line hashed), `lockfile-js/` (`package.json`
  and a version 3 `package-lock.json`), `lockfile-sdist/` (names the sdist-only project). Skill pieces
  `skill-with-python-lockfile`, `skill-with-the-same-python-lockfile` (the same bytes, a second skill),
  `skill-with-js-lockfile` (a Bun tool) and `skill-with-sdist-lockfile` (`deferred`); agent pieces
  `agent-with-python-lockfile-skill`, `agent-with-the-same-python-lockfile-skill` and
  `agent-with-js-lockfile-skill`. Each tool prints a marker the package computes, so no script text carries it.
- `expect: { node: { fields } }` reads a held image as `status.images.name=<image>.<field>` (the same
  `key=value` array pick as `status.base.runtimes.name=python.version`).

## Secrets, host-tool skills, floods and paging

- World kind `secret` (`api-token`): an org secret with a random value the runner makes and keeps
  in memory. The value is never printed, logged or put in a brief; it carries `/ + = & "` so
  percent and JSON encodings differ from the raw text. `{{name:<piece>}}` in a later piece is the
  secret's binding name.
- World kind `skill` (`skill-host-fixtures`): `body.spec` is the skill manifest. The runner packs it
  with a `SKILLS.md`, publishes it as a skill package (`POST /v1/skills/packages`), releases it as
  1.0.0, and an agent piece names it with `{{urn:<piece>}}` in `skillRefs` (and `{{name:<piece>}}`
  in a permission target). `PUT /v1/skills` alone does not reach a session. Tools reach the model
  only after `load_skill`, so a skill's name has no run tag (`<piece>-<scenario id>`): the mock
  script spells it out in a `load_skill` call. Host-tool manifests use the snake_case keys
  `host_exec`, `adapter_id`, `required_secrets` (the host reads those).
- A `secret` piece with an `egress:` block (`egress-token`) is an egress secret instead: it takes
  `bindingId` (fixed, not run-unique, because the guest's placeholder is `vamsec_` plus the id
  with `/` and `-` as `_` and a mock script must write it) and `allowedDestinations`.
- A `secret` piece may carry `auth` (`{ type: bearer }`, `{ type: header, headerName, prefix }` or
  `{ type: basic, username }`), its key type; the pieces `typed-key-*` do. For `basic`, `secret-absent` also looks for the
  base64 text of `username:value`. With `deferred: true` the piece only makes a value, and an `identity-request`
  body writes it as `{{value:<alias>}}` (another save of the same secret).
- `mock-provider` with `provider: key-service` (`mock-key-service`) stands in for `api.keybank.example`: it takes a key
  in any header, logs only the header and the form it saw (`authorization=bearer:<alias>`), never a value, and
  repeats the request's headers in its answer, compressed for `Accept-Encoding: deflate` and in part for
  `Range: bytes=a-b`. The tool `keybank_call` unpacks an answer, and joins the parts with `parts: 8`.
- `mock-provider` with `provider: aws-service` (`mock-aws-service`) stands in for AWS at `shelf.objects.example`: it works
  each signature out again with its own code (`src/aws_service.rs`), logs `signed-by=<alias>` or `signed-by=nobody`, and
  answers a wrong one with a 403 that repeats it. `secret-absent` with the piece's name looks for every signature it got.
- `mock-provider` with `provider: token-service` (`mock-token-service`) stands in for three token addresses:
  `login.keybank.example`, `oauth2.googleapis.com` and `tokens.elsewhere.example` (the `token_uri` of a key file, which
  VAM must not use). It checks the client secret, or the signature and claims, with its own code (`src/token_service.rs`),
  logs at `/<host>/token` how VAM signed in and with which piece, never a value, and gives a new token that
  `mock-key-service` logs as `token-1`, `token-2` and so on. `hold` holds its answers. A `secret` piece with
  `auth: { type: google_service_account }` (`google-key-file`) gets a key file with a new RSA key at each run.
- The fake origin `oversize.e2e.test` and the `egress_probe` adapter exist only in a `process-guest`
  `vamd` started with `VAMD_E2E_MOCK_SCRIPTS`: a default `vamd` does not compile them in
  (`scripts/e2e/check-vamd-build.sh` checks for `oversize.e2e.test`). The origin echoes the
  `Authorization` value it is sent, or the last one, repeated to `?size=N` bytes, over TLS signed
  by a CA made at start. The proxy uses a 64 KiB scrub buffer against it so a scenario stays small.
  Tool processes cannot open the proxy's port-55 socket in process mode, so the `egress_probe`
  host tool opens it and reports a verdict (`small-ok`, `oversize-refused`, `later-refused`,
  `leak-none`); the host redacts tool output, so the adapter checks the raw bytes itself.
- `requires: [piece]` makes a piece available to the `{{urn:..}}` and `{{name:..}}` placeholders.
- The fixture adapters `secret_echo`, `secret_forms` and `bulk_output` exist only on a node started with
  `VAMD_E2E_MOCK_SCRIPTS` (the runner always sets it). An ordinary node has neither.
- `expect: { secret-absent: { secret: api-token } }` searches the latest run's thread messages (all
  views), run events, receipt with its model appendix, and workspace files for the secret in every
  form (raw, base64 and base64url padded or not at three alignments, hex, percent-encoded,
  JSON-escaped) and for any run of 12 or more of its bytes. A hit is `product` and names the form
  and the place only, never the bytes.
  With no run in the scenario it searches the node's connector, MCP connection and secret listings instead
  (`/v1/connectors`, `/v1/mcp/connections`, `/v1/secrets`); it fails as `scenario` when none of them answers.
- `expect: { thread: { role, contains, maxBytes } }`: the matched message's text is also at most
  `maxBytes` bytes. The observation lists the sizes seen.
- `flood: { as: <org alias>, path: /v1/node, count: 300 }` sends `count` GETs with that identity's
  key, in parallel on keep-alive connections, and records the answers by status.
  `expect: { flood: { rateLimited: { atLeast: N }, retryAfter: present, recovers: true } }` judges
  them: at least N answered 429, every 429 carries `Retry-After` in seconds, and after sleeping that
  long one request with the same key is answered 2xx. A failure lists the counts by status. Use a
  second identity so no other scenario's key is throttled.
  `flood` also takes `method` (`post`, `put`, `delete`, `patch`; `get` by default) and `body`
  (a YAML mapping sent as JSON; strings take the usual placeholders, and `path` takes `{{remembered}}`
  words). A write goes out with a fresh `Idempotency-Key` per request, so the requests never replay
  one another. `expect: { flood: { answers: [{ status: 200, count: 5 }, { status: 429, errorCode: app_busy, count: 1 }] } }`
  checks exact counts of answers by status and, when given, the body's `errorCode` (else `code`).
- `together: { as: <org alias>, requests: [{ method, path, body, status, fields }], oneOf }` sends
  2 to 8 different requests at the same moment and judges each answer: `status` is exact and
  `fields` are matched as in `identity-request`. `method` is `post` unless given, a POST without
  `body` sends `{}`, and each write goes out with a fresh `Idempotency-Key`. Each waits up to 90 s.
  `oneOf` names fields that exactly one of the answers has, so either order of the two passes.
- `sleep: { secs: 12 }` waits 1 to 60 seconds, for a timer on the node such as an idle sweep.
- `GET /v1/approvals` is read page by page (`pagination.nextPageToken` as `pageToken`) when a
  node pages it.

## Triggers, Space and thread ids (`crates/vam-e2e/src/triggers.rs`)

World pieces:
- Kind `broker` (`trigger-test-broker`): starts `$VAM_E2E_TEST_BROKER` (`scripts/e2e/run.sh` copies
  the `hsp-echo-broker` binary to `e2e-bin` and exports the variable) on a short socket path
  (`/tmp/vtb-<pid>-<n>/b.sock`; a Unix path is limited to 108 bytes) and registers it with
  `PUT /v1/hosted/brokers`. `body` is the request; `{{socket}}` is the path. The broker id is
  fixed: a second broker exporting the same tool would collide in the node's tool catalog. The
  process is stopped, and its directory removed, when the scenario ends.
- Kind `workspace-seed` (no piece uses it since ids became the identity; the kind stays for a
  recorded fixture): copies a recorded Drive9 fixture
  (`e2e/world/fixtures/<fixture>/{workspaces,chunks}`) into the node's `drive9` store at arrange
  time (a chunk already present is kept). `workspaceId` and `thread` are the names the recording
  node gave. An agent or playbook piece may use a fixed urn when no other piece shares it.

Steps and expects:
- `fire-trigger: { key, times, kind: scheduled|run-now, label }` runs
  `$VAM_E2E_TEST_BROKER fire --state-dir <dir> --key <k> --times <n> --kind <kind>` and reads one
  JSON object per fire (`outcome`, `runId`, `denyReason`, `busyReason`). An `ACCEPTED` or `QUEUED`
  fire becomes the latest run, so `expect: { run }`, `{ file }`, `{ receipt }` and `{ thread }`
  follow it. `label` is the `e2e-step` label of the message the grant carries.
- `expect: { fire: { outcomes: [..], reason, sameRun } }` judges the latest `fire-trigger`.
- `expect: { grant: { tool, fields, count, absent } }` reads `GET /v1/keys?holder=broker` (rows
  whose `holder` starts `broker:`) and waits up to the settle time. `count` counts live grants
  (a revoked row, `revokedAt` set, stays listed but is not counted); the other keys see every row.
- `revoke-grant: { via: api }` is `DELETE /v1/keys/{id}` for the latest grant.
- `bearer-request: { method, path, token: grant|grant-secret, status }` sends one request with the
  grant read from `<broker dir>/grant-token` (never printed) as the bearer; the body is a real run
  start whose prompt carries the `bearer` label. Pair it with `expect: { runs: { count } }`.
- `expect: { runs: { count, latest: { fields } } }`: runs listed for the latest run's agent, and
  fields of the latest run's status. When no run started in the scenario (every start was refused),
  `count` alone counts the runs the scenario's members list (a deactivated member's revoked key is
  skipped).
- `chat: { thread: { id: latest } }` names the latest run's thread by the `th_...` id the thread
  list reports. `chat: { thread: { id: "{{var}}", space: "{{var}}" } }` writes into a thread the
  scenario remembered (one vamd opened, such as a request thread; remember the ids with
  `identity-request ... remember`). `expect: { spaces: { workspace, fields } }` and
  `expect: { threads: { workspace, count, fields, by: name|id, messages } }` read `GET /v1/spaces`
  and the workspace's thread list (`workspace` is a `workspace-seed` alias, else the latest run's).

Test broker contract: `hsp-echo-broker --triggers --socket <dir>/b.sock` serves the tool
`echo_arm_trigger {run, after_ms?, times?}` (optional `--state-dir`, `--gateway-socket` for an armed
`after_ms` firing); on an Invoke that carries a grant it writes the whole token to
`<dir>/grant-token` (mode 0600) and answers with labels only. `fire --state-dir <dir>
--gateway-socket <p> --key K ...` requires the gateway socket: the runner reads it from
`gatewaySocket` of `GET /v1/hosted/brokers/trigger-test-broker` and the step fails with a clear
message while vamd reports it empty (until the gateway exists). Until vamd issues grants, the first
`expect: { grant }` of each trigger scenario is red.


## Schedules (`crates/vam-e2e/src/schedule.rs`)

The schedule broker (`vam-schedule-broker`) runs as a real process beside the process-mode node.
The model is the mock. Times are seconds ahead through a relative `once` (`when: {once: {in:
PT10S}}`), never cron, so no clock seam is needed; cron, DST and catch-up arithmetic are unit tests.

- Piece fields for kind `broker`: `bin` (the env var that names the binary; default
  `VAM_E2E_TEST_BROKER`; `schedule-broker` uses `VAM_E2E_SCHEDULE_BROKER`, which
  `scripts/e2e/run.sh` exports), `args` (the process arguments with `{{socket}}` and `{{dir}}`;
  default `--triggers --socket {{socket}}`) and `restartWithGateway: true` (vamd opens the broker's
  gateway only after the registration, so the runner reads `gatewaySocket` and starts the process
  again with `--gateway-socket <path>`). Cleanup removes the registration
  (`DELETE /v1/hosted/brokers/{id}`) of every broker piece, then stops the process.
- `wait-scheduled-run: { within, label }` waits (default 30s) for a run of the scenario's agent
  with `source.kind: trigger` and `source.brokerId: vam.schedule` that the scenario has not seen.
  It becomes the latest run, so `expect: {run | file | thread | receipt | runs | spaces}` follow
  it. `label` is the `e2e-step` label of the schedule's message, for the mock rules. None in time
  is `product`.
- `expect: { scheduled-runs: { count, within } }` watches the whole window (default 5s) and passes
  only if exactly `count` such runs exist at its end and never more.
- `stop-broker: {}` / `start-broker: {}` stop (SIGTERM, SIGKILL after 5s) and start the schedule
  broker again with the same dir, socket and gateway socket; no new registration.
- `{{schedule-id}}` in a `chat` text is the newest `sch_...` word in a tool result of the latest
  run's thread.
- Mock placeholder `{{last:<prefix>}}` in a reply's `toolCall.args` string values
  (`vam-inference/src/mock_script.rs`): the newest word that starts with `<prefix>` in the
  request's user and tool messages. Mock only.

### Delegation (`crates/vam-e2e/src/delegation.rs`)

For work vamd starts on its own after a person's run (a child that `delegate_run` started, and the
report run that brings its result back).

- `wait-run: { agent, within, label, as }` waits (default 30s) for a run of the agent piece `agent`
  that the scenario has not seen, listed as the identity of the run before it, or as the `org` piece
  `as` when given (a report run on the asker's thread after the colleague's run; `check` refuses an
  alias that is not an org piece). It becomes the latest
  run. `label` is the `e2e-step` label of the child's message (a report run has none: its mock rule
  matches `contains: "<vam:report"`). None in time is `product`.
- `of: <index>` on an `expect` reads the run at that index (from 0, in the order the scenario saw its
  runs) instead of the latest: `run`, `event`, `approval`, `thread`, `thread-records`, `thread-info`,
  `receipt`, `runs`. `stop: { of: <index> }` stops that run.
- `{{run:<index>}}` in an expected value (`fields`) is the run id at that index;
  `{{urn:<piece>}}` and `{{name:<piece>}}` also expand in expected values and in `contains`.
- A `chat` text expands `{{urn:<piece>}}` and `{{name:<piece>}}` as `cli` does, so the model can be
  told a target by name; a mock tool call reads it back as `urn:vam:agent:local.vam.dev/e2e/{{last:<alias>-}}`
  (give each target its own alias, none a prefix of another).
- `thread-records` takes `contains: <text>`: only message records whose text holds it are selected,
  so a field can be said of one message (the report) among the thread's others.
- At the end of a scenario, runs of its agent pieces that it never followed (a child no `wait-run`
  read) are cancelled and their sessions ended with the scenario's own runs.

Results the scenarios read (the contract the tools must meet; a change is a spec change):

- `schedule_create` answers with `scheduleId` (`sch_...`), so a tool message contains `sch_`.
- `schedule_list` answers `{"schedules":[...]}`; for a caller with none, exactly
  `"schedules":[]` appears in the result text.
- `schedule_get` of a schedule that is not the caller's answers the typed error `NOT_FOUND`; of
  the caller's own it answers the schedule with a `fires` list whose entries carry `outcome`, and a
  fire skipped because the workspace was busy has `"outcome":"skipped_busy"`.
- `schedule_delete` revokes the grant: the grant row in `GET /v1/keys?holder=broker` has
  `revokedAt` set.

Until the tools exist the stub answers every call with `UNIMPLEMENTED`, so each schedule scenario
is red at the first check of a result (`class product`).

## Effects the world counts (`crates/vam-e2e/src/effects.rs`)

The `effects-test-broker` piece is the `hsp-echo-broker` binary started with `--effects`
(`crates/vam-orchestrator/src/hsp_echo_effects.rs`). Tools: `echo_create_ticket {title, holdMs?}` and
`echo_create_note {title, holdMs?}` (mutating) and `echo_find_ticket {title}` (read). Every call
appends a line to `<dir>/ledger.jsonl` and syncs it BEFORE the call holds for `holdMs` and answers,
so a kill during the hold leaves an effect that happened with no answer. The broker is its own
process: the ledger survives a guest kill and a vamd restart, and its registration survives a vamd
restart. `hsp-echo-broker ledger --state-dir <dir>` prints one JSON line per tool and title with its
count. Duplicates are counted here, never by the journal under test.

- `kill-guest: {}` sends SIGKILL to the latest run's process guest (found through the pid files
  under `/tmp/vam-process-guest` and the node's state dir) and waits until it is gone. A crash, never
  a stop. Needs process mode; no live guest is `env`.
- `remove-snapshot: {}` removes the folders under the node's drive9 `suspend/` (`<state>/drive9/suspend`,
  one folder per suspended run; a node parks one run at a time in a scenario), while the run is
  parked, so its next decision finds the snapshot gone. No folder is `product` (the run was not
  suspended); a node without a state folder of its own is `env`.
- `damage-app-data: {}` flips the first 4 KiB of the newest history file under the node's
  `<state>/drive9/data-sets`, the data of the app pressed last, as a failing disk would. No file is
  `product` (the app's data was never saved there).
- `clean-up-after: { days: N }` stops vamd, adds N days to the time it counted (table
  `cleanup_clock`), starts it and waits (up to 90s) until the clean-up of old app data has finished
  a pass. No finished pass is `product`.
- `node-files-lack: { text }` fails as `product` if VAM's database or any file below the node's
  drive9 and snapshot folders holds the text. Records of runs (`<state>/spool`) don't count. With
  `present: true` one file must hold it: use that before a delete, to show that the search works.
- `broker-files-lack: { broker, text, present, within }` does the same for a service's state folder
  (`{{dir}}/state` of its piece), whatever its files are called, also while the service is stopped.
  `within: 120s` waits for it; without it the files are read once.
- `mock-object-storage` (kind `mock-provider`, `provider: object-storage`) is a pretend S3 storage at
  `https://storage.example`, empty at the start of each scenario. It checks signatures and conditions.
  Set `nodeEnv: { VAMD_PROCESS_COPIES_EVERY_SECS: "1" }` so that a round starts every second.
- `copies-key: { as }` makes a recovery key, stores its check code and remembers the public key as
  `{{<as>}}`. The key itself stays in the runner.
- `copies-settings: { key, off, startOver, storage, status, fields }` is a `PUT /v1/node/copies` as the
  operator, based on the settings of now. The first one stores the storage's password as
  `copies/storage-password` (alias `copies-password` for `secret-absent`). `storage` replaces single
  fields. Default status 200, and copies on unless `off: true`.
- `copies-storage:` takes one of `answers: well|nothing|access-denied|no-safe-replace|no-note`
  (`no-note` stores no take-over note, so the old machine of a restore goes on),
  `damage: <page id>` (cuts the newest piece of that app's data in half),
  `another-machine: <page id>` (replaces that app's list as a second machine with the same key would),
  `another-machines-people: true` (does so with the newest set's list of people and apps) and
  `taken-over: true` (writes the signed note that a restore elsewhere leaves).
- `expect: { copies: { key, sets, app, absent, has, owner, lacks, another-machines-list-stays, node } }`
  opens the storage with the remembered key alone, and `node` compares fields of
  `GET /v1/node/copies`. It is read again for up to 60s, until everything holds.
- `empty-machine: { admin }` prepares a second machine beside the node: the same environment, an empty data
  folder, not started. With `admin: true` vamd was started there once to make its first admin, `setup`.
  The end of the scenario stops and removes it.
- `restore: { key, on, stopped, check, answers, exit, contains, absent }` runs `vamd --restore` in a terminal and
  types the storage's password, the remembered key and `answers` (default: `yes` to each question). `on` is
  `empty` (default) or `first`, the node itself; `stopped` stops its vamd meanwhile. It is `product` when
  the exit code differs (default 0), when a secret is shown, or when a rehearsal or a restore on the node changes a
  file there or on the storage (only below `drive9` while vamd runs, and never SQLite's `-shm`).
- `use-machine: { which: empty|first }` sends the later steps to that machine, and starts it if needed.
- `expect: { same-data: [<page id>] }`: both machines have the same versions of those apps' data, with the same
  numbers, checksums and files.
- `space-of-app: { space, app, ref }` stops vamd, makes the personal Space the shared App's Space of
  that ref, and starts vamd. A shared App's own runs can't publish a page, but Spaces from before
  App switches existed hold published apps; this makes one. A Space that isn't there is `env`.
- `place-of-app: { page, as }` reads from the node's database the `spaceId` of the app's own place
  (the Space whose `app_place_of` is the page), which no answer shows, and keeps it as `{{<as>}}`.
  A database without the column, or an app with no place, is `product`.
- `wait-suspended: {}` waits (up to 90s: the keep-warm sweep runs once a minute) until a folder
  under the node's drive9 `suspend/` is sealed (its three `.enc` files there, no plaintext file
  left), so the parked run was suspended. None is `product`.
- `wait-pool: {}` waits (up to 90s: the pool fills at vamd start and on the minute tick) until the
  node's `<state>/drive9/warm-pool.json` names a pooled VM, so a run started next can take it
  (`VAMD_WARM_POOL` in `nodeEnv`). A pool that never fills is `product`; a node without a state
  folder of its own is `env`.
- `suspend-dir-empty: {}` waits (up to 20s) until the node's drive9 `suspend/` holds no folder; a
  folder left is `product`.
- These three suspend steps look only at folders made since the scenario started: the node's state
  folder outlives a scenario, and an earlier run may have left a between-runs snapshot there.
- `expect: { ledger: { piece, tool, title?, count } }` waits (up to 20s) until the named broker piece's
  ledger holds exactly `count` lines for the tool (and title); a different count is `product`.
- Event names with no emitter yet: `effect.recorded`, `effect.replayed`, `effect.reconciled`,
  `run.resumed`, `model.fallback`.

## Outcomes per agent version (`crates/vam-e2e/src/outcomes.rs`)

What receipts add up to per agent version, and the steps that move an agent between versions.
`piece` is the alias of an agent piece in `given`. Every `fields` takes the matchers above; numbers
compare by value (`1` matches `1.0`), in every `fields` family.

- `expect: { agent-stats: { piece, version?, k?, fields } }` reads
  `GET /v1/agents/{urn}/outcomes[?version=&k=]` (`version`: `X.Y.Z` or `draft`; omitted lists the
  versions that have runs) and matches `fields` as dotted camelCase paths into the answer
  (`passK.value`, `effects.duplicates`, `costMissing.0`). A non-2xx answer is `product`.
- `expect: { release-diff: { piece, version, k?, fields } }` reads
  `GET /v1/agents/{urn}/outcomes/diff?version=` (`base.*`, `candidate.*`, `changes.*`). `product`
  on a non-2xx.
- `edit-agent-draft: { piece, set: { <dotted spec path>: value } }` reads the piece's draft
  (`GET /v1/agents/{urn}`), sets the paths inside its `spec` and puts it back (`PUT /v1/agents`).
  A non-2xx is `harness`; a path through a scalar is `scenario`. The edit changes the draft's
  digest, so later `chat { draft: true }` runs form a new draft group.
- `release-agent: { piece, version, refused? }` posts the release (`version` like `1.1.0`).
  `refused: true` passes only on a 4xx; a refused plain release is `harness`.
- `verify-receipt: { file, trustedKeys?, tamper? }` verifies a receipt file saved earlier (a path
  from the repo root) with the built `vam receipt verify`, pinned with `--trusted-keys` when given.
  `tamper` changes one byte in a copy and wants a failure naming the signature.

Fixtures under `e2e/world/fixtures/receipts/`: `receipt-effects-not-journaled.json` is a receipt a
node issued while receipts said "effects not journaled on this version" (a real run of the
`agent-with-builtins` write scenario on the base before effects were listed), and `node-keys.json`
is that node's public key in the `vam node keys` shape (`signingKeys[]`, no secret). Never
regenerate them: an old receipt that stops verifying is the failure they exist to catch.

## Notifications (`crates/vam-e2e/src/notifications.rs`)

The user's notification list, read through the API as one identity. A route that answers 4xx fails the step at once
(`product`); a row that is not there yet is waited for until `within` (the step budget when omitted).

- `expect: { notifications: { kind, count, run, unread, state, fields, absent, as, within, approval, digest } }`
  reads `GET /v1/notifications?state=` (all pages) as `as` (the bootstrap identity when omitted). `kind` and
  `run: latest` and `unread` pick the matching rows; `count` is exact (at least one when omitted); `absent: true` needs
  none (it fails as soon as one is there, so wait for the thing that would write it first). `fields` are dotted
  camelCase paths over the first matching row, with the same matchers as `receipt` fields. `state` is `open`
  (unresolved) or `all` (default). `approval: latest` needs the row's `approvalId` to be the request id of the latest
  run's pending approval; `digest: receipt` needs its `receiptDigest` to equal the latest run's
  `signature.receiptDigest`.
- `expect: { notification-summary: { action, warn, unread, as, within } }` reads `GET /v1/notifications/summary`.
- `notification-mark: { action: read|acted|get, kind, as, of, status, refused, contains }` takes the first record (of
  `kind`) in the list of `of` (the bootstrap identity when omitted) and calls `/read`, `/acted` or, for `get`, `GET`
  on its id as `as`. It passes on a 2xx answer, on exactly `status` when given, or on any 4xx with `refused: true`;
  `contains` looks in the answer body.
- `via: cli|app` on `approve`, `deny` and `decide-gate`: `cli` runs the built `vam approve decide` (`VAM_E2E_CLI`,
  with `--host`, `--token` and `VAM_CA_FILE`; the CLI sends `X-Vam-Surface: cli`), `app` sends `X-Vam-Surface: app`.
  Without `via` the runner sends no surface header, so the surface stays `api`.
- Tag `notifications`.

**Benchmark probes** (mock only, written to `summary.json` under `bench.notify`; never fail a scenario). After every
`expect: { approval: pending }` or `{ gate: pending }` the runner reads the run's pending approvals and gates and the
open list, and after those and every decision it reads the whole list.
- `pendingListed {listed, pending}`: pending approvals and gates that an unresolved record's `approvalId` names, over
  all pending ones seen in the run (the P2 line; must reach 100%).
- `shownWithin60s {within, total}`: action records with `firstShownAt - createdAt <= 60`. The runner looks at the
  summary once after parking and lists when `action` is above zero, as the app does when its badge rises; it does not
  wait 15 seconds between polls (the P7 line, host side only).
- `medianToActSecs`: median of `actedAt - createdAt`; the scenario script's own pace, so recorded and never scored.
- Both of the last two read `"unmeasured"` while no action record has been seen (the routes answer 404).

### Fix cards (`crates/vam-e2e/src/fixes.rs`)

- `fix: { from: latest-denial, as, tool, decision, status, contains, fields, ref, remember, sameMessageAs }`
  presses a button on a denial's fix card: `POST /v1/change-requests/{decisionRef}/decide` with
  `{ "decision": "approve" | "refuse" }` (`approve`, Fix it or Ask for it, when omitted; `refuse` is Dismiss) as
  `as` (the bootstrap key when omitted). The reference is the `decisionRef` of the newest `policy.decided` or
  `egress.decided` event of the latest run that carries a `denial` (at `denial` or `data.denial`) with one; the step
  waits for it up to the step budget, and a run with none fails as `product`. `tool` only takes an event naming that
  tool. `ref: <text>` sends that literal reference instead (one no denial has). `status` is one number or a list of
  allowed ones; `contains` and `fields` judge the answer body. `remember: <name>` keeps the answer's `message`;
  `sameMessageAs: <name>` needs the answer's `message` to equal the one kept (a member answering another member's
  reference gets the missing-reference text).
- `expect: { notifications: { kind: change.requested } }` is a known kind. As for every kind, rows are matched
  only when their `runId` is one of the scenario's runs (or with `run: latest`); `notification-summary` has no such
  filter.

## Channels (`crates/vam-e2e/src/channels.rs`)

Slack through the fake transport of `vam-notify-broker` (the `notify-broker` piece; `scripts/e2e/run.sh` builds the
fake-transport binary and exports `VAM_E2E_NOTIFY_BROKER`). No Slack call leaves the process: each Web API call the
broker would make is one line `{"method","body"}` in `<broker dir>/state/sent.jsonl`, the token removed. A message
has `body.channel` (the Slack user id), `body.blocks` (Block Kit) and `body.metadata.event_type` (`vam.<kind>`).
List `trigger-test-broker` before `notify-broker` in `given` when both are used (`fire-trigger` reads the first
broker started). Tag `notifications`; a scenario that waits for the wall clock also carries `slow` and is left out of
`--smoke`.

- `node-notify: { slack: { botToken, appToken }, appUrl }`: `PUT /v1/node/notify` with
  `{ slack: { enabled: true, botTokenRef, appTokenRef }, appUrl }`; the refs are the vault names of the two `secret`
  pieces.
- `link-contact: { channel, account, as, verify }`: `POST /v1/me/contacts` `{ channel, address }` as `as`; with
  `verify` (the default) the runner takes the code from the response (ten Crockford base32 symbols, `XXXXX-XXXXX`;
  shown once, design 3.6: the code goes user to bot) and writes it as the account with `vam-notify-broker fake dm`. `verify: false` leaves the contact unconfirmed.
- `unlink-contact: { channel, as }`: `GET /v1/me/contacts`, then `POST /v1/me/contacts/{id}/unlink`.
- `notify-prefs: { quietHours, always, as }`: `PUT /v1/me/notification-prefs` with `{ quietHours: { start, end, tz },
  always: [kinds] }`. Quiet hours are `HH:MM` in an IANA zone, so there is no seconds value. `quietHours: now` is
  runner shorthand for the next whole UTC minute (start = the current minute, end = one minute later; near the end
  of a minute the runner waits for the next one first). A scenario that uses it waits for the window with
  `within: 150s`.
- `channel-click: { account, message, action, handle, via-socket, status }`: a Slack user presses a button. The runner
  runs `vam-notify-broker fake click --state-dir <state> --account <A> --message <kind|latest> --action <a>
  [--handle forged|replay|from:<account>] [--gateway-socket <path>]`, which talks to the running broker over
  `<state>/fake.sock` and prints one JSON object `{"status":"OK|INVALID|NOT_LINKED|NOT_PERMITTED|ALREADY_RESOLVED",
  "detail":""}`. Exit 0 whenever the click reached `ActOnNotification`. `--message` picks the latest message of that
  kind sent to the account that the broker holds a handle for. `--handle` omitted uses that message's own handle;
  `forged` is a handle vamd never issued; `replay` is the handle of the last click again; `from:<account>` is the
  handle of the latest message of that kind sent to that other account. `via-socket: <broker id>` sends the same
  call through that broker's gateway socket (`gatewaySocket` of `GET /v1/hosted/brokers/{id}`) instead of the
  notification broker's own. `status` is the answer wanted (`OK` when omitted). `fake dm --state-dir <state>
  --account <A> --text <t>` is a user writing to the app.
  `--action` is the id of a button (`approve`, `deny`, `opt_0`) or, for convenience, the label of a gate option
  (`go`), mapped to the button's id. The broker tells vamd the gate option id as rendered in `RenderedAction.option`, never the label. `--message` falls back to the latest message of that kind to anyone when none went to `--account` (a click
  from an unlinked account). A click on an action the message never offered answers `INVALID` without calling
  `vamd`. `fake dm` exits 0 for a code that linked (`LINKED`) and for a DM that holds no code (`IGNORED`), 1 for any
  other link outcome. `fake handles --state-dir <state>` prints a JSON list of `{delivery_id, kind, account, actions,
  handle_held}` (never a handle value). `fake act-raw --state-dir <state> --account <A> --handle <h> --decision <d>
  [--gateway-socket <path>]` calls `ActOnNotification` with that handle and decision, no message needed.
  `node-notify` first unlinks the owner's Slack contacts left by an earlier scenario of the same run (one vamd, one
  bootstrap owner).
- `expect: { channel-messages: { to, kind, count, buttons, openInVam, inputs, updated, mentions, absent, within } }`
  reads `sent.jsonl`. `to` is the account (`T1/U1`) or its user id; `kind` the message kind; `count` the number of
  `chat.postMessage` calls; `buttons`, `inputs`, `openInVam` look at the last message (the last `chat.update` when
  `updated: true`); `inputs` counts input elements; `openInVam` looks for the text `Open in VAM`; `mentions` is a word
  the last update's text must hold (the surface that decided); `absent: true` needs no message. A mismatch is waited
  for until `within` (the step budget when omitted), then fails as `product`.
- `expect: { broker-state: { piece, lacks } }`: no file in the broker's state directory holds the value of a secret
  piece named in `lacks`, or a literal text (`vam_na_`). It fails when the directory is empty, so a broker that wrote
  nothing cannot pass.

**Benchmark probes** (mock only, written to `summary.json` under `bench.notify`, never fail a scenario):
`channelShownWithin60s {within, total}` and `channelMedianSecs` (record `createdAt` to `firstShownAt` for the kinds a
`channel-messages` expect saw; a delivery held by quiet hours is not counted) and `triggeredDecidedFromChannel
{completed, total}` (a trigger-started run decided by a good `channel-click` that then succeeds). All read
`"unmeasured"` until a message was seen.

## Connectors (`crates/vam-e2e/src/connectors.rs`)

Connector scenarios use runner-hosted loopback listeners (Microsoft login, Microsoft Graph, Linear, the
filebox service and one per company of the ticketdesk service; std-only HTTP, started once per run when a scenario `given`s a `mock-provider` piece). Tag `connectors`. Token values are made by the runner, kept in memory,
added to the scrub list and never printed or logged; a listing that holds one fails the `connectors` expect.

- World piece `kind: mock-provider`, `provider: microsoft-login | microsoft-graph | linear-server | filebox | ticketdesk | declared`. `microsoft-login` serves
  `POST /{tenant}/oauth2/v2.0/token` for `refresh_token` grants it was told about, logs form field **names** (and the
  values of `client_id`, `grant_type`, `scope` only), and answers `invalid_grant` once revoked. `linear-server` is a
  streamable-HTTP MCP server at `/mcp` (`list_issues`, `get_issue`, `save_issue`, `save_comment` and the unvetted
  `export_workspace`) that needs the runner-made bearer. A piece resets its provider at the start of each scenario.
- World piece `org-administrator` (`kind: org`, `role: OrgAdmin`): a second identity with `users:admin` and not the
  operator key. It is not `org-admin`, which is the bootstrap key (role Owner).
- `connector-node: { id, enabled, consent: { tenant }, as, refused }`: `PUT /v1/connectors/{id}/node` with
  `{ enabled, consent: { tenantId } }`. `as` is an `org` alias (the bootstrap key when omitted).
- `connector-connect: { id, url, piece, tenant, upn, as, refused }`: connects as the app would. `microsoft-365` uses
  `PUT /v1/connectors/microsoft-365/connection` with `{ accessToken, refreshToken, idToken }`; the id token is
  unsigned and carries `tid` (`tenant`), `preferred_username` (`upn`) and `iss`. Any other id uses the MCP routes
  (`PUT /v1/mcp/connections`, then `…/oauth/tokens`) with the id, the `url` (or the provider's address with `piece`)
  and, for the Linear mock, its bearer. Rows made (MCP rows, and the `microsoft-365` connection by `DELETE …/connection`) are removed at cleanup as the same identity.
- `connector-check: { id, as }`: `POST /v1/connectors/{id}/connection/check`; must answer 2xx.
- `mock-provider: { piece, revoke }`: with `revoke: true` the provider refuses everything from then on. A filebox
  piece also takes `expire: true`, `holdToken: true | false` and `rotateSecret: true` (see "Admin-supplied clients").
- `expect: { connectors: { id, as, fields, absent } }`: the entry of `GET /v1/connectors` for the caller; `fields`
  are dotted paths with exact values, `absent` are paths that must not exist. A 404 or a missing entry is `product`.
- `expect: { mock-requests: { piece, path, has, lacks, count } }`: what the provider saw at `path`. `has`/`lacks`
  name fields: a form field (`resource`, `client_secret`), `name=value` for the logged non-secret ones, or for Linear
  `authorization`, `authorization-wrong`, `method=<rpc>`, `tool=<name>`.
- `refused: true` on these steps means the answer is 400, 403 or 409. A 404 or 405 is a missing route and fails
  the step as `product`; other answers fail it too.
- The runner gives `vamd` `VAMD_CONNECTOR_MICROSOFT_365_CLIENT_ID` and `VAMD_PROCESS_CONNECTOR_ENDPOINTS` whenever the
  mocks run (`PASS_CONNECTOR_ENDPOINTS` is on). The second is a JSON map `{"microsoft-login": <base url>,
  "linear-server": <mcp url>}` of plain-http loopback URLs. It exists only in a `process-guest` build, needs
  `VAMD_PROCESS_GUEST_BIN`, and a default `vamd` refuses it like every `VAMD_PROCESS_*` variable
  (`scripts/e2e/check-vamd-build.sh` proves the marker is absent). It maps Linear's own MCP URL and the Entra
  authority host (`login.microsoftonline.com`) to the mocks, for the MCP client and the token refresh; every other URL
  keeps the SSRF rules.

### Admin-supplied clients (filebox, `mock-filebox-server`)

For connectors whose OAuth client the org's admin registered with the provider (`client: org`, `clientSecret:
org_vault`). `mock-provider` with `provider: filebox` is a fictional Box-like service on one loopback listener, for
three hosts: the MCP server `https://mcp.filebox.example/mcp` (`search_files`, `get_file_content`; bearer required), RFC 9728
metadata (`/.well-known/oauth-protected-resource[/mcp]`, naming `https://auth.filebox.example`) and RFC 8414 metadata
(`/.well-known/oauth-authorization-server`: authorize, token, revocation, S256, `client_secret_post`, **no**
registration endpoint). `GET /authorize` mints a code for a client id starting `e2e-filebox-client`, the redirect URI
and the S256 challenge and answers a 302 (the runner plays the browser). `POST /token` is a confidential client: it
needs the current client secret (else 401 `invalid_client`), single-use codes checked with verifier and redirect URI,
and **single-use rotating refresh tokens** (a spent one answers `invalid_grant`). `POST /revoke` answers 200.

- It logs form field names, the values of `client_id`, `grant_type`, `redirect_uri` and `resource`,
  `client-secret=current|old|wrong|none`, `refresh=fresh|reused|unknown`, and for the MCP server `authorization`,
  `authorization-expired`, `authorization-wrong`, `method=<rpc>`, `tool=<name>` and `tool-ok=<name>` (a call the
  provider answered). Never a secret value.
- `mock-provider: { piece, expire: true }`: the current access token is refused from now on (until a refresh).
  `holdToken: true` makes the token endpoint log a refresh request and then wait (at most 30 s); `false` releases it.
  While held, an MCP call with an expired token is logged on arrival and answered 401 only on release: the node makes a
  caller that starts during a refresh wait for it, so this is what keeps two tasks in flight on the same expired token.
  Runs of one agent and member share a workspace and queue behind each other, so two overlapping tasks use two agents.
  `rotateSecret: true`: the provider's client secret changes and the old one is refused (`client-secret=old`).
- The client secret, a value the provider never held, the rotated secret and every token it issued are in the scrub
  list; `expect: { secret-absent: { secret: <piece alias> } }` judges all of them.
- Seam: `mcp:https://mcp.filebox.example/mcp` is mapped to the mock with the other `mcp:` keys. The key
  `oauth:https://auth.filebox.example` (discovery, exchange and refresh at the pinned endpoints; every URL on that
  origin keeps its path) is on (`PASS_OAUTH_SEAM`, `connectors.rs`). The `/.well-known/` metadata of an `mcp:` server
  is answered by the same mock, so Enable's discovery runs the real code against it.
- `connector-node` takes `client: { clientId, clientSecret: { piece, which: current | rotated | wrong } }`, sent as
  `client: { clientId, clientSecret }` in the body (the secret value comes from the mock, never printed; leave
  `clientSecret` out to send none), and `contains` (the refusal's body holds the text). A node with a client is sent
  `client: null` at cleanup so the org secret does not outlive the scenario.
- `connector-connect` with a filebox `piece` plays the app (D29): it reads `node.client.clientId`,
  `node.client.authorizeEndpoint`, `node.client.tokenEndpoint` and `mcp.url` from the caller's `GET /v1/connectors`
  entry (a missing field is `product`), makes a PKCE pair, asks the mock's authorize endpoint (the pinned endpoint's
  path) for a code and posts `{ code, codeVerifier, redirectUri }` to `POST /v1/connectors/{id}/connection/oauth/code`.
  `redirectUri` (default `squrell://oauth`) overrides the redirect URI. `via: tokens` plays an app that holds the
  tokens itself: `PUT /v1/mcp/connections` (`tokenEndpoint` and `clientId` override the node's values) and then
  `PUT …/oauth/tokens`; with `refused: true` either step may refuse, and `contains` must be in that body.
- `api-call: { method, path, as, refused, contains, absent }`: one `GET` (default) or `DELETE` as an identity. Without
  `refused` the answer is 2xx; with it 400, 403 or 409 (a 404 or 405 is a missing route) and the body holds `contains`.
  `absent: <filebox piece alias>`: no form of that piece's secrets is in the answer body.
- `expect: { connectors }` fields also take `{ present: true }` and `{ contains: text }`.
- Fixture `marketplace-community-connectors` also lists `filebox-connector` (connector `filebox`: `discover`, `client:
  org`, `clientSecret: org_vault`, `search_files` and `read_file`, MCP `https://mcp.filebox.example/mcp`) and
  `org-secret-without-org-client` (`org_vault` without `client: org`, refused).

### Company address (ticketdesk, `mock-ticketdesk-server`)

For a connector the admin points at the company's own instance of a service (`profile: oauth`, fixed `endpoints`, one
`tenant` parameter `{subdomain}` entered at Enable, `client: org`, `clientSecret: none`, REST bindings). `mock-provider`
with `provider: ticketdesk` is a fictional Zendesk-like service at `https://<company>.ticketdesk.example` (the scenarios use
`acme` and `globex`). Each company has its own loopback listener and all share one provider state: an `oauth:` or `rest:`
seam key maps one https origin to one `http://127.0.0.1:<port>` with no path, and the request reaches the mock with a
loopback `Host`, so the listener is what names the company (`host=<company>` in the log).

- OAuth endpoints are fixed, there is no metadata. `GET /oauth/authorizations/new` mints a code for a client id starting
  `e2e-ticketdesk-client`, the redirect URI and the S256 challenge (302; the runner plays the browser); a code belongs to
  the company that minted it. `POST /oauth/tokens` is a public client: a request with a `client_secret` is refused
  (401 `invalid_client`), codes are single-use and checked with verifier and redirect URI, refresh tokens are single-use
  and rotate (a spent one answers `invalid_grant`).
- The REST API (`GET /api/v2/search.json`, `GET /api/v2/tickets/{id}.json`, `POST /api/v2/tickets.json`) answers 401 unless
  the bearer is the current access token **of that company**.
- It logs field names, the values of `client_id`, `grant_type` and `redirect_uri`, `host=<company>`,
  `client-secret=none|present`, `resource=none|present`, `refresh=fresh|reused|unknown`, `method=<verb>` and
  `bearer=current|stale|placeholder|unknown|none`; never a value. `mock-requests` judges the union of fields over the
  requests it keeps, so assert one company with `with: "host=acme"` and `count`.
- `mock-provider: { piece, shortTokens: true }`: access tokens issued from now on live 60 s (`expires_in: 60`), inside the
  node's 120 s swap window, so every call refreshes first. Only the ticketdesk piece takes it.
- The client secret a test sends (`clientSecret: { piece: mock-ticketdesk-server }`, any `which`), and every token the
  provider issues, are in the scrub list under the piece's alias; `expect: { secret-absent: { secret: <alias> } }` judges
  them all. One ticketdesk piece per scenario.
- Seam: `oauth:https://acme.ticketdesk.example` and `…globex…` are on (`PASS_OAUTH_SEAM`; the node already accepts any
  https origin). `rest:https://<company>.ticketdesk.example` (the egress gate answers the company's host from the same
  listener) is on (`PASS_REST_SEAM`, `connectors.rs`, since CN-6.4): vamd accepts the key and the gate dials the listener for that host.
- `connector-node` takes `tenant: { subdomain }`, sent as written in `PUT /v1/connectors/{id}/node` (so the scenario tests
  what the node refuses). A node that accepted a `tenant` is sent `tenant: null` at cleanup with the client.
- `connector-connect` with a ticketdesk `piece` plays the app for a `client: org` connector with no secret: it reads
  `node.client.clientId` and `node.client.authorizeEndpoint` from the caller's `GET /v1/connectors` entry, makes a PKCE
  pair, asks the company's listener (named by the authorize host) for a code and posts `{ code, codeVerifier,
  redirectUri }` to `POST /v1/connectors/{id}/connection/oauth/code`. `via: tokens` plays an app that holds the tokens:
  `PUT /v1/connectors/{id}/connection` with `{ accessToken, refreshToken }` (the node must refuse it and name the
  exchange). The connection is removed at cleanup with `DELETE /v1/connectors/{id}/connection`.
- Fixture `marketplace-community-connectors` also lists `ticketdesk-connector` (connector `ticketdesk`: `profile: oauth`,
  `endpoints` on `https://{subdomain}.ticketdesk.example`, `tenant { subdomain, ticketdesk.example, "Ticketdesk address" }`,
  binding `api` / `vamsec_ticketdesk_api`; skill `ticketdesk-tickets` in python3 with `ticket_search` (GET, prefixes
  `/api/v2/search.json` and `/api/v2/tickets/`) and `ticket_create` (POST, exact `/api/v2/tickets.json`, asks first),
  both on `{subdomain}.ticketdesk.example`, which reads its host from `.vam/connector.json` next to its manifest; the
  assistant `ticketdesk-assistant`), and two listings that are refused: `company-address-outside-its-suffix` (a binding on
  `{subdomain}.elsewhere.example`) and `rest-connector-with-a-foreign-placeholder` (placeholder `vamsec_m365_graph`).

### API keys and the connector kit (`mock-notesdesk-server`, `provider: declared`)

For a connector whose sign-in is an API key the member types (`provider.kind: api_key`, one field, `inject: bearer`),
and for the developer kit (`vam connector init`, `validate`, `test`) that builds one from nothing.

**`provider: declared`.** `mock-provider` with `provider: declared` is a mock built from a publisher's test file: the
piece's `fixture` is a listing directory and the mock serves its `tests/connector-test.json` (`vam_spec::connector_kit`:
`hosts`, `routes [{ method, path | prefix, status, body }]`, `cases [{ tool, input, expect: ok | refused, contains }]`;
types, checks and the route matcher only, no I/O). `vam connector test` reads the same file, so a publisher's CI and VAM's
own scenarios judge one mock. The runner binds one loopback listener per host the test files of the run name before
`vamd` starts and maps each as `rest:https://<host>` (`PASS_REST_SEAM`), so the egress gate dials the listener for that
host; the listener names the host in the log. One declared piece per scenario.

- Every route needs `Authorization: Bearer <key>` with the one key the runner made for the scenario (else 401); a request
  no route matches is 404 (behind the key). It logs `host=<first DNS label>` (`api`, `eu`), `method=<verb>`,
  `path=<path>`, `bearer=current|stale|placeholder|unknown|none` (a real token without the `Bearer` scheme is `unknown`;
  a `vamsec_` value, with or without it, is `placeholder`) and `query-key=present|none` (the key, an old key, a
  placeholder or a parameter named like a key in the query string), never a value. `mock-requests` judges them as for the
  other providers (`with: "host=eu"`, `has`, `lacks`, `count`).
- The key is in the scrub list under the piece's alias; every key that replaced it is `<alias>#key-<n>`.
  `expect: { secret-absent: { secret: <alias> } }` and `api-call.absent: <alias>` judge them all.
- `connector-connect: { id, apiKey: { piece, which }, as, refused, contains }`: the member types a key,
  `PUT /v1/connectors/{id}/connection` with `{ apiKey }`, for a REST and an MCP connector alike (no `piece`, `url`, `via`,
  `tenant`, `upn` or `expiresIn` next to it). `piece` is a declared piece or `mock-linear-server` (its bearer is the key of an MCP
  connector; `which: current` only). `which: current` types the key the provider accepts now; `which: other` first makes
  the provider replace its key (the old one is `bearer=stale` from then on) and types the new one. The connection is removed
  at cleanup with `DELETE /v1/connectors/{id}/connection`. A key is entered by the member only; no scenario types one as an admin.
- `api-call.absent` takes the alias of any piece that holds a secret under its alias (filebox, ticketdesk, declared,
  linear-server, and `secret` pieces): no form of it is in the answer body. Not for a Google key file, whose `type` is also
  a word of the listings: check `lacks: PRIVATE KEY` with an `identity-request`.
- The other key types of connectors: `ledger-connector` (`basic`), `bank-connector` (`client_credentials`, token address
  `login.keybank.example`), `cloudstore-connector` (`google_service_account`) and `shelf-connector` (`aws`), each with a skill
  of one reading tool that takes a `path`, and an assistant. The first three reach `mock-key-service`, the last
  `mock-aws-service`; both repeat what they got. `headed-bugwatch-connector` and `paired-bugwatch-connector` reach
  `mock-linear-server` with the key in `X-Api-Key` and as a password (`x-api-key`, `basic=<user name>` in its log). Six listings
  with one mistake each are refused. A scenario enters these keys with an `identity-request` and a deferred `secret` piece
  (`{{value:new-client-secret}}`, `{{value:company-google-key}}`). The marketplace cleanup removes them. Overlay
  `marketplace-community-connectors-bank-update/` is the tag `bank-connector-v1.1.0`: its token address moved.
- Fixture `marketplace-community-connectors` also lists `notesdesk-connector` (connector `notesdesk`: `provider: { kind:
  api_key, fields: [{ name: key, label: "Notesdesk API key" }] }`, binding `api` / `vamsec_notesdesk_api`, `value:
  api_key`, `inject: bearer`, host `api.notesdesk.example`; skill `notesdesk-notes` in python3 with `note_search` (GET, prefix
  `/v1/notes`) and `note_create` (POST, exact `/v1/notes`, asks first), which take `host` and `path` arguments so a test can aim
  them elsewhere; assistant `notesdesk-assistant`; `tests/connector-test.json` with the hosts `api.notesdesk.example` and
  `eu.api.notesdesk.example`), `keyed-bugwatch-connector` (connector `keyed-bugwatch`: `api_key`, MCP
  `https://mcp.bugwatch.example/mcp`, vetted `list_issues` and `get_issue`; served by `mock-linear-server`) and
  `api-key-with-two-fields` (two fields, refused). The overlay `marketplace-community-connectors-notesdesk-update/` is the tag
  `notesdesk-connector-v1.1.0`: the connector's binding and the skill's shapes also name `eu.api.notesdesk.example`. The node
  accepts the `api_key` kind: a listing's summary shows `provider: api_key` and the field's label (`fields: [{ label }]`); the
  key itself is entered through `PUT /v1/connectors/{id}/connection` (REST and MCP connectors; for an MCP connector the node writes the member's static MCP row, and the generic `PUT /v1/mcp/connections` refuses the id, naming the API key).
  A header-named key (`inject: header` with a `headerName`) is not exercised yet: no fixture uses it.

**The kit.** Scenarios that run the CLI use `cli` steps on a copy of a tree under `world/fixtures/connector-kit/`:
`empty` (one `.keep`; `vam connector init` treats a directory holding only `.keep` as empty and writes the kit into it),
`broken-file` (a marketplace root whose listing passes each file's checks and fails the listing's: two connectors whose
placeholders are the same string, and a skill whose egress names binding `files` and host `api.elsewhere.example`) and
`broken-tool` (a valid listing whose `note_leak` puts the placeholder in the query string and whose `note_wander` reads a
path outside its shape). The world pieces `marketplace-connector-kit` (fixture `empty`, no tags; the scenario tags the tree
`init` wrote with `git-tag: { root: { same: true } }`) and `marketplace-kit-broken` (fixture `broken-file`, tag
`kit-broken-v1.0.0`) put a tree on a node's side, so the offline report and the install can be compared.

- `vam connector test` prints `pass <tool>` or `fail <tool>: <the gate's words>` per case and, when at least one case ran
  and none failed, `the key never reached a tool`. When no case ran it says `no case ran` and exits 6, unless the only
  listings were remote MCP connectors (checked: nothing runs for them). It makes its own key as `vamkey_` plus 32 hex digits, so a scenario checks
  `absent: ["vamkey_"]` (the output and every file in the tree). It reaches nothing off the machine.
- The words the scenarios hold the CLI and the node to: `cannot tell apart` (placeholders), ``binding `files` `` and the host
  (a skill's egress its connector does not declare), `only valid as the Authorization value` (a placeholder in the
  query string), `declared shape` (a path or host outside a tool's shape), `one field` (an API-key sign-in with several
  values), `API key` (a client sent to an API-key connector; a generic MCP connect for an API-key connector id), `ask your admin`
  (a key entered before the connector is enabled).

### Skills that call Microsoft Graph as the member

- `mock-provider` with `provider: microsoft-graph` serves `GET /v1.0/me/messages` (two fixed messages, with senders) and
  `POST /v1.0/me/sendMail` (202), the Teams addresses (`GET /v1.0/chats`, `GET` and `POST`
  `/v1.0/chats/{id}/messages` and `…/members`, `POST /v1.0/teams/{id}/channels/{id}/messages` and
  `…/messages/{id}/replies`), and 404 for the rest. It answers 401 unless the bearer is the login mock's current
  access token. It logs `method=<verb>` and `bearer=current|stale|placeholder|unknown|none` per request, never a value.
  The login mock tracks the token a connect or a refresh made current; a token handed over with `expiresIn: 0` is
  stale from the start.
- `mock-provider: { piece, mailbox: N }` (Graph only): from then on the mailbox list (`GET /v1.0/me/messages` without
  `$search`) answers N messages of a real mailbox's size, at most `$top` (default 10): 152-character ids, sender
  `Sender <i> <sender<i>@e2e.example>`, subject `Mailbox message <i>`, a 255-character preview, newest first. Use it
  where the size of a result matters (a card that must be trimmed to fit).
- `mock-provider: { piece, refuseTeams: true }` (Graph only, alone in its step): from then on the Teams addresses
  (`/v1.0/chats…`, `/v1.0/teams/…`) answer 403 with Graph's "Missing scope permissions" body; mail answers as before.
- `connector-connect` takes `storedScopes: [..]` (`microsoft-365`, not with `refused`): after the node accepts the
  sign-in, the runner writes the list as that connection's `scopes_json` in the node's `vamd.db`, as a sign-in made
  under an older connector file has it. Exactly one row changes, else class `env`.
- `connector-connect` takes `expiresIn` (seconds, `microsoft-365`): sent as `expiresIn` in the connection body.
  `expect: { secret-absent: { secret: microsoft-365 } }` judges the connection's access and refresh tokens.
- `mock-requests` takes `method` and `path: "*"` (any path), and `count: 0` passes when nothing was seen. `with: <field>`
  keeps only the requests that carry that field before `count`, `atLeast`, `has` and `lacks` judge them
  (`with: grant_type=refresh_token, count: 1`).
- `skill` pieces take `files: { <path in the package>: <path under e2e/world/fixtures> }`, packed next to `SKILLS.md`
  and `manifest.json`. `skill-m365-probe` uses it for `probe.py` (python3 stdlib): it reads `{ method, path }` from
  stdin and calls Graph through the guest proxy with `X-Target-Url` and only the placeholder `vamsec_m365_graph`.
- Runner switches: `PASS_SKILL_CONNECTOR_FIELDS` (`forms.rs`: `requiresConnector` and per-tool `egress` in a
  published manifest) has been on since CN-2 W1, and `PASS_GRAPH_ENDPOINT` (`connectors.rs`: the `microsoft-graph`
  key of the seam, served by the egress gate for `graph.microsoft.com`) since CN-2 W2.
- A call that waits for the member to connect or reconnect is observed as `expect: { run: paused }` plus
  `expect: { approval: pending, tool: <tool> }`. A refusal by the egress envelope is observed as a tool message
  containing `declared shape`.

## Cards (skills that name a card)

Scenarios for a skill whose tools name a card (`ui.show` for a result, `ui.ask` for an approval).

- `skill` pieces take `deferred: true`: the runner works out the piece's name and URN at `given` time but does not
  publish it. A `publish-skill` step does, so a refusal at publish is a step result (class `product`), not a harness
  failure while the world is built. An agent piece that `requires` a deferred skill is also `deferred: true` (it is saved at `given` time
  and released by the `publish-skill` step that releases the skill, since vamd refuses to release an agent whose skill is
  not released).
- `publish-skill: { piece, refused, contains, as, release }` (`as` and `release: false`: see "Roles and drafts"): packs the deferred skill piece (its `files:` included, as for any
  skill piece), publishes it and, when accepted, releases it as 1.0.0. With `refused: true` the answer must be 4xx and
  its body must contain `contains` (a tool name, a card file path or a JSON pointer).
- `approve: { amend: { <field>: <value> }, refused, as, via }`: decides AMENDED with `amendedArgs`. With
  `refused: true` the answer must be 4xx and the approval must stay pending (an edit of a field the card does not
  offer). Without it the decision must be accepted and the run must leave PAUSED.
- Card files are fixtures under `e2e/world/fixtures/mail-calendar-cards/jigs/` and are packed to `jigs/<name>.json`
  in the package. Expectations read the card through events (`expect: { event: outbox.card | card.skipped, fields }`),
  the pending approval's claims (`expect: { approval: pending, tool, fields: { card.data.<path> } }`) and the receipt.

## Marketplace (`crates/vam-e2e/src/marketplace.rs`)

Scenarios for installing artifacts from a Git marketplace. Tags `connectors`, `members`. They run in process mode
with the mock model. The runner makes the repositories; vamd reaches them through a process-only seam, so the
default vamd still accepts only `https://`.

**World pieces.** `kind: git-marketplace`, with `fixture` (a directory under `e2e/world/fixtures`), `url` (the
https URL the node is told about), `tags` (lightweight tags on the first commit), `preconfigured: true` (the node
lists it from the start under the id `squrell`; nobody adds it) and `publisherDomain` (what the admin confirms
when adding it). The runner copies the fixture, makes a repository on `main`, commits and tags it, and clones it
bare to `<out>/marketplaces/<piece>/bare.git`. It is made again at the start of every scenario that gives the piece.
Commits are deterministic (fixed author, committer and dates, no host config, no hooks), so the same fixture has the
same commit SHAs in every scenario: a node that remembers a tag's commit must not see it move between scenarios.

- `marketplace-squrell`: id `squrell`, `https://github.com/squrell-inc/vam-marketplace`, tag `microsoft-365-v1.0.0`.
  Fixture `marketplace-squrell/` is a vendored copy of the public `squrell-inc/vam-marketplace` repository (the
  real `m365-mail` skill in Bun TypeScript, the Executive assistant, the Morning triage playbook, README, LICENSE,
  CI workflow and Bun tests). Never edit it by hand: change the marketplace, copy it here and update `SOURCE`
  (marketplace commit, tag and git tree hash); `scripts/marketplace/check-snapshot.sh` (in `local.sh --fast`)
  fails when the copy drifts from its stamp. Process-mode tools find the guest's egress proxy in
  `VAM_EGRESS_ENDPOINT` (bun gets no `HTTP_PROXY`).
  Overlays: `marketplace-squrell-update/` (the index names `microsoft-365-v1.1.0`, one playbook text changes),
  `marketplace-squrell-moved-tag/` (one file that changes, for a re-pointed tag).
- `marketplace-community`: added by an admin. Four listings: `helpful-notes` (good: a skill whose egress declares a
  `/` prefix on `notes.example.test`, a playbook, an agent, all under `market.community.example`),
  `with-a-connector`, `claims-the-squrell-name` (an artifact under `hub.squrell.cloud`) and `claims-the-org-name`
  (an artifact under `local.vam.dev`, the e2e registry domain). Overlay `marketplace-community-broken/` (an index
  that is not JSON).
- `marketplace-access`: added by an admin, domain `access.community.example`. Three listings of one agent each
  (`open-helper`, `quiet-helper`, `kept-helper`, URNs `urn:vam:agent:access.community.example/community/<name>`,
  shape copied from `helpful-notes`), each with an index `access.default`: `open-notes` `{org, open}`,
  `quiet-notes` `{restricted, approval}`, `kept-notes` `{org, open}`; tags `<id>-v1.0.0`. Overlay
  `marketplace-access-update/` is the tag `kept-notes-v1.1.0`: its index says `{org, everyone}` and the agent
  description changes. Used by the agent-access scenarios only; an index with `access` is refused by a build
  that does not know the field.
- `marketplace-private` and `marketplace-private-second`: private repos, `https://github.com/acme-example/…`, with the
  fixtures of `marketplace-access` and `marketplace-assistant` and `needsKey: true`. Such a piece asks for an access key,
  as a private repo on github.com does: the runner makes the key at `given` and serves the repo with Git's own
  `http-backend` on a loopback address (`crates/vam-e2e/src/git_server.rs`), which answers 401 without the key.
  The key is `{{access-key:<alias>}}` in a `cli` step's `env`.
- `marketplace-connector-kit` (domain `kit.community.example`, starts empty) and `marketplace-kit-broken` (domain
  `kitbroken.community.example`, one listing `kit-broken`): see "API keys and the connector kit".
- `marketplace-community-connectors`: added by an admin, domain `connectors.community.example`. Six listings that ship a
  connector file (`connector.json`, the `spec/connectors/*.json` format): `bugwatch-connector` (installs: remote MCP at
  `https://mcp.bugwatch.example/mcp` with discovery) and three that must be refused with a reason
  (`reserved-connector-id` takes the id `linear`, `unknown-profile-connector` names the profile `generic`,
  `connector-with-a-secret` asks for `squrell_relay`), and two for admin-supplied clients (`filebox-connector` installs,
  `org-secret-without-org-client` is refused; see "Admin-supplied clients"). Overlay `marketplace-community-connectors-update/` is the tag
  `bugwatch-connector-v1.1.0` whose connector asks for one more scope and one more tool. The runner maps the Bugwatch MCP
  URL to the `linear-server` mock through the `mcp:<https url>` key of the connector seam (`PASS_MCP_SERVER_SEAM`), so
  `connector-connect: { id: bugwatch, url: "https://mcp.bugwatch.example/mcp", piece: mock-linear-server }` connects the
  installed connector through the MCP routes. `expect: { connectors }` reads array indexes (`provider.scopes.2`).

**The seam (on since CN-4.4).** `PASS_MARKETPLACE_SEAM` (`connectors.rs`) is `true`: the runner gives vamd
`VAMD_PROCESS_MARKETPLACE_URLS`, a JSON map from each piece's `url` to its `file://…/bare.git` (`http://127.0.0.1:<port>/…` for a piece with `needsKey`). It exists only in a
process-guest build (a default vamd refuses it like every `VAMD_PROCESS_*` variable and has no `file://` transport; the
release gate checks both). A process-guest vamd does not read marketplaces on a timer: every read is a step.

**Steps.** `refused: true` means 400, 403 or 409 (a 404 or 405 is a missing route and fails as `product`);
`contains` is text the refusal's body must hold. `as` is an `org` alias (the bootstrap key when omitted).
`marketplace` is the alias of a `git-marketplace` piece in `given`.
`marketplace-add`, `-put`, `-refresh`, `-install` and `-update` also take `status`, the one status the refusal must have.

- `git-tag: { piece, tag, move, overlay, root }`: adds a tag. With `overlay` (a fixture directory) its files are copied
  over the work tree and committed on `main` first, so the tag names a new commit and the index at the branch head
  changes. `root: { same: true }` does the same with the tree the previous `cli` step left (a connector kit the CLI
  wrote is what gets tagged); it is one source, so not with `overlay`. `move: true` lets an existing tag move to the
  new commit (or to HEAD without an overlay).
- `git-key: { piece }`: the repo of a `needsKey` piece stops taking its key and takes a new one.
- `marketplace-add: { piece, key, url, as, refused, contains }`: `POST /v1/marketplaces` with `{ url, publisherDomain }`,
  and `accessKey` when `key` is given: `right` (the one the repo takes now), `wrong` (one it refuses), `classic` (GitHub's
  older kind) or `empty`. `url` sends another address than the piece's.
- `marketplace-put: { marketplace, key, enabled, as, refused, contains }`: `PUT /v1/marketplaces/{id}` with the fields given.
  Every answer to a marketplace step is searched for every key, and for the login header made from it.
- `marketplace-refresh: { marketplace, as, refused, contains }`: `POST /v1/marketplaces/{id}/refresh`.
- `marketplace-install: { marketplace, listing, as, refused, contains }`:
  `POST /v1/marketplaces/{id}/listings/{listing}/install`.
- `marketplace-update: { marketplace, listing, as, refused, contains }`:
  `POST /v1/marketplaces/{id}/listings/{listing}/update`.
- `catalog-write: { kind, urn, action, as, refused, contains }`: `kind` is `agent | playbook | skill`, `action` is
  `put` (agent, playbook: `PUT /v1/{agents|playbooks}` with a minimal body), `release`
  (`POST …/{urn}/release`; skills under `/v1/skills/packages/{urn}`) or `delete`. `refused` defaults to **true**:
  nobody may change an installed row.
- `chat.agent` also takes a literal `urn:vam:agent:…` (an agent a marketplace installed).
- Cleanup removes the marketplaces the steps added (`DELETE /v1/marketplaces/{id}` as the same identity).

**Expects.** Fields are dotted paths (numbers index arrays) with exact values, `{ present: true }` or
`{ contains: text }`; `absent` are paths that must not exist.

- `marketplaces: { marketplace, as, fields, absent, list, listed }`: the entry of `GET /v1/marketplaces`, found by the
  piece's `url` when no step has added it (a command has). `list` are fields beside the entries; `listed: false` means that
  there is no such entry. From here on `{{marketplace:<alias>}}` is its id.
- `listings: { marketplace, listing, as, fields, absent }`: the entry of `GET /v1/marketplaces/{id}/listings`.
- `catalog: { kind, urnPrefix, as, count, fields }`: the artifacts whose URN starts with `urnPrefix`, read from
  `GET /v1/agents` and `GET /v1/playbooks` (`records`) and `GET /v1/skills/packages` (`packages`). The lists hold every
  release of an artifact, so an artifact counts once, at its newest release (a draft is not counted); `fields` hold on
  each. Records carry `tier` (same value as `catalogTier`), `readOnly` and `origin` (see below).
- `mock-requests.path` also takes a leading or trailing `*` (`"*/send"`, `"/v1.0/me/messages/*"`); a request that has
  not arrived yet is waited for (8 s) unless `count: 0`.

**Routes the scenarios expect** (written here so the waves that build them agree; all `users:admin` only; shapes
follow `/v1/connectors`):

| Route | Answer |
|---|---|
| `GET /v1/marketplaces` | `{ marketplaces: [{ id, name, url, publisherDomain, trust: squrell \| unverified, preconfigured, enabled, lastCheckedAt, lastError, indexDigest, tagsSeen: [{ tag, commit }], private, accessKeyAddedAt }], gitAvailable, privateAllowed }`. `private` is true when a key is saved; `accessKeyAddedAt` is there only then. `lastCheckedAt`, `lastError` and `indexDigest` are absent until set. The Squrell entry (`id: squrell`) is there from boot. |
| `POST /v1/marketplaces` | `{ url, publisherDomain, accessKey? }`; 201 `{ marketplace }`. The URL is https only (no user info, port, query; public addresses only). The domain must equal the index's and must not be a domain the node reserves (Squrell's, the org's, `local.vam.dev`, `*.local`, another marketplace's) or one the catalog already publishes under; the first read must be clean or nothing is added. 400 refused, 409 duplicate or catalog clash. |
| `PUT /v1/marketplaces/{id}` | `{ enabled?, accessKey? }`, at least one. A key is tried before it is saved; an empty string removes it. |
| `DELETE /v1/marketplaces/{id}` | Added ones only. |
| `POST /v1/marketplaces/{id}/refresh` | Reads the index and the tags only (installs nothing). 200 `{ marketplace }`; a broken index answers 200 with `lastError` set on that marketplace only; a tag that now names another commit is refused (409, text says "moved"). |
| `GET /v1/marketplaces/{id}/listings` | `{ listings: [{ id, displayName, description, ref, commit, requiresNode, connector, artifacts: [{ kind, path, urn }], installed: null \| { ref, commit }, updateAvailable, summary, error }] }`. `summary` is `{ artifacts: [capability summary per artifact], tools: [{ skill, name, sideEffect, approvalRequired, showCard?, askCard? }], egress: [{ host, methods, paths: [{ path, exact, anyPath }], anyPath, canWrite, writesByPrefix, bindings, text }], connector, requiresConnector }`; `egress` has one entry per host and `anyPath` is true when a `/` prefix is declared. `error` (a missing or moved tag, a failing package, an artifact outside the publisher domain, a node too old) means the listing cannot be installed as it stands. A disabled marketplace lists none. |
| `POST …/listings/{listing}/install` | Installs the index's `ref` as the last refresh read it. Refused with a reason for a listing with a connector (non-Squrell), an artifact URN under a reserved domain, or a moved tag. A repeat at the same tag is a no-op. |
| `POST …/listings/{listing}/update` | The same at the new `ref`. |

Installed catalog rows carry `tier: marketplace`, `readOnly: true` and `origin: { marketplace, listing, ref, commit,
packageDigest }`.

**Order independence.** One vamd serves the whole run, so installs would outlive a scenario. Every marketplace
scenario gives the same result alone, in a batch and in any order, because the runner resets the node's marketplace
state through a process-only seam: `POST /v1/process/marketplace-reset` (bootstrap key; compiled only into a
`process-guest` vamd and answered only in process mode; the release gate proves the path is absent from a default vamd).
It deletes every catalog row of tier `marketplace` with its origin and install records, and clears the read state of
the preconfigured Squrell entry (re-enabled, unread). It runs when a scenario with a `git-marketplace` piece starts
and again at its cleanup, before the added marketplaces are deleted. Pins and the git cache are kept: the runner's
repositories are deterministic, so a tag has the same commit in every scenario. Nobody else can remove an install:
`DELETE /v1/marketplaces/{id}` is refused while one exists (409), and a catalog `DELETE` answers 409 for an installed
URN and 405 for any other (the catalog keeps every release).

**Installed rows.** `GET /v1/agents`, `/v1/playbooks` and `/v1/skills/packages` rows (and `GET /v1/agents/{urn}`)
carry `tier` (`user | platform | marketplace`, same as `catalogTier`), `readOnly` (true for `marketplace`) and, for
installed rows, `origin: { marketplace, listing, ref, commit, packageDigest }`. An agent or playbook that changes
between tags is a new release (next patch); the unchanged artifacts keep their release and their `origin` follows the
new tag.

**Test-only create tool.** `skill-m365-overreach` / `agent-with-m365-overreach` (deferred; published by a
`publish-skill` step) declare `POST` on exactly `/v1.0/me/messages` and then try `POST /v1.0/me/messages/<id>/send`.
The refusal ("declared shape", Graph saw no send) turns green with exact paths in the egress envelope.
The skill piece's field is `egress[].paths` (exact, proto `ToolEgress.paths = 5`); the refusal text names the declared
shape as `POST graph.microsoft.com exactly /v1.0/me/messages`. A write method declared with `pathPrefixes` still
publishes, with a warning, and the capability summary sets `writesByPrefix` on that egress entry.

**Graph mock** (`mock-microsoft-graph`): besides `GET /v1.0/me/messages` and `POST /v1.0/me/sendMail` it serves
`$search` on messages (logged as the field `search`), `GET /v1.0/me/messages/{id}`, `GET /v1.0/me/calendarView`,
`POST /v1.0/me/findMeetingTimes`, `POST /v1.0/me/messages` (a draft, id `d1`), `POST …/messages/{id}/send`,
`POST /v1.0/me/events` and `POST …/events/{id}/forward`, all logged with `method=` and `bearer=`. The send and forward routes
are accepted on purpose, so a refusal comes from the envelope and not from a missing route.
A message posted to a Teams chat or channel is logged with `text=<its words>` too.
`mock-provider: { piece, hold: true }` makes `sendMail` log the request and then wait; `hold: false` releases it.

### Streams

`stream-open: { name, as, lastEventId, after, status }` opens `GET /v1/stream` in the background (a `curl -N` child; the bearer goes to curl on stdin). On 200 it checks `text/event-stream` and `Cache-Control: no-cache`. `stream-expect: { name, event, fields, count, absent, within, remember }` waits for frames; `fields` are dotted paths over `{ id, event, data }` (`data.runId`, `data.payload.version`); `count` means exactly that many; `absent` means none within `within` (3 s default); `remember: { field, as }` keeps the first match's field (default `id`) as `{{as}}`, for `lastEventId`. `stream-close: { name }` drops the connection. Streams end with the scenario.

### Live speech

`voice-live: { as, credential, signIn, path, status, seconds, send, end, name, messages, code, lacks }` opens `GET /v1/voice/live` (a WebSocket), waits for `ready`, sends `seconds` of sound in pieces of a tenth, then `send` (`{ text }` or `{ bytes: n }`), and ends as `end` says: `stop` (default), `wait` (send nothing more, read to the end), `drop` (close once a `text` came) or `hold` (keep it as `name`). `signIn` is `header` (default), `protocol` (as a browser; the answer must name only `vam-voice.v1`) or `none`. The sign-in must be in no answer header and not in the server's log. `status` means a plain refusal before the connection. `messages` must arrive in that order, others between them allowed. `voice-live-end: { name, end, messages, code }` ends a held one.

`stream-text: { name, run, reply, equals | startsWith | absent, before, minPieces, spread, within }` checks the live answer text (`reply.delta` frames only). It joins pieces by run and reply number, and fails on a piece with an `id`, on an `at` that is not the UTF-16 length of that reply's text so far, and on a reply number lower than an earlier one of its run (a `stream.reset` starts the texts again). `run` (`{{run:0}}`) keeps one run's pieces. `reply` is a count from 0 in order of arrival, or `"{{var}}"` holding a reply number kept with `stream-expect ... remember: { field: data.payload.reply, as: var }`. Exactly one of `equals`, `startsWith` (both need `reply`) and `absent` (a list of texts no reply may contain; without `run`, no reply of any run; it also needs at least `minPieces` pieces, so a silent stream does not pass). `before: { event, fields }`: the reply's pieces all arrive before the first such frame (with `absent`, the event is only waited for). `minPieces` (default 1) and `spread` (the least time between the first and the last piece's arrival) show that the text came while it was written. `within` defaults to 30 s.

The mock reply key `pieces: [..]` streams exactly those deltas, in place of `text` (not with `text` or `fillerBytes`), pausing `delayMs` / number of pieces after each, the last included.
