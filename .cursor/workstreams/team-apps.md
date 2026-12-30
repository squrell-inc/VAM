# Workstream: Sharing apps with colleagues

```yaml
status: active
slug: team-apps
current_phase: 2
design_docs:
  - design/team-apps.md
specs: spec/features/team-apps/
branch: feat/team-apps   # VAM and Squrell-App
```

## Goal

A team opens, uses and improves one app on one set of data, and nobody gets into the owner's workspace.

## Out of scope

- Sharing a workspace. Moving an app back into a workspace. Sharing an app in the old format.

## Locked decisions

Do not re-litigate without editing this list. All are from the design, approved 2026-12-30.

1. A shared app lives in its own hidden workspace, with its own machine and data, and no agent.
2. The app and its data move once, at the first share, in one database step.
3. VAM checks the person's level at every step. An agent has the level of its person, never more.
4. Publishing to a shared app always asks on a card.
5. Three new routes, all in later phases: `versions/restore`, `activity` and `owner`. No new agent tool.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

- [x] 1, the app's own place: built and verified 2026-12-30 (`1-own-place.md`).
- [ ] 2 to 9: see section 8 of the design.

The lane is not released before phase 5: until then no agent can change a shared app.

**Next step:** write the spec of phase 2 (colleagues open and press), from section 8 of the design and the hand-offs of `1-own-place.md`.

## Phase 1 breakdown

**Approved by Roshan 2026-12-30 08:44Z**, with the default for questions 3 and 7. Written 2026-12-30 against `0600d970` (FA1 to FA4 and FA6 are in). The contract is `spec/features/team-apps/1-own-place.md`; nothing here adds to it. All is read in
code; nothing was built or run for this plan. **Benchmark delta:** none. Files without a crate are in `crates/vam-orchestrator/src/`. **Place** = an app's own place,
**link** = its row in `app_copies`, **list** = a saved file list (`page-<hash>` for a version, else a save of a workspace). A wave's agent reads this head, "Decided for
all waves", "Rules for every wave", its own part, and the TA-R ids named there.

### Facts checked in code
**Fits the spec's notes.** `get_space_in` (`spaces.rs:1150`) is behind nearly every caller in table B, so one condition there closes them. `page_json` (`api/pages.rs:81`) is
the one source of `spaceId`, for pages and pins. All codes of TA-R5 exist in `page_data.rs:46` (`Refusal`). `not_refreshable` exists (`api/pin_refresh.rs:81`).
`template_agent` (`api/page_templates.rs:45`) falls back to the page's agent, so a template copy needs no change. The label words in `manager.rs:595` find nothing for a
place, so no example files come. `spaceId` is not in `required` of the schema `Page` (`docs/api/openapi.yaml:13051`).

**Where the spec's notes no longer fit**
1. FA6 is in: the parts about an open need not wait. `may_press` (`app_call.rs:370`) is now the one gate of a press, an open and a stay.
2. An open waits by itself in the old line (`app_open.rs:164`, fixed to the first `space_id`), and `in_the_turn` (`:190`) then takes the new `space_id` under the **old**
   line's turn. The note names only `published_since` (`app_call/core_press.rs:343`); both need the change.
3. `Changes::hold` (`page_data/turn.rs:280`) takes a press's turn (`call_turn`), which says "full" at once when 4 presses wait. The spec's `app_busy` comes "after 15 s".
   So the move uses `hold_alone` (`app_queue.rs:350`), which FA6 added.
4. `go_back` (`turn.rs:205`) and `delete` (`:233`) hold the workspace that the caller read **before** waiting. After a move that is the wrong line. TA-R8 needs a second look.
5. Not in table B, but they reach a place: `bind_space_agent` (`spaces.rs:616`, an UPDATE that never calls `get_space`), and `POST /v1/sessions/restore` (`api/mod.rs:300`), which
   starts a session from a snapshot's workspace and never looks at spaces.
