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
- [x] 2, levels: built and verified (`2-levels.md`). TA-R48 met by phase 6 (`:person`).
- [x] 4, your agent uses shared apps: built 2026-12-31 (`4-agents-use-shared-apps.md`), security review done.
- [ ] 5, change a shared app: planned 2026-12-31 (`5-change-a-shared-app.md`), breakdown below.
- [x] 7, pass a shared app on: built 2026-12-31 (`7-owners.md`); the review of its own is not done yet.
- [ ] 3 to 9: see section 8 of the design.

The lane is not released before phase 5: until then no agent can change a shared app.

**Next step:** phase 5, change a shared app: W1.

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

## Phase 2 breakdown

**Approved by Roshan 2026-12-30 18:58Z**, with two pull requests (question 1). Written 2026-12-30 against `62c41fdb`. The contract is `spec/features/team-apps/2-levels.md`; nothing here adds to it. All is read in code; nothing was
built or run for this plan. **Benchmark delta:** none. Files without a crate are in `crates/vam-orchestrator/src/`. A wave's agent reads this head, "Decided for all waves", its own
part, "Rules for every wave" of phase 1, and in the spec the TA-R ids named there with tables A to D.

### Facts checked in code
**Fits the spec's notes:** `may_press` (`app_call.rs:372`) gives the owner to all callers; `begin` (`:219`) writes the row and finds the old key before the gate; `replay` (`:277`) gives a stored
answer without a check; `set_page_audience_in` runs in the move's commit too (`app_move.rs`, `write_step`).

**Beside the spec's notes**
1. `release_key` exists (`page_calls.rs:273`). A refusal that must free its key sets it; `refuse` (`app_call.rs:239`) always says `false` today.
2. `replay` starts over when the first press freed its key, at most 3 times. So a retry behind a refused press meets the gate again by itself.
3. A press that waited goes to `published_since` with the page read at its turn (`app_call.rs:674`). The check of TA-R45 belongs there, for every press, before the version is compared.
4. `save_held` (`data_sets/saving.rs:169`) can add a version to the history and still answer an error, when the note after it fails. The next save then finds "nothing changed". A number that
   goes up only on a good answer would hide that change until VAM starts again.
5. `record` (`notifications.rs:755`) counts an open notice up and makes no new one. So "a new one in place of any old one" (TA-R60) needs the old one resolved first, as
   `record_app_data_not_saved` does.
6. `data_sets/tests.rs:349` inserts a row by position, and `pages.rs:1228` lists the columns of `page_audience_users`: both change with the new columns.
7. The daily clean-up also takes a call's turn (`cleanup.rs:344`), and so does going back and deleting (`page_data/turn.rs:303`).
8. Closing an account ends its keys, sessions and schedules (`users.rs:1011`). Nothing there touches pages, places or machines of apps.
9. `page_access` has two callers, `GET /v1/pages/{id}` and the assets (`api/pages.rs:117`). The asset route says 404 for every app after the check.
10. **`main` has PR 630, the lane has not.** One conflict, in `manager.rs`. `load_snapshot_for_owner` (`session.rs`) asks `load_session_for_owner` and `get_space`, which both hide a place in the
    lane, so its answer is already that of an unknown snapshot. The check in `handle_restore_session` can go when a test shows this.

### Scenario delta
The 11 new ones are in the spec's table, `needs: process`, landed `status: pending` with `expectFail: { step, class: product }`. "Snacks" is the app of `a-shared-app-is-not-open-to-colleagues-yet`.

| Scenario | Proves (TA-R) | Red today at | Green in |
|---|---|---|---|
| `sharing-an-app-takes-a-level-for-each-person` | 40, 41 | the first share: 400 | W2 |
| `a-person-with-look-opens-but-cannot-press` | 47, 49 | the first share | W3 |
| `the-whole-company-has-a-level-and-named-people-a-higher-one` | 43, 44 | the first share | W3 |
| `someone-without-access-cannot-tell-that-an-app-exists` | 46 | the press: 403, not 404 | W3 |
| `a-removed-person-is-refused-at-the-next-click` | 45, 46, 60 | the first share | W4 |
| `a-colleague-opens-and-presses-a-shared-app` | 47, 48, 50 | the first share | W4 |
| `only-the-owner-manages-a-shared-app` | 51 | the first share | W4 |
| `an-app-shared-with-you-is-in-your-list` | 52 | the first share | W4 |
| `a-shared-app-works-after-its-owners-account-is-closed` | 53 | the first share | W4 |
| `an-open-app-hears-of-a-change-and-wakes-no-machine` | 54, 55 | the first share | W5 |
| `a-colleague-is-told-once-that-an-app-was-shared` | 59, 60 | the first share | W7 |

Changed: the bodies of the TA1 scenarios that share an app, in W2. `a-shared-app-is-not-open-to-colleagues-yet` goes, and the three with `owner_only` get 404, in W3 (approved, question 2 of the spec).
`a-moved-app-comes-back-...` gets its colleague in W7. TA-R42 has existing scenarios; TA-R56, 57 and 58 have unit tests only, as the spec says.

### Waves
One after the other in one worktree, each in a fresh agent.

| Wave | Items | Model, effort | Why | Depends on | Size | Status |
|---|---|---|---|---|---|---|
| **PR 1** W1 | 2.1, 2.2 | Sonnet medium | One small merge with a check to prove; 11 scenarios after a pattern | none | M, 900, mostly YAML | [x] |
| W2 | 2.3 to 2.5 | Sonnet high | Security: who has which level | W1 | M, 700 | [x] |
| W3 | 2.6 to 2.9 | Sonnet high | Security: each press and open is checked, also after a wait | W2 | L, 900 | [x] |
| W4 | 2.10 to 2.12 | Sonnet medium | What a colleague reads, after an existing pattern, and the papers | W3 | M, 700 | [x] |
| **PR 2** W5 | 2.13, 2.14 | Sonnet medium | One number, raised in few places | PR 1 | M, 500 | [x] |
| W6 | 2.15, 2.16 | Sonnet high | Many people at once: a mistake shows old data or lets the line hang | W5 | M, 800 | [x] |
| W7 | 2.17 to 2.20 | Sonnet medium | One notice, two optional fields, the papers | W6 | M, 700 | [x] |

The spec's "Delivery" says three pull requests. Two save one full test run (35 to 40 minutes), and the security part still stands alone in PR 1. No Haiku wave, as in phase 1.

**Reviews**, read-only, Sonnet high, one per pull request against the spec. PR 1 is the security review: the order of checks on every route of table A, each row of TA-R45, and that no answer differs
between "no access" and "no page". The thread reads `page_access`, the gate and the replay itself. PR 2: every place that saves data, when a shared answer counts, the line, and the notice.

**CI lines** (nothing runs on lane pull requests; the body also says what ran and what did not):
- PR 1: `CI: scenarios=` the 9 of W2 to W4, the TA1 scenarios that share an app, the three changed ones, the eight that the spec says must stay green, and
  `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,opening-an-app-wakes-it-and-shows-the-newest-data,opening-an-app-while-its-agent-works-uses-that-machine lane=yes`
- PR 2: `CI: scenarios=` the 2 of W5 and W7, the 4 of PR 1 that open or press, `a-moved-app-comes-back-in-its-own-place-after-a-restore,a-copy-from-before-the-first-share-brings-the-app-back-private,copies-go-on-after-a-restore-and-the-old-ones-go,the-owner-goes-back-in-the-data-of-a-moved-app,going-back-works-for-an-app-made-of-files,a-failed-save-tells-the-owner-once`

**Once per pull request, by one Sonnet agent of its own and not by a wave agent:** what phase 1 lists under "Once per pull request". **Not run until the release:** `vam-orchestrator`'s
integration tests, a microVM, many people on a real node (phase 9).

### Decided for all waves
- **Stored.** `pages.org_level TEXT`, `page_audience_users.level TEXT`, both NULL for old rows, no default. An unknown word reads as no level. `data_sets.change_no INTEGER NOT NULL DEFAULT 1`.
- **One function gives the level**, in `page_share.rs`: `page_access` answers `Access::Viewer(page, Option<Level>)`, and `Level` is ordered `Look < Use < Change`. An app without a level is `None`, as
  a missing page. No route reads `page.audience` or the two columns by itself to let someone in.
- **"Without access" is `page_access` = `None`.** Someone who may read a shared document and presses in it keeps today's 403 `owner_only`: they know the page (TA-R46 speaks of people without access).
- **Order on a route:** the body as today (it says nothing about the page), then access, then the level, then everything else.
- **The caller and the owner are two values** in `CallContext` and `OpenJob`. The owner is for the machine (`SessionNeed.owner`), the caller for rate, name, history and row. No field is called just "user".
- **What VAM does by itself in a place** (the clean-up) waits in the line as one of the 30 and belongs to no person. The owner's going back and deleting count for the owner.
- **`shared=true` with `spaceId`** gives an empty list: a shared app names no workspace. With a `kind` other than `app`, empty too.
- **A change number that can't be written** is tried once more and then logged. The save stands, and the person gets their answer.

### W1: main and the scenarios (PR 1)
- [x] `TA-2.1` **Main into the lane.** Merge `origin/main` (merge commit). In `manager.rs` take main's `load_snapshot_meta`. Drop the lane's check in `handle_restore_session` only if a unit test shows
  that `load_snapshot_for_owner` answers a place's snapshot, for the app's owner too, exactly as an unknown one, with no session row left; else move it into that function. `create_snapshot` of a
  session in a place stays "not found". Tests: both, and the existing ones of TA-1.6 and of PR 630.
- [x] `TA-2.2` **The 11 scenarios**, pending. What each shows is in the spec's table.

**Traps**
1. The old-key check in `a-removed-person-...` needs the same body and key as the first press.
2. `a-shared-app-works-after-...`: the owner is an `org-member` and builds with an agent that is not theirs. Close the account as `a-bad-audience-is-refused` does.
3. `someone-without-access-...` compares two answers: write out the full fields for the real id and for the id that doesn't exist.

**T1:** `cargo test -p vam-orchestrator --lib -- session app_place snapshot`; `cargo run -p vam-e2e -- check`. Scenarios: the 11, once, red at the named step.

### W2: levels (PR 1)
- [x] `TA-2.3` **Stored levels** (R40, R42, R43). The two columns with `add_column_if_missing`; `set_page_audience_in` takes people with an optional level and an `orgLevel`, and writes named rows for `org` too
  when the page is an app. `share` (`app_move.rs`) carries them through both ways. Tests: a database of phase 1 opens and gives nobody a level; the move and a later change store the same.
- [x] `TA-2.4` **The check** (R43, R44, R53). `page_access`: for an app, only in a place, the higher of the named level and `orgLevel`; `orgLevel` only while the switch is on; the owner's closed
  account doesn't matter for an app in a place. Tests: a table with a row for each case of R43 and R44.
- [x] `TA-2.5` **The audience route** (R40, R41, R42). `parse_audience` gets the page: `people` and `orgLevel` for an app, `userIds` for all others, unknown fields refused for an app only. The order of R41. `audience_body` with
  levels. Tests: each row of the body table, each pair of refusals in order, 50 and 51 people. The bodies of the TA1 scenarios.

**Traps**
1. An old app (`page.json`) gets the app's body rules first and `old_format` after (R41).
2. The rows of `org` must not open a document: `page_access` for other pages keeps its old arms.
3. `{"audience":"owner","orgLevel":null}`: "left out" means left out. Null is 400.

**T2:** `cargo test -p vam-orchestrator --lib -- page_share app_move api::pages pages::`. Scenarios: the one of W2, the TA1 ones that share.

### W3: every press and open (PR 1)
- [x] `TA-2.6` **The door** (R46, R49). A check before `begin`: no access gives 404 and no row; "look" gives 403 and a refused row without its key. The same 404 in `post_open`, `put_template` and
  `post_start` (`api/page_actions.rs`), before the kind of page. Tests: every route for an app, an old app, a document and no page, byte for byte the same.
- [x] `TA-2.7` **The caller is not the owner** (R47, R48). `may_press` lets a level in and gives both. Rate, opens, name, the history's `who` and the row take the caller. Tests: 31 presses of one
  person beside one of the owner; the name in the app; the id in the history.
- [x] `TA-2.8` **Checked again** (R45). At its turn for every press, not only after a move; in `in_the_turn` for an open; in `replay` right before the stored answer. A refusal there frees the key. Tests: each row of
  the table of R45, with the switch off and with the account closed while a press waits.
- [x] `TA-2.9` **The scenarios that change** (R46): one goes, three say 404.

**Traps**
1. The agent's way (`use_app`) calls neither `handle` nor the door. It must stay as it is: no agent gets into a place (phase 4).
2. "Look" is refused before the key is looked at, so also a press without a key gets 403 and not 400.
3. A press that already runs ends and answers, also after its person was removed.
4. Don't read the level once and carry it along: every check asks the store.

**T3:** `cargo test -p vam-orchestrator --lib -- app_call app_open app_place page_share api::page_calls api::page_actions api::pages use_app outside_action`. Scenarios: the four of W2 and W3, the three changed.

### W4: what a colleague sees, and the papers (PR 1)
- [x] `TA-2.10` **Reading** (R50, R51). `get_page` for a viewer of an app: table B, read counted, no reason when it can't be drawn, `dataVersion` and older versions 404. Tests: each row of tables A and B.
- [x] `TA-2.11` **The list** (R52, R53). `GET /v1/pages?shared=true`: the access rule in SQL, so that a page of 50 is full. Tests: paging with apps without access between; the same answer as `page_access` for a
  set of apps with every kind of audience, so that the two can't drift apart.
- [x] `TA-2.12` **Papers** (R40 to R53). `docs/api/openapi.yaml`, the types made from it, the two new codes in `sdk/typescript/src/errors.ts`, `AGENTS.md`, the row in each other spec named in "Spec changes",
  statuses, this tracker.

**Traps**
1. `originThreadId` goes only for apps; other pages keep it.
2. `version.files` holds the names of the app's source files: left out, not empty.

**T4:** `cargo test -p vam-orchestrator --lib -- api::pages page_share pages::`; `npm run check:gen` and the tests in `sdk/typescript`. Scenarios: the CI line of PR 1.

### W5: anything new? (PR 2)
- [x] `TA-2.13` **`change_no`** (R54). The column; one function that raises it; called in `save_held` right after the history has the version, whatever fails after that (fact 4), in `go_back_locked` and
  `carry_out`; all rows once in `run_startup_reconciliation`, before a request is served; the seconds of the restore in `restore/switch.rs`. Tests: each row of table C, and a stop between the save and the number.
- [x] `TA-2.14` **`?since=`** (R55). In `get_page`, right after the access check and before all else. Tests: bad values, with `version` and `dataVersion`, a document, an app without data (0), nothing written.

**Traps**
1. A delete finished after a stop finds the data already gone. The number has gone up at the start, so it need not again; it must have gone up in one of the two.
2. Someone without access gets 404 also for a bad `since`.
3. A stay and `?since=` are two things: `?since=` never touches `app_use`.

**T5:** `cargo test -p vam-orchestrator --lib -- data_sets page_data api::pages reconcile restore`. Scenario: the one of W5.

### W6: one answer, and the line (PR 2)
- [x] `TA-2.15` **The line of a place** (R58). `call_turn` gets who waits and the rules of the place: 30, 4 for each person, one more of both behind an open, and an end 15 s after joining or after the
  open that ran, whichever is later. A workspace keeps its rules to the letter. A press that moves on after a move keeps what is left of its time. Tests: the list in the spec.
