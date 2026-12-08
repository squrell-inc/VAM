# Workstream: app-data (Pages lane)

Design: design/pages-app-data.md. Plan: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB

### Phase 5b — Data checkpoint spike

**Goal:** Find out, by killing VMs and timing reads, whether a frozen copy of one data folder can be
kept safely and quickly while the rest of the workspace rolls back. Output: a go or no-go for 5c.
**Depends on:** none (runs beside 5a and lane 1)
**Spec:** `spec/features/app-data/1-checkpoint-spike.md` (approved 2026-12-08), design §8 phase 5b
and the spike pass criteria
**Plan:** approved 2026-12-08 (coordinator, for Roshan)
**Status:** VERIFIED 2026-12-08. GO for 5c. Results in VAM PR 343 (stays open, never merges; 5c cherry-picks `checkpoint_data`, `compose_with_subtrees`, `head_data_dirs` and the `app_data` flag). Kills 400/400, timing release build 10 MB slowest 85 ms, 256 MiB slowest 550 ms, manifest edit and directory backend pass. 3 of 3 labelled runs used.
**Exit:** the spike PR body has pass or fail for each of the five design criteria (AD-R1 to AD-R8)
and a go or no-go for 5c with reasons (AD-R9). Nothing merges to `main`; by default nothing merges
to `feat/app-data` either (open question 1).

**Where it runs (checked on `feat/app-data`).** The `firecracker` job in `rust.yml` runs on a
GitHub-hosted `ubuntu-latest` runner. It opens `/dev/kvm` with a udev rule (the "KVM access"
step). It is not a self-hosted runner. It starts on full-tier runs when VM paths change, and on a PR
into `feat/*` only when the body says `CI: lane=yes`. That full lane takes about 60 min (assets, VM
tests, scenarios), so it is the wrong tool for 400 kills. A new workflow file cannot be started by
`workflow_dispatch` until it is on `main`, which is ruled out here. So the spike adds its own
**label-gated** workflow on the spike branch. The workflow comes from the PR head, so it never
reaches a base branch:

- `.github/workflows/spike-app-data.yml`: `on: pull_request: types: [labeled]`, job
  `if: github.event.label.name == 'run-ad-spike'`. It does not trigger on `synchronize`, so pushes
  and ordinary PR runs never start it. It runs on `ubuntu-latest` and copies the lane's KVM access
  step, the assets cache key and `scripts/e2e/firecracker-assets.sh` from `rust.yml` (lines
  335 to 430). `concurrency: spike-app-data`, no cancel. `timeout-minutes: 75`. It needs no secrets
  and no model.
- Kill count comes from a committed file `spike/app-data/run.env`: `KILLS=10` for the smoke run,
  then `KILLS=200`. The work is split as a matrix `mode × shard` (journal, wal; 2 shards of
  KILLS/2), so each job stays well under the timeout. A separate `timing` job runs AD-R3, AD-R4 and
  AD-R5, plus AD-R7 and AD-R8.
- To start a run: `gh pr edit <n> --add-label run-ad-spike`. To run again after a push, remove the
  label and add it back (`gh run rerun` would reuse the old SHA).
- The PR's normal `rust.yml` run stays on the fast tier with `CI: lane=no`, so the 60-min lane
  does not run on every push.
- **Run budget: at most 3 labelled runs.** That is 1 smoke run (KILLS=10), 1 full run (KILLS=200)
  and 1 spare. A third failure stops the wave (playbook §2). The full run is about 4 kill jobs of
  ~35 min plus a ~25 min timing job, about 3 runner-hours. Actions minutes are free because VAM is
  public.
- The directory (process) backend (AD-R8) needs no KVM. It also runs in the wave session and
  locally (`SIGKILL` of the process guest), so its code is checked before any labelled run.

**Scenario delta**

None. The spike ships no product surface, route or guest behaviour, so it adds, changes and retires
no `e2e/scenarios/`. 5c writes the scenarios (`app-data-survives-crash` and the rest) in its own
Wave 0. Test code compared with results:

| Piece | Kind | Committed on the spike branch? |
|---|---|---|
| `crates/vam-storage` unit tests for `compose_with_subtrees` (subtree swap, outside paths kept, unnamed folder rolled back) | test, runs in the fast tier | yes |
| `crates/vam-orchestrator/tests/data_checkpoint_spike.rs`, `#[ignore = "needs KVM: spike workflow"]`: kill harness (AD-R1, R2, R6, R7) and timing (AD-R3, R4, R5), env `KILLS MODE SHARD SEED BACKEND FALLBACK` | test harness, KVM only | yes |
| Same harness with `BACKEND=directory` (AD-R8) | test harness, no KVM | yes |
| `scripts/spike/ad-writer.py`: guest SQLite write loop, journal or WAL | harness input | yes |
| `ad-5b-kills.jsonl`, `ad-5b-timing.json`, per-mode summary | **results fixture**: uploaded Actions artifact (7 days) and pasted into the PR body as tables | no |

**Wave 0:** none, because there are no pending scenarios. The harness is the test, and the smoke
run (KILLS=10) proves it can fail for the right reason. It must show the live-image read (AD-R6)
failing at least once, or explain why it did not.

**Items**

- [x] `AD-5b.1` Storage prototype (AD-R1, AD-R7, AD-R8 basis). Add
  `WorkspaceManager::checkpoint_data(session, dirs) -> manifest hash` and
  `compose_with_subtrees(base, overlay, dirs)` beside `compose_with_host_dir`
  (`crates/vam-storage/src/manifest.rs:237`, `workspace.rs:949`, `compose_head` `workspace.rs:1504`).
  On ext4 it reads the subtrees from the **frozen** image (`image_read.rs`). On the directory backend
  it copies them from the session tree. Mark both `#[doc(hidden)]` and spike-only. Acceptance: unit
  tests above; `cargo test -p vam-storage`.