6. `delete_page_rows`, `sweep_orphan_manifests` (`page_publish.rs:3117`) and `page_manifest_in_use` (`pages.rs:757`) know no workspace, as the spec says; the sweep runs only at a start.
7. When an app's data is empty, a machine gets no app folder at all (`vam-storage/src/workspace/app_data.rs:187`), and the guest then fails with "cwd does not resolve"
   (`vam-runtime/src/app_handler.rs:446`). In a workspace the agent's files make the folder; in a place nothing does.
8. `durably` (`data_sets.rs:373`) can answer an error although the commit landed (the sync of the folder after it failed).
9. A finished "app deleted" mark for the same folder is quiet only while a data set of that workspace uses the folder (`data_sets/removals.rs:245`). The move wakes it again,
   and it would then cut the agent's own later `data/` files (against TA-R17).

**Found beside the task, not in this phase:** `POST /v1/sessions/restore` doesn't check who owns the snapshot (`api/mod.rs`, `manager.rs:1927, 4092`; read only, not tried).
TA-1.6 closes it for places alone. For other workspaces it is a matter for the owner, see question 7.

### Scenario delta
All 17 are new, `needs: process`, landed `status: pending` with `expectFail: { step, class: product }`. "Snacks" is the app of
`an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`. **Moved** in the column "Red today" means: right after the share the scenario reads the page and asks
`spaceId: { absent: true }` (TA-R14). Today the `PUT` answers 200 and moves nothing, so without that line some of them would be green for the wrong reason.

| Scenario | Proves (TA-R) | Copy from | Red today | Green in |
|---|---|---|---|---|
| `sharing-an-app-moves-it-and-keeps-its-data-and-history` | 1, 6, 13 | snacks, `going-back-works-for-an-app-made-of-files` | moved | W3 |
| `a-shared-app-is-not-open-to-colleagues-yet` | 2 | `only-the-owner-opens-an-app-and-an-old-app-says-so` | moved | W3 |
| `an-old-app-cannot-be-shared` | 3 | `an-owner-presses-an-app-button-and-the-data-changes` | 200, not 400 | W3 |
| `an-app-is-not-shared-while-its-agent-works` | 4 | snacks, `a-press-while-a-run-waits-for-approval-is-kept` | 200, not 409 | W3 |
| `a-shared-app-stays-in-its-place-when-sharing-stops` | 10 | the row above | moved | W3 |
| `a-moved-app-works-while-its-old-workspace-is-busy` | 11 | `opening-an-app-while-its-agent-works-uses-that-machine` | moved | W3 |
| `a-moved-app-works-without-the-agent-that-built-it` | 11, 12 | snacks twice, the access policy of `a-member-who-may-not-run-the-agent-cannot-copy-the-template` | moved | W3 |
| `the-owner-goes-back-in-the-data-of-a-moved-app` | 13 | `opening-an-app-after-going-back-runs-the-change-again` | moved | W3 |
| `an-apps-own-place-is-in-no-list` | 14, 21 | snacks | moved | W3 |
| `no-work-can-start-in-an-apps-own-place` | 22 | snacks, the new step | the step finds no place | W3 |
| `an-agent-in-the-old-workspace-cannot-change-a-moved-app` | 17 | `an-app-made-of-files-says-that-there-are-more-rows` (agent with shell) | moved | W4 |
| `deleting-a-moved-app-leaves-nothing-on-the-disk` | 15, 18 | `an-app-that-was-deleted-leaves-nothing-on-the-disk` | moved | W4 |
| `a-moved-app-outlives-its-old-workspace` | 20 | `deleting-a-workspace-and-its-app-data-leaves-nothing-on-the-disk` | moved | W4 |
| `publishing-from-the-old-folder-of-a-moved-app-is-refused` | 16 | snacks | moved | W5 |
| `a-pin-of-a-moved-app-stays-and-is-not-refreshed-by-an-agent` | 23 | `refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version` | moved | W5 |
| `a-moved-app-comes-back-in-its-own-place-after-a-restore` | 24 | `copies-go-on-after-a-restore-and-the-old-ones-go` | moved | W6 |
| `a-copy-from-before-the-first-share-brings-the-app-back-private` | 25 | the row above | moved | W6 |

TA-R5, 7, 8, 9 and 19 have unit tests only, as the spec says. One new step for `vam-e2e` (TA-1.1). No world piece is missing.