- [x] `TA-2.16` **The shared answer** (R56, R57). The data of the last good look lives in the place's slot in `app_queue.rs`, put there while the open still has its turn. Whoever takes the turn and is no open drops
  it in the same step, under the same lock. An open looks for it before it waits and each time it wakes, asks for access right before it answers, and checks version and age. Tests: 50 opens make one look; each reason of
  R57 alone; one removed person among the 50.

  **The key.** What is kept is found by a key of its own type, `ScreenKey`, not only by the place. Today it has one value, because an app has one screen. Apps with many screens (the lane full-apps) will put
  the screen and its values in it. So the slot holds a small map from key to answer, and whoever takes the turn drops all of it. No other change for them here.

**Traps**
1. An open that waits must not take the machine's turn only to find the shared answer.
2. The age counts from the start of the look, not from its end.
3. `Hold`, `RunStartGuard` and `try_idle_turn` drop the answer too. `Block::new` alone does not: nothing has changed yet.
4. A slot that nobody holds may be thrown out of the map (`:slot`, over 1,024 places). The answer goes with it, which is fine.
5. A waiter whose person has 4 waiting is refused at once, while others still get in.

**T6:** `cargo test -p vam-orchestrator --lib -- app_queue app_open app_call app_idle page_data::turn cleanup`. Scenarios: the four of PR 1 that open or press.

### W7: the notice, copies, papers (PR 2)
- [x] `TA-2.17` **`app.shared`** (R59, R60). A new `Kind`, `info`; written in `set_page_audience_in`, which reads first who had a level by name. An open old one is resolved before a new one. Cleared when a save ends the
  person's access, and in `delete_page_rows`. `vam-e2e`'s list of notices. Tests: the list in R59; from `users` to `org` with the person dropped from the names: access stays, so does the notice.
- [x] `TA-2.18` **Copies** (R61). `PageFacts` (`vam-storage/src/copy_format/lists.rs`): `orgLevel` and the levels by person, left out when empty, format number 1. `copies/facts.rs:134`: the named people with `org` too.
  Tests: lists with and without; other apps' lists keep their checksum; a new level alone sends a new list.
- [x] `TA-2.19` **Restore** (R61). `restore/switch.rs:463` writes the levels, sends no notice, and a list without them opens nothing. The changed scenario.
- [x] `TA-2.20` **Papers** (R54 to R61). `openapi.yaml`, `docs/src/content/docs/orchestrator/notifications.md`, `e2e/docs-features.yaml`, statuses, this tracker, and the whole-phase review.

**Traps**
1. `NewNotification` wants an agent's label. It stays empty here: no agent is named. Look what a mail then writes as sender (`notify_delivery.rs:1368`).
2. The title of an app was written by an agent: one line and cut, as for `app_data.not_saved` in a place.
3. `agent_of` (`copies/facts.rs:226`) takes all people for `org`. The named ones are among them already.

  Note for the release: data with change files not yet run answers a going back 503 `app_data_unavailable`. Older guest images ignore `no_values`, so the image and the daemon ship together. TA-R137 stays pending until W8 (`:approvers`).

**T7:** `cargo test -p vam-orchestrator --lib -- notifications notify_delivery page_share app_move copies restore`; `cargo test -p vam-storage --lib -- copy_format`; `cargo test -p vam-e2e --lib`. Scenarios: the CI line of PR 2.

