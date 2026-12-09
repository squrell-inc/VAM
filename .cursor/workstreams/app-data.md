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

### Phase 5c — App data folder

**Goal:** An app's data folder survives a stop, a guest crash and a vamd restart. After each app
call the guest freezes and vamd keeps a frozen copy of only the data folder; on a stop or crash,
HEAD is the last turn commit with the data folder replaced by that copy. The call reply says
whether the data is durable.
**Depends on:** 5b (GO, 2026-12-08). Lane 4 (`feat/page-apps`: `page.json`, `RunAppHandler`, call
route, app sessions, template copy) and lane 2a (`feat/artifacts-dashboard`: `pages` table,
page-version GET) for waves 0b, 6 and 7 only. Both have approved specs and no code yet.
**Spec:** `spec/features/app-data/2-data-folder.md` (approved 2026-12-08, DF-R1 to DF-R31), design
sections 2 to 6, 8 phase 5c and 9.
**Plan:** approved 2026-12-08 10:41Z (coordinator, under Roshan's standing approval). Answers: Sonnet high for waves 1, 3, 4, 6 (Opus only after two stalls); main merges into feat/app-data need no owner word; open questions 3 to 5 as defaulted; class A flags accepted. DF-R15 change waits: settle with lane 4 at wave 4, then coordinator takes it to Roshan.
**Status:** VERIFIED 2026-12-09. All 31 requirements met (spec status verified). Waves: W0a PR 345, W1 347, W2 349, W3 350, W4 351, W5 352, lane 4 catch-up 371, W0b+W6 375 (with a directory-backend cache fix in vam-storage: sessions no longer hardlink cache files), W7 with main merged in (lanes 1-4 released). Eight app data process scenarios green; the microVM guest-crash scenario stays pending on the image-backend publish issue lane 4's firecracker scenarios share. Spec changes approved by Roshan 2026-12-09: DF-R15/R16 option B, DF-R12 event on the publishing run, DF-R1 link wording. Ready for /release.
**Follow-ups from reviews (minor, tracked):** (a) done in wave 4: `CallGuard` abandons an in-flight checkpoint read when the handler future is dropped, and `AppDataGate::seal` (called by `plan_end` for a `Stopped` end, before `app-data.json` is read) abandons a read in flight, waits for a pointer write that has begun and refuses later calls; (b) bound the guest's `guest_dial` while the frozen-section lock is held, so a hung dial can't block later sections; (c) early checkpoint failures (unreadable app-data.json, no thread scope, unavailable) write no `app_data_checkpoint_failed` event; (d) a fsync failure after the pointer rename reports ReadFailed though the pointer moved; (e) checkpoint lease bind needs a run, so app sessions without a run are refused (code 7) until wave 6. From the W4 review: (f) `app_data_kept` events fire in plan_end before the commit, so a failed commit can overstate them; (g) a corrupt app-data.json on the live dead-tree restart path commits with no event; (h) trailing-slash dir mismatch between data_kept and fell_back lists; (i) a gate entry made by seal() on a restart-path stop is never forgotten until vamd restarts. Item (a) done in W4.
**Exit:** all nine scenarios below `active` and green (the firecracker one in the lane); every
DF requirement `Proves` filled; docs note (DF-R27) merged.

Line numbers below are `feat/app-data` at `04f961e` (same as the spec's `193165b` for these
files). Spike code is on `origin/claude/ad-spike` (PR 343); each item says what it takes from it.
Nothing of the spike's workflow, `run.env`, `ad-writer.py`, `vam-runtime/src/ad_spike.rs` or the
kill harness `tests/data_checkpoint_spike.rs` is taken.

**Scenario delta**

All new. Nine, as the spec lists; the phase is at the top of the 3 to 8 range because the stop,
crash and restart paths each need their own.

| Scenario | Change | Layer | Given | DF ids | Active after | Why |
|---|---|---|---|---|---|---|
| `a-data-folder-outside-the-app-folder-is-not-kept` | new | process | `org-admin`, `agent-with-shell` | R4 (R3, R29) | wave 2 | a `page.json` in HEAD with `dataFolder: "../shared"` gives `workspace.app_data_dir_refused` at the next session start. Needs no lane 4 code: the run writes `page.json` itself |
| `an-app-call-reply-says-durable-after-the-checkpoint` | new | process | `org-admin`, lane 4's app piece | R7, R30, R8, R11, R13, R17 | wave 6 | the reply says `durable: true`; an idle end commits the live data |
| `a-data-folder-over-its-limit-is-not-durable` | new | process | as above, `nodeEnv: VAMD_APP_DATA_MAX_ENTRIES: "3"` | R12, R13 | wave 6 | handler writes 5 files: result returned, `durable: false`, `workspace.app_data_checkpoint_failed` |
| `app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back` | new | process | `org-admin`, `agent-with-shell`, lane 4's app piece | R3, R15, R18, R21, R31 | wave 6 | call joins a live run (AP-R24), handler writes `data/rows.txt` and `scratch.txt`, stop: row kept, `scratch.txt` and the run's `partial.txt` gone, `workspace.app_data_kept`, commit record lists the kept folder |
| `a-data-folder-named-mid-session-is-not-kept` | new | process | as above | R5 | wave 6 | the run edits `page.json` to name `store`, handler writes both folders, stop: `data/` kept, `store/` rolled back |
| `a-vamd-restart-keeps-app-data-from-its-last-checkpoint` | new | process | `org-admin`, lane 4's app piece | R16 | wave 6 | call 1 durable (row 1); call 2 over the entry limit (row 2, not durable); `restart-vamd`: HEAD's `data/` holds row 1 only. Before 5c the live commit holds row 2, so it is red at the right step |
| `app-data-survives-a-guest-crash-from-its-last-checkpoint` | new | **firecracker** | `org-admin`, `agent-with-shell`, lane 4's app piece | R7, R8 (frozen image), R15 | wave 6 | call in a live run, then `kill-guest`: HEAD has the row from the frozen copy |
| `a-bad-later-snapshot-keeps-the-last-good-one` | new | process | `org-admin`, lane 4's app piece | R22, R23, R24, R25 | wave 7 | good snapshot set at an end; a later run writes a non-JSON snapshot; page GET still renders the good one |
| `a-template-copy-starts-with-an-empty-data-folder` | new | process | `org-admin`, `org-member`, lane 4's app piece | R26 | wave 7 | member's copy has no file under the data folder and renders the empty state. See open question 7: likely passes once AP-R43 lands |

**Wave 0** (two parts, because eight of the nine need steps that only lane 4 brings)

- **0a, now.** Writes `a-data-folder-outside-the-app-folder-is-not-kept` as `pending`, red at the
  `expect: { event: workspace.app_data_dir_refused }` step, class `product`. Uses existing steps
  only (`chat`, `stop-session`, `expect: event | file`). `expectFail` names that step.
- **0b, after lanes 2a and 4 are on `feat/app-data`** (open question 1). Writes the other eight as
  `pending`, using lane 4's page-publish and page-call steps and its app world piece, never a step
  of our own that duplicates them (two lanes adding the same runner step in `crates/vam-e2e` would
  conflict). Each must fail at the step 5c adds (`durable` in the reply, a file after the stop,
  the `app_data_*` event, the page GET body), class `product`, not at a lane 4 step. Written
  before that, they would fail at the publish or call step, which is red for the wrong reason, so
  they are not written early. If one of them passes before the 5c code exists, it is wrong
  (`a-template-copy-…` is the likely case, open question 7).
- Scenario rules (design/scenarios.md §3, §8): behaviour names only, no phase or wave numbers in
  ids, pieces or mock labels; mock rules matched by step label; `guards` name
  `turn_commit.rs`, `session_end.rs`, `workspace.rs`, `manifest.rs`, the new `app_data.rs`, and
  for the crash scenario `image_read.rs` and `vam-runtime/src/freeze.rs`.

**Items**

Group A, buildable now (no lane 4 or 2a code):

- [x] `AD-5c.1` Storage: subtree read, limits, compose (DF-R20, DF-R11, DF-R12 read side, DF-R19
  storage side). Beside `compose_with_host_dir` (`crates/vam-storage/src/manifest.rs:237`). **From
  the spike:** cherry-pick `compose_with_subtrees`, `build_subtrees_from_image`,
  `build_subtrees_from_tree`, `checked_subtrees`, `under_any` and their four unit tests; rework
  `WorkspaceManager::checkpoint_data` (`workspace.rs`, near `materialize_host_dir` `:866`): no
  `ack_id`, no `data-checkpoint.log`, no fallback, not `#[doc(hidden)]`; takes `dirs` and limits
  (`max_bytes`, `max_entries`), stops reading as soon as a limit is passed and returns
  `{manifest_hash, bytes, entries}` or a typed `OverBytes | OverEntries | ReadFailed`. Image
  backend reads the frozen session image (`image_read.rs`); directory backend copies from
  `materialized/` (DF-R11). Compose returns which folders fell back to the base because their
  overlay subtree could not be read (DF-R19). Drop `read_live_data_dirs`, `spike_put_head_file`,
  `data_checkpoint_acks`, `newest_data_checkpoint`, `checkpoint_data_fallback`,
  `compose_with_data_checkpoint` (its job moves to AD-5c.7). Acceptance: `cargo test -p vam-storage
  --lib manifest::` and `--lib workspace::` targeted tests: subtree swap keeps outside paths and
  rolls back unnamed folders; checkpoint deletions drop base files; names are plain relative
  paths; over entries and over bytes refuse without reading the rest; both backends; unreadable
  overlay falls back.
- [x] `AD-5c.2` Proto flag (DF-R6). `bool app_data = 5;` on `CommitTurnRequest`
  (`proto/vam/v1/vsock_rpc.proto:317-322`) with a comment ("data checkpoint: host reads only the
  session's data folders, no turn row, `round` ignored"). **From the spike:** the proto line and
  the `app_data: false` constructor edits (`crates/vam-runtime/src/pep.rs:214`,
  `turn_commit/tests.rs` `request()`). Acceptance: `cargo test -p vam-spec`; unit test "commit
  turn app_data decode" in `vam-orchestrator --lib turn_commit::tests`. A `proto/` change runs the
  workspace tests in CI.
- [x] `AD-5c.3` `app-data.json` (DF-R29 shape, DF-R9 order). Small module in `vam-storage`
  (`app_data_state.rs`): `{dirs: [string], checkpoint: {manifest_hash, taken_at_ms} | null}` at
  `layout.session_dir(sid)/app-data.json` (`config.rs:74`), written by temp file, fsync, rename;
  read tolerates a missing file (no data folders) and ignores the temp file. The pointer is
  written only after `commit_manifest` has stored chunks and manifest. Ordering field: open
  question 4. Acceptance: `cargo test -p vam-storage --lib app_data_state::`: round trip; a
  crash before rename (temp left behind) reads the previous pointer.
- [x] `AD-5c.4` `dataFolder` rule and session-start read (DF-R1 rule, DF-R28, DF-R3, DF-R4,
  DF-R5, DF-R29 write). New `crates/vam-orchestrator/src/app_data.rs`:
  `validate_data_folder(value) -> Result<normalised, reason>` (1 to 4 valid workspace names, no
  `..`, no leading `/`, no `.vam`, trailing slash dropped). The same function is called by lane
  4's manifest check in AD-5c.10. Read HEAD's `page.json` files (open question 3), resolve
  `<app folder>/<value>` under `workspace/`, refuse a value that fails the rule or resolves outside
  the app folder or through a link in HEAD (mode `0o120000` on the folder or a parent), and emit
  `vam.v1.workspace.app_data_dir_refused {app, dataFolder, reason}` on the session's run (none for
  an app session). **From the spike:** `head_data_dirs` reworked (`apps/<n>/app.json` and
  `data.dir` become `page.json` and `dataFolder`; manifest paths start `workspace/`; reads capped as
  the spike did, 1 MiB per file). Call it after `materialize` in `manager.rs:1319`, under the
  workspace lock, and write `{dirs, checkpoint: null}` (AD-5c.3). The set is fixed for the
  session: later code reads `app-data.json`, never HEAD again (DF-R5). New event constants in
  `events.rs` (beside `:33`). Acceptance: `cargo test -p vam-orchestrator --lib app_data::`
  (rule, normalising, link, outside, `app-data.json` written at start); turns green
  `a-data-folder-outside-the-app-folder-is-not-kept`.
- [x] `AD-5c.5` Host checkpoint on `CommitTurn` with `app_data` (DF-R8, DF-R9, DF-R10, DF-R11,
  DF-R12, DF-R14 host side). `turn_commit.rs`: `TurnCommitter::checkpoint_data` (trait `:114`,
  `DirectoryTurnCommitter` `:168`, `ImageTurnCommitter` `:310`); in `handle_commit_turn` (`:890`)
  branch on `app_data` **before** the digest, round and recorder checks, so `round` is ignored and
  no `turn_commits` row is written. Gate in `app_data.rs`: a per-session "handler ran since the
  last checkpoint" mark (set by `mark_handler_ran`, which lane 4's call path calls in AD-5c.10);
  no mark: refuse code 9 `FailedPrecondition` (DF-R10). No data folders: no read, durable false
  recorded (DF-R14, open question 5). Limits from node settings `VAMD_APP_DATA_MAX_BYTES`
  (268435456) and `VAMD_APP_DATA_MAX_ENTRIES` (10000), read in `daemon.rs` like the other `VAMD_*`
  settings; the read runs on a blocking thread under a 5 s timeout. Over a limit, timeout or read
  error: answer at once (the guest thaws), keep the pointer, emit
  `vam.v1.workspace.app_data_checkpoint_failed {reason, dirs}`. A read abandoned at the timeout
  never writes the pointer (generation check). Success: pointer written, then the answer
  (`manifest_hash` = subtree manifest). The outcome per call is kept in `app_data.rs` for the
  reply's `durable`, from vamd's own record, never from what the guest says. **From the spike:**
  the trait method, both impls and `checkpoint_data_with` reworked (dirs from `app-data.json`, not
  HEAD; no `VAM_AD_SPIKE_FALLBACK`); the `handle_commit_turn` branch reworked; the test
  `an_app_data_request_checkpoints_and_writes_no_turn_commit` as a start. Acceptance:
  `cargo test -p vam-orchestrator --lib turn_commit::` and `--lib app_data::`: no mark refused;
  mark then commit answers the hash, no row, pointer moved; over entries leaves the pointer and
  emits the event; a slow committer (paused tokio time) answers within 5 s and its late result
  does not move the pointer; no dirs takes no checkpoint.
- [x] `AD-5c.6` Guest checkpoint call (DF-R7, DF-R30 library side). `vam-runtime`:
  `checkpoint_app_data(lease)` = `freeze::around_frozen` (`freeze.rs:128`) around a `CommitTurn`
  with `app_data: true`. **From the spike:** `pep.rs` `request_data_checkpoint`, reworked (no ack id
  in `round`). Add one guest-wide lock taken by every frozen section, the turn commit at
  `agent.rs:1588` included, so an app call in a live run never freezes during a turn commit
  (DF-R7). Freeze failure: no request, the call is not durable. Wiring into `RunAppHandler` is
  AD-5c.10. Acceptance: `cargo test -p vam-runtime --lib freeze::` and `--lib pep::` with the fake
  freezer: sync, freeze, request, thaw in order; freeze failure sends nothing; refusal still
  thaws; two frozen sections never overlap.
- [x] `AD-5c.7` Stopped end: compose, events, stop summary (DF-R15, DF-R18, DF-R19, DF-R21,
  DF-R31; DF-R17 regression). `session_end.rs` `plan_end` (`:642`): for `Disposition::Stopped`
  read `app-data.json`; per folder, keep the checkpoint when it is newer than the base turn commit
  (`resolve_stop_base` `turn_commit.rs:354`; ordering, open question 4), else the base's copy.
  `prepare_end` (`workspace.rs:1211`) takes the overlay so `PreparedEnd.base_manifest` and
  `files_hash` are the composed files, which the conversation's commit record must match;
  `rolled_back` and `dropped` leave the kept folders out. Events
  `vam.v1.workspace.app_data_kept {dir, checkpointAt}` per kept folder; an unreadable overlay uses
  the base and emits the DF-R19 event (open question 6), never blocking the end. Stop summary:
  `thread_recorder.rs:477` `set_end_commit` gains `kept_data: [{dir, checkpoint_at_ms}]`. A clean
  end (`EndBase::Live`) is unchanged: live tree, data included (DF-R17). Applies to every
  `Stopped` end: stop, guest crash, vamd restart with a running run. Acceptance:
  `cargo test -p vam-orchestrator --lib session_end::` (rig `:1336`), both backends: stop keeps the
  checkpointed folder and rolls back the rest; a newer turn commit wins; an unreadable checkpoint
  falls back and finishes; summary lists the kept folder and not in `dropped`; a live end with a
  pointer commits the live data. `cargo test -p vam-storage --lib workspace::` for the
  `prepare_end` overlay.
- [x] `AD-5c.8` vamd restart recovery (DF-R16; DF-R15 for a restart with a running run).
  `settle_dead_trees` (`session_end.rs:1106`, disposition `:1165`): a dead tree with no running
  run is committed live as today, but each data folder is replaced by its checkpoint from the dead
  tree's `app-data.json` when one exists; with a running run it takes the AD-5c.7 path. No
  `app-data.json` or a null checkpoint: unchanged. Acceptance: `cargo test -p vam-orchestrator
  --lib session_end::` dead-tree tests for the three cases; regression scenarios in the CI line.
- [x] `AD-5c.9` Docs (DF-R27). `docs/src/content/docs/security/secrets-proxy.md:35`: production
  note (`VAMD_SECRETS_MASTER_KEY` from the secret manager), key file beside the state database
  citing `secrets.rs:1474-1522` instead of `:1150-1182`, app data not encrypted by this key.
  Also the three events in `telemetry/event-catalog.md` and the two limits in the settings table
  of `orchestrator/overview.md:99`. Acceptance: `cargo run -p vam-e2e -- check`; docs build.

Group B, after lanes 4 and 2a are on `feat/app-data`:

- [x] `AD-5c.10` Lane 4 wiring (DF-R7, DF-R30 trigger; DF-R10 mark; DF-R13, DF-R14 reply; DF-R1,
  DF-R2, DF-R28 in the publish check). vamd's call path calls `mark_handler_ran` when it forwards
  `RunAppHandler` and puts `durable` in the 200 reply from the AD-5c.5 record (OpenAPI too). The
  guest's `RunAppHandler` calls `checkpoint_app_data` after a handler has run, in an app session
  or a run's session. Lane 4's `page.json` check calls `validate_data_folder` (`manifest_invalid`
  at `/dataFolder`) and refuses a `snapshot` outside the data folder (`/snapshot`, DF-R2). The
  `app_data` branch of `handle_commit_turn` accepts an app session's lease (no run). An app
  session whose guest dies ends `Stopped` (open question 8). `storage/turn-commits.md`: one
  paragraph on data checkpoints. Acceptance: unit tests named in DF-R1, DF-R2, DF-R28, DF-R14;
  turns green the six lane 4 scenarios above, the firecracker one in the lane.
- [x] `AD-5c.11` Snapshot fields (DF-R22, DF-R23, DF-R24, DF-R25). Migration on lane 2a's `pages`:
  `snapshot_manifest TEXT NULL`, `snapshot_at INTEGER NULL`. After HEAD moves at a session end in
  a Space with app pages, read each app's snapshot file from the new HEAD; set both fields only
  for a JSON object within lane 4's 1 MiB cap, else keep the last good values. Lane 2a's page GET
  renders an app page with no live session from `snapshot_manifest` when set. Acceptance: unit
  tests "pages snapshot columns" and the refresh cases; turns green
  `a-bad-later-snapshot-keeps-the-last-good-one`.
- [x] `AD-5c.12` Template copy (DF-R26). Lane 4's copy writes no file under the copy's data
  folder and starts both snapshot fields null. Acceptance: unit test on the copy's fields; turns
  green `a-template-copy-starts-with-an-empty-data-folder` (open question 7).

**Waves**

(a) Buildable now:

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0a | scenario `a-data-folder-outside-the-app-folder-is-not-kept` | — (pending, red at the event step) | vam | Sonnet low | 30 min | — | `CI: scenarios=a-data-folder-outside-the-app-folder-is-not-kept lane=no` | [ ] | |
| 1 | AD-5c.1, AD-5c.2, AD-5c.3 | — (unit tests) | vam | Opus high (storage: frozen-image read, compose, crash-safe pointer) | 150 min | 0a | `CI: scenarios=workspace-matches-conversation-after-vm-stop,follow-up-continues-after-stop lane=yes` (proto and image reader change) | [ ] | |
| 2 | AD-5c.4 | `a-data-folder-outside-the-app-folder-is-not-kept` | vam | Sonnet medium (new module, session start in `manager.rs`) | 90 min | 1 | `CI: scenarios=a-data-folder-outside-the-app-folder-is-not-kept,follow-up-continues-after-stop lane=no` | [ ] | |
| 3 | AD-5c.5, AD-5c.6 | — (unit tests) | vam | Opus high (freeze and timeout concurrency, vsock) | 150 min | 2 | `CI: scenarios=workspace-matches-conversation-after-vm-stop lane=yes` (guest freeze path) | [ ] | |
| 4 | AD-5c.7, AD-5c.8 | — (unit tests; stop and restart scenarios stay green) | vam | Opus high (stop, crash and restart paths) | 180 min | 3 | `CI: scenarios=follow-up-continues-after-stop,follow-up-continues-after-vamd-restart,work-survives-vamd-restart-mid-task,workspace-matches-conversation-after-vm-stop lane=yes` | [ ] | |
| 5 | AD-5c.9 | — | vam | Sonnet low | 30 min | 4 | docs-only: the `docs` job runs; no `CI:` line | [ ] | |

(b) Waits for lane 4 and lane 2a code on `feat/app-data`:

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0b | the other eight scenarios | — (pending, red at the 5c step) | vam | Sonnet low | 60 min | 5; lanes 4 and 2a merged in | `CI: scenarios=an-app-call-reply-says-durable-after-the-checkpoint,a-data-folder-over-its-limit-is-not-durable,app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back,a-data-folder-named-mid-session-is-not-kept,a-vamd-restart-keeps-app-data-from-its-last-checkpoint,app-data-survives-a-guest-crash-from-its-last-checkpoint,a-bad-later-snapshot-keeps-the-last-good-one,a-template-copy-starts-with-an-empty-data-folder lane=yes` | [ ] | |
| 6 | AD-5c.10 | `an-app-call-reply-says-durable-after-the-checkpoint`, `a-data-folder-over-its-limit-is-not-durable`, `app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back`, `a-data-folder-named-mid-session-is-not-kept`, `a-vamd-restart-keeps-app-data-from-its-last-checkpoint`, `app-data-survives-a-guest-crash-from-its-last-checkpoint` | vam | Opus high (guest and vamd, calls joining a live run) | 150 min | 0b | `CI: scenarios=an-app-call-reply-says-durable-after-the-checkpoint,a-data-folder-over-its-limit-is-not-durable,app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back,a-data-folder-named-mid-session-is-not-kept,a-vamd-restart-keeps-app-data-from-its-last-checkpoint,app-data-survives-a-guest-crash-from-its-last-checkpoint,a-data-folder-outside-the-app-folder-is-not-kept lane=yes` | [ ] | |
| 7 | AD-5c.11, AD-5c.12 | `a-bad-later-snapshot-keeps-the-last-good-one`, `a-template-copy-starts-with-an-empty-data-folder` | vam | Sonnet medium (migration on another lane's table, page GET) | 120 min | 6 | `CI: scenarios=a-bad-later-snapshot-keeps-the-last-good-one,a-template-copy-starts-with-an-empty-data-folder lane=no` | [ ] | |

PR titles `AD-5c W<n>: <summary>`, body lists items, "Do not merge", the wave's `CI:` line and
"Local CI" (`scripts/ci/local.sh --fast --base origin/feat/app-data`, or `--scenarios …`). Never the
full `cargo test -p vam-orchestrator` (it fills the disk): `--lib` with a module filter, as each
item says. Spike timings for the wave briefs: freeze plus subtree read, release build, 10 MB
slowest 85 ms, 256 MiB slowest 550 ms; the 5 s limit is about 9 times the worst case at the cap.

**Open questions** (each with a default)

1. How do lane 4 and 2a code reach `feat/app-data`? **Default:** after both are released to
   `main`, one merge PR of `main` into `feat/app-data` (working agreement rule 5, "the work needs
   … on `main`"), on the owner's word. Group B starts after it.
2. Opus for waves 1, 3, 4 and 6, as briefed. Playbook §2 lists Sonnet high for concurrency and
   security work, and §10 asks the owner before a model outside §2. **Default:** Opus 5.5 high for
   those four, confirmed at plan approval; otherwise Sonnet high.
3. Which `page.json` files count at session start? **Default:** every `page.json` in HEAD under
   `workspace/` with a string `dataFolder`, published or not, as the spec says ("app manifests in
   HEAD"). Counting only pages published as kind `app` would need lane 2a's table and move
   AD-5c.4 into group B.
4. **Spec flag, class A (DF-R9, DF-R29).** DF-R15 keeps "the newer of" checkpoint and base, but
   `turn_commits.created_at` is in seconds (`turn_commit.rs:507`), so a turn commit and a
   checkpoint in the same second cannot be ordered by `taken_at_ms`. **Default:** add
   `turn_round` to the checkpoint in `app-data.json` (the newest turn commit round of the run when
   the checkpoint was taken); the base is newer only when its round is higher. Host-only file, no
   behaviour change; needs a one-line spec change.
5. DF-R14 with no data folders: the guest cannot know, because lane 4's `RunAppHandlerRequest`
   has no field for it. **Default:** the guest always freezes and asks after a handler run; vamd
   answers at once without a read (not accepted, code 9, message `no_data_folders`), no event,
   `durable: false`. A field on lane 4's message would be a lane 4 spec change, not taken.
6. DF-R19 says "write an event" without a name. **Default:** `app_data_checkpoint_failed` with
   `phase: "end"` and the folder; no fourth event type.
7. **Spec flag, class A (DF-R26).** A manifest holds files only (`manifest.rs:15-29`), so an
   empty folder cannot be in HEAD; and AP-R43 already writes no data folder files and no
   snapshot, so the template scenario will likely pass as soon as lane 4 lands (not red for the
   right reason). **Default:** read "empty" as "no files under it". Wave 0b runs the scenario
   before any 5c code; if it passes, record a class A change making it an `active` guard at wave
   0b and proving the null snapshot fields by a unit test.
8. **Seam with lane 4, possibly class B.** DF-R15 lists a guest crash as `Stopped`; lane 4's spec
   does not say how an **app session** (no run) ends when its guest dies, and
   `handle_commit_turn` binds a run's lease today. **Default:** wave 6 ends a dead app session
   `Stopped` (base = HEAD at session start plus the checkpoint) and accepts an app session's lease
   on the `app_data` branch only. If lane 4 commits a dead app session live, that is a class B
   change to DF-R15 for the owner.
9. Lane conflict rule (playbook §11.2): lane 4 will also build in `vsock_rpc.proto`,
   `manager.rs`, `session_end.rs` and `vam-runtime`. **Default:** group A runs while lane 4 has no
   build wave open in the same file; the orchestrator checks `feat/page-apps` before each group A
   wave and holds the wave if it does.
10. **Spec flag, class A (DF-R20 line).** DF-R20 puts `compose_with_host_dir` at
    `workspace.rs:1504`; it is `manifest.rs:237` (`workspace.rs:1504` is `compose_head`).
    **Default:** fix the citation with the next spec edit.

**Phase close:** all nine scenarios `active` and green in CI, the firecracker one once in the lane;
DF `Proves`/`Status` lines filled; release on the owner's word; team checklist written at the
close from the nine scenarios (call, stop, restart, template copy). Group A alone does not close
the phase.