### Waves
One after the other in one worktree, each in a fresh agent.

| Wave | Items | Model, effort | Why | Depends on | Size | Status |
|---|---|---|---|---|---|---|
| **PR 1** W1 | 1.1, 1.2 | Sonnet medium | One runner step; 17 scenarios with one to copy each | none | M, 900, mostly YAML | [ ] |
| W2 | 1.3 to 1.8 | Sonnet high | Security: decides who can reach a place | W1 | M, 900 | [x] |
| **PR 2** W3 | 1.9 to 1.15 | Sonnet high | Moves a person's data; stops, locks and waiting presses cross | PR 1 | L, 1,000 | [x] |
| W4 | 1.16 to 1.20 | Sonnet high | Deletes files: a mistake loses data or leaves deleted data behind | W3 | L, 900 | [x] |
| W5 | 1.21 to 1.23 | Sonnet medium | Two small refusals after a pattern, then papers | W4 | S, 400 | [x] |
| **PR 3** W6 | 1.24 to 1.26 | Sonnet medium | One optional field and one branch in the restore | PR 2 | M, 400 | [x] |

No Haiku wave: the mechanical part is the papers, and it costs less inside W5. **Reviews**, read-only, Sonnet high, one per pull request against the spec. PR 1: who reaches a
place. PR 2: the move and its stops, the second look after each hold, everything that deletes. PR 3: `restore/switch.rs`, and that other apps' lists keep their checksum.

**CI lines** (nothing runs on lane pull requests; the body also says what ran and what did not). PR 1 turns no new scenario green, because nothing makes a place yet:
- PR 1: `CI: scenarios=an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,opening-an-app-wakes-it-and-shows-the-newest-data,only-the-owner-opens-an-app-and-an-old-app-says-so,opening-an-app-while-its-agent-works-uses-that-machine,pinning-a-page-puts-it-on-the-dashboard-list,a-background-agent-sees-todays-app-data`
- PR 2: `CI: scenarios=` the 15 of W3 to W5 and `applying-a-background-job-leaves-app-data-alone,a-page-shared-with-named-people-reads-for-them-only,an-org-page-reads-for-every-active-member,an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,going-back-works-for-an-app-made-of-files,an-app-that-was-deleted-leaves-nothing-on-the-disk,deleting-a-workspace-and-its-app-data-leaves-nothing-on-the-disk,a-workspace-deleted-with-keep-still-runs-its-app,an-idle-workspace-with-an-app-is-emptied-and-the-app-still-works lane=yes`
- PR 3: `CI: scenarios=` the two of W6 and `copies-go-on-after-a-restore-and-the-old-ones-go,a-restored-app-takes-a-press-and-its-outside-actions-are-refused,deleted-app-data-leaves-the-copies,a-restore-rehearsal-changes-nothing`

**Once per pull request, by the lane owner and not by a wave agent:** `cargo test --lib` of each touched crate (`vam-orchestrator` takes 35 to 40 minutes on 4 cores),
`cargo +1.97.0 clippy -p <crate> --all-targets -- -D warnings`, fmt, `npm run check:gen` in `sdk/typescript` (PR 2), one `scripts/e2e/run.sh` build, then the CI line with 4
`vam-e2e` side by side. The new scenarios run once red on the commit of W1, and lose `pending` when green. **Not run until the release:** `vam-orchestrator`'s integration
tests, a microVM.

### Decided for all waves
- **Stored.** `spaces.app_place_of TEXT` with a unique index where it is not null. `app_copies(space_id, path, page_id, base_version, made_at)`, key `(space_id, path, page_id)`:
  a second app may use the folder after the first is deleted, while old saves still need the first link. `path` is the folder, `apps/<name>`; `made_at` in unix seconds.
- **A place's row.** Owner = the app's owner, one fixed label, `agent_urn`, `agent_version` and `app_id` NULL, `is_default` 0, `created_via` `api` (the CHECK allows no new word).
- **Order of locks, always this way:** the line (turn or hold), the guard of `space_moves`, the workspace's write lock file, `data_set_locks`, `HEAD.lock`, then the store's
  connection or the history file. **Only one workspace is ever held.** The new place needs no hold: nobody knows its id before the commit.