### Found in W1
- `load_snapshot_for_owner` answers a place's snapshot as an unknown one; the check in `handle_restore_session` is gone. A new caller of `manager.restore_session` must go through it.
- `a-removed-person-is-refused-at-the-next-click` doesn't look at the notice (R60). W7 adds that step. Adding a step is allowed, changing one is not.
- From the first red step on, no step of the 11 has run. A step that asks for something the spec doesn't say is reported, not edited. `an-open-app-hears-...` counts on version 3 being the move of the data.
- The reviews of both pull requests run on Opus (Roshan's coordinator, 2026-12-30); all waves stay on Sonnet.

### Risks, in order
1. **Someone gets in who should not** (R43, R45, R46): a stored answer to an old key, a press after a wait, a shared answer, or a route that reads the audience itself. One function, W3's table tests, the security review.
2. **An old screen** (R54, R56, R57): a change that raises no number, or a shared answer that outlives a press. The answer is dropped in the same step that gives the turn away; the number goes up also when the save then fails.
3. **The line hangs or is unfair** (R58): a waiter that is never woken, or one person who fills it. Tests with paused time; a workspace's line keeps all its tests unchanged.
4. **A colleague spends or signs as the owner** (R48): two named values, and a test for each of rate, name, history and row.

### Open questions
| No | Question | Default | Changes behaviour, a route, a code, a format or a decision? |
|---|---|---|---|
| 1 | Two pull requests in place of the three in the spec's "Delivery"? | Yes: one full test run less, and the security part still stands alone | No, only the delivery. Roshan 2026-12-30 18:58Z: yes |

### Coverage
R40, R41: 2.3, 2.5. R42: 2.3, 2.5. R43: 2.4. R44: 2.4. R45: 2.8. R46: 2.6, 2.9. R47, R48: 2.7. R49: 2.6. R50, R51: 2.10. R52: 2.11. R53: 2.4, 2.11. R54: 2.13. R55: 2.14. R56, R57: 2.16. R58: 2.15.
R59, R60: 2.17. R61: 2.13, 2.18, 2.19. All 22 have an item. TA-2.1 has no requirement of this phase: it brings in PR 630 and keeps TA-R22.

### Found in W2
- `level_not_allowed` is answered for every app body with a known `audience` and `orgLevel` `change`, whatever else is wrong in it.
- A person named before the levels has no `level` in the audience answer, and an `org` app from then has no `orgLevel`: both are optional in `openapi.yaml` (W4).
- Until W7 a copy holds no level and names nobody beside `org`, so a restored shared app is open to its owner alone.

### Found in W3
- **Closed 2026-12-30** (the step no longer asks for that code). `the-whole-company-has-a-level-...` stayed pending, red at `then.5`: it asks for `errorCode` `page_not_found` on `GET /v1/pages/{id}` of a person without access. That route's 404 for a
  page that doesn't exist has no `errorCode` (only with `dataVersion`), and the spec asks for none. All other steps pass (tried with that one field left out). `a-removed-person-...` (W4) asks the same.
- `app_call::let_in` is the check of a level on a press, an open, a stay and a replay; `may_press` calls it. W5's `?since=` and W6's shared answer need the same question.
- A retry that is refused right before the stored answer frees no key when the first press ran: else the same key could press twice. A press refused at its own turn frees its key.
- The core of an app made of files is told no name, for the owner either: the name (`CallContext.by`) reaches only the program of an old app, which can't be shared. `:person` is phase 6.
- TA-R2 in `1-own-place.md` still names the removed scenario (W4, papers).

### Found in W4
- **Closed 2026-12-30** (the step now asks for `press`). `only-the-owner-manages-a-shared-app` stayed pending, red at `then.14`: it wants `versions.0.cause` `moved_in` after a press and then the share. The move adds no data version when there is a history, so the newest stays `press` (as `sharing-an-app-moves-it-and-keeps-its-data-and-history` shows). Everything else in it passes (tried with that one field left out). TA-R51 stays pending with it.
- `GET /v1/pages/{id}` checks access once, before it draws. TA-R45 asks no second check for a read.

### Found in W5
- `?since=` asks `page_access` through `reach`, not `let_in`: every level may ask, and a refusal is the 404 of a missing page. A 204 has no body.
- `change_no` is raised by `raise_change_no` (`data_sets.rs`) alone, forced to disk. W6 and W7 add no save path. A new way to write a history must call it.
- A delete that fails after its history changed raises the number too (`carry_out`), as the history may be empty by then.
- `openapi.yaml` has no `since` yet (W7, TA-2.20).

### Found in W6
- A place's line is `place_turn`, a workspace's stays `call_turn`: the caller says which, by `is_app_place`. A new way to wait for an app that may be in a place (phase 4's agents) must use `place_turn` with the person.
- A press that moved keeps the time from its first join; behind an open in the new place its 15 s begin when the open ends (TA-R58).
- An admin's delete of an app's data waits as the admin's own, not the owner's.
- A kept answer is dropped by every turn that is no open, and by a run start. Code that changes a place's data without the turn would leave an old screen for 10 s.
- `openapi.yaml` still says that up to 4 wait (the description of the calls route): W7, TA-2.20.

### Found in W7
- The notice is written and closed in `set_page_audience_in`; "no access left" is read from what is stored, not from the org switch.
- `app.shared` alone leaves `agentUrn` and `agentLabel` out of the answer; other kinds with no agent keep the empty strings.
- The whole-phase review of TA-2.20 is the pull request's review, not a wave's.

## Phase 3 (VAM) breakdown

The contract is `spec/features/team-apps/3-pins-of-shared-apps.md` (TA-R70 to TA-R74). One small pull request.

- [x] W1, code: a colleague pins a shared app; two scenarios.
- [x] W2, docs: `openapi.yaml` and its types, the spec changes, statuses, this tracker.

## Phase 6 breakdown

Contract: `spec/features/team-apps/6-approvers-and-activity.md` (TA-R170 to R187), and TA-R48 of `2-levels.md`. Read in code at `f577ef1c`; line numbers are from that commit. `O/` = `crates/vam-orchestrator/src/`, `S/` = `crates/vam-spec/src/`.
Every wave agent reads: this head, "Decided for all waves", its own brief, "Rules for every wave" of phase 1, and only its TA-R ids in the spec.

### Facts checked in code

1. **The manifest keeps only `askFirst`** (`S/small_app.rs:374`): confirmed. `:approvers` needs its own field, else it is published as a free button.
2. `published_since` (`O/app_call/core_press.rs:343`) refuses a waiting press when a button "began to ask". If `:approvers` is stored with `askFirst: true`, an approver would hit that by mistake.
3. `at_the_door` (`O/app_call.rs:240`) is sync and reads no manifest. The mark needs the published version's manifest, which is an async file read.
4. **A refused press stores an unchecked action name** of up to 128 characters (`page_calls.rs:305`), from anyone with a level, "look" too. The activity list would show it: a way around the "[secret]" step and into the owner's screen.
5. A replay that finds its row gone answers 503 (`replay`, `:393`), and the agent's press then says "may have saved" (`use_app/press.rs`, end of `run_press`). Both matter once refused rows are left out (R172).
6. `forward` (`app_call.rs:1419`) is the one way to the machine for a person and for an agent: the one place for R182.
7. The search for secrets of the live text (`O/live_reply.rs:564`, `hash_rows` `:422`) is the pattern R183 needs, but it reads only the company's and one person's secrets. R183 wants everybody's.
8. `chores.rs:570` `looks_like_a_key` knows key shapes but only says yes or no.
9. **There is no `published_by` or `made_from`** in `page_versions`: they come with phase 5. Versions name a run, and a run its owner. Only 20 versions are kept (`pages.rs:363`).
10. **The data history is a file of its own**, so `data_went_back` can't be in the same commit as the change (R186). Deleting begins with a mark in VAM's database, and that mark can be taken back (`take_back_removal`).
11. A row doesn't say "may have been saved": a time-out that undid everything and a broken link can have the same code. The stored answer, which has the words, is gone after 24 h. `result: unknown` needs a field.
12. Display names can't hold line breaks or text-direction signs, and login names no spaces or brackets (`users.rs:1601, 1647`), so `Name (login)` can't be faked. Two people may share a display name.
13. `agent_display_name` can be set by who starts a run (`run_context.rs:253`: only filled when missing). The name for `try_app` must not be made that way.
14. The database has `secure_delete` on. `forget_calls_in` (`page_calls.rs:865`) runs in the first commit of a data delete, `delete_page_rows` (`pages.rs:168`) in the last of an app delete.

### Scenario delta

All six are new, `needs: process`, landed `status: pending` with `expectFail: { step, class: product }`. Base: the snack app of `a-colleague-opens-and-presses-a-shared-app`. What each shows is in the spec's table.

| Scenario | Proves (TA-R) | Red today at | Green in |
|---|---|---|---|
| `only-approvers-press-an-approvers-only-button` | 170, 171, 176, 177 | the publish: `:approvers` is no mark | W4 |
| `an-agent-never-presses-an-approvers-only-button` | 173, 174 | the publish (the test before it fails) | W4 |
| `a-button-saves-who-pressed-it` | 179, 180, 181, 48 | the publish: `:person` isn't declared | W2 |
| `the-owner-sees-who-did-what` | 172, 182, 185, 186, 187 | `typedValuesNote` is missing | W6 |
| `a-secret-that-was-typed-is-not-kept` | 183 | the activity: 404 | W6 |
| `what-people-typed-goes-with-the-data` | 182, 184 | the activity: 404 | W6 |

R175 and R178 have unit tests only, as the spec says. No scenario changes or goes. **Benchmark delta:** none.

### Waves

One pull request into `feat/team-apps`, one worktree, waves one after the other, each a fresh agent.

| Wave | Items | Model, effort | Why | Depends on | Status |
|---|---|---|---|---|---|
| W0 | 6.1 the six scenarios | Sonnet low | Follows a pattern (playbook's row for wave 0) | none | [x] |
| W1 | 6.2 mark, 6.3 manifest, 6.4 drawn mark | Sonnet medium | Three crates, a field in a stored format | W0 | [x] |
| W2 | 6.5 `:person` in the files, 6.6 filled in, 6.7 in tests | Sonnet medium | Reader, core, host and guest | W1 | [x] |
| W3 | 6.8 stored and shown, 6.9 copies | Sonnet medium | A column, two routes, the copy format | W1, **TA2's W5 to W7 merged** | [x] |
| W4 | 6.10 the check, 6.11 the limit, 6.12 agents | Sonnet **high** | Security: decides who may approve | W3 | [x] |
| W5 | 6.13 keeping, 6.14 hiding secrets, 6.15 deleting, 6.16 the note | Sonnet **high** | Security: secrets and people's words | W4 | [x] |
| W6 | 6.17 events, 6.18 the list | Sonnet medium | A new route and table; the review reads it | W5 | [x] |
| W7 | 6.19 papers | Sonnet low | Docs, types, statuses | W6 | [x] |

No Haiku wave: the only mechanical part (types made from `openapi.yaml`) is one command in W7. No Opus.
**Can start now:** W0 to W2. They touch none of TA2's open files. W3 waits for TA2's second pull request, because it changes the same function (`set_page_audience_in`, W7 of TA2) and the same copy fields.

**Once, before the merge, by one Sonnet agent and not by a wave** (tracker, "Once per pull request"): `cargo test --lib` of `vam-spec`, `vam-app`, `vam-page`, `vam-runtime`, `vam-storage`, `vam-orchestrator` (35 to 40 minutes); clippy with `cargo +1.97.0 clippy -p <crate> --all-targets -- -D warnings`; `cargo fmt --all --check`; `npm run check:gen` and `npm test` in `sdk/typescript`;
`scripts/e2e/run.sh --scenarios` with the six and: `a-colleague-opens-and-presses-a-shared-app,a-person-with-look-opens-but-cannot-press,a-removed-person-is-refused-at-the-next-click,sharing-an-app-takes-a-level-for-each-person,only-the-owner-manages-a-shared-app,a-colleague-is-told-once-that-an-app-was-shared,an-agent-uses-an-app-made-of-files,an-agent-tests-an-app-made-of-files-with-made-up-data,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,the-owner-goes-back-in-the-data-of-a-moved-app,deleting-a-moved-app-leaves-nothing-on-the-disk,a-moved-app-comes-back-in-its-own-place-after-a-restore`.
Not run until the release, and named so in the pull request: `vam-orchestrator`'s integration tests, a microVM.

### Decided for all waves

- **Manifest:** `actions.<name>.approversOnly: true`, only written for `:approvers`, next to `askFirst: true` (an older reader then at least asks). `AppManifest::approvers_only(action)` is the only reader; a value that is there and isn't `false` counts as yes.
- **Who may press it** is one function, `may_press_marked(store, page, caller, manifest, action)`, called after the level check: the owner, or a row in `page_audience_users` with `approver = 1` **and** its own `level` `use` or `change`. The company's level never helps. Nothing is cached.
- **Stored:** `page_audience_users.approver INTEGER NOT NULL DEFAULT 0`. `Audience.people` becomes a list of a struct `Named { user_id, level, approver }`, not a longer tuple.
- **`app_values(call_id TEXT PRIMARY KEY, page_id TEXT NOT NULL, state TEXT NOT NULL, values_json TEXT, created_at INTEGER NOT NULL)`**, `state` = `kept`, `not_kept` or `gone`. Deleting empties `values_json` and sets `gone`; that is how the list knows `valuesGone`. The row itself goes with the app.
- **`app_told(page_id, user_id, at, PRIMARY KEY (page_id, user_id))`.**
- **`app_events(id INTEGER PRIMARY KEY AUTOINCREMENT, page_id TEXT NOT NULL, user_id TEXT NOT NULL, kind TEXT NOT NULL, detail TEXT NOT NULL, at INTEGER NOT NULL)`**, index `(page_id, at, id)`, seconds, `detail` a JSON object, in a new file `O/app_events.rs` with one `add_event_in(tx, page_id, user_id, kind, &detail)`. **Phase 7 uses exactly this.** Whoever is first makes the file; the second adds only its kinds. `CREATE TABLE IF NOT EXISTS` in both.
- **"Shared with anyone at that moment"** is one function in `page_share.rs`: the app is in its own place and at least one active person who isn't the owner has a level now (named, or by the company while its switch is on).
- **`typedValuesNote`** is a boolean for the owner, "use" and "change", and left out for "look". A press whose values were `not_kept` doesn't end the note.
- New code goes into new files where it can (`app_events.rs`, `app_values.rs`, `key_shapes.rs`, `api/page_activity.rs`), with one-line calls in the shared ones: TA2, TA3 and TA4 work there too.

### Rules

Those of phase 1 in the tracker ("Rules for every wave": the `export` line, never the full `--lib` of `vam-orchestrator`, never edit a `then`), and: pull the lane before each wave; commits with `Signed-off-by`, no AI lines (`AGENTS.md` §7); the spec wins over this plan; two failed fix cycles and you stop and report. At the end of each wave: `cargo fmt --all --check`, `cargo check --workspace`, the **T** line.

### Briefs

### W0: scenarios (Sonnet low)
- **6.1** The six files in `e2e/scenarios/`, pending. What each shows: the spec's table "Scenarios". Requirement ids in the first comment line.
- Read: `e2e/scenarios/a-colleague-opens-and-presses-a-shared-app.yaml` (copy it), `a-removed-person-is-refused-at-the-next-click.yaml` (old key), `an-agent-uses-an-app-made-of-files.yaml` (use_app steps), `a-secret-card-waits-for-the-right-secret.yaml` (a stored secret), `e2e/README.md` only for a step you miss.
- App: snack app plus `approve (id: integer) :approvers` whose SQL sets `approved_by = :person`. The secret scenario needs a free text value. `a-button-saves-...` uses a `:free` button with `:person`, so that it can go green in W2, before approvers can be picked (W3).
- Two colleagues: `org-member` twice (`as: asha`, `as: omar`). In `a-button-saves-...` a **colleague** presses, not only the owner: this is what TA-R48 lacks today.
- The list's JSON is in the spec under "Allowed routes" and in question 3 below.
- Traps: `went_back` can't be shown before phase 5, so use a second publish. A red publish shows as a failed tool answer, so put `expectFail` on the first request that needs the page. The agent scenario uses the owner's private app: phase 4 isn't there.
- Typed "looks like a key" text: one that the repository's secret scan allows (`.gitleaks.toml`), put together as other scenarios do.
- **T0:** `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --scenarios <the six>` once: each red at its named step, class `product`.

### W1: the mark (Sonnet medium). TA-R170, R175
- **6.2** `Mark::Approvers` in `S/app_files/mod.rs:108` and `header.rs:75-110`: exactly one of three, the three fault texts name all three.
- **6.3** `approversOnly` in `action_entry` (`S/small_app.rs:357`), `AppManifest::approvers_only` (beside `asks_first`, `S/app_manifest.rs:97`), and a check in `check_publish_rules` that it is a boolean.
- **6.4** The drawn mark `data-vam-approvers`: `Checked` (`S/blocks/mod.rs:101`) gets the marked actions from `page.json`; `button` (`render.rs:1809`) and `form` (`:1860`) write it; `DRAWN_DATA_ATTRS` (`crates/vam-page/src/rules.rs:72`) allows it for drawn pages only, value fixed.
- Look at the other places that match on the mark: `small_app.rs:450, 523` (they warn about free buttons; an approvers-only one with `confirm` is fine).
- Traps: a source document, a card and an `Html` block that write `data-vam-approvers` themselves must be refused (`html.rs:967`, `render.rs:2097`). Escape nothing by hand. The picture is the same for everybody: don't pass the reader in. Row buttons and menus go through `button` too: test one.
- The lane `feat/full-apps` changes `header.rs`, `mod.rs`, `small_app.rs`, `render.rs`: smallest possible edits, no moving of code.
- Tests: each mark and each pair; the manifest of each; the faults; the page source that forges the mark; the drawn page of a read, an open and a press (`app_call_page` and `app_open` tests).
- **T1:** `cargo test -p vam-spec --lib -- app_files small_app app_manifest blocks`; `cargo test -p vam-page --lib`; `cargo test -p vam-app --test check --test faults --test starter`; `cargo test -p vam-orchestrator --lib -- app_call_page app_open small_app`.

### W2: `:person` (Sonnet medium). TA-R179, R180, R181, R174, R48
- **6.5** Reader (`S/app_files/mod.rs:575-630`, `header.rs`): `:person` in an action needs no declaration; a value named `person` is a fault, as `here` is for a question; in a question, `tables.sql`, `sample.sql` or a change it stays a fault, with words that say only a button can use it. **Second lock:** `unknown_param` in `crates/vam-app/src/check.rs:237`.
- **6.6** `CoreAsk::Press` (`S/app_core.rs:123`) gets `person: Option<String>` with `serde(default)`. `vam-app/src/press.rs:88` binds it as text under the name `person`, never from `values`. The host fills it in `core_press::request`, from `ctx.caller` at its turn: `Asha Rao (asha)`, or `asha`. If the person can't be read: 503, nothing pressed.
- **6.7** `try_app` (`crates/vam-runtime/src/try_app/mod.rs:569`): the person of the run. The host puts it in a new run input that it **always overwrites** and that is in `HOST_INPUT_FIELDS` (`O/run_context.rs:31`). R174: a test that an approvers-only button runs there like any other.
- Traps: don't use `pressed_by_person` (`app_call.rs:115`): it gives an empty name when the read fails. An agent's press gives its **person**, not the agent. `:Person`, `@person` and `$person` stay faults. `{person}` in a message isn't in the spec: still a fault. The core must stop, and not bind null, when the name is missing.
- A press that sends `person` gets 400 `input_invalid` from `check_input` already: a test, for the person's and the agent's way.
- Tests: each fault; `Robert'); drop table--` as a display name is only text; somebody else's display name; an agent's press; an owner.
- **T2:** `cargo test -p vam-spec --lib -- app_files app_core app_input`; `cargo test -p vam-app`; `cargo test -p vam-runtime --lib -- try_app core_run`; `cargo test -p vam-orchestrator --lib -- app_call run_context use_app`. Scenario: `a-button-saves-who-pressed-it`.

### W3: picking approvers (Sonnet medium). TA-R176, R177, R178
- **6.8** The column (`O/pages.rs:147`), `Named`, `set_page_audience_in` (`O/page_share.rs:306`), `parse_app_audience` (`O/api/pages.rs:790`: `approver` true or false, left out is false, `null` is 400, "look" with true is 400 `audience_invalid`), `audience_body` (`:700`: always there for an app, nowhere else), and `page.approver` in `get_page` only: the owner always true, a colleague as stored.
- **6.9** Copies: next to the levels that TA2 brought into `PageFacts` (`crates/vam-storage/src/copy_format/lists.rs`), `O/copies/facts.rs`, `O/restore/switch.rs:463`. Left out when nobody is one; format number stays 1; a list without the field gives nobody.
- Traps: the first share writes the audience through `app_move.rs` in the move's own commit: it must carry the approvers too. A person who goes down to "look" can't keep the pick: every save replaces the whole list. `page_share.rs` test `:740` writes `level = 'approver'`: that word stays unknown. Tests that list columns: `pages.rs:1228`.
- The list (`shared=true`) and the pins don't get `approver`: not in the contract.
- Tests: each refusal and their order with `level_not_allowed`; `users` and `org` with named people; the move; a database from before; a copy with and without the field; a new approver alone sends a new list; other lists keep their checksum.
- **T3:** `cargo test -p vam-orchestrator --lib -- page_share app_move api::pages pages:: copies restore`; `cargo test -p vam-storage --lib -- copy_format`.

### W4: who may press it (Sonnet high). TA-R171, R172, R173
- **6.10** `may_press_marked` (see "Decided"). Called: at the door after the level (`O/app_call.rs:240`), before a stored answer is given (`replay`, `:365`), at its turn with the manifest of the version that runs (`admit`, `:712`, and `published_since`), and in `refuse_or_free`. Answer 403 `approvers_only`. At the door: a refused row without key and values. At its turn: the key is freed (`refuse_and_free`).
- Read the manifest at the door only for a caller who isn't the owner. If it can't be read: 503, never through.
- **6.11** At most 30 refused rows a minute for each person and app, counted from the table (`status = 'refused'`, kind `app_call`), agents' presses with their person's. Over it: no row, same answer. Nothing counts against the 30 real presses.
- **6.12** `check_press` (`O/use_app.rs:534`): right after the button is found, before values and card, `approvers_only: a person must press this button in the app; nothing was pressed`, for the owner's agent too. Again in `go` (`use_app/press.rs`). `answer.rs:150`: `approversOnly: true` on the button, only when it is.
- Traps: fact 2: "began to ask" doesn't count for an approvers-only button. Fact 5: when a refused row is taken out, a retry that waits on it must start over and not say 503, and an agent must hear "nothing was pressed". "Look" gets `level_too_low` first. An unknown action stays 404 for everyone. A press that runs already ends.
- If phase 4 is in the lane: its press of a shared app must go through the same `check_press`. If not, leave a line in the tracker for phase 4.
- **For phase 4 (not in the lane when W4 was built):** its press of a shared app must go through `check_press` (`use_app.rs`), which refuses an approvers-only button to every agent (TA-R173).
- Tests: a table with owner, approver with "use" and "change", "use" alone, company "use", named "look" under company "use", closed account, removed; each at the door, with an old key, and while waiting; a version that adds the mark while a press waits, and one that takes it away; 31 refusals, then the same key.
- **T4:** `cargo test -p vam-orchestrator --lib -- app_call page_calls page_share use_app app_place api::page_calls`. Scenarios: `only-approvers-...`, `an-agent-never-...`, `a-removed-person-is-refused-at-the-next-click`, `an-agent-uses-an-app-made-of-files`.

### W5: typed values (Sonnet high). TA-R182, R183, R184, R185
- **6.13** `O/app_values.rs`: at the top of `forward` (`O/app_call.rs:1419`) for a small app that is shared now, for a person and an agent. Prepare the text outside the database lock, then one commit: shared still? then insert, and `app_told` for a person's `kept` press. An error: 503, nothing sent.
- **6.14** First hide, then cut at 2,000 characters with "…". All secrets of everybody: a new read of **all** rows of `host_secrets` (`O/secrets.rs:1627` filters by person), `masking_values`, one `SecretRedactor` with "[secret]" kept in memory and made anew when the hash of the rows changes (pattern: `O/live_reply.rs:564`). Then key shapes: move `looks_like_a_key` (`O/chores.rs:570`) to `O/key_shapes.rs` as "where are they", with GitHub's other prefixes, Slack and private key blocks added; `chores` keeps its answers.
- One secret that can't be opened, or no vault while rows exist: `not_kept`. No rows at all: nothing to hide.
- **6.15** 90 days in `sweep_app_call_retention` (`O/page_calls.rs:748`); the owner's delete in `forget_calls_in` (`:865`); the app in `delete_page_rows` (`O/pages.rs:168`, `app_told` too). `O/copies/tests/secrecy.rs:350`: name `app_values`, `app_told` among the tables that must be filled and not copied; `O/app_retention/tests.rs:1249` lists the tables of a page.
- **6.16** `typedValuesNote` in `get_page`, from "shared now" and `app_told`.
- Traps: hide in keys and nested values too. Never use `DefaultRedactor` (it takes out e-mail addresses). No values in a log line, an error text or `Debug`. Checking 6.14 is no "use" of a secret. A second send after `run_changes` keeps nothing twice. Reading the page doesn't end the note.
- Tests: the spec's "Unproven" lists of R182 to R185, each its own test; a secret of a third person; one across the cut; base64, URL form, split by spaces.
- **T5:** `cargo test -p vam-orchestrator --lib -- app_values key_shapes chores app_call page_calls secrets live_reply api::pages page_data app_retention copies::tests::secrecy`. Scenarios: none green yet (they need W6); run the three once and see them stop at the activity.

### W6: events and the list (Sonnet medium). TA-R186, R187
- **6.17** `O/app_events.rs` (see "Decided"; skip the table if phase 7 made it). `shared` and `level` inside `set_page_audience_in`, by comparing before and after there: covers the first share too, and an equal save writes nothing. `data_deleted` in the mark's commit (`O/page_data.rs:539`), taken out again in `take_back_removal` (`O/data_sets/removals.rs:231`); `asAdmin` from the asker. `data_went_back` in the commit that raises TA2's `change_no` after going back. `delete_page_rows` removes them.
- **6.18** `O/api/page_activity.rs`, route in `api/pages.rs:63`. Order: access (404), level (403 `owner_only`), small app (404 `not_an_app`), `before` (400). Three reads of 51 rows each (presses, versions, events), merged by `(at, source, row)` descending. `before` = `paging::token("activity", [page id, at, source, row])`; another app's or a broken one is 400 `input_invalid`, `field` `before`.
- `result`: a new column `unsure` on `page_app_calls`, set where `MAY_BE_SAVED` is said (`core_press::may_be_saved` also for an agent, `unknown_end`, `fail_running_app_calls`); `failed` with it reads `unknown`. Index `(page_id, created_at)`.
- Traps: **fact 4**: show `action` only if it is a well-formed action name, else leave it out. The agent's name is read as its person sees it, one line, cut; no agent id, run, chat or workspace. A closed account keeps its name. `not_kept` gives `"values": "not kept"`. A retried delete writes one event. An admin without access gets 404.
- `published`: the person is the owner of the version's run (question 2); not known: leave the row out.
- Tests: the spec's lists for R186 and R187; a row added between two pages; one name in a refused press that is a secret text.
- **T6:** `cargo test -p vam-orchestrator --lib -- app_events api::page_activity page_share app_move page_data page_calls app_call pages:: copies::tests::secrecy app_retention`. Scenarios: `the-owner-sees-...`, `a-secret-that-was-typed-...`, `what-people-typed-...`, `the-owner-goes-back-in-the-data-of-a-moved-app`.

### W7: papers (Sonnet low)
- **6.19** `docs/api/openapi.yaml` (new route, `approver`, `typedValuesNote`, 403 `approvers_only`, the drawn mark), types with `npm run gen`, `sdk/typescript/src/errors.ts:92` and its test, `docs/src/content/docs/runtime/tools.md:473-495`, `crates/vam-orchestrator/skills/vam-pages/apps.head.md:51-60` (at most 300 bytes for both the mark and `:person`; the whole guide at most 8 KiB), `e2e/docs-features.yaml` if a doc page asks for it, `AGENTS.md` only one sentence.
- Statuses of R170 to R187. TA-R48: status `met`, its note replaced by "met by TA-R179", `a-button-saves-who-pressed-it` added to its Proves. The rows of "Spec changes" also in the other specs named there (FA-R3, UA-R25, TA-R40, R41, R49, R61). Tracker: boxes, progress row with the scoreboard, "Found in W…".
- Traps: write what is there, not what the design says. Phase 4 also adds up to 300 bytes to `apps.md` (TA-R113). Merge the lane first: the generated file conflicts easily, so make it again and never merge it by hand.
- **T7:** `npm run check:gen` and `npm test` in `sdk/typescript`; `cargo test -p vam-orchestrator --lib -- pages_skill`; `cargo run -p vam-e2e -- check`.

### Security points for the builders and the final review

One review of its own, read-only, on the whole pull request, against R171, R173, R183 and R187 first. The orchestrator reads `may_press_marked`, its callers and `app_values.rs` itself.

**Who may approve**
1. **Lost right, old key:** pressed as approver, pick taken away, same key again: 403, not the stored answer. The same with the level, the account and the share.
2. **Lost right while waiting:** in the line, after a move of the app, and while a machine starts. Checked at its turn, from the store.
3. **The mark appears while a press waits:** the new version's mark counts. When it goes away, nobody was let in before.
4. **By the company:** company "use" never makes an approver, and neither does a stored `approver` next to "look", no level or an unknown word.
5. **Naming oneself:** only the owner's save sets it. "Change" can't, but can publish without the mark. The list must show that publish.
6. **Fail closed:** the manifest, the row or the switch can't be read: 503, no press. A broken `approversOnly` counts as marked.
7. **Order:** no access 404, "look" `level_too_low`, then `approvers_only`, then key and values. No answer tells a non-approver whether a key was used or a value was right.

**Agents**
8. The owner's own agent, `:free` rule on `use_app`, a saved "always", a yes on a card, a repeated call: all refused, no card made.
9. A cleared press whose version changes: `app_changed` as today. Phase 4's way into shared apps must use the same check.
10. **Known and accepted by the spec:** an agent with a private app can publish it without the mark and then press. See question 5.
11. The drawn mark can't come from a page source, an `Html` block, data or a name, and never decides anything in VAM.

**The name**
12. `person` sent as a value, declared, in other case, with `@` or `$`; a display name with quotes, brackets or somebody's login name; two people with one name; a person who can't be read: never an empty or wrong name, and never SQL.
13. In `try_app` the name comes from VAM, also if the run's own inputs carry that field.

**Secrets and typed words**
14. Any person's secret, typed by any other; every form that the redactor knows; across the cut; in a key; in a nested value. The search is made anew after a secret is added, changed or deleted, also between two presses.
15. A secret split over two fields, or sent as a number, isn't found. The spec speaks of texts: write it down, don't claim more.
16. **The action name** of a refused press (fact 4), an agent's name and a title are other people's text too.
17. Values in no receipt, run event, log, error, `Debug` or copy; `not kept` when the vault fails, and never the raw text.
18. An app that stops being shared, and is shared again; the note after that (stays told).

**The list**
19. Another app's `before`, a made-up one, very large numbers; a colleague with "change"; an admin; an app deleted between two pages.
20. Flooding: 31 refusals a minute; by a person with "look"; by an agent. Rows for real presses are never pushed out.
21. No run id, chat, workspace, place or agent id of a colleague, also not in `detail`.
22. One event for one change: failed save, equal save, a delete that is finished later, a move that is cut off before and after its commit.

### Conflicts with what runs beside this

| Work | Where | What to do |
|---|---|---|
| **TA2, W5 to W7** (not pushed yet at the time of reading) | `page_share.rs` `set_page_audience_in`, `app_call.rs` (the line), `page_data.rs` `go_back_locked`, `copies/facts.rs`, `restore/switch.rs`, `copy_format/lists.rs`, `get_page` | W0 to W2 before it, W3 and later only after its merge |
| **TA4** | `use_app.rs` `check_press`, `use_app/press.rs`, `answer.rs`, `app_call.rs`, `apps.md`, `tools.md` | W4 changes about 15 lines there. If TA4 merges first, W4 puts the check into its shared path. If TA6 is first, TA4 must run its press through `check_press` |
| **TA3 pins** | `delete_page_rows`, `openapi.yaml`, table tests | One-line edits |
| **TA7** | `app_events.rs`, `app_told` (emptied at a new owner), `page_audience_users` (new owner's row goes, old owner isn't an approver), `openapi.yaml` | The table above is the agreement. The second one in adds only kinds |
| **TA5** | `published_by`, `made_from`, `went_back` | It changes one function, `who_published`, and adds one kind |
| **`feat/full-apps`** (other lane) | `app_files/header.rs`, `mod.rs`, `small_app.rs`, `app_core.rs`, `blocks/render.rs`, `rules.rs` | Large changes there. W1 and W2 keep edits small; the merge comes when both lanes meet in `main`. Then check that own blocks and screens carry the drawn mark, and that `:person` is refused in the logic of screens |

`openapi.yaml`, the generated types, the tracker and `apps.md` are touched in W7 only.

### TA-R48: does phase 6 cover it?

**Yes.** TA-R179 fills in the person who pressed, for the owner, a colleague and an agent's person, "in every small app". So the open part of TA-R48, "their name goes to the app", is met once W2 is in. The spec doesn't say so. **Smallest addition:** no new requirement, only one row in "Spec changes" of phase 6 ("TA-R48, met by TA-R179") and the scenario `a-button-saves-who-pressed-it`, pressed by a colleague, in TA-R48's Proves. An app gets the name only in SQL that uses `:person`; no other way of telling it is added.

### Open questions

| No | Question | Default | Changes behaviour, a route or a decision against the spec? |
|---|---|---|---|
| 1 | R186 wants `data_went_back` in the same commit as the change. The data history is its own file, so that can't be. | Write it right after, with TA2's change number: once more on an error, then only a log line. The change stands | **Yes, wording of R186** |
| 2 | Who published, before phase 5 brings `published_by`? And versions beyond the 20 kept? | The owner of the version's run. Not known, as after a restore: not in the list. Deleted versions leave the list | No, but the list isn't complete for old versions: tell the owner |
| 3 | The spec shows no JSON for `shared`, for a changed approver, and for a delete by an admin. | `shared`: `from` and `to` as `{audience, orgLevel}`. `level`: `from` and `to` (`null` for none), plus `approverFrom`, `approverTo`. `published`: `version`, `madeFrom` if known. `data_deleted`: `asAdmin` | **Route detail**, adds to the example |
| 4 | `unknown` and `valuesGone` can't be told from today's rows. | One column `unsure`, and `state` in `app_values`. Presses from before read `failed` | No, storage only (design's table gets one field more) |
| 5 | An agent can publish its owner's private app without the mark and press then. | Accept, as the spec does for "change". The list shows the publish | No. Closing it would be new behaviour |
| 6 | Do agents' refused presses count in the 30 kept a minute of their person? | Yes: "for each person and app". A repeat of a call without a row is checked anew | No |
| 7 | A waiting press by an approver, when `:free` became `:approvers` meanwhile: refuse as "now asks" (FA-R46)? | No, it is pressed: R171 is the newer rule | Reading of R171 against FA-R46 |
| 8 | One pull request in place of the two in "Delivery"? | One: one full test run less. The review reads W4 and W5 as two parts | Only delivery |

### Coverage

R170, R175: W1. R174, R179, R180, R181, **R48**: W2. R176, R177, R178: W3. R171, R172, R173: W4. R182, R183, R184, R185: W5. R186, R187: W6. All 18 and R48 are in exactly one wave.
**Not here, by the spec:** the grey button, the note, the list on the screen and picking in the Share window (phase 8, Squrell App); `went_back` rows (phase 5 makes them); the kind `owner` (phase 7); R173 for shared apps, if phase 4 merges later than this (one check, already shared).

### Risks, in order

1. An old key or a waiting press approves after the right was taken away (R171). W4's table tests, the review.
2. A secret or a person's words end where they shouldn't (R183, R184, fact 4).
3. The door now reads a file for each colleague's press. Only for non-owners, off the async threads.
4. The merge with `feat/full-apps` in the reader and the drawing.

## Phase 4 breakdown

**Approved by the coordinator for Roshan, 2026-12-30.** Written 2026-12-30 against `f577ef1c` (TA2's PR 1 is in, PR 2 is not). The contract is `spec/features/team-apps/4-agents-use-shared-apps.md`; what it doesn't settle is under
"Where the spec needs a word". All is read in code; nothing was built or run for this plan. **Benchmark delta:** none. Files without a crate are in `crates/vam-orchestrator/src/`. **The place** = an
app's own place; the struct `use_app::Place` is something else, the run's workspace. A wave's agent reads this head, "Facts", "Decided for all waves", its own part, "Rules for every wave" of phase 1,
and in the spec the TA-R ids named there with "Notes for the builder".

### Facts checked in code
**Fits the spec's notes:** `place`, `find`, `apps` (`use_app.rs:112, 337, 312`); `run_press`, `own_machine` (`use_app/press.rs:158, 304`); `ask::run`, `ask::tables`; `Cause` (`whose_words.rs:93`),
`stronger` (`:210`), `Findings::cause` and `standing_cause` (`:324, :350`), `write_mark_on` with `'others'` in SQL (`:712`), `chores.rs:623`. `pause` is at `:815`, not `:828`. The gate is
`let_in` / `may_press` (`app_call.rs:266, 489`), and it needs no agent for an app in its place.

**Beside the spec's notes**
1. **The tool can't start a machine today.** `press::run` gets `&SqliteWorkflowStore`; a start wants `&Arc<SqliteWorkflowStore>` and a `SessionManager` (`SessionNeed`, `app_call.rs:1042`). Neither
   reaches `handle_execute_host_tool` (`brokers.rs:654`): the brokers are started from inside the manager's own loop. TA-4.8 builds the way there.
2. **A call can be dropped half way:** `ask::run` drops the question when the run stops, and a broken link drops a press (that is why `RowGuard` exists). A machine start that is dropped leaves a
   session row that never boots. A person's press runs in a task of its own (`app_call.rs:172`); an agent's doesn't.
3. `Cause::SharedApp` exists and means a shared **App** (an agent for others), stored as `shared_app`. The new cause needs another name and another word in the table.
4. `Mark::stronger` and the SQL in `write_mark_on` hold the same order twice, and differ on purpose: a named cause in the table is never replaced by another named one.
5. A node with 56 places taken answers `node_full` (`start_session`), not the `machine_unavailable` of TA-R104. It has to be translated.
6. An app made of files is told no name, whoever presses, and only such apps can be shared. So "the app gets `by`" (TA-R106) means the value in `CallContext`, and no scenario can see it.
7. The data history says only `{kind: agent, runId}` for an agent's press (`page_data/looking.rs`, `entry`), and the receipt line has neither title nor owner (`app_call.rs:1576`).
8. `repeat` (`press.rs`) gives the stored answer of an earlier press, with the app's data in it, and checks nothing.
9. `answer::read` and `answer::pressed` name files of the workspace (`buttonsIn`, "the rest is in the file"). For a shared app the agent has no such files, and a path must not be shown (TA-R101).
10. `list_shared_apps` leaves the person's own apps out, and gives nothing to `local` and `operator`. The unit world of `use_app/tests.rs` runs as `LOCAL_USER_ID`: a colleague there must be a real, active user.
11. The machine waits 630 s for a host tool (`vam-runtime/src/pep.rs:41, 824`), and `the_longest_wait_is_under_what_the_machine_waits` already compares. TA-R108 only adds a start and the line of a place.
12. Room for the texts: the description has 775 of 1,000 characters, `apps.md` about 6.8 of 8 KiB (phase 6 wants 300 bytes too).

### Where the spec needs a word
| What | Default |
|---|---|
| **History:** TA-R106 wants the person and the agent's name in the data history. That is a changed answer of `GET /v1/pages/{id}/data`, but the head says `changed_routes: []` | Add optional fields to `by` of an agent's press in an app in its place: `userId`, `displayName`, `agent: {name}` (phase 6's form). `openapi.yaml` and one row in "Spec changes" |
| **`runId` there** would show a colleague's run to the owner; TA-R187 (phase 6) forbids that for the activity | Left out when the presser isn't the owner |
| **Receipt:** title and owner are two new fields of a line, also not in the head | Add `title` and `owner`, for shared apps only |
| **A yes for one page id** (TA-R112) has no place where the id is kept with the card | One column, `approvals.app_page_id`, NULL for all else |
| **A repeated call** (fact 8) isn't named in TA-R107 | It checks the level first, like a person's retry (TA-R45), else `app_not_found` or `level_too_low` |

Nothing in the spec is impossible. No new route, tool, tool argument or locked decision.

### Scenario delta
All three are new, `needs: process`, `status: pending` with `expectFail: { step, class: product }`. Copy the app from `a-colleague-opens-and-presses-a-shared-app` and the mock of a tool loop from
`an-agent-uses-an-app-made-of-files`. The agent is `agent-that-uses-apps` for both people; the colleague is an `org-member` with a chat of their own. The mock names the app by its title.

| Scenario | Proves (TA-R) | Red today at | Green in |
|---|---|---|---|
| `an-agent-asks-and-presses-a-shared-app` | 100 to 106 | the list: "This workspace has no apps." | W4 |
| `an-agent-is-refused-like-its-person` | 102, 104, 105, 107 | the count with "look": `app_not_found` | W3 |
| `a-free-button-of-a-shared-app-stays-free` | 109 to 112 | the reading: `app_not_found` | W3 |

TA-R108 and TA-R113 have unit tests only, as the spec says. Must stay green: `a-shared-app-and-a-background-job-get-no-use-app` and the scenarios of agent-apps 2 and 6.

### Waves
One pull request into `feat/team-apps`. One wave after the other in one worktree, each in a fresh agent.

| Wave | Items | Model, effort | Why | Files | Depends on | Size | Status |
|---|---|---|---|---|---|---|---|
| W0 | 4.1 | Sonnet low | Three scenarios after a pattern | `e2e/scenarios/` | none | S, 350 YAML | [x] |
| W1 | 4.2, 4.3 | Sonnet high | Security: one wrong order lets a mail press a button | `whose_words.rs`, `whose_words/links.rs`, `choice_use.rs`, `chores.rs`, `open_thread.rs` | W0 | M, 500 | [x] |
| W2 | 4.4 to 4.7 | Sonnet high | Security: which apps, which words, which card | `use_app.rs`, `use_app/{answer,card,press}.rs`, new `use_app/shared.rs`, `page_share.rs`, `hitl.rs`, `security.rs` (`gate_use_app`) | W1 | L, 800 | [x] |
| W3 | 4.8 to 4.11 | Sonnet high | Security and concurrency: checks after a wait, a start that may be dropped | `use_app/{press,ask,shared}.rs`, `manager.rs` (a few lines), `workflow.rs` (one field), `app_call.rs` | W2, **TA2 PR 2** | L, 900 | [x] |
| W4 | 4.12 to 4.14 | Sonnet medium | A changed answer, and the texts in two crates | `page_data/looking.rs`, `app_call.rs` (`receipt_lines`), `openapi.yaml`, `vam-runtime/src/skills.rs`, `apps.head.md`, docs | W3 | M, 400 | [x] |

**After W2 and before W3** no agent can press or ask a shared app: `runnable_agent` still answers `app_changed`. So a stop between waves is safe.

**CI line** (nothing runs on lane pull requests, the thread runs it; the body says what ran and what did not):
`CI: scenarios=an-agent-asks-and-presses-a-shared-app,an-agent-is-refused-like-its-person,a-free-button-of-a-shared-app-stays-free,a-shared-app-and-a-background-job-get-no-use-app,an-agent-finds-reads-and-presses-an-app,an-agent-uses-an-app-made-of-files,an-agent-press-asks-where-the-app-is-marked,an-agent-press-asks-after-the-chat-reads-flagged-text,an-agent-press-with-bad-values-shows-no-card,an-agent-sees-why-a-press-failed,an-agent-asks-an-apps-data-and-nothing-changes,a-query-that-would-change-data-is-refused,an-agent-reads-an-apps-tables-and-notes,an-ask-rule-shows-the-query-on-the-card,a-tool-that-brings-outside-words-pauses-saved-choices,a-report-leaves-the-outside-words-pause-behind,a-colleague-opens-and-presses-a-shared-app lane=yes`

**Once per pull request, by agents of their own:** what phase 1 lists under "Once per pull request", and the security review that the spec asks for, read-only, against the spec: every pair of marks,
every place that asks for a cause, every row of TA-R107, and that no answer tells an app without a level from one that doesn't exist. **Not run until the release:** `vam-orchestrator`'s
integration tests and a microVM (a cold start on a real node).

### Decided for all waves
- **The cause** is `Cause::AppWords(Option<AppRef>)`, last in the enum. `AppRef` is a small `Copy` value made from the page id (the first 16 bytes of its SHA-256), so `Cause` stays `Copy`. Stored as `app_words` or
  `app_words:<hex>`. An unknown word still reads as a doubt.
- **One order, one function**, for the memory, the findings and the table: nothing, app words without an app, with one app, others, "could not check", a named cause. Two different apps make `Others`.
  `write_mark_on` reads the row, merges in Rust and writes under the same lock, in place of the SQL condition. A named cause in the table stays as it is (fact 4).
- Like `Others`, the new cause never waits in memory, doesn't travel with a report, and is written for a run without a mark as "unchecked".
- **The mark is written before anything is pressed or asked**, as soon as the app is known, so "the mark can't be written" is `storage_unavailable` with "nothing was pressed" or "nothing was changed". A list and an
  `app_unclear` are marked just before their answer. A fault carries which app it was about: a refused press marks too.
- **`app_not_found` is one text**, for a wrong name, an app without a level and one whose level went away. It never marks the chat and never says that an app exists.
- **Shared or not** is asked of the page's workspace (an app in its own place), never of `audience`. All that is new for shared apps is in `use_app/shared.rs`; the other files call it in a few lines.
- **A shared app that was published again** while the agent waited answers `app_changed`, as today. It doesn't go on with the new version like a person's press.

### W0: the scenarios
- [x] `TA-4.1` **The three scenarios**, pending. What each shows is in the spec's table. The history step reads `versions.0.by` as in "Where the spec needs a word"; the receipt step reads `title` and `owner`.

**Trap:** in `an-agent-is-refused-...` the owner takes the level away between `approval: pending` and `approve`, with a `:ask` button. "Look" and "use" are two `PUT`s of the audience in one scenario.
**T0:** `cargo run -p vam-e2e -- check`; the three scenarios once, each red at its named step.

### W1: the new cause
W1 and W2 may be built before TA2's second PR merges (coordinator for Roshan, 2026-12-30); the pull request still waits for it.

- [x] `TA-4.2` **The mark** (R109, R110). The cause, its word, the one merge, the findings (also behind a report), `pause`, and `pause_for_outside_words` with the cause as an argument. Tests: every pair of marks in both orders,
  "could not check" too, in the table, in memory and in the findings; one app, a second app, a list before and after; a restart; a hand-off, a background job, a report, a schedule, a new chat and a continued one.
- [x] `TA-4.3` **Every place that asks** (R110). `card_reason` "this chat holds words from a shared app: asks every time, a new chat starts clean"; `words_note`; `choice_use`; the lists of causes in tests. No catch-all arm.
  Tests: a saved choice for another tool asks; a chore asks.

**Traps**
1. The derived `Ord` on `Cause` must not merge two different apps: `min` would keep one of them.
2. Nobody calls the new cause yet; W2 does. No `#[allow(dead_code)]` stays after W2.
3. `Origin::Paused` and `another_started` never get it: it is no foreign start.

**T1:** `cargo test -p vam-orchestrator --lib -- whose_words choice_use chores open_thread own_words grants`. Scenarios: `a-tool-that-brings-outside-words-pauses-saved-choices,a-report-leaves-the-outside-words-pause-behind`.

### W2: which apps, which words, which card
- [x] `TA-4.4` **Finding and listing** (R100, R101, R102). The shared apps of the run's person: `list_shared_apps` and, by a new query beside it, their own in a place. The order of R102, `app_unclear` with the page id and the owner's name. Tests: the
  spec's; the level taken away between two calls; no path and no workspace of another person in any answer; a run of a shared App and of a job get none.
- [x] `TA-4.5` **Reading** (R103 without the tables). `app` is the page id; `level`, `owner`, `shared`. No file names (fact 9): a long button list and cut data say so without a path. For the tables, until W3: the line that the machine sleeps.
- [x] `TA-4.6` **The words** (R109). The mark where the tool runs, for each kind of call. Tests: the spec's list, and a refused press, a wrong value and a repeat.
- [x] `TA-4.7` **The card** (R105's refusal, R111, R112). `level_too_low` before any card, by `let_in`. The exception for a free button. `named` for shared apps, the column, and `yes_stands` with the page id. Tests: every cause against a free button of
  this app, of another shared one and of a private one; flagged text in a row; two apps with one title and owner.

**Traps**
1. `check_press` asks `runnable_agent`, which refuses a place. For a shared app ask `may_press` with `Level::Use` instead.
2. A title is shown on one line (`card::one_line`) and stands in the app's part of an answer, never in VAM's. So does the name of an owner.
3. The words are judged at the gate, before the mark of this very call. That is right: the agent hasn't read its answer yet.
4. The folder that a moved app left (`links_of_space`) leads to the person's own app; still ask `let_in`, and pass over a page that is gone.
5. `host_tools.rs:8412` lists the source files of the tool that may not touch the data's changes: add `use_app/shared.rs`.

**T2:** `cargo test -p vam-orchestrator --lib -- use_app page_share hitl whose_words host_tools::`. Scenarios: `an-agent-finds-reads-and-presses-an-app,an-agent-uses-an-app-made-of-files,an-agent-press-asks-where-the-app-is-marked,an-agent-press-asks-after-the-chat-reads-flagged-text`.

### W3: the machine of the place
First merge the lane in, so that TA2's line (TA-2.15) is there.
- [x] `TA-4.8` **The way to a machine** (R104, R105). The store holds a weak link to the manager, bound in `SessionManager::new` (weak sender, weak store); from it the tool gets both for a start. None there: `machine_unavailable`. Start, wait and press run in a
  task of their own, so a dropped call leaves neither half a machine nor an open row (fact 2). Tests: the call dropped during the start; no manager.
- [x] `TA-4.9` **Questions and tables** (R103, R104). In the place: its line, `data_before_a_start`, `ensure_session_for` with `OPEN_CAP`, `node_full` as `machine_unavailable`, then today's question. After it `take_back`, as an open does. The tables only when a
  machine is awake. Tests: the spec's.
- [x] `TA-4.10` **Presses** (R105, R106's row). `caller` is the person, `owner` the page's, `by` the agent; the person's limiter of `app_call`; `ensure_session_for` with `SESSION_CAP`; then `forward`. Tests: the row, the history's `who`, `by`.
- [x] `TA-4.11` **After a wait** (R107, R108). At the turn, in this order: the run goes on (its own machine, looked up by the run's workspace), the level, the version and place. The line with the person's id and 15 s in all, a question too. The repeat. Tests:
  each reason alone, during the card and during the line; 20 presses by hand and 11 by the agent; the fifth waiting call; the sum of the waits against 630 s, with a start.

**Traps**
1. `own_machine` answers two things at once. Take the check of the run out; never use its target for a shared app, and never the place's session for the check of the run.
2. The limiter lets 10 through at once and 30 a minute: pass the times in, as `ten_calls_burst_...` does.
3. The texts of `app_has_moved` say that an agent can't use a shared app yet. Now: "the app is shared now and has moved, call again".
4. A stopped run ends a wait, but not a press that already runs.
5. A question takes a call's turn, so it drops the shared screen of TA-2.16. That is wanted; it isn't an open.

**T3:** `cargo test -p vam-orchestrator --lib -- use_app app_call app_queue app_open app_place page_calls`. Scenarios: `an-agent-is-refused-like-its-person,a-free-button-of-a-shared-app-stays-free,an-agent-asks-an-apps-data-and-nothing-changes,a-colleague-opens-and-presses-a-shared-app`.

### W4: who pressed, and the papers
- [x] `TA-4.12` **History and receipt** (R106). As in "Where the spec needs a word". Tests: the owner's agent, a colleague's agent, an agent that is gone; the receipt line without values, a private app's line as before.
- [x] `TA-4.13` **What the agent is told** (R113). The description, the text of `app`, `apps.md`. Tests: the lengths, both name shared apps, the sum of waits in `vam-runtime`.
- [x] `TA-4.14` **Papers.** `openapi.yaml` and the types made from it, `tools.md`, the new cause in `permissions.md`, the two fields in `run-receipt.md`, `e2e/docs-features.yaml`, the rows in the other specs named in "Spec changes", statuses, this tracker.

**T4:** `cargo test -p vam-orchestrator --lib -- page_data app_call receipt pages_skill`; `cargo test -p vam-runtime --lib -- skills pep`; `npm run check:gen` in `sdk/typescript`; `cargo run -p vam-e2e -- check`. Scenarios: the CI line.

### Beside the other pull requests of the lane
| Who | Where it meets this phase | How to keep it small |
|---|---|---|
| TA2 PR 2 | `app_queue.rs` (`call_turn` gets who waits), `app_call.rs`, `page_share.rs` | W1 and W2 don't need it. W3 calls the line in one function of `shared.rs` and never edits `app_queue.rs` |
| TA6 | `use_app.rs` `check_press` and `answer::buttons` (TA-R173), `forward` (values kept, TA-R182), `looking.rs`, `apps.head.md`, the description | W2 leaves one place in `check_press` for refusals by mark. Whoever is second adds TA-R173 for shared apps. TA-R48's name comes with `:person` and is not built here |
| Phase 3 | `page_share.rs`, `tools.md`. `pin_app` stays as it is | A new query at the end of the file, no change to `list_shared_apps` |
| All | This tracker, `openapi.yaml`, "Spec changes" | Keep both sides. Merge the lane in before W3 and before the pull request, not between |

**If TA2's PR 2 is not in the lane when W3 begins:** W3 is built with today's `call_turn` (four wait in all, 15 s only at the front), and all but the line part of TA-R108 is met. TA-R108 stays pending, and the pull request waits for PR 2 and then
one small change in that one function with its two tests. It is not merged before, as the spec's "Delivery" says.

### Risks, in order
1. **Words of others press a button** (R109 to R111): a weaker mark replaces a stronger one, or a second app keeps the first one's mark. One merge function, a table test of every pair, the security review.
2. **An agent does more than its person** (R102, R105, R107): a level read once and carried along, a stored answer, an answer that shows that an app exists. `let_in` at the gate, at the turn and before a repeat.
3. **The way to a machine** (R104, R105): new wiring in `manager.rs`, a start that is dropped, a manager kept alive by the store. A weak link, a task of its own, and a cold start in all three scenarios.
4. **An agent takes the line from people** (R108): one limiter and one share with its person.
5. **W3 is too big.** If it passes about 1,000 lines, it stops after TA-4.9 and a new agent goes on.

### Open questions
| No | Question | Default | Changes behaviour, a route, a code, a format or a decision? |
|---|---|---|---|
| 1 | The history's `by` for an agent's press gets the person and the agent's name? | Yes, optional fields | Yes: the answer of `GET /v1/pages/{id}/data` |
| 2 | Is `runId` left out there for a colleague's run? | Yes, as TA-R187 will | Yes: the same answer, only for shared apps |
| 3 | `title` and `owner` in the receipt line of a shared app? | Yes, the spec asks for both | Yes: two optional fields of the receipt |
| 4 | A column `approvals.app_page_id`? | Yes. The other way, the id on the card's first line, shows people an id | One column, no answer changes |
| 5 | Does a repeated call check the level before it gives the stored answer? | Yes | Yes: a refusal that TA-R107 doesn't name |
| 6 | Start W1 and W2 before TA2's PR 2 is merged? | Yes, the pull request still waits for it | No, only the order |

### Coverage
R100, R101, R102: 4.4. R103: 4.5, 4.9. R104: 4.8, 4.9. R105: 4.7, 4.8, 4.10. R106: 4.10, 4.12. R107, R108: 4.11. R109: 4.2, 4.6. R110: 4.2, 4.3. R111, R112: 4.7. R113: 4.13. All 14 have an item.

## Phase 5 breakdown

**Planned 2026-12-31 against `cc656cbf`** (phases 1, 2, pins and 4 are in), approved by the coordinator for Roshan 2026-12-31 with all six default answers under "Open questions". The contract is `spec/features/team-apps/5-change-a-shared-app.md` (TA-R130 to R152), with one addition
of the coordinator at TA-R137 (see "The addition"). All is read in code; nothing was built or run. **Benchmark delta:** none. Files without a crate are in `crates/vam-orchestrator/src/`. **The place** = the app's own place;
**the chat** = the workspace of the agent's run. A wave's agent reads this head, "Facts", "Decided for all waves", its own part, "Rules for every wave" of phase 1, and in the spec its TA-R ids with "Notes for the builder".

### Facts checked in code
**The spec's pointers hold:** `page_publish::run` (`page_publish.rs:1446`), `prepare_small_app` (`:1039`), `in_the_line::Publishing` (`:36`), `own_machine`, `gate_use_app` (`security.rs:3627`), and the four places that read `app_copies`
(`app_place.rs:212-224`, `cleanup/moved.rs:244-295`, `manager.rs:825`, `app_retention.rs:289`).

**Beside the spec's notes**
1. **More readers of `app_copies`:** `moved_away` (`app_place.rs:181`), `moved_from` (`:194`, used at `cleanup.rs:269, 306`), `links_of_space` in `cleanup.rs:251`, `cleanup/moved.rs:134`, `data_sets/removals.rs:254`,
   `app_retention/reaping.rs:194` and `use_app/shared.rs:139`, `moved_data_folders` also in `data_sets/starting.rs:41` and `data_sets/copying.rs:77`, and SQL in `cleanup/leftovers.rs:133`.
   Two would do harm with a copy's row: `link_of_page` takes the **last** link of a page, and `app_retention.rs:289` clears the app's own chat when the **colleague's** workspace is deleted.
2. **The clean-up never comes to a copy's link:** it goes by `moved_from`. Copies' links need an end of their own (TA-R144).
3. **A long message is taken for `RunAppHandler` only** (`vam-runtime/src/app_handler.rs:87`); one frame holds 64 KiB. The new message needs that door opened for its name alone, on both sides.
   A machine that doesn't know a message answers `VAM_CODE_UNIMPLEMENTED` (`driver.rs`), as for `AskAppData`.
4. **`try_app` runs in the machine, which knows no links, and `data` left out means `copy`** (`try_app/mod.rs:306`). VAM refuses at `try_app_refusal` (`security.rs:1142`), for `copy` and for nothing given.
5. **The gate for a tool call is not async**, and on a microVM the files of a save are read in an async pass (`read_from_image`). So the gate can't look into the files; it can name the save. See "Decided".
6. **An update of a page writes `refresh_note` and `size` anew** (`pages.rs`, `publish_page_version`). For a shared app the note must stay as it is. The agent, its version and the chat are only written for a new page: right as it is.
7. **`page_versions.run_id` is NOT NULL.** A version from a restore already has `''`, so "no run" is `''`. Readers: `api/pages.rs:546`, `write_failed_event_without_a_run` (`app_call.rs:1660`, would write an event of run `''`),
   `page_versions_for_run`, `is_first_app_of_run`.
8. `source_manifest` names a save of the workspace the files came from. Nobody outside `pages.rs` and `page_publish.rs` reads it.
9. Phase 4 left what this phase needs: `store.machines()`, `shared::there` (line, start, checks after each wait), `check_again`, `Cleared`, `yes_stands`, and the column `app_page_id` on a card. `let_in` with `Level::Change` says "press its buttons": it needs words for this.
10. An app made of files has no picture files (`app_files::NAMES`): "the pictures of the asked version" (TA-R146) is nothing today.
11. `add_link_in` has one caller, the move, and links aren't in the copies on your own storage. **After a restore on a new node no folder has a link** (question 4).
12. `apps.md` has about 7,000 of 8,192 bytes; this phase may take 500 and phase 6 wants 300.

### Decided for all waves
- **`app_copies` gets** `kind TEXT NOT NULL DEFAULT 'moved'` (`moved`, `copy`) and `state TEXT NOT NULL DEFAULT 'made'` (`made`, `being_made`). `links_of_space`, `link_of_page`, `moved_from` and `moved_data_folders` read `moved` only.
  One new reader, `linked_app(space, folder)`, reads both kinds, takes the link whose app is alive, and knows the main workspace of a background job. Only publishing, `try_app`, naming a copy and finding an app by its folder use it.
- **`page_versions` gets** `published_by TEXT` and `made_from INTEGER`, both may be NULL. Every publish writes `published_by` from now on, a private app's too; `made_from` only from a link or a going back.
- **The target.** `page_publish::run` gets one struct: where the files come from (always the chat), and where the app is (workspace, path, page, whose machine). For all but a linked folder it is today's values, and today's tests pass unchanged.
- **The card's yes** is kept with the card's row in one JSON column, `publish_plan`: page id, base, title, marks that open (W8), number of people, and the save (session, round, hash). After the yes VAM reads **that save**, not the newest one, and refuses with "publish
  again" if it is gone. Without a readable plan the yes counts for nothing.
- **Until W5 is in, a publish from any linked folder is refused** as today, with TA-R132's words for one that is "being made". So a stop between waves never makes a private second app.
- **The publish to a place runs in a task of its own**, as an agent's press does, and holds the app's line from its check to its prepare.
- **A row for a going back** in `page_app_calls` has the kind `version_restore`, so that no list of presses takes it for one. It counts in the person's 30 a minute.
- New code goes into new files: `app_copy.rs`, `page_publish/{shared,card}.rs`, `page_restore.rs`, `vam-runtime/src/put_folder.rs`. TA6 and TA7 change the files around them at the same time.

### The addition
Decided by the coordinator, 2026-12-31. W0 writes it into the spec: a row in "Spec changes" (TA-R137, TA-R146, class B, "coordinator for Roshan"), these words at TA-R137, and the line about `:approvers` under "Hand-offs", which says the opposite today.
> WHEN someone who isn't the owner publishes to a shared app or goes back a version, and a button that is `:approvers` in the newest version would be `:free`, `:ask` or gone, THE SYSTEM SHALL refuse with "only the owner can change who may press this" and the button's
> name, before any card, and store nothing. WHEN the owner's agent publishes such a version THE SYSTEM SHALL say on the card which buttons anyone who may press can now press.

Buttons are matched by name. "Gone" counts too, or two publishes would do what one may not. **What it doesn't close:** a new button with another name and the same SQL. "Change" is full trust, and the activity shows who published.

### Scenario delta
All are new, `needs: process`, `status: pending` with `expectFail: { step, class: product }`. App and people from `a-colleague-opens-and-presses-a-shared-app`, the tool loop and the card from `an-agent-is-refused-like-its-person`. A new world piece, `agent-that-changes-shared-apps`:
`agent-that-builds-apps` denies all it doesn't name, `use_app` and `try_app` too, so the spec's "with `agent-that-builds-apps`" can't work for them.

| Scenario | Proves (TA-R) | Red today at | Green in |
|---|---|---|---|
| `a-colleague-changes-a-shared-app-from-their-own-chat` | 130, 132, 134, 135, 137, 140, 142, 143, 151 | `copy`: unknown argument | W5 |
| `the-owner-publishes-from-the-old-folder` | 135, 140 | the publish: "not possible yet" | W5 |
| `two-people-change-a-shared-app-and-the-second-starts-again` | 131, 136, 141 | `copy` | W5 |
| `a-change-that-does-not-fit-the-real-data-is-refused` | 138, 139 | `copy` | W5 |
| `only-an-editor-copies-publishes-and-goes-back` | 133, 135, 144, 150 | the versions with "change": 404 | W6 |
| `going-back-a-version-keeps-todays-data` | 146, 148, 150 | the restore: 404 | W6 |
| `going-back-to-a-version-that-does-not-fit-is-refused` | 147 | the restore: 404 | W6 |
| `only-the-owner-opens-an-approvers-only-button` (the addition) | 137, 146 | the first publish: `:approvers` is no mark | W8 |

**Goes, in W5:** `publishing-from-the-old-folder-of-a-moved-app-is-refused`. TA-R145, R149 and R152 have unit tests only. Must stay green: the scenarios of full-apps 2 to 4 and of phases 1 to 4.

### Waves
**Two pull requests** into `feat/team-apps`: PR 1 = W0 to W5 (links, message, copy, publishing back), PR 2 = W6 to W8. If TA6's mark isn't in the lane after W7, PR 2 goes without W8, and W8 is a small third one. One wave after the other in one worktree, each in a fresh agent. No Opus.

| Wave | Items | Model, effort | Why | Files | Depends on | Size | Status |
|---|---|---|---|---|---|---|---|
| W0 | 5.1, 5.2 | Sonnet low | Scenarios after a pattern, one spec row | `e2e/scenarios/`, `e2e/world/`, spec 5 | none | M, 700 YAML | [x] |
| W1 | 5.3 to 5.5 | Sonnet medium | Two migrations, and each reader named here | `app_place.rs`, `cleanup*`, `app_retention.rs`, `pages.rs`, `data_sets/` | W0 | M, 500 | [x] |
| W2 | 5.6, 5.7 | Sonnet high | Security: VAM writes into a machine | `vsock_rpc.proto`, `vam-runtime`, `driver.rs` | W0 | M, 500 | [x] |
| W3 | 5.8 to 5.10 | Sonnet high | Security: whose files go where, half-made copies | new `app_copy.rs`, `use_app*`, `security.rs` | W1, W2 | M, 600 | [x] |
| W4 | 5.11 to 5.13 | Sonnet high | Security: a card that can't be skipped, and what its yes is for | new `page_publish/card.rs`, `security.rs`, `hitl.rs` | W3 | M, 600 | [x] |
| W5 | 5.14 to 5.17 | Sonnet high | Security and concurrency: two workspaces, the line, one commit | `page_publish.rs`, `page_publish/{in_the_line,shared}.rs`, `pages.rs` | W4 | L, 900 | [x] |
| W6 | 5.18 to 5.20 | Sonnet medium | A new route, on checks, line and keys that are there | new `page_restore.rs`, `api/pages.rs`, `page_calls.rs` | W5 | M, 600 | [x] |
| W7 | 5.21, 5.22 | Sonnet low | Texts, types, statuses | `openapi.yaml`, `apps.head.md`, docs | W6 | S, 300 | [x] |
| W8 | 5.23, 5.24 | Sonnet high | Security: who may open an approval | `page_publish/card.rs`, `page_restore.rs` | W6, **TA6 W1** | S, 250 | [x] |

W1 and W2 share no file and may run side by side in two worktrees.

**Once per pull request, by one Sonnet agent of its own:** what phase 1 lists under "Once per pull request", with `vam-runtime` and `vam-spec`. **Scenarios, run in the session, no CI:** those of the pull request and
`an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays,a-new-column-keeps-all-data-of-an-app-made-of-files,an-agent-tests-an-app-made-of-files-with-made-up-data,an-agent-asks-and-presses-a-shared-app,an-agent-is-refused-like-its-person,a-free-button-of-a-shared-app-stays-free,a-moved-app-outlives-its-old-workspace,deleting-a-moved-app-leaves-nothing-on-the-disk,a-workspace-deleted-with-keep-still-runs-its-app,a-pin-of-a-moved-app-stays-and-is-not-refreshed-by-an-agent,a-background-job-comes-back-for-review-and-applies`.

**Security review, once per pull request, read-only, against the spec:** the message (path, links, whose machine, no way to read), the card that can't be skipped, which machine gets each request, every reader of links; in PR 2 the route, a stored answer after a lost level, and the addition.
**Guest image:** new. `scripts/build-rootfs.sh` once W2 to W5 are merged, then one real run by hand on a microVM: copy, change, publish, go back. **Not run until the release:** that run and `vam-orchestrator`'s integration tests.

### W0: the scenarios
- [x] `TA-5.1` **The eight scenarios and the world piece**, pending; what each shows is in the spec's table and under "The addition". The folder comes from the title (`Snack money`: `apps/snack-money`, then `-2`). In the last one: the owner shares an app with an approvers-only button; a
  colleague with "change" publishes it as `:free`, and is refused without a card; the owner's agent does the same and the card names the button; after that the colleague's going back is not refused.
- [x] `TA-5.2` **The addition in the spec**, as above.

**Trap:** the scenario of the old folder stays green until W5; don't touch it here.
**T0:** `cargo run -p vam-e2e -- check`; the eight once, each red at its named step.

### W1: links and versions
- [x] `TA-5.3` **The kind of a link** (R152). The two columns, old rows `moved`, the readers of fact 1 one by one, `linked_app`. Tests: each reader with a link of each kind; a workspace of a colleague that is deleted, emptied and cleaned while the app lives; the app's data deleted, and the
  colleague's saves are untouched; a database from before.
- [x] `TA-5.4` **The end of a link** (R144). Copies' links go with the app (`delete_page_rows`) and with the workspace; `moved` ones as today. Tests: an app deleted; a level that ended and came back; a folder with a dead and a living link; a workspace whose old saves hold data.
- [x] `TA-5.5` **Who and from what** (R140's columns, R148's version without a run). The two columns, `published_by` for every publish, and the readers of fact 7: no event for a version without a run. Tests: a version from before, from a restore, without a run.

**Trap:** `moved_away` must go on refusing in W1. **T1:** `cargo test -p vam-orchestrator --lib -- app_place app_move cleanup app_retention data_sets pages:: copies restore`. Scenarios: `a-moved-app-outlives-its-old-workspace,deleting-a-moved-app-leaves-nothing-on-the-disk`.

### W2: the message
- [x] `TA-5.6` **In the machine** (R132). `PutNewFolder { folder, files }`, answer: done, or a refusal with a code. Only `apps/<name>`, only names of an app's files (the shared `is_app_file`), at most 2 MiB. Written next to its place and renamed at the end, as the agent's user. It never follows a link, on
  no part of the way, and leaves nothing behind when it fails. Tests: the spec's list, `apps` itself a link, a folder that appears between the check and the rename.
- [x] `TA-5.7` **From VAM** (R132, R133). The exchange in `driver.rs`, in pieces when long; "doesn't know the message" as an answer of its own. Tests: a machine that knows it, one that doesn't, one that never answers, a link that breaks after the message.

**Traps**
1. Open the long way in (fact 3) for this name only; every other method stays refused in pieces.
2. The rename must fail when the target is there, an empty folder too (`RENAME_NOREPLACE`). **T2:** `cargo test -p vam-runtime --lib -- put_folder app_handler`; `cargo test -p vam-orchestrator --lib -- driver`; `cargo check --workspace`.

### W3: taking a copy
- [x] `TA-5.8` **The call** (R130, R133). `copy` in `parse`, `Request`, `plan`; `let_in` with "change", also again after a wait; the refusals; the mark of the chat before the answer. No card unless the rule asks. The version's files by `pinned_files`, so `data/` can't be in them. The text of the tool,
  and its length. Tests: each refusal and its order, a shared App's run, a job, each cause of a mark.
- [x] `TA-5.9` **Name and link** (R131, R132). The name; then the link as "being made" with the kind `copy`; then the message to the run's own machine; then "made". "There is already one" from the machine takes the next number, at most five times. Tests: the spec's, and VAM stopped before and after the message.
- [x] `TA-5.10` **`try_app`** (R134), as in fact 4, for a folder and a file in it.

**Traps**
1. The files of the machine may be newer than the saved ones: the machine has the last word on a name.
2. The path in the link is the folder without `/` at the end, as the move writes it.
3. Add `app_copy.rs` to the list of sources at `host_tools.rs:8412`.
4. TA6 changes `check_press` in `use_app.rs`; stay out of that function. **T3:** `cargo test -p vam-orchestrator --lib -- app_copy use_app security host_tools::`; `cargo test -p vam-runtime --lib -- try_app`. Scenarios: `an-agent-tests-an-app-made-of-files-with-made-up-data,an-agent-asks-and-presses-a-shared-app`.

### W4: the card
- [x] `TA-5.11` **Before any card** (R135, R136, R145). For kind `app` and a linked folder: level, app, no job's copy, base; the words of R136 with the name of who published, or without a name when it isn't known. A test for each, and that none leaves a card or a row.
- [x] `TA-5.12` **The card** (R137). In the gate, after Cedar allowed or asked; a rule that denies shows none. No "Always", nothing to change on it. "For 5 people" counts active people with a level, without the owner. Tests: rule, saved choice and App rule that allow still ask; an owner's name and a title in one line.
- [x] `TA-5.13` **The yes** (R137). `publish_plan`, spent on sight, compared after. Tests: another app, base, title, save; more people and fewer; a restart between card and yes; two cards at once.

**Traps**
1. `page_publish` for all else must take today's path: the same tests, unchanged. Don't call the new gate for a card, a document or a folder without a link.
2. A lookup that fails refuses. It never falls back to a private publish.
3. The path of the call is cleaned first (`normalize_entry_path`), or `apps/x/../y` finds no link. **T4:** `cargo test -p vam-orchestrator --lib -- page_publish security hitl choice_use use_app`. Scenario: `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`.

### W5: publishing back
- [x] `TA-5.14` **The target**, a change without a new behaviour, committed by itself: `run`, `prepare_small_app`, `Publishing`, `look`, `prepare` take it. T5 is green before the next item.
- [x] `TA-5.15` **In the place** (R138, R139, R141). The files of the card's save, the shared reader, the line as the person (`place_turn`), the start, level, base, title and people again, then check, look, trial. Tests: which machine each request goes to; a level that ends in the line; a full node; the pairs of R141.
- [x] `TA-5.16` **The commit** (R140, R142). `store_files` in the place, the page's own path in `page.json`, version, `published_by`, `made_from` and the base in one commit; then the prepare, still in the line. `refresh` is left out with a warning and an old note stays. Tests: VAM stopped before and after; `?since=`; a kept
  look isn't shown; pins keep their size; a second publish from the same folder.
- [x] `TA-5.17` **Told** (R143). The card in the chat, the receipt with title and owner, the company's rules. The old scenario goes, four turn green.

**Traps**
1. Never hold the lines of two workspaces. Nothing takes the chat's line here.
2. `prepare_small_app` runs its check **before** the line today. For a place it must run in it, because it needs the machine.
3. `take_back` for the place's session after a check and a look, as an open does, or a later save is allowed that nobody asked for.
4. The sum of line, start, check, look, trial and prepare stays under the 630 s that the machine waits: add it to `the_longest_wait_is_under_what_the_machine_waits`.
5. Past about 1,000 lines stop after 5.15, with the refusal of "Decided" still there. **T5:** `cargo test -p vam-orchestrator --lib -- page_publish pages:: app_open app_queue small_app receipt`. Scenarios: the first four of the delta, `a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays`.

### W6: going back and the versions
- [x] `TA-5.18` **The route** (R146, R148, R149). Order: access, level, small app and shared, body, key, limit, line, `newest`. The mixed files; `published_by`, `made_from`, run and agent empty; no link changes. Tests: the spec's list; the version is gone by its turn; `newest` with and without.
- [x] `TA-5.19` **Does it fit** (R147). `check` and `look` in the place; never a trial and no new change file. `does_not_fit` with file, line and reason. An app without data is only checked. After the commit the one prepare, so that the first screen is made. Tests: a question and a button that don't fit; no data; a machine that hangs.
- [x] `TA-5.20` **The versions** (R150). Open to "change"; `publishedBy`, `madeFrom`, `runId` as in question 3. Tests: each level, a stranger, an admin; a closed account; versions from before.

**Traps**
1. A stored answer is given only after the level was asked again.
2. The version's title is the newest one's, and a title inside the old `app.blocks` changes nothing.
3. Compare with the newest version **in** the line. **T6:** `cargo test -p vam-orchestrator --lib -- page_restore api::pages page_calls app_call pages::`. Scenarios: the three of the delta.

  Built so: the version is made in `page_publish/restore.rs`, and its commit writes the request's answer too. Data whose change files have not run (after going back in the data) is not looked at
  and never tried: 503 `app_data_unavailable`, "open the app and try again". `vam-e2e` now picks a list element by a number too (`versions.version=3`).

### W7: the papers
- [x] `TA-5.21` **What the agent is told** (R151). `apps.md` within 500 bytes and 8 KiB, the tool's description within 1,000 characters.
- [x] `TA-5.22` **Papers.** `docs/api/openapi.yaml` and its types, `tools.md`, `e2e/docs-features.yaml`, statuses, the rows in the other specs named in "Spec changes", one sentence at the end of the `vam-app` row in `AGENTS.md`, this tracker.

  Note for the release: data with change files not yet run answers a going back 503 `app_data_unavailable`. Older guest images ignore `no_values`, so the image and the daemon ship together. TA-R137 stays pending until W8 (`:approvers`).

**T7:** `cargo test -p vam-orchestrator --lib -- pages_skill use_app openapi`; `npm run check:gen` in `sdk/typescript`; `cargo run -p vam-e2e -- check`.

### W8: who may open an approval
- [x] `TA-5.23` **Refused for all but the owner** (the addition at R137, R146). One function, `opened_buttons(newest, new)`, over the marks of both `actions.sql`. A publish: at the gate if the save can be read there, else before the line, and always again in the line; `page_refused:`. A going back: in the line, 403 `owner_only`. If the newest version's
  marks can't be read: refused. Tests: `:free`, `:ask`, gone, renamed, another button added; a mark that came while the card was open; an owner who changed meanwhile.
- [x] `TA-5.24` **The owner's card** names each such button: "Anyone who may press can now press: approve". It is part of the yes. The words in `openapi.yaml`; the scenario green. An owner who goes back is not refused, and no answer changes.

**Needs from TA6, and no more: its W1** (`TA-6.2`, `TA-6.3`: `Mark::Approvers` in `vam-spec/src/app_files`, and `approversOnly` in the published `page.json` with `AppManifest::approvers_only`). Not the picking of approvers (its W3), the check at a press (its W4) or the activity. TA6 gets from here `published_by`, `made_from` (its
`who_published`), and the kind `version_restore`, which its list must not show as a press.
**Trap:** at the gate the files can't be read on a microVM (fact 5). There the refusal comes from the run of the tool, which first reads the save and only then asks: see question 1. **T8:** `cargo test -p vam-orchestrator --lib -- page_publish page_restore`; `cargo test -p vam-spec --lib -- app_files`. Scenarios: the new one, `only-approvers-press-an-approvers-only-button` if it is there.

### Beside the other pull requests of the lane
| Who | Where it meets this phase | How to keep it small |
|---|---|---|
| TA6 | `use_app.rs`, `app_call.rs`, `pages.rs`, `page_calls.rs`, `apps.head.md`, `openapi.yaml` | New files here; W8 last; the texts in W7 only |
| TA7 | `published_by` and the levels after a new owner; `app_copies` | The owner is read at each step, never kept in a plan or a link |
| All | This tracker, `openapi.yaml`, "Spec changes" | Keep both sides. Merge the lane in before W1, W4, W6 and W8, not between |

### Risks, in order
1. **A yes is used for something else** (R137, R138): other files, app or people. The plan with the card, read again in the line; the security review.
2. **A copy's link is taken for a move** (R152): a colleague's saves are cut or the app's data is lost. One reader for both kinds, a test for each of the others.
3. **A publish hits the wrong machine or workspace** (R138, R140). The target as one struct, a test that records every request.
4. **A half-made copy** makes a second private app (R132). The link is written first, and refuses.
5. **A publish holds the line of everybody** for its start, check, look and trial. A press waits 15 s and then hears `app_busy`. The spec accepts it (question 2 there).

### Open questions
All six defaults approved by the coordinator for Roshan, 2026-12-31.

| No | Question | Default | Changes behaviour, a route, a code, a format or a decision? |
|---|---|---|---|
| 1 | The gate can't read the files of a microVM's save, but R137 and the addition want the marks and "these files" judged before the card. Read them where? | Give the gate the few files through a blocking read off the runtime, at most 5 s; if that fails, refuse and show no card. The yes is for the save | No, but it is the one new way of reading in the gate |
| 2 | Is a button that is **gone** also "removed"? | Yes, only the owner may take an approvers-only button away | Yes: wider than the words "removes or loosens" may mean |
| 3 | `runId` of a colleague's publish: shown to the owner? | No, only of the owner's own runs, as phase 4 did for the history and TA-R187 will | Yes: narrower than R150's "only for the owner" |
| 4 | After a restore on a new node no folder has a link, so the old folder would publish a private second app | Accept for now, say it in the docs: take a new copy. Follow-up: links in the copies | No for the default; the fix is a format |
| 5 | The owner goes back to a version without the mark: say so? | Allowed, the answer stays as in the spec; the screen warns in phase 8 | No |
| 6 | Two pull requests in place of three? | Yes; W8 is a third one only if TA6 is late | Only the delivery |

### Coverage
R130: 5.8. R131: 5.9. R132: 5.6, 5.7, 5.9. R133: 5.7, 5.8. R134: 5.10. R135, R136: 5.11. R137: 5.12, 5.13, 5.23, 5.24. R138, R139, R141: 5.15. R140: 5.5, 5.16. R142: 5.16. R143: 5.17. R144: 5.4. R145: 5.11 (a job's copy finds the link of its main workspace by `linked_app`, 5.3).
R146, R148, R149: 5.18. R147: 5.19. R150: 5.20. R151: 5.8, 5.21. R152: 5.3. All 23 have an item.

### Known limits
Found by the security review of W5.
- A machine that is killed while it takes a copy can leave `apps/.vam-new-*` in the workspace.
- The check of the audience at a publish compares only the number of people, not who they are.
- A publish to a shared app has SQLite's words left out by `vam-app` (`no_values`). A machine image from before that field ignores it.

## Phase 7 breakdown

Written 2026-12-31 against `7cae9c77`. The contract is `spec/features/team-apps/7-owners.md` (approved); nothing here adds to it. All is read in code; nothing was built or run. **Benchmark delta:** none.
Files without a crate are in `crates/vam-orchestrator/src/`. A wave's agent reads this head, "Decided for all waves", its own part, "Rules for every wave" of phase 1, and the TA-R ids named there.

### Facts checked in code
**Fits the spec:** the columns to change are `owner_user_id` in `pages`, `spaces` and `data_sets`, no fourth. `app_copies` names no owner, a place has no agent, App, background job or create key. The rows of ended
sessions, runs, presses and finished deletes (`data_removals`) name who it was then and stay. The copies read the owner from `pages` and `spaces` (`copies/facts.rs:134, 173`), so a change alone makes a new list.

**Gaps in today's code that an owner change opens**
1. **A change that waits doesn't look at the owner again.** `share` (`app_move.rs:97`) saves with the owner of *now*; `go_back` and `delete` (`page_data/turn.rs:193, 233`) read the page again but not whose it
   is. So an old owner's request that waited would share, set back or **delete** the new owner's app.
2. **A press keeps the owner from before its wait.** `ctx.owner` is set in `gate` (`app_call.rs:437`), and `published_since` (`core_press.rs:343`) returns early when the version is the same. The machine would start for
   the old owner. An open reads fresh (`app_open.rs:269`).
3. `may_press` (`app_call.rs:489`) uses the page in hand for the owner, and `home_of_page` (`app_place.rs:158`) wants its owner to match the place's. A person who becomes owner between two reads gets a false 404.
4. `Refusal::Busy` answers **409** and `NotSaved` `app_data_not_saved` (`page_data.rs:84`). The spec's table wants 429 `app_busy` and 503 `app_data_unavailable`: the route needs its own mapping.
5. `set_page_audience_in` can't be used: it sends the old owner `app.shared` and, with phase 6, writes `shared` and `level` events.
6. Notices are unique by person, kind and subject. Moving one with `UPDATE user_id` breaks when an app comes back to an earlier owner, and leaves its unsent mails with the old one. Resolve and write anew with `record`.
7. `proto_to_json` leaves out empty lists, zero and false: `sharedApps: []` must be written by hand. `runId` is `required` in `openapi.yaml:1255` and must become optional.
8. VAM's own accounts (`operator`, `local`) never get a level (`is_nameable_user_id`). See question 3.

### Scenario delta
Both new ones: `needs: process`, `agent-that-builds-apps`, land `pending` with `expectFail: { step, class: product }`. No new step or world piece. The maker is an `org-member`, never `org-admin` (fact 8).

| Scenario | Proves (TA-R) | Copy from | Red today at | Green in |
|---|---|---|---|---|
| `an-owner-passes-an-app-on` | 200 to 205 | `only-the-owner-manages-a-shared-app` | the `PUT .../owner`: 404, not 200 | W3 |
| `an-admin-passes-on-the-apps-of-a-closed-account` | 200, 206, 208, 209 | `a-shared-app-works-after-its-owners-account-is-closed` | the admin's first `PUT`: a 404 without `errorCode: page_not_found` | W2 |

Unchanged and green: `a-shared-app-works-after-its-owners-account-is-closed`. TA-R207 and 210, and all races, have unit tests only, as the spec says.

### Waves
One after the other in one worktree, each in a fresh agent. **One pull request** into `feat/team-apps`. Needs only phase 2.

| Wave | Items | Model, effort | Why | Depends on | Size | Status |
|---|---|---|---|---|---|---|
| W0 | 7.1 | Sonnet low | Two scenarios after a pattern | none | S, 250 YAML | [x] |
| W1 | 7.2 to 7.5 | Sonnet **high** | Security and concurrency: one commit, and every waiting request | W0 | M, 800 | [x] |
| W2 | 7.6 to 7.8 | Sonnet **high** | Security: who may pass on, admins, the closed account | W1 | M, 700 | [x] |
| W3 | 7.9 to 7.12 | Sonnet medium | Notices and fields after a pattern, copies, papers | W2 | M, 600 | [x] |

`CI: scenarios=an-owner-passes-an-app-on,an-admin-passes-on-the-apps-of-a-closed-account,a-shared-app-works-after-its-owners-account-is-closed,only-the-owner-manages-a-shared-app,a-removed-person-is-refused-at-the-next-click,a-colleague-opens-and-presses-a-shared-app,a-colleague-is-told-once-that-an-app-was-shared,the-owner-goes-back-in-the-data-of-a-moved-app,deleting-a-moved-app-leaves-nothing-on-the-disk,a-moved-app-comes-back-in-its-own-place-after-a-restore,a-failed-save-tells-the-owner-once`
No CI runs on the lane: the thread runs this line itself, once, after W3, with what phase 1 lists under "Once per pull request". **Not run until the release:** `vam-orchestrator`'s integration tests, a microVM.

### Decided for all waves
- **Order of locks:** `audience_order.turn(page)`, then `hold_for_move(place, page, 15 s)`, then the store. So a share and a pass-on never cross, and presses that wait go after it. The work is `detached`.
- **The machine:** a save that fails while it is put away refuses. An old "not saved" mark with no machine there doesn't (question 2). A delete that has begun refuses with 503.
- **`home_of_page`** finds a place by `app_place_of` alone. Its callers have checked the person before; the owner stays a condition for ordinary workspaces.
- **"Shared with anyone now"** is `shared_with_anyone_in(conn, page_id)` in `page_share.rs`: in its place, and an active person other than the owner has a level now. Phase 6's branch (`claude/project-thread-di9m7t`) has it. If it isn't in the lane yet, copy it with that name and signature.
- **`app_events`** (phase 6's plan, W6, is the agreement): `(id INTEGER PRIMARY KEY AUTOINCREMENT, page_id, user_id, kind, detail TEXT NOT NULL, at INTEGER NOT NULL)`, index `(page_id, at, id)`, new file `app_events.rs`, `add_event_in(tx, page_id, user_id, kind, &detail)`.
  Ours: kind `owner`, `user_id` = who did it, `detail` `{"from","to","asAdmin"}`. Look in the lane at the start of W1. **There:** add only the kind. **Not there:** make the file, `CREATE TABLE IF NOT EXISTS`, delete the rows in `delete_page_rows`, and name the table in `app_retention/tests.rs:1249` and `copies/tests/secrecy.rs`; tell phase 6's thread.
- **`app_told`** (phase 6, `app_values.rs`): **there**, `DELETE ... WHERE page_id` in the commit, with a test. **Not there:** don't make it; write one line under "Found in" here, and phase 6 adds the delete to `app_owner.rs`. TA-R205 then stays pending for that part.
- **Phase 4**: if its presses are in the lane, they must take the owner at their turn too (`rg owner_user_id use_app*`). If not, leave that line for phase 4.

### W0: the scenarios
- [x] `TA-7.1` Both (R200 to 206, 208, 209), as in the spec's table. Written without the activity step: the route is not in the lane, so R206 is left for the later phase. In the second: `sharedApps.0` with title, `people`, `wholeCompany`, the same on a repeat, and `sharedApps: []` at the end. The activity step (R206) only if `GET .../activity` is in the lane; else leave it for the later phase and say so. The new owner deletes the app at the end.
**T0:** `cargo run -p vam-e2e -- check`; both once, red at the named step. **Files:** the two models above, `e2e/README.md:616`.

### W1: the change itself (new file `app_owner.rs`)
- [x] `TA-7.2` **Waiting requests** (R200, R204). `share`, `go_back`, `delete`: at their turn, `NotFound` when the owner is no longer the one the caller was read as; an admin's delete of data goes on. Tests: each waits, the owner changes, nothing happens to the app.
- [x] `TA-7.3` **A press at its turn** (R201). In `admit`, `ctx.owner` and the owner in `ctx.page` from the page read there, whatever its version; `home_of_page` as decided. Tests: a press and an open of the old owner, the new owner and a third person wait over the change: they work, and the session's owner is the new one.
- [x] `TA-7.4` **The commit** (R201, R202, R206). In one `durably` transaction, after reading again: page, place, old owner as expected, no delete begun, the new person active and nameable, the right of the caller. Then the three tables, `audience_updated_at`, the new owner's row out, the old owner's row deleted and written as `change` if
  their account is open, `owner` becomes `users` then, the event, `app_told`. After an error, where the owner is says what happened, as `write_step` does.
- [x] `TA-7.5` **Stops** (R201, R202). A `Watch` as in `app_move.rs`. Tests: a stop before and after the commit, an unsure commit; a machine that can't save; **a test that lists every column of the schema whose name has `owner` and fails on one that is neither changed nor on a list with a reason**; each audience, 50 people become 51, a closed old owner, an app back to its first owner.
**Read:** `app_move.rs:66-132, 316-420`, `page_data/turn.rs:180-430`, `app_call.rs:437-530, 786-880`, `core_press.rs:343`, `page_share.rs:337`.
**T1:** `cargo test -p vam-orchestrator --lib -- app_owner app_move app_place app_call app_open page_data page_share app_retention copies::tests::secrecy`. Scenarios: `a-colleague-opens-and-presses-...`, `only-the-owner-manages-...`.

### Found in W1
- `app_events` was not in the lane: `app_events.rs` is new, with the table, `add_event_in` and the delete with the page. **Phase 6** adds its kinds only.
- `app_told` is not in the lane. **Phase 6** adds `DELETE FROM app_told WHERE page_id` to `in_the_commit` of `app_owner.rs`, with a test; that part of TA-R205 is pending until then. Its `approver` column needs nothing: the old owner's new row takes the default 0.
- Phase 4's presses are not in the lane. When they are, they take the owner at their turn too.
- `shared_with_anyone_in` is copied into `page_share.rs` with phase 6's name and signature.
- Every rule of the route's table but the body and the replay (TA-7.7) is in `may_pass_on`, which `pass_on` asks before the place is held and again in the commit. It answers `NotPassed`, one value for each row.
- `app_owner.rs` has `#[allow(dead_code)]` on `pass_on`: W2 removes it with the route.
- A second pass-on that waited answers `owner_only`, not "not found": it is checked as a new one. A share, a going back and a delete that waited answer "not found".

### W2: the route and the closed account
- [x] `TA-7.6` **`PUT /v1/pages/{id}/owner`** (R200, R209), new file `api/page_owner.rs`. App key as on the audience route. An admin (`has_users_admin`) counts only while the owner's account is closed, asked fresh and again in the commit, before "a level but not the owner" gives 403. For an admin also `shared_with_anyone_in`, else 409. The answer has the three fields and no more. Tests: each row of the table, each pair in order, a person closed and an owner's
  account closed while it waits, an admin with and without a level, an admin who names themselves (allowed, the event says so).
- [x] `TA-7.7` **The same request again** (R207). Before the access check: the last `owner` event is by this caller and to this person, who still has the app: 200, no notice, no event. Tests: old owner, admin, passed on once more, passed back.
- [x] `TA-7.8` **`sharedApps`** (R208). `api/users_admin.rs:117`: after `deactivate_user`, also for a closed account; one query, the apps in a place owned by them that `shared_with_anyone_in` accepts. `people` = active named people with a level, `wholeCompany` = `orgLevel` while the switch is on. Fact 7. Tests: private, stopped, org with the switch off, two apps, none.
**Read:** `api/pages.rs:118-133, 892-940`, `api/page_data.rs:137-165`, `api/users_admin.rs`, `users.rs:1010-1046`, `page_share.rs:127-225`.
**T2:** `cargo test -p vam-orchestrator --lib -- app_owner api::page_owner api::pages api::page_data users page_share`. Scenarios: `an-admin-passes-on-...`, `a-shared-app-works-after-...`.

### Found in W2
- `users:admin` is asked again in `may_pass_on`, by the asker's account as it is then (role and closed), so also in the commit. A key or session that is revoked or runs out during the wait (15 s at most for the place) is not read again, as on every route.
- The replay (7.7) is inside `pass_on`, after the page's turn and not in the route: a second copy that waited behind the first hears 200 too.
- `an-owner-passes-an-app-on` stays pending, now red at `then.1` (the notice, W3). The activity step of R206 is still left out: the route is phase 6's.
- `openapi.yaml` has neither the route nor `sharedApps` until TA-7.12.

### W3: what the people see, copies, papers
- [x] `TA-7.9` **Notices** (R205), in the commit. `Kind::AppPassedOn` (`app.passed_on`, info), text of the spec, target the page, no agent fields, as `record_app_shared`; none for who did it to themselves. The new owner's `app.shared` is resolved; an open `app_data.not_saved` as in fact 6. It ends when the app is passed on again or deleted. Kind list in `crates/vam-e2e/src/notifications.rs`.
- [x] `TA-7.10` **Fields** (R203). For an app in a place, `page_json` leaves out `originThreadId` unless the thread's workspace belongs to the page's owner, and the versions leave out `runId` unless the run is theirs (`run_owner_user_id`). Private pages stay as they are. Tests: page, list, pins, versions; an app that was never passed on shows both.
- [x] `TA-7.11` **Copies and old saves** (R210; the spec's builder note, R18). Tests only, unless one fails: the next round sends new lists, a restore gives the new owner, an older copy the old one; the new owner deletes the data, and the next clean-up clears the old saves in the old owner's workspace.
- [x] `TA-7.12` **Papers** (R200, 203, 205, 208). `openapi.yaml` and types, `docs/src/content/docs/orchestrator/notifications.md`, one sentence in `AGENTS.md`, `e2e/docs-features.yaml`, "Spec changes" rows for R51, R53 and R59 in `2-levels.md`, statuses, this tracker.
**Read:** `notifications.rs:438-505, 618-690, 834, 2205`, `api/pages.rs:85-115, 530`, `pages.rs:168-205`, `copies/facts.rs:120-190`.
**T3:** `cargo test -p vam-orchestrator --lib -- app_owner notifications notify_delivery api::pages api::pins copies restore cleanup`; `cargo test -p vam-e2e --lib`; `npm run check:gen` and `npm test` in `sdk/typescript`. Scenarios: `an-owner-passes-...`, `a-colleague-is-told-once-...`, then the CI line.

### Found in W3
- Phase 6 is not in the lane (no `app_told`, no activity route): the `app_told` part of TA-R205 stays pending, and no scenario reads the activity.
- Phase 4's presses are in the lane. A shared press waits in the place's line with the page read before: it now takes the owner of its turn for the data and the machine (`use_app/shared.rs`).
- TA-7.11 (R210): `restore/tests/app_place.rs` has a pass-on before a copy and after it. No test yet that the new owner's delete of the data clears the old saves in the old owner's workspace.

### The final review (read-only, Sonnet high, a security review of its own)
1. **Who gets in:** every row of the route's table, order included; no answer tells a stranger that the app exists or who owns it; the replay (7.7) answers only who did it.
2. **An admin:** nothing while the owner's account is open, asked again in the commit; naming themselves works only for a closed account, and the event has `asAdmin`; passing to another gives them no new access.
3. **Races:** press, open, kept answer, share, go back, delete, a second pass-on and closing either account, each before, during and after the commit. No machine of the old owner is left or starts.
4. **Every table that names an owner:** the test of 7.5, and what is held in memory (`app_queue`, `app_use`, `CallContext`).
5. **What leaks from the old owner:** `originThreadId`, `runId`, workspace ids, notices and their mails.

### Found in the review (passed, small findings, fixed)
- The data's history of an app in its own place named runs of an earlier owner (`agent_edit`, `tables_changed`, an old press of an agent). `page_data/looking.rs` now leaves `runId` out unless the run is the current owner's, as the versions do.
- Added the test that a new owner's delete of the data clears the old saves in the old owner's workspace (TA-7.11).
- `get_thread` has its doc comment again (`spaces.rs`).
- "Safety" of the spec says that the replay (TA-R207) answers also after the caller lost their admin right.

### Open questions
| No | Question | Default | Changes behaviour? |
|---|---|---|---|
| 1 | The table puts "is the owner already" (400) before access (404). A stranger could then find out that an app exists and who owns it | Body and `person_not_active` first, then access, and "is the owner already" after it | **Yes, the order** of one row. Against TA-R46 otherwise |
| 2 | Refuse when an old save failed and no machine is there? R201 says "can't save" refuses, R205 moves an open "not saved" notice | Only a save that fails now refuses. Else a closed owner's app could stay stuck | No, the only reading that fits both |
| 3 | The old owner is `operator`: such an account can't have a level | No row; they lose access, and an app only they had stays `owner` | No, today's rule. Only on nodes used with the bootstrap key |
| 4 | "`Idempotency-Key` as for the other writes": the page's audience route asks for none | Taken, not required; R207 makes a retry safe | No |
| 5 | A closed owner's app goes to the only named person: `users` with nobody named | Leave it so; nobody else has access | No |

### Coverage
R200: 7.2, 7.6. R201: 7.3 to 7.5. R202: 7.4, 7.5. R203: 7.10. R204: 7.1, 7.2. R205: 7.4, 7.9. R206: 7.4. R207: 7.7. R208: 7.8. R209: 7.6. R210: 7.11. All 11 have an item.

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-30 | 1 | W1 to W5: the 17 scenarios and the `place-of-app` step; an app's own place; the move on the first share; deleting, old saves and the old workspace; the refusals of a publish from the old folder and of a pin refresh; the papers. W6 (copies and restore) is left. Scoreboard: 15 of the new scenarios green, 2 pending (W6); fix cycles and wall time not recorded |
| 2026-12-30 | 1 | W6: the mark of an app's own place in its list, the restore that makes the place again, the papers. Scoreboard: all 17 new scenarios green; fix cycles and wall time not recorded |
| 2026-12-30 | 1 | Verified, with the last review points: the report of a restore for an app in its own place, the missing tests and the spec changes found in the build. Pull requests 632 and 635; waves 3 to 6 are in one pull request. Scoreboard: all 17 new scenarios green; fix cycles and wall time not recorded |
| 2026-12-30 | 2 | W7: the `app.shared` notice, the levels in the copies and the restore, the papers. Scoreboard: the 3 scenarios of the wave green; wall time not recorded |
| 2026-12-30 | 3 (VAM) | W1 and W2: pins of shared apps and the papers. Scoreboard: the 2 new scenarios are no longer pending and pass. Also passed: lib tests for pins, page_share, pin_refresh, pin_app, app_place (113); pin_refresh_api, pin_stored_call_api; vam-e2e check; 7 scenarios; openapi_yaml (16); sdk (25). Not run: CI, full workspace, microVM; fix cycles and wall time not recorded |
| 2026-12-31 | 7 | W1: the change of owner itself (`app_owner.rs`), `app_events`, waiting requests and presses read the owner again. Scoreboard: the 2 scenarios of the wave green, the 2 new ones pending (W2, W3); lib tests of the wave green; wall time not recorded |
| 2026-12-31 | 4 | W0 to W4: agents find, read, ask and press shared apps; history, receipt, tool and guide texts, docs, openapi. All 14 requirements met. Scoreboard: the 3 new scenarios green, 0 red; fix cycles and wall time not recorded |
| 2026-12-31 | 2 | Verified. Scoreboard: all 13 scenarios of the phase green; 5092 lib tests; two reviews on Opus; the app spec `team-apps.live` passed. Next: plan and build phase 4 (`4-agents-use-shared-apps.md`); phase 3 in Squrell App is its own work. The lane is not released before phase 5 |
| 2026-12-31 | 5 | W0: plan and six default answers approved (coordinator for Roshan); the eight scenarios and `agent-that-changes-shared-apps`, pending; the `:approvers` rule in spec 5. Scoreboard: 0 green, 8 red for the right reason, 0 fix cycles |
| 2026-12-31 | 5 | W4: the card of a publish to a shared app and its yes (`page_publish/card.rs`). The old-folder scenario approves the card. Scoreboard: 5 delta scenarios red at later steps (W5, W6), old-folder, W3's two and `a-wrong-change` green; lib tests of the wave green; clippy of `vam-orchestrator` clean; wall time not recorded |
| 2026-12-31 | 5 | W5: a publish from a linked folder goes to the shared app, checked, tried and stored in the app's own place (`page_publish/shared.rs`); the old-folder refusal and its scenario are gone. Scoreboard: 4 more delta scenarios green, 4 red (W6, W8); 94 app and sharing scenarios pass; 884 affected lib tests; clippy and fmt of `vam-orchestrator` clean; no CI, no microVM; wall time not recorded |
| 2026-12-30 | 6 | W5, built before W3 and W4 (no code of theirs is needed): the values of presses of a shared app are kept with stored secrets and key shapes hidden, deleted after 90 days, with the data and with the app; `typedValuesNote`. The marketplaces' access keys are hidden too, not only `host_secrets`. TA-R182 to TA-R185 met by unit tests. Scoreboard: the three scenarios of W5 stop at the activity list (W6); 0 fix cycles of the code, wall time not recorded |
| 2026-12-31 | 6 | W3: the owner picks approvers (`approver` on each named person, told back by the audience route and as `page.approver`), kept in the copies and brought back by a restore. TA-R176 to TA-R178 met by unit tests; `openapi.yaml` is W7's. No scenario run; fix cycles 0, wall time not recorded |
| 2026-12-31 | 6 | W4: only the owner and approvers press an approvers-only button, checked at the door, before a stored answer and at its turn; at most 30 refused presses a minute are kept; an agent never presses one. `audience_invalid` of the audience route now also comes as `errorCode`. TA-R171 to TA-R173 met. Scoreboard: `only-approvers-...` and `an-agent-never-...` active and green; `the-owner-sees-who-did-what` (also TA-R172) waits for W6 |
| 2026-12-31 | 6 | W6: `app_events` and `GET /v1/pages/{id}/activity` (TA-R186, TA-R187); `openapi.yaml` is W7's. Scoreboard: `a-secret-that-was-typed-...` and `what-people-typed-...` active and green; `the-owner-sees-who-did-what` stays pending, it presses faster than the limit of calls allows (green with the burst lifted by hand); 1 fix cycle, wall time not recorded |
| 2026-12-31 | 6 | W7: `openapi.yaml` and its types, `LevelError` for `approvers_only`, docs, the pages guide, statuses, spec changes. `the-owner-sees-who-did-what` waits 21 s between presses, so the real limit holds; now active and green. Scoreboard: T7 and that scenario green; wall time not recorded |
| 2026-12-31 | 6 | Security review fixes: a typed secret is hidden whole only, the owner's press is searched for their own secrets (TA-R183 reworded); a refused press keeps no values; the hash of what was sent goes with the values; the activity list names only buttons of the pressed version. Unit tests added for each |
| 2026-12-31 | 6 | Narrowed which secrets typed values are checked against (TA-R183 reworded; replaces the rule of the row above). An approvers-only button is also refused to an agent in a shared app before its machine is started. Unit tests updated and added |
| 2026-12-31 | 7 | W3: the notice, no earlier chat or run for the new owner, `openapi.yaml`, docs. Phase 4 merged in. Scoreboard: `an-owner-passes-an-app-on` active; the CI line (11) and phase 4's 4 shared-app scenarios pass; lib tests of the wave green; fmt, `cargo check --workspace`, clippy of `vam-orchestrator` and `vam-e2e` clean; wall time not recorded |
| 2026-12-31 | 6 | Phase 7 merged in: one `app_events`, the `owner` entry names people, `app_told` is emptied with a new owner (TA-R205), TA-R183 reworded |
| 2026-12-31 | 6, 7 | TA-R183: the 16 characters are counted without whitespace. TA-R184, TA-R202: passing an app on deletes the values and hashes of the old owner's own presses. Unit tests added |
| 2026-12-31 | 5 | W8: only the owner removes or loosens `:approvers` on a shared app, by a publish or a going back, checked again in the commit; the owner's card names the buttons. TA-R137 met, spec 5 verified. Scoreboard: the last delta scenario green; 46 of the 47 team-apps scenarios pass, `only-the-owner-manages-a-shared-app` is red at `then.1` since W6 (it still wants 404 for the versions with "change", which TA-R150 opened); its `then` waits for approval. No CI, no microVM |

### Found in W7 (phase 6)
- A scenario that presses more than 10 times in a row has to wait: 30 a minute per person, 10 at once.
