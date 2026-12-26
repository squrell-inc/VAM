# Workstream: Data sets (safe data for apps)

```yaml
status: shipped
slug: data-sets
current_phase: DS7
design_docs:
  - design/data-sets.md
```

## Goal

An app's data has a history of its own: every press is safe on disk, the owner can go back, and what is
deleted is gone. Branch `feat/data-sets`; one release PR to `main` when DS1 to DS5 are done.

## Phases

| Phase | Name | Spec | State |
|---|---|---|---|
| DS1 | The history file | `spec/features/data-sets/1-history-file.md` | verified, on the lane (#524) |
| DS2 | Data moves in | `spec/features/data-sets/2-data-moves-in.md` | verified, on the lane; its firecracker scenarios wait for the release PR |
| DS3 | Routes and going back | `spec/features/data-sets/3-history-and-going-back.md` | verified, on the lane; its firecracker scenario waits for the release PR |
| DS4 | Clean-up | `spec/features/data-sets/4-cleanup.md` | verified, on the lane; what needs a real machine waits for the release PR |
| DS5 | Squrell App: history in the app | `spec/features/data-sets/5-history-in-the-app.md` (Squrell-App) | on the App lane (#135), verified against a made-up node |
| DS6 | Sending copies | `spec/features/data-sets/6-copies-elsewhere.md` | verified, on the lane against a stand-in storage; a real bucket waits for the release |
| DS7 | Bringing back | `spec/features/data-sets/7-bringing-back.md` | verified, on the lane against a stand-in storage; a real bucket and an empty VM machine wait for the release |
| DS8 | Squrell App: the Copies card | `spec/features/data-sets/8-copies-card.md` (Squrell-App) | on the App lane (#137), verified against a made-up node |

## DS1 breakdown

**Scenario delta:** none. Nothing in vamd calls the library, so its proofs are Rust tests; DS2 brings the scenarios.

| Wave | Items | Requirements |
|---|---|---|
| W1 | The library `crates/vam-storage/src/history_file.rs`, its unit tests, and the kill test `tests/history_file_kill.rs` | DS-R1 to DS-R29 |

## DS2 breakdown

**Scenario delta:** 10 process and 3 firecracker scenarios new, `app-data-survives-a-guest-crash-from-its-last-checkpoint`
from pending to active, and one step, `damage-app-data`. The other app data scenarios don't change.

| Wave | Items | Requirements |
|---|---|---|
| W1 | Additions to the history library; locks on HEAD; the register, the move and its kill test | DS-R200 to R212, R215 |
| W2 | Starts, saves, ends, sleeping machines | DS-R213, R214, R216 to R242, R256, R257 |
| W3 | Publishing, background copies, the Files routes, page pictures, the daily job | DS-R243 to R255, R258 to R260 |

All three waves are one change on the lane: between them vamd would read app data from one place and save it to another.

## DS3 breakdown

**Scenario delta:** 9 process scenarios new and active, 1 firecracker scenario new and pending
(`going-back-does-not-wake-an-older-machine`).

| Wave | Items | Requirements |
|---|---|---|
| W1 | History library: go back, empty, replace, remove | DS-R313 to R315, R323 to R325 |
| W2 | The steps, the mark, locks, what counts as in use, finishing a cut delete, the notice, the kill test | DS-R316 to R322, R326 to R340, R342 to R344 |
| W3 | The three routes, the look, deleting an app, docs and scenarios | DS-R300 to R312, R341 |

All three are one change on the lane: a delete without its finishing at start would leave half-deleted data.

## DS4 breakdown

**Scenario delta:** 6 process scenarios new and active, and three steps: `clean-up-after`, `node-files-lack`, `space-of-app`.

| Wave | Items | Requirements |
|---|---|---|
| W1 | Counted time, the marks of whole workspaces, durable lists, the size limit that keeps two versions | DS-R400 to R405, R416, R428, R429, R444 |
| W2 | The daily pass and its kill test | DS-R406 to R415, R417 to R427, R430, R443 |
| W3 | Emptying, deleting, the reaper, the notice, the gates, the option `appData` | DS-R431 to R442, R444 to R446 |

All three are one change on the lane.

## DS6 breakdown

**Scenario delta:** 10 process scenarios new and active, three steps (`copies-key`, `copies-settings`, `copies-storage`), the
check `copies`, and a stand-in S3 storage inside `vam-e2e`.

| Wave | Items | Requirements |
|---|---|---|
| W1 | The locked format and its fixed example, reading a history for a copy | DS-R612 to R624 |
| W2 | The storage client, the sender, deletes, sets, the notice, the kill test | DS-R611, R615 to R645 |
| W3 | The routes, the secrets named `copies/...`, the key command, docs and scenarios | DS-R600 to R610, R614, R625, R646 |

All three are one change on the lane.

## DS7 breakdown

**Scenario delta:** 9 process scenarios new and active, the steps `empty-machine`, `restore` and `use-machine`, `damage` in
`copies-storage`, and `expect: same-data`.

| Wave | Items | Requirements |
|---|---|---|
| W1 | Tests of the four rules that weren't reviewed again, the note, removing the old set | DS-R721 to R725 |
| W2 | Reading, checking and building; the switch; what is shown and asked | DS-R703 to R720, R726, R727, R731, R732 |
| W3 | `vamd --restore`, the lock, `vam node restore`, `--check` | DS-R700 to R704, R728 to R730 |
| W4 | Scenarios on two machines, docs | all |

All four are one change on the lane: a restore without the rule for the old set would leave two machines on one copy.

## Before release

From DS6:

- [x] `deny.toml` ignores RUSTSEC-2026-0173 and RUSTSEC-2026-0374, both from crates that `age` brings: approved by Roshan, 2026-12-25 18:44Z.
- [ ] Awaiting Roshan's look: one recovery key opens the data of every app, and people's scrambled passwords are in the copies.
- [ ] Run against a real S3 or R2 test bucket: `If-Match` and `If-None-Match` honoured, the list id shown by HEAD, 2 GB pieces. Amazon documents all of it; for Cloudflare R2 it isn't proven. Roshan gives the bucket's details once the other lanes are done (2026-12-25).
- [ ] `proc-macro-error2` 2.0.1 prints a future-incompatibility warning when VAM is built.
- [ ] Known limits: on a storage that takes files and refuses to delete them, each check leaves a tiny `vam-test-*` file. A list that someone removes on the storage is noticed at the app's next change or in the daily look. A stray file that the daily look can't delete is in vamd's log only, not in `problems`.

From DS7:

- [ ] A real `vam node restore --check` and a restore from the test bucket (Roshan's) onto an empty VM machine, with a press in
  an app there. No thread has a microVM or a real storage.
- [ ] Release DS6, DS7 and DS8 together.


From DS3:

- [ ] `going-back-does-not-wake-an-older-machine` must pass in the release PR's microVM job.
- [ ] Check in the CI log that the two full-disk tests ran. Where user namespaces are refused they print `NOT CHECKED`.

From DS5 (Squrell App):

- [x] DS5 app data history, Squrell App only: PR #135 on feat/data-sets. Spec 5-history-in-the-app.md is `verified` against a made-up node, DS-R500 to R533 met. R533 gives `workspace.removal_stuck` (DS-R445) its words.
- [x] 2026-12-25: the web app checked in Chromium on a real process-guest node with DS3; two display faults repaired (Squrell-App PR #141). Repeat with `e2e/app-data-history.live.spec.ts`.
- [x] Found by that check: a press while a run is paused was not saved, and lost if the run was stopped. Fixed in #550, checked in the browser on 38d9a98 (Squrell-App PR #144). VAM and its guest image must be updated together.
- [ ] By hand: the same in the desktop app, Safari, Firefox and on a phone.
- [x] feat/data-sets and feat/agent-apps are joined in both repositories (2026-12-26). A press and a question of an agent now check the app's data as a person's press does, and the list of versions names the agent's run.
- [ ] Older gap, not from DS5: the desktop's `page_apps_route` does not allow the start and confirm requests of outside actions, so those buttons likely fail in the desktop app.

From DS8 (Squrell App):

- [x] DS8 Copies card, Squrell App only: PR #137 on feat/data-sets (cb36ad6). Spec 8-copies-card.md is `verified` against a made-up node, DS-R800 to R819 met.
- [x] 2026-12-25: checked on a real node with a pretend storage, also after a restore (Squrell-App PR #147). Repeat with `e2e/copies-card.live.spec.ts`.
- [ ] Fault in VAM: after a restore, when an app was deleted on the old machine and then here, `problems` keeps a nameless `list_changed` for good.
- [ ] By hand on a node with DS6 and the test bucket, on web and in the desktop app: no key yet, first setup, wrong password, change settings, turn off and on, two operators at once, a stop and its notice. Also Safari, Firefox and a phone.
- [ ] Release DS8 together with DS6, not after it: without DS8 the app opens a chat for the notice `copies.stopped`.
- [ ] The card names `vam node restore`, which comes with DS7. Release DS6, DS7 and DS8 together.
- [ ] Known limits: a browser's password manager may offer to save the storage password. On the desktop a 400, 413 or 429 at the very first read hides the section until the next read.

## Notes for later phases

From DS7:

- The code is `restore.rs`, `restore/` and `copies/restored.rs`. The switch is one commit in `restore/switch.rs`.
- **A new table of VAM's database makes a machine "not empty" as soon as a start of VAM writes a row to it.** Then
  `a_fresh_vamd_is_empty` fails. Decide whether the row is VAM's own, and add it to the list in `restore/machine.rs`.
- A new column that a page, a workspace or a person needs after a restore must go into the lists of the copies.
  `a_restored_machine_equals_the_source` compares the rows of every table that has any, column by column, and fails for a new
  one until someone decides.
- `vamd.lock` lies beside the database. Two vamds on one folder are refused.
- A second vamd beside the node of a scenario is `Vamd::beside`; `vam_e2e::terminal` types into a command.

From DS4, for DS6 and later:

- The code is `cleanup.rs`, `cleanup/` and `app_retention/`. A pass runs once per counted day; `cleanup/clock.rs` counts.
- A workspace goes only through `Changes::remove_space`. Anything new that starts, publishes or uploads in a workspace
  must ask `refuse_if_space_is_going`, and ask again under the lock it writes with.
- Whatever removes a saved file list must call `note_lists` first, or its pieces stay for good.
- A new table with rows of a workspace fails `emptying_removes_all_a_delete_removes_except_the_apps` until someone decides.
- A run of a shared agent can't publish an app (AS-R22), so emptying matters today only for workspaces from before
  2026-12-10. `space-of-app` makes one for a scenario.
- Follow-up, the first one: the idle rule of the reaper still trusts the date (`reap_expired_spaces`).

From DS3, for DS4:

- The code is `page_data.rs`, `page_data/turn.rs`, `page_data/looking.rs` and `data_sets/removals.rs`.
- A `done` mark of kind `app` keeps its folder out of HEAD and turn lists until it is removed. A `done` mark of kind `data`
  doesn't: the app lives on and its data set names the folder. Reviews of background copies made before a delete hide the
  folder of either kind, so remove a mark only when no job from before it is open.
- `data_removals.facts` of kinds `data` and `app` holds `{"newestBefore": n}` for the audit record.
- `Changes::hold` takes a workspace for a change: its turn, no agent at work, no idle app machine, its write lock.
- Known limits: a restore that is cut off right after its commit is not in the audit log (the version itself says who and
  when); an approval that waits in an app session ended by a restore can't be sent afterwards.

From DS2, for DS3 and DS4:

- The code is `crates/vam-orchestrator/src/data_sets/`. The register is the table `data_sets`; a set's id is its page id.
- A version's `who` is the person for a press, the run id for an agent's edit and `vam` for a move. `press` is the press's
  call id, `app_version` the published version of the page.
- A save names the version it builds on (`SaveRules.base`). Going back adds a version, so a session that still runs is
  refused with `version_moved` at its next save, and its files go to `kept/`. Going back must therefore refuse while a
  session holds the app, or end it first.
- A machine that sleeps is woken only if every version it holds is still the newest one, so going back needs nothing there.
- Take `data_sets::HISTORY_WAIT` for opening a history, never a longer wait inside a request.
- Locks, in this order: the workspace's write lock, a history's file lock, the lock on HEAD. Never the other way round.
- DS4 adds its clean-up to `data_sets/daily.rs`. The job keeps a space's sessions from starting while it moves that space
  (`SpaceMoves`); clean-up that touches files of a space should use the same guard.
- `kept/<session>/` now also holds whole session folders whose app data could not be saved, without a `workspace_kept` row.
- A deleted page's row and history stay (DS-R203). DS3's delete and DS4's clean-up must be in the same release as DS2.
- DS4: a space with an `unreadable` data set must keep its old manifests and their chunks. They may hold the only
  readable copy (DS-R208, DS-R210).
- DS3: when a page is deleted while the app's machine runs, its data folder becomes ordinary files of the space, and an
  app published there again starts with them. Delete must end the machine first, or remove the folder.
- A test node for all of this is `data_sets/test_node.rs`.

From DS1:


- Open a history file only through `HistoryStore`: any other open handle drops SQLite's locks when it closes.
- A block row's layout (`lead`, `pad`, 512-byte pages) is what makes thinning remove bytes for good. Code that
  writes `block` rows must go through `add_version`.
- DS4: thinning trusts the time it is given. A clock that jumps far ahead would remove all but the newest version.
- A rebuild that is killed leaves its folder `.rebuild-*` beside the target. The caller's clean-up owns it.
- A rebuild is not forced to disk. If a caller needs the folder to survive a power cut, it must sync it.
- Deleting a history (DS3, DS4) must also remove `<id>.db-journal`: SQLite would replay a left-over journal into a
  new file of the same id.
- Speed in a release build, on a cloud machine: a save takes 25 ms for a 10 MB app and 0.44 s for a 200 MB app; 500 saves
  on 10 MB take 33 MB; a rebuild takes 19 ms and 0.37 s.
- Only Linux was built and run; the macOS branches (`renamex_np`, plain paths for folders) were not.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-24 | DS1 W1: history file built | 61 unit tests, the kill test (220 kills) and a test with several processes green; spec review found 4 faults, all fixed; no scenarios; no CI run |
| 2026-12-25 | DS2 W1 to W3: app data moves in | 3,639 orchestrator, 306 storage and 146 API tests, 207 kills of a move and 1,200 of presses and ends, 10 new and 19 older process scenarios green; two spec reviews, all found faults fixed; no microVM, power cut, macOS or real upgrade; no CI run |
| 2026-12-25 | DS3: list, look, go back, delete | 3,700 orchestrator and 328 storage tests, the API tests, more than 3,000 kills over five change flows, 9 new and 73 older process scenarios green; the kill tests found 2 faults and two spec reviews 6, all fixed; one microVM scenario pending; no microVM, power cut or macOS; no CI run |
| 2026-12-25 | Fix: a press while a run waits for an approval was lost on a stop | 1 new process scenario, red first with `lease run_id is required`; 492 machine and 3,700 orchestrator unit tests and 160 process scenarios green; `caps_a_version_over_forty...` hits its 2 s limit on this cloud machine, with and without the fix; one independent review, two faults fixed. Known: a press in the moment after the agent's last answer says "not saved", then stays with the run as its author; no microVM; no CI run |
| 2026-12-25 | DS6: copies of app data elsewhere | 3,918 orchestrator unit tests before the last fixes and all copies tests after them, 200 random kills of the sender and one at every step, 10 new and 169 older process scenarios green; the kill test found 1 fault and two spec reviews 25, one of which could end vamd, all fixed but one listed above; no real S3 or R2, power cut, macOS or real network; no CI run |
| 2026-12-25 | DS7: bringing back | 3,996 orchestrator unit tests, 11 with the real vamd and a terminal, 1,336 storage, CLI and e2e tests, 233 API tests, a restore killed at every step and 100 times at random, 9 new and 21 older app data scenarios green; the tests found 4 faults, a spec review 10 and a second look 4, all fixed; no real storage, microVM, power cut or macOS; the other API test files and the other scenarios were not run; no CI run |
| 2026-12-25 | Fix: `list_changed` stayed for good after a delete on both machines | Found by DS8 on a real node. DS-R631 changed (class B). 1 new process scenario, red first; 127 unit tests of the copies, 474 e2e crate tests and all 20 copies and restore scenarios green; the other tests weren't run; no CI run |