- **Old or new save?** A list whose `created_at` is not after the link's `made_at` is from before the move. In doubt (same second) it counts as before.

### Rules for every wave
- `export CARGO_TARGET_DIR=/home/user/VAM/target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`. At the end of the wave:
  `cargo fmt --all --check`, `cargo check --workspace`, the wave's **T** line; then only what failed.
- **Never** `cargo test --tests` or the full `--lib` for `vam-orchestrator`, nor `scripts/ci/local.sh --fast`.
- Never edit a scenario's `then` to make it pass. No phase or wave names in scenario ids. Commits have `Signed-off-by` and no AI lines (`AGENTS.md:259`).
- The spec wins over this plan. Where the code makes a requirement impossible, stop and report; don't choose a new behaviour.
- **FA5 is built beside this** and changes who may write app files. Likely conflicts: `page_publish.rs` `run` (`:1407`), `use_app.rs`, `host_tools.rs`, `security.rs`, `vam-runtime`'s
  file tools, `AGENTS.md:135`, `e2e/README.md`. Here: a few lines in `page_publish.rs` that call a function in a new file, none in `use_app.rs`, `host_tools.rs`,
  `security.rs` and `vam-runtime`, one sentence at the end of the `AGENTS.md` row, a new entry at the end of its list in the README. Pull the lane before each wave.

### W1: the step and the scenarios (PR 1)
- [ ] `TA-1.1` **`place-of-app: { page, as }`** (R22). `crates/vam-e2e/src/cleanup.rs` beside `space-of-app`; register it in `scenario.rs:244, 666`, `engine.rs:3390`, `check.rs:1022`; one
  entry in `e2e/README.md`. It reads `space_id` from `spaces` where `app_place_of` is the page, and keeps it under the name. No column or no row is a failure of class
  `product`, not `harness`. Tests: it parses; an unknown field fails; found, not found, no such column.
- [ ] `TA-1.2` **The 17 scenarios**, pending (R1 to 4, 10 to 18, 20 to 25). What each shows is in the spec's table, what makes it red in "Scenario delta".

**Traps**
1. `a-moved-app-outlives-...` needs the old `spaceId`: remember it before the share. After it, no answer has it.
2. The clean-up scenarios show first with `node-files-lack: { present: true }` that the marker is there; use `VAMD_APP_IDLE_SECS: "5"` and `sleep: 25` as their models do.
3. An open's answer has no `state`; look in `page.clean.body`. A cold start needs the machine asleep, but in a place the first open after the share is always cold.
4. `a-moved-app-works-without-...`: the owner of the app must not own the agent, or the policy doesn't bind them. Build the apps as `org-member`.

**T1:** `cargo test -p vam-e2e --lib -- cleanup scenario check`; `cargo run -p vam-e2e -- check`. Scenarios: the 17, once, red at the named step.

### W2: the hidden place, and an app without an agent (PR 1)
Nothing makes a place in production yet: tests make one with TA-1.3. Allow dead code where needed and say so in the commit.

- [x] `TA-1.3` **The tables and a place** (R6, R12, R24). `spaces.rs` schema (`:240` on, `add_column_if_missing` as at `:354`): column, index, `app_copies`. New file `app_place.rs`:
  `make_place_in(tx, owner, page_id) -> space_id` (as `create_hidden_space_in`, `:1090`), `add_link_in`, `links_of_space`, `link_of_page`. Tests: a database from before opens twice;
  a second place for one app fails; after a restart the place has no agent and no App (`apps.rs` `fill_personal_apps` skips an empty agent: prove it).
- [x] `TA-1.4` **"Not found" at the root** (R22). `get_space_in` (`:1150`) and `get_thread_in` leave out places; `bind_space_agent` (`:616`) gets `AND app_place_of IS NULL`. New reader
  `app_place::home_of_page` (a workspace or a place) for the allowed ones: `app_call.rs:443-453`, `app_open.rs`, `copies/facts.rs:164` (its SQL reads `spaces` itself). Test: one table with
  a row for each line of table B, by its function or route, all as for an id that doesn't exist and with nothing started.