- [x] `AD-5b.2` Checkpoint trigger and writer (AD-R1, R2). Prototype `bool app_data = 5` on
  `CommitTurnRequest` (design §4.2) on the spike branch only. With it set, the host freezes through
  the existing guard (`crates/vam-runtime/src/freeze.rs`), runs `checkpoint_data`, answers the
  manifest hash and writes no turn commit row. Add `ad-writer.py`, which uses Python `sqlite3` on
  the standard base: insert row n, commit, request a checkpoint, repeat. The host side of the
  harness records the highest row id in each **acknowledged** checkpoint, so acks survive the kill.
  Acceptance: one VM run in the smoke job shows acks advancing.
- [x] `AD-5b.3` Kill harness (AD-R1, R2, R6, R7). Drive vamd as `e2e_tests.rs`
  `test_vamd_real_firecracker_e2e` does. Then `SIGKILL` the Firecracker process after a seeded
  uniform random delay (0.2 to 5 s into the loop). Compose HEAD as last turn commit plus the newest
  acked checkpoint. Check it with rusqlite (already in `Cargo.lock`): `PRAGMA integrity_check` =
  `ok` and every acked id present. Also read the **live** killed image and record failures and
  missing rows (AD-R6). AD-R7 case: the guest edits `apps/<name>/app.json` mid-session to name a
  second folder, then the VM is killed. Pass when only the folder read from HEAD at session start
  is kept and the second folder is rolled back. Each run writes one JSON line; the job writes a
  count table to `$GITHUB_STEP_SUMMARY`.
- [x] `AD-5b.4` Timing (AD-R3, R4, R5). Data folder of 10 MB and of 256 MiB (fill with one SQLite
  db plus files). At least 20 runs each, timed from checkpoint request to manifest hash
  (freeze + subtree read). Report the median and the slowest; pass is judged on the slowest. With
  `FALLBACK=1`, measure a reflink copy of the image per call, read at session end (reuse the turn
  commit snapshot path; `crates/vam-storage/tests/turn_commit_cost.rs` shows reflink against copy
  on this runner). The fallback runs only if AD-R3 or AD-R4 fails, with the same sizes and a
  KILLS=200 rerun of AD-5b.3 against it.
- [x] `AD-5b.5` Directory backend (AD-R8). Same harness with `BACKEND=directory`
  (`Drive9Backend::Directory`): `SIGKILL` the process guest, then check AD-R1, R2 and R7. It runs
  in the session and in the spike workflow's `timing` job.
- [x] `AD-5b.6` Spike workflow and run (all). `.github/workflows/spike-app-data.yml` as above, plus
  `spike/app-data/run.env`. Smoke run with KILLS=10, fix, then the full run with KILLS=200.
- [x] `AD-5b.7` Results and go/no-go (AD-R9). PR body: one table per criterion with counts and
  times, the run URL and the seed. Pass or fail for criteria 1 to 5, then go or no-go for 5c with
  the reason for any no-go. Update the spec's `Proves`/`Status` lines and the progress log.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 1 | AD-5b.1 to AD-5b.6 (smoke run only: KILLS=10, 1 labelled run, 1 spare) | harness runs end to end; AD-R8 locally | vam | Sonnet medium (it crosses vam-storage, proto, guest runtime, vamd and CI, and the plan cannot fix the harness details) | 180 min | — | `CI: lane=no` (fast tier) + label `run-ad-spike` once | [ ] | |
| 2 | AD-5b.6 full run (KILLS=200), AD-5b.4 fallback only if needed, AD-5b.7 | AD-R1 to AD-R9 measured | vam | Sonnet low (edits `run.env`, adds the label, reads artifacts, writes tables) | 60 min wall + run time | 1 | `CI: lane=no` + label `run-ad-spike` once | [ ] | |

Wave 2 works on the same branch and PR as Wave 1. PR title `AD-5b: data checkpoint spike`, body
"Do not merge".

**Open questions** (each with a default)

1. Does anything from the spike merge into `feat/app-data`? **Default: no.** The PR stays open
   until 5c starts, then closes. 5c cherry-picks `checkpoint_data` and `compose_with_subtrees` into
   its own waves with real tests. The label workflow and `app_data` prototype never reach a base
   branch.
2. Is there a dev KVM host? **Default: none. Only the hosted-runner job is used.** A host is used
   only if the owner names one.
3. The slowest timing run is over the limit but the median is under, which is likely on a noisy
   nested-virt runner. **Default:** rerun the timing job once in the same labelled run. If it is
   still over, mark AD-R3 or AD-R4 failed and measure the fallback (AD-R5). The go or no-go then
   rests on the fallback, not on the failure alone.
4. Prototype the `app_data` vsock flag, or have the host trigger the freeze? **Default: prototype
   the flag** (spec allows it). The timing then covers the real guest round trip that 5c ships.
5. Kill timing: kill only during writes, or at any moment? **Default:** uniform random over 0.2 to
   5 s after the loop starts, seeded, with the seed in the PR body. That covers mid-write, mid-commit
   and mid-checkpoint (frozen) kills. The harness logs which phase each kill hit.
6. Smoke run fails for an infrastructure reason (assets, KVM missing on the runner). **Default:**
   counts as one of the 3 runs; the wave reports instead of guessing past the budget.

**Phase close:** results in the PR body; the spec's requirement lines updated; go/no-go relayed to
the owner; no release (nothing ships). No team checklist: the spike has no user-facing step.