- [x] `TA-1.5` **Lists and names** (R14, R21). `list_spaces`, `default_space_ids`, `find_default_space`, `app_spaces.rs:169`, `saved_choices.rs:96, 165`: leave out places beside
  `hidden_for_job IS NULL`. `api/pages.rs`: `page_json` leaves out `spaceId` for a page in a place, `list_pages` with a place's id is empty. `pin_app.rs`: several apps with one name, no
  workspace label for a moved one. `notifications.rs:505-560`: for a place the text names the app, `space_id` is empty and `target` is the page. Tests: one per row of table A.
- [x] `TA-1.6` **Sessions** (R21, R22). `session.rs:425` leaves out sessions of places in SQL, because it pages; `load_session_for_owner` (`:470`, used only by the routes by id) answers
  "not found" for one; `restore_session` (`api/mod.rs:1569` on) reads the snapshot's `workspace_id` first and answers as for an unknown snapshot. Tests: each route, and a full
  page of 50 with places between.
- [x] `TA-1.7` **The gate without an agent** (R2, R11). `runnable_agent_of` (`app_call.rs:453`) asks for the home first. In a place: owner check as today, no look for an agent,
  an empty `AgentSpec`. Tests: press, open and stay with the agent gone, retired and not allowed; the same app in a workspace still gives 403; anybody else gets 403
  `owner_only` and 404 for the page, with `users` and `org` stored.
- [x] `TA-1.8` **The machine in a place** (R12). `start_session` (`app_call.rs:1069`): the node's own image and the default size (`resolve_run_image` and `resolve_floor` without values), no
  agent identity, secrets, internet or examples; caps 64 and 56, sleep, rate and line stay as they are. The app's folder is made in the machine's files before it starts
  (fact 7). Tests with `MockVmm`: image, size, no egress and no broker; each limit; a full line in another workspace doesn't matter; an app without data starts.

**Traps**
1. Every new condition must be "is it a place", never "has it no agent": normal workspaces without an agent exist.
2. `resolve_session_identity` (`manager.rs:703`) falls back to files of the workspace for a session without a run. For a place it must end at "no agent" before it reads any file.
3. A read of `spaces` by raw SQL bypasses TA-1.4. Go through `grep -rn "FROM spaces"` once more and note each hit in the commit: left out, allowed, or not reachable.
4. A workspace of a background copy keeps its own rules; don't reuse `hidden_for_job` for a place, `whose_words.rs:544` and `background.rs` read it as a job.

**T2:** `cargo test -p vam-orchestrator --lib -- app_place spaces session app_call app_open api::pages pin_app notifications saved_choices app_spaces app_quota api::me grants gateway
requests delegation background::tests run_start copies::tests`. Scenarios: the CI line of PR 1.

### W3: the move (PR 2)
- [x] `TA-1.9` **The lists** (R6). New file `app_move.rs`, no change in `page_publish.rs` but a word of visibility. For each kept version (up to 20) copy `page-<hash>` **byte for byte**
  from the old `manifests/` to the place's, and read it back against its name. Sync each file, then `manifests/`, the place's folder and `workspaces/`. Tests: 20 versions; two versions
  with one list; a list that can't be read gives `storage_unavailable` and changes nothing.
- [x] `TA-1.10` **The step** (R1, R5, R6). Order: `hold_alone` 15 s; the checks and the end of the machine as `Changes::hold`; read the page again; `check_readable`, no started removal;
  `Mover::move_space` and `finish_cuts` for the old workspace; TA-1.9; then **one** `durably`: look again for `space_blocked_in` and a live session, `make_place_in`, `pages.space_id`,
  `data_sets.space_id`, `add_link_in`, the audience (`set_page_audience` split into an `_in(tx)` part), the rows of sleeping machines. Files of those machines go after the
  commit. Runs in `detached` (`turn.rs:369`). Tests: TA-R5's rows, and that no other table changes.
- [x] `TA-1.11` **The route** (R1, R3, R4, R10). `put_audience` (`api/pages.rs:714`): owner, body, `org_sharing_off`, then `old_format`, then: `owner`, or already in a place, changes only the
  audience and holds nothing; else TA-1.10. Tests: each kind of run (going, waiting, paused, ending), and one that begins between the look and the step: 409.
- [x] `TA-1.12` **A second look after each hold** (R8). `go_back`, `delete`, `delete_page_only`, the clean-up's `thin` and `trim_big` (`cleanup.rs:280, 348`) and a second share read the
  page again once they hold; if it is elsewhere they let go and hold the new one. Tests: each pair of TA-R8 in both orders; a caller that hangs up.
- [x] `TA-1.13` **Who waited in the old line** (R9). A press: `admit` (`app_call.rs:636`) sees after its turn that the page moved, gives the turn back, waits in the new line with the time left,
  and moves its call row's `space_id` (pattern: `move_app_call_to_version`). An open: `in_the_turn` answers "moved" and `looked` goes on in the new line with the same `until`.
  Tests: each held across the step: no machine in the old workspace, one history entry, never more than its time.
- [x] `TA-1.14` **What a stop leaves** (R7). At a start and in the daily clean-up, under the hold: a `page-` list goes when no page **of that workspace** uses it, also old lists after a
  move; a workspace folder of a move that never got its row goes too. Tests: `data_sets::test_node` and the five stops of TA-R7, each version of page and data read after each.
- [x] `TA-1.15` **Nothing else changes** (R13). Tests only: address, versions, history, going back, deleting the data, pin, unpin, template and its copy, before and after.

**Traps**
1. `durably` answers an error: read where the page is. In the place: sync again and go on, answer 200. In the old one: refuse, and leave the copied lists to TA-1.14. Never undo.
2. Old lists don't go right after the step: a reader that began before it would get a 503.
3. Never write a list again from its parts: it holds the old workspace's id, and its name is its checksum.
4. `drop_rows_of_space` (`suspend.rs:1461`) also deletes files. Inside a commit that fails, the machine would be gone. Split rows and files.
5. TA-1.14 must not touch a list of a publish that is going on: only under the hold, and `sweep_orphan_manifests` keeps its rule for a store that is not whole (`reconcile.rs:254`).
6. `Held` keeps a `Turn` today; let it keep a `Turn` or a `Hold`. Dropping must free the guard and the lock before the line.
7. A share that waits must not start the move after its 15 s: the time covers the line and the ending run together, as the spec's row says.

**T3:** `cargo test -p vam-orchestrator --lib -- app_move app_place page_data app_queue app_call app_open page_share api::pages page_publish::tests::in_line data_sets cleanup suspend`.
Scenarios: the ten marked W3.

### W4: the old workspace, deleting and cleaning (PR 2)
- [x] `TA-1.16` **Deleting a moved app** (R15). `carry_out` (`page_data.rs:591`) works on the place as it is. After its last step: the place's row, sessions and folder. The link stays until TA-1.19
  lets it go (question 1). The clean-up finds a place whose page is gone, so a stop at any step, and an app without data, end the same way. Tests: a stop at each `Step`.
- [x] `TA-1.17` **A start from an old save** (R17). `folders_outside_head` stays as it is for new saves. For a **base** list from before the move, the linked `data` folder is left out too:
  a turn's save, a snapshot, and HEAD put back from a snapshot (`manager.rs` `restore_head_from_snapshot_if_missing_at`; `vam-storage/src/workspace.rs:150, 1844`). Finished marks older than
  the link no longer count for its folder (fact 9). Tests: each kind of save; a `data/app.db` written after the move is kept and never reaches the app.
- [x] `TA-1.18` **Background jobs** (R19). `hidden_folders` (`data_sets/copying.rs:66`) also names linked folders whose `made_at` is not before the job's copy. Tests: a copy from before the move,
  reviewed and applied after it; one made after it keeps its own `data/` files.
- [x] `TA-1.19` **Old saves** (R18). `cleanup.rs:249` `spaces()` adds linked workspaces and their background copies; `cleanup/copies.rs:208` `apps()` adds the linked app, only for lists
  from before the move. Sound history: 30 days. Data or app deleted since: the next pass. The link goes when its app is gone or no such save is left, and never before.
  Tests: 30 days, a damaged history, a save after the move, another app at the same path, a deleted app.
  Built so: a link goes only once no such save is left **and** the app is gone or the old workspace is deleted or emptied. While both live it stays, because TA-R16 and phase 5 find
  the old folder by it. A move is written in a later second than the one its link names, so no save from after it counts as one from before.
- [x] `TA-1.20` **The old workspace goes** (R20). `app_retention.rs:199, 215` and `removing.rs` work by `space_id`, so the app stays; also clear the moved page's `origin_thread_id` and
  `refresh_thread_id` through the link. Links go after trees and copies. Tests: by a person, idle, a background copy that outlives it, a stop halfway, then open and press.

**Traps**
1. Don't write a `data_removals` mark for the old workspace: `marked_folders` would cut the agent's own later files there for ever.
2. A pass deletes a save only after it has read the app's history in full; "can't be read" keeps the save (as `fate` does). For a linked app the history is under the page id, not the workspace.
3. The page is gone and the link is there: that is "deleted", not "unknown". The page is there and not in its place: that can't be, so keep everything and log it.
4. A save may hold two apps' data. Judge each folder alone, as today.

**T4:** `cargo test -p vam-orchestrator --lib -- app_place app_move cleanup data_sets page_data background app_retention manager::tests suspend`; `cargo test -p vam-storage --lib --
workspace`. Scenarios: the three marked W4, and the existing ones about deleting and background jobs in the CI line.

### W5: two refusals and the papers (PR 2)
- [x] `TA-1.21` **Publishing from the old folder** (R16). `page_publish.rs:1407` `run`, right after the run's context: `app_place::moved_away(space, path)`; the words of TA-R16. It joins `pages`,
  so after the app is deleted the folder may publish again. Tests: nothing stored, no second page; another folder; a page of another kind in the same folder is not refused.
- [x] `TA-1.22` **Refreshing a pin** (R23). `api/pin_refresh.rs:162`, beside the Inbox check, before any run, thread or claim. Test: 422, no run, the hourly count unchanged.
- [x] `TA-1.23` **Papers** (R1, 3, 4, 5, 14, 16, 23). `docs/api/openapi.yaml` (`:1451` on, the errors; `:13059`, `spaceId`), generated types, `AGENTS.md:135`; the row of "Spec changes" in AR-R3, SL-R19, AP-R13,
  AP-R22, FA-R43, FA-R150, FA-R46, FA-R159, FA-R30, DB-R17, DS-R251, DS-R326 and DS-R417's files; statuses in the spec; this tracker.

  Built so: the publish of a background copy of the old workspace is refused too, so that a job makes no second app for the folder either.

**T5:** `cargo test -p vam-orchestrator --lib -- page_publish pin_refresh app_place`; `npm run check:gen` in `sdk/typescript`. Scenarios: the two marked W5.

### W6: copies and restore (PR 3)
- [x] `TA-1.24` **The mark** (R24). `vam-storage/src/copy_format/lists.rs:70` `WorkspaceFacts`: one optional field, `default` and left out when empty, so other apps' lists keep their checksum;
  the format number stays 1. `copies/facts.rs:164` sets it and names no agent for a place. Tests: a list with and without it, one from before; the round after the move sends a new list.
- [x] `TA-1.25` **The restore** (R24, R25). `restore/switch.rs:378` `workspace`: with the mark, a row as TA-1.3 makes it (agent and App empty, `app_place_of` set); without it, as today. Tests: after
  the restore and one more start still no agent and no App; a list from before the share makes the old workspace, audience `owner`.
- [x] `TA-1.26` **Papers** (R24). DS-R616's row in the data-sets spec, statuses, this tracker.

**Traps**
1. `workspace_in` takes the page's agent when the workspace has none; for a place that would bring an agent back.
2. A restore brings no link (spec, notes): the clean-up must do without one.

  Built so: the list's agent entry stays the page's agent, as for any app (DS-R618): the restored page keeps it, and an outside action needs it. The place's row has no agent. The restore also
  writes no files into a place, which had only the lists of its versions.

**T6:** `cargo test -p vam-storage --lib -- copy_format`; `cargo test -p vam-orchestrator --lib -- copies restore app_place`. Scenarios: the CI line of PR 3.

### Risks, in order
1. **A stop or an unsure commit in the middle of the move** (R6, R7): the step lands but its lists are not on the disk, or the answer says no and the app has moved. TA-1.9 forces lists
   first; TA-1.10 has one commit and looks again after an error; TA-1.14 tests five stops.
2. **The wrong line after the move** (R8, R9): a delete, going back, a press, an open or the clean-up holds the old workspace and changes the app in the new one, beside a press there.
   TA-1.12 and 1.13; lock order above, and never two workspaces at once.
3. **Someone still reaches a place** (R21, R22): session routes by id, restore from a snapshot, raw SQL, `bind_space_agent`, or an agent filled in at a start or a restore. TA-1.4 to 1.6, 1.25.
4. **Old saves** (R17 to R19): taken for new ones, deleted data comes back; new ones taken for old, an agent's files go; or the only sound copy of a damaged history is deleted.
5. **An app without data** in a place has no folder on the machine (fact 7). TA-1.8.

### Open questions
| No | Question | Default | Changes behaviour, a route, a code, a format or a decision? |
|---|---|---|---|
| 1 | TA-R15 deletes the link with the app, TA-R18 needs it to find old saves | The link stays until the clean-up finds no old save, then it goes | No, a reading |
| 2 | When do the old lists go after a move? | At the next start or daily clean-up, not at once | No |
| 3 | The old workspace is deleted while the moved app's history is damaged and an old save is the only sound copy. The spec is silent | Delete as asked; the person sees no extra warning | **Yes, behaviour.** Roshan 2026-12-30 08:44Z: yes to the default |
| 4 | Another app of the workspace has an outside action that waits for a yes when the owner shares | Its machine ends, as with going back or deleting today | No |
| 5 | A session in a place, asked for by its id by the app's owner | 404, as for everybody | No (TA-R22) |
| 6 | An older VAM restores a new copy | It ignores the mark and makes a visible workspace. The format number stays 1 | No: the field was approved (spec, question 4) |
| 7 | `POST /v1/sessions/restore` doesn't check the snapshot's owner, for any workspace | Close it for places here; an own fix on `main` for the rest | **Yes, a route outside this phase.** Roshan 2026-12-30 08:44Z: yes to the default, the wider fix is made in its own lane |

### Coverage
R1: 1.10, 1.11. R2: 1.7. R3, R4: 1.11. R5: 1.10. R6: 1.3, 1.9, 1.10. R7: 1.14. R8: 1.12. R9: 1.13. R10: 1.11. R11: 1.7. R12: 1.3, 1.8. R13: 1.15. R14: 1.5. R15: 1.16. R16: 1.21.
R17: 1.17. R18: 1.19. R19: 1.18. R20: 1.20. R21: 1.5, 1.6. R22: 1.1, 1.4, 1.6. R23: 1.22. R24: 1.3, 1.24, 1.25. R25: 1.25. All 25 have an item, and every item names a requirement.

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-30 | 1 | W1 to W5: the 17 scenarios and the `place-of-app` step; an app's own place; the move on the first share; deleting, old saves and the old workspace; the refusals of a publish from the old folder and of a pin refresh; the papers. W6 (copies and restore) is left. Scoreboard: 15 of the new scenarios green, 2 pending (W6); fix cycles and wall time not recorded |
| 2026-12-30 | 1 | W6: the mark of an app's own place in its list, the restore that makes the place again, the papers. Scoreboard: all 17 new scenarios green; fix cycles and wall time not recorded |
| 2026-12-30 | 1 | Verified, with the last review points: the report of a restore for an app in its own place, the missing tests and the spec changes found in the build. Pull requests 632 and 635; waves 3 to 6 are in one pull request. Scoreboard: all 17 new scenarios green; fix cycles and wall time not recorded |
