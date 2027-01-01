# Workstream: Full-blown apps

```yaml
status: active
slug: full-apps
current_phase: FA10
design_docs:
  - design/full-apps-small-app.md
  - design/full-apps-many-screens.md
specs: spec/features/full-apps/
branch: feat/full-apps   # VAM and Squrell-App
```

## Goal

An agent writes an app as a folder of short files, and the guest program `vam-app` runs it. This part covers apps with
one screen: they open at once, wake in the background, and keep their data when the tables change.

## Out of scope

- Sharing with colleagues (team apps). The drag board, calendar and timeline (app look).

## Locked decisions

Do not re-litigate without editing this list. All are from the design, approved 2026-12-29.

1. The app folder is the only app format in the end. rc.12 stops teaching the old format; its code goes after that release
   (changed 2026-12-30, chosen by the coordinator for Roshan).
2. The published version is what runs. The machine sends back data only; VAM draws the page.
3. VAM never opens an app's database. The core has no network and reaches only the app's data folder.
4. The core is started for each request. It is kept running only if FA8 misses a speed goal.
5. One new route, `POST /v1/pages/{id}/open`. No new agent tool.
6. Every agent can make and use apps without a setting. A rule that names the tool as denied still wins.
7. Squrell App keeps where a person is. VAM and the core remember no place (second design, 2026-12-30).
8. A press says the page version and the place it was drawn from. A button that became stricter since is refused.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

| | Phase | Needs | Spec |
|---|---|---|---|
| [x] | FA1 The core | | `1-the-core.md`, approved 2026-12-29 |
| [x] | FA2 Publish and press | FA1 | `2-publish-and-press.md`, approved 2026-12-29; #619, #623, #624 |
| [x] | FA3 Tables that change | FA2 | `3-tables-that-change.md`, approved 2026-12-29; #625, #626 |
| [x] | FA4 Agents test and use it | FA2; its part on changed tables FA3 | `4-agents-test-and-use.md`, approved 2026-12-29; #627 |
| [x] | FA5 Every agent | FA4 | `5-every-agent.md`, approved 2026-12-29; #631, #633 |
| [x] | FA6 Open and wake | FA2; FA3 for changed tables | `6-open-and-wake.md`, approved 2026-12-29; #628, #629 |
| [x] | FA7 In Squrell App | FA6; FA5 for the permissions screen | `7-in-squrell-app.md` in Squrell-App and `7-typed-text.md` here (the page script), approved 2026-12-29 |
| [ ] | FA8 Proof: speed, real machines, a real model | FA7, FA10 to FA16 | `8-proof.md` |
| [x] | FA9 Company rules | FA4 | `9-company-rules.md` here and in Squrell-App (the Look screen), approved 2026-12-29 |
| [x] | FA10 Screens | | `10-screens.md` |
| [ ] | FA11 Logic and lists | | `11-logic-and-lists.md` |
| [x] | FA12 Charts | | `12-charts.md`, approved 2026-12-30. Unproven: Safari, Firefox, a real touch screen, boxes under 250 px; the browser checks were throwaway Chromium scripts |
| [x] | FA13 Own blocks | FA10 | `13-own-blocks.md` |
| [ ] | FA14 Design | FA12, FA13 | `14-design.md` |
| [x] | FA15 Screens in Squrell App | FA10's spec | `15-screens.md` in Squrell-App, `15-new-screen.md` here (the page script) |
| [ ] | FA16 Agents write them | FA10, FA11, FA13, FA14 | `16-agents-write-them.md` |

FA8 comes last and proves the whole lane: `8-proof.md`.

## FA1 breakdown

Written 2026-12-29 against `feat/full-apps` `00f9ccb2`. The contract is `spec/features/full-apps/1-the-core.md`; nothing here
adds to it. "Tested" means tried on 2026-12-29 in a small program outside the repo, with the workspace's `rusqlite` 0.43.0
and SQLite 3.54.1. **Benchmark delta:** none; speed is FA8.

### Scenario delta

FA1 adds no scenario. Nothing in VAM starts the core before FA2, so tests run the real program instead.

| Scenario | Change | Layer | Why |
|---|---|---|---|
| `node-check-with-no-key-shows-the-local-features-and-changes-nothing` | changed: also expects `unknown app core [optional]: the base manifest does not list its tools` | process | FA-R18 |

W6 changes it first and sees it red for the missing row, then builds the row. There is no wave 0.

### Items

Every test on a "Proves" line is in one item. An item is done when its tests pass, the wave's checks are green, and the
requirement's `Proves` line names the tests.

**W1: types, shared parts, a static look**

- [x] `FA-1.1` **Request and answer** (FA-R1 types, FA-R6 `app_output`). New `crates/vam-spec/src/app_core.rs`; `lib.rs:5-9`;
  `app_output.rs:73-128`: a new `read_core` beside `read_answer`. The enum `HandlerAnswer` stays as it is, so `vam-orchestrator`
  (`app_call.rs:1360-1407`) and `vam-runtime` (`try_app/mod.rs:460-482`) don't change.
  Tests: `core` is kept for each kind of answer; an old answer reads as before, also one with a `core` of its own.
- [x] `FA-1.2` **Near names** (FA-R4, the measure). Move `nearest` and `matching` from `blocks/schema.rs:80-134` to a new
  `near.rs` with no feature; `blocks/schema.rs` re-exports `nearest`, so `blocks/check.rs:11` stays. Tests: the block tests, unchanged.
- [x] `FA-1.3` **Shared locks and clock** (Delivery). New public `crates/vam-ask/src/lock.rs`: `uri`, `settle`, `json_bytes`,
  `json_value` from `door.rs:23-74, 247-261`. `Clock` (`lib.rs:20-56`) is public already. No change in behaviour.
  Tests: the 20 tests and the program test of `vam-ask`, unchanged.
- [x] `FA-1.4` **The cutter** (FA-R3, statements). New `crates/vam-spec/src/app_files/sql.rs`: tokens, header lines, where a
  statement ends. Tests: `--name:`, Windows line ends, `;` in text, in both kinds of comment, in `""`, `[]` and backticks,
  in a trigger with `case ... end`, a doubled quote, an unclosed text.
- [x] `FA-1.5` **The crate and a static look** (FA-R6, FA-R18 `build-reader.sh app`). New `crates/vam-app`; `Cargo.toml:19`;
  `scripts/release/build-reader.sh:8-31`. The program reads a request, opens `app.db` read-only, runs the questions, prints
  the answer. Tests: a look answers with no environment; a broken request and one over 2 MiB end with code 2 and the fixed line.
  Done: the musl file is static, answers a look by hand, and its size is in the progress log (about 1.7 MB is expected).

**W2: the reader, all in `vam-spec`**

- [x] `FA-1.6` **Files and grammar** (FA-R1, FA-R2, FA-R3, FA-R5). `app_files/mod.rs`, `header.rs`, `notes.rs`. Tests: the to-do
  app; builds without default features; each refused name, a missing file, `query.sql`, both sides of 256 KB; each row of the
  grammar and its faults, each name kept free, no mark and both marks, a note on a table, a column and neither, a default with
  a comma; each first word in each file, behind a comment too.
- [x] `FA-1.7` **Faults** (FA-R4, reader). `app_files/fault.rs`; used but not declared, declared but not used. Tests: file, line,
  name, words and fix for each; near names for values, types and files; 21 faults.

**W3: what SQL may do, and the check**

- [x] `FA-1.8` **The list per place** (FA-R10). `vam-app/src/rule.rs`, `open.rs`. Tests: each statement FA-R10 names, in each kind
  of file, plain, behind a comment, inside `with` and inside a trigger, with the hash of `app.db` before and after; a sample
  row that sets off an updating trigger works.
- [x] `FA-1.9` **Rows** (FA-R9). `rows.rs`. Tests: each kind of value, 9007199254740993 out, `count(*)`, two `id`.
- [x] `FA-1.10` **The check and SQLite's faults** (FA-R7, FA-R4 SQLite side, FA-R3 `vam-app` side). `check.rs`, `fault.rs`. Tests: no
  rows, sample rows, a sample row that breaks a rule, an action whose trigger is wrong, no file touched; SQLite's message for a
  wrong table, column, value, function and syntax, one without a position, 21 faults; the tricky texts of `FA-1.4` are cut
  where SQLite cuts them (`rusqlite::Batch`).

**W4: look, prepare, press**

- [x] `FA-1.11` **Values** (FA-R8, FA-R9 the way back). `values.rs`, on `app_input::check_input` (`app_input.rs:98`). Tests: each type,
  each refused value, both ends of 64 bits, a date that does not exist, a default for a missing, a blank and a null value,
  `{x}` inside a value, 9007199254740993 back from text, 5 / 2 is 2.5.
- [x] `FA-1.12` **Look and prepare** (FA-R11, FA-R12, FA-R13). `look.rs`, `prepare.rs`. Tests: a delete with `returning`, a link, a
  folder without the right to write; no file, 0 bytes, a killed press, a killed start, WAL with and without rows left, no
  database, other tables; each look leaves the folder as it was; `tables.sql` killed after each statement, 8 at once, without
  `if not exists` started twice, no sample row.
- [x] `FA-1.13` **Press** (FA-R14, FA-R15 a question that fails). `press.rs`. After the
  save the connection is set to query only and has the list for questions (FA-R11). Tests: a failing second statement,
  `raise(rollback)`, `insert or rollback`, a foreign key, an unknown action; a question that fails after a press, the row is there.

**W5: limits and the lock on the commit**

- [x] `FA-1.14` **Limits** (FA-R16, FA-R15 too much). `open.rs`, `rows.rs`, `lib.rs`. Tests: both sides of each limit, an endless question, a sort over 64 MiB; a
  question that gives too much after a press, the row is there.
- [x] `FA-1.15` **Watchdog and commit** (FA-R17, FA-R15 time). `run.rs`, `main.rs`. Tests of the program: a slow `like`, 400 presses
  that end around the commit, the next look after a cut-off press; a question that runs out of time after a press, the row is there.
- [x] `FA-1.16` **The whole program** (FA-R6). `tests/program.rs`. Tests: each kind of request, a broken one, no environment, and
  neither output nor error stream holds a value, file or row that it should not.

**W6: the way to the machine** (FA-R18)

- [x] `FA-1.17` **Image and release.** `scripts/build-rootfs.sh:29-31, 180-199, 206-208, 429-437`; `scripts/release/package.sh:5, 10, 30, 37, 95-106`;
  `.github/workflows/release-build.yml:173-185, 234-238, 255, 268`; `scripts/e2e/run.sh:86,97`; `scripts/e2e/firecracker-assets.sh:120,146`.
  Tests: `package.test.sh:18-72`, `rootfs-reader.test.sh:72-92`.
- [x] `FA-1.18` **`vam node init` and `vam node check`.** `node_install.rs:307-411`, `node_check.rs:189-266`. Tests: install with and
  without it (`:1455`), the rebuild (`:1411`), the row (`:1021`).
- [x] `FA-1.19` **The scenario and the papers.** The scenario above; `NOTICE:81`; `AGENTS.md:66` (17 crates) and the table at `:134`;
  `installation.md:157`; the two "Same row there" rows in `harness-hardening/1-reader-in-the-kit.md` and `5-node-check.md`;
  the spec's `Proves` lines; `cargo deny`.

**Coverage.** R1: 1.1, 1.6. R2: 1.6. R3: 1.4, 1.6, 1.10. R4: 1.2, 1.7, 1.10. R5: 1.6. R6: 1.1, 1.5, 1.16. R7: 1.10. R8: 1.11.
R9: 1.9, 1.11. R10: 1.8. R11 to R13: 1.12. R14: 1.13. R15: 1.13, 1.14, 1.15. R16: 1.14. R17: 1.15. R18: 1.5, 1.17 to 1.19.

### Waves

One commit or more per wave on the working branch, checked before the next wave starts. One pull request into `feat/full-apps`
after W6. Size is code and tests together.

| Wave | Items | Model | Why | Needs | Size | Checks | Status |
|---|---|---|---|---|---|---|---|
| W1 | 1.1 to 1.5 | Sonnet medium | New crate and shared types; takes away the build risk first | none | M, 900 lines | B, `T1` | [x] |
| W2 | 1.6, 1.7 | Sonnet medium | Pure text work with many cases, no SQL runs | W1 | M, 1,100 lines | B, `T2` | [x] |
| W3 | 1.8 to 1.10 | Sonnet high | SQL permissions | W2 | M, 1,000 lines | B, `T3` | [x] |
| W4 | 1.11 to 1.13 | Sonnet high | Handles the person's data file; repair and transactions | W3 | L, 1,200 lines | B, `T3` | [x] |
| W5 | 1.14 to 1.16 | Sonnet high | The lock between commit and watchdog | W4 | M, 700 lines | B, `T3`, `T5` | [x] |
| W6 | 1.17 to 1.19 | Sonnet low | Copies the way of `vam-ask` line by line | W1 | M, 400 lines | B, `T6` | [x] |

W6 shares no file with W2 to W5, so it may run beside W2. The default is last, because all waves share one build folder.
After W6, one read-only reviewer (Sonnet medium) reads the diff against the spec, and `rule.rs`, `prepare.rs` and `run.rs` in full.

**Checks**, each once per wave. First in every shell:
`export CARGO_TARGET_DIR=/home/user/VAM/target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`.

- **B:** `cargo fmt --all --check`; `cargo check --workspace`; `cargo +1.97.0 clippy <-p for each crate changed> --all-targets -- -D warnings`.
- **T1:** `cargo test -p vam-spec --lib`; `cargo check -p vam-spec --no-default-features`; `cargo test -p vam-ask`;
  `cargo test -p vam-app`; `scripts/release/build-reader.sh app --out /tmp/vam-app-out`, then `file` on it and one look by hand.
- **T2:** `cargo test -p vam-spec --lib`; `cargo check -p vam-spec --no-default-features`; `cargo test -p vam-app`.
- **T3:** `cargo test -p vam-app`; in W3 also `cargo test -p vam-spec --lib app_`.
- **T5:** the static build of T1 again, with one look and one press by hand; `cargo test -p vam-ask` if `vam-ask` changed.
- **T6:** `scripts/release/test/run.sh package`, `... rootfs-reader`, `... workflow`; `cargo test -p vam-cli --lib node_`;
  `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --scenarios` with the four `node-check-*`,
  `node-init-from-a-release-bundle-hands-the-reader-to-the-image-build`, `node-init-from-a-release-bundle-needs-no-checkout`
  and `node-init-from-a-bundle-without-the-reader-stops-and-says-so`; `scripts/release/install-tool.sh cargo-deny`, then `cargo deny check`.
- **Never** `cargo test --tests` for `vam-orchestrator`, and not `scripts/ci/local.sh --fast` either (trap 1).
- **Not run until the release:** `vam-orchestrator` integration tests, the smoke set, `release-build.yml`, an image build with
  Docker, a microVM. The PR body says so.

### Interfaces between the waves

**`vam_spec::app_core`** (W1 writes all of it; later waves only use it). Names in JSON are snake case.

```rust
pub struct CoreRequest { pub files: Files, pub ask: CoreAsk, pub limit_ms: u64 }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoreAsk {
    Check,
    Look { data_folder: String },
    Prepare { data_folder: String },
    Press { data_folder: String, action: String, values: Map<String, Value> },
}
pub struct CoreAnswer { pub ok: bool, pub result: Option<CoreResult>, pub state: Option<Map<String, Value>>,
                        pub error: Option<CoreError>, pub core: Option<CorePart> }   // None is left out
pub struct CoreResult { pub message: String }
pub struct CoreError { pub code: String, pub message: String }
#[derive(Default)] // each field is left out when empty
pub struct CorePart { pub more: Vec<String>, pub faults: Vec<Fault>, pub needs: Option<Needs>,
                      pub columns: BTreeMap<String, Vec<app_ask::Column>> }          // by question
pub enum Needs { Tables, Repair }
pub struct Fault { pub file: String, pub line: Option<u32>, pub place: Option<Place>, pub wrong: String, pub fix: String }
pub enum Place { Question(String), Action(String) }
// Fault has Display: "actions.sql, line 4, action add: table todo has no column named titel. Did you mean title?"
pub mod code { NEEDS_PREPARE, APP_FAULTS, DAMAGED, REFUSED, TOO_MUCH_DATA, TOO_SLOW, BUSY }  // &str, the spec's words
// and one const per limit of FA-R4, FA-R6 and FA-R16
```

`app_output::read_core(&RunAppHandlerResponse) -> Option<CorePart>`: `None` without a `core`, or with one of another shape. It
cuts lists and texts to their limits, because the machine is not trusted.

**`vam_spec::app_files`** (W1: the signatures, `sql.rs`, and `read` filling only `questions`; W2: the rest).

```rust
pub type Files = BTreeMap<String, String>;               // name inside the app folder, text
pub fn read(files: &Files) -> Result<App, Vec<Fault>>;   // at most 20 faults, by file and line
pub struct App { pub questions: Vec<Question>, pub actions: Vec<Action>, pub tables: Vec<Sql>, pub sample: Vec<Sql>,
                 pub notes: app_ask::TableNotes }
pub struct Sql { pub text: String, pub line: u32 }       // one statement, and the line of its first word
pub struct Question { pub name: String, pub many: bool, pub sql: Sql }
pub struct Action { pub name: String, pub values: Vec<ValueDef>, pub mark: Mark, pub message: Option<String>,
                    pub description: Option<String>, pub statements: Vec<Sql> }
pub struct ValueDef { pub name: String, pub kind: ValueKind, pub default: Option<Value> }  // None: required
impl Action { pub fn input_fields(&self) -> Value }      // the field map for app_input; `text` is `string`
```

`vam_spec::near::nearest(word, options, n)` as today.

**`vam-app`** depends on `vam-spec` (no default features) and `vam-ask` (`lock`, `Clock`), and adds `column_decltype` to `rusqlite`.

| Module | Holds | Wave |
|---|---|---|
| `main.rs` | input, watchdog, prints one answer | W1, W5 |
| `lib.rs` | `pub fn answer(request, &Arc<Run>) -> CoreAnswer`, one arm per kind | W1 |
| `run.rs` | `Run { clock, phase: Mutex<Phase> }`; `Run::commit(conn)` is the only place that commits a press | W1, W5 |
| `open.rs` | in memory, read-only, for writing; the locks of `vam_ask::lock` plus those of FA-R10 | W1, W3, W4 |
| `rule.rs` | `enum Where { Question, Action, Sample, Tables }`, `under(conn, Where, f)`: the list is on during `f` only | W3 |
| `rows.rs` | runs the questions: state, `more`, or the question and its fault | W1, W3, W5 |
| `fault.rs` | SQLite's error to a `Fault` with line and near name | W3 |
| `check.rs`, `values.rs`, `look.rs`, `prepare.rs`, `press.rs` | one kind or job each | W3, W4 |

`Phase` is `Working`, `Saved { message, question: Option<String> }` or `Answered`. W4 calls `Run::commit`; W5 adds the lock inside it,
so `press.rs` doesn't change. `question` is the one that runs now, so the watchdog can name it.

### Traps

**The spec or the plan says one thing, the code another**

1. **`local.sh --fast` runs what we may not run.** Any change in `vam-spec`, `Cargo.toml`, `Cargo.lock` or a workflow makes
   `affected-crates.sh:25, 67-77` answer "workspace" (tested), so `--fast` runs all tests of `vam-orchestrator` and fills the disk.
   The base stays `feat/full-apps`, so this holds for every wave. Hence the lists above, as in `read-threads.md`, ET2.
2. **`"text"` is sometimes a text (FA-R10).** `default "abc"` and `default abc` in `create table` are texts for SQLite, also with
   both double-quote settings off (tested). In every other place the rule holds. Question 5.
3. **`pragma_` functions pass a check (FA-R7, FA-R10).** SQLite asks the list about the pragma only when the statement runs, and a
   check only prepares actions (tested). So also refuse reading a table whose name starts with `pragma_`; that is asked at prepare.
4. **`app_input` lets 2^63 to 2^64 - 1 through (FA-R8),** `app_input.rs:223`. The core must refuse them itself.
   It also turns `5.0` into `5` for `number`, so bind a `number` as a real, always.
5. **SQLite seldom gives a position (FA-R4).** It gives none for a wrong table, for a wrong column in `insert` or `update`, or for
   "incomplete input" (tested), so none for the spec's own example. Find the name in the statement for the line; else take
   the statement's line. A broken trigger or view shows as an error of the action or question that uses it, with a name that
   the statement lacks. Then point at the trigger or view in `tables.sql`.
6. **A journal beside `app.db` is not yet a cut-off write (FA-R12).** A running press has one too. Don't take `needs_repair` of
   `vam-ask` (`files.rs:175`). SQLite answers extended code 776 for a cut-off write, and 5 (busy) for a running one (tested).
7. **A read-only look at a WAL file makes `app.db-shm`** (tested), but a look must leave the folder as it was. Read the header
   first (bytes 18 and 19 are 2), and answer `needs` without opening SQLite. The same for a missing file and one of 0 bytes.
   `immutable=1`, as in `vam-ask`, is wrong here, because it sees no other writer.

**Easy to get wrong**

8. `tables.sql` needs more than its list says: insert, update and read on `sqlite_master`, `CreateTable` for `sqlite_sequence`,
   `CreateIndex` for `sqlite_autoindex_...`, and `Reindex` for each `create index` (tested). The `reindex` statement stays out by its first word.
9. "Inside a trigger" is `accessor` being set. It is also set for a view and a `with` name, but only for reads. SQLite reports
   a foreign key's own delete without one (tested), so a sample row with `insert or replace` that sets off `on delete cascade`
   will be refused. That follows the spec.
10. A new list applies to statements that are already prepared (tested): prepare and run under the same one. VAM's own
    `begin`, `commit` and `pragma` run with no list on.
11. `raise(rollback)` and `insert or rollback` end the transaction (tested). Stop at once; a later statement would be kept.
12. A `deferrable` foreign key fails at the commit, and the transaction stays open (tested): roll back, answer `refused`.
13. The clock can interrupt a commit (tested). Take the progress handler off before it; the lock in `Run::commit` replaces it.
14. `rusqlite` waits 5 s for another writer by itself (tested). Set 1 s on every connection.
15. `hard_heap_limit` counts for the whole process. Test the sort over 64 MiB in `tests/program.rs`, not beside other tests.
16. `SQLITE_OPEN_NOFOLLOW` refuses a link anywhere in the path. Tests must `canonicalize` their folder, as those of `vam-ask` do.
17. `execute` of `rusqlite` fails for `returning` and for a `select` in an action. Step through the rows and drop them.
18. A default is "of that type": `check_input` alone would take `"5"` for an integer. Read it as JSON with `serde_json`, so a comma
    or bracket inside a text is safe.
19. `package.sh` needs `--app`, so `release-build.yml` and every node call in `package.test.sh` change in the same commit.
20. The rebuild key gets `app` only when the bundle has one, as for `ask` (`node_install.rs:351-355`). Otherwise old bases rebuild.
21. This session needs `apt-get update` before `apt-get install musl-tools`. The static build then works here: `vam-ask` built in
    about a minute, 1,700,416 bytes.
22. Commits need `Signed-off-by` and no AI lines (`AGENTS.md:258`), whatever a session's own default says.

### Open questions

Plan and all defaults approved by the coordinator under the owner's delegation, 2026-12-29 11:27Z. They are in the spec.
None touches a route or a locked decision.

1. **Changes behaviour (FA-R2).** `tables.sql` with no `create table`, for example empty or with only a view: the look would answer
   `needs: tables` after every prepare, and the second prepare fails on "already exists". **Default: a fault in the reader,
   "make at least one table".** Needs a row in "Spec changes".
2. **Fills a gap (FA-R12, FA-R14, FA-R16).** No code is given for a full disk, `app.db` over 256 MiB, too much memory, or a value over
   1 MB. **Default: no new code.** In an action, and while the tables are made: `refused`. In a question: `app_faults` with the
   question. Both carry SQLite's words. A link or folder in place of `app.db` is `damaged`.
3. **Fills a gap (FA-R8).** How does `{value}` in a message show null, a boolean and a number? **Default: nothing, `true` or `false`,
   and the number as sent.** And may the message hold a quote? **Default: it is read as a JSON text, like a default.**
4. **Fills a gap (FA-R3).** Is `-- name: ...` in `tables.sql` and `sample.sql` a header? **Default: no, a plain comment,** so a note may
   start with "Name:".
5. **Narrows FA-R10.** May `default "abc"` stay a text (trap 2)? **Default: yes.** It is harmless; the test leaves this place out,
   and the spec gets a row.
6. **Fills a gap (FA-R12).** The data folder itself is missing. **Default: a look says `needs: tables`; a prepare or press ends with code 2,**
   as a request it can't use. FA2 makes the folder.
7. **The checks, not the product.** The brief names `local.sh --fast`, which breaks the rule about `vam-orchestrator` (trap 1).
   **Default: the lists above.** The release pull request runs the rest.

## FA2 breakdown

Written 2026-12-29 against `feat/full-apps` `e2b529ba`. The contract is `spec/features/full-apps/2-publish-and-press.md`; nothing here adds to it. "Tested"
means tried on 2026-12-29 in this container, outside the repo; the rest is read in code. **Benchmark delta:** none. In these crates, `src/`: `vam-spec` has
`blocks/`, `app_manifest.rs`, `app_output.rs`; `vam-runtime` has `app_handler.rs`, `app_ask.rs`, `landlock.rs`, `exec.rs`, `docs.rs`, `pep.rs`, `try_app/`,
`tool_words.rs`, `skills.rs`; `vam-app` has `open.rs`, `answers.rs`, `rows.rs`. Files without a crate are in `vam-orchestrator`.

### Scenario delta

All new, `status: pending`, with `expectFail: { step: when.N, class: product }` (`e2e/README.md:463`). The check doesn't ask for openapi, and no world piece
is missing. Each is red for the right reason today: the publish answers "path must name page.json", the mocked run still ends well, so the first red step is
`GET /v1/pages?kind=app` with `remember: pages.0.pageId`.

| Scenario | Layer | World | Proves (FA-R) | Copy from | Green in |
|---|---|---|---|---|---|
| `an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix` | process | builds | 32, 34 | `an-agent-finds-reads-and-presses-an-app` | W4 |
| `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` | process | builds | 30, 38, 43 | `an-owner-presses-an-app-button-and-the-data-changes` | W6 |
| `an-unpublished-edit-does-not-change-an-app-made-of-files` | process | builds, held live by its `delete_file` that asks | 31, 40, 45 | the same | W6 |
| `changed-tables-are-refused-while-an-app-made-of-files-has-data` | process | builds | 36 | `deleted-app-data-is-gone-and-the-app-starts-empty` (`DELETE /v1/pages/{id}/data`, 204) | W6 |
| `a-refused-press-of-an-app-made-of-files-changes-nothing` | process | builds | 43, 44 | as the second | W6 |
| `a-new-question-shows-right-after-publishing-again` | process | builds, held live | 47 | as the third | W6 |
| `going-back-works-for-an-app-made-of-files` | process | builds | 45 | `an-owner-goes-back-to-older-app-data` | W6 |
| `an-agent-uses-an-app-made-of-files` | process | uses | 37, 49 | `an-agent-finds-reads-and-presses-an-app` | W7 |
| `a-copy-of-an-app-made-of-files-starts-empty-and-works` | process | builds, `org-member` | 39 | `a-template-copy-starts-with-an-empty-data-folder` | W7 |
| `an-app-made-of-files-says-that-there-are-more-rows` | process | builds, with shell | 41, 48 | as the second | W8 |
| `an-app-made-of-files-whose-data-folder-was-removed-keeps-its-data` (asked for by the approver at W7) | process | a new piece: with shell and a `delete_file` that asks | 43, 44 | `an-agent-that-deletes-the-data-folder-does-not-delete-the-data` | W7 |
| `an-app-made-of-files-works-on-a-microvm` | firecracker | builds | 42 | `an-app-handler-cannot-reach-the-network-or-secrets` | the release PR |

FA-R50 adds none: `an-owner-presses-an-app-button-and-the-data-changes` and `an-agent-finds-reads-and-presses-an-app` stay green in W1, W2, W4, W6 and W7. A
wave that turns a scenario green takes `pending` off and never edits what it expects.

### Items

**W0**
- [x] `FA-2.0` **The 11 scenarios.** Run each of the ten once and note the red step in the PR.

**W1: the message** (FA-R41)
- [x] `FA-2.1` **The mark and long requests.** `proto/vam/v1/vsock_rpc.proto:184-193`: `bool only_look = 7`. `driver.rs:342` `app_exchange`: an envelope
  over 64 KB goes as `Stdin` frames (`vam-vsock/src/frame.rs:217` `split_payload`), a shorter one in one `ControlGrpc` frame as today.
  `vam-runtime/src/bin/vam-runtime.rs:517` puts them together again, for `RunAppHandler` only. Tests: vam-runtime both sides of 64 KB and of 2 MiB, a stream
  that breaks off; vam-orchestrator the same two sides in `driver.rs` (tests from `:1070`), an old app's request is byte for byte as before.
- [x] `FA-2.2` **Shared rules and words** in a new `vam-spec/src/small_app.rs`: the path rule of FA-R30, the command, `page_data` (W8 fills it), and the
  saved-press messages of FA-R44. FA4 and FA5 need the same. The core's fixed texts at `answers.rs:18` and `rows.rs:151` move to `vam-spec/src/app_core.rs`
  as constants, so vamd can tell "took too long" and "gives too much data" from "failed". Test: each message.
- [x] `FA-2.3` **A hard link is no data file** (question 1). `vam-app/src/open.rs:43-50`: a file with more than one name is `NotAFile`.
  A row for FA-R12 in FA1's spec. Test in `tests/look.rs`: the link is `damaged`, both folders are as before.
- [x] `FA-2.4` **A static core for the scenarios.** `scripts/e2e/run.sh:86, 97` (trap 1).

**W2: the guest and its locks** (FA-R33, R40, R41, R42, R45, the guest's part)
- [x] `FA-2.5` **Start the core.** New `vam-runtime/src/core_run.rs`; `app_handler.rs:212` hands over when `argv` is exactly `["vam:app"]`. Program by
  `docs::find_helper` (`docs.rs:48`) as `app_ask.rs` does. Tests: no program is code 12; `vam:app` as an ordinary command fails (FA-R33); a `vam-app` in the
  workspace is not started; a missing app folder for all four kinds; a link at each level of the way (FA-R40); a killed core, then a press that works
  (FA-R45).
- [x] `FA-2.6` **Save or not** (FA-R41). A marked request skips `run_then_checkpoint` (`:222`) and the picture (`:338`). Tests: no save call and no picture
  after a check and a look; both after a prepare and a press; a mark that doesn't fit the kind is refused.
- [x] `FA-2.7` **The locks** (FA-R42). A policy of its own in `landlock.rs`, limits by `exec.rs:1265`. Test with a stand-in program: another file, `/tmp`,
  the network, the environment, a write in a look, a 101 MiB file (allowed), 257 MiB (not), a lock that can't be set.

**W3: what a publish is made of, all in `vam-spec`** (FA-R34, R37)
- [x] `FA-2.8` **The maker of `page.json`** (FA-R37). `small_app.rs`. Tests: each row of the table, a node maximum of 5 s, the result passes
  `app_manifest::validate` (`:620`) and `check_publish_rules` (`:115`), names with odd letters.
- [x] `FA-2.9` **The words of the page check** (FA-R34). `CheckOptions` (`blocks/mod.rs:77`) gets one more option, and `Action` of `app_files` its header's
  `line` (trap 4); the old words are in `blocks/check.rs:378, 397, 497-522, 819, 1296, 1371-1381, 1445, 1798, 2637-2646, 2837`, `blocks/mod.rs:155, 207`,
  `issue.rs:161`, `layout.rs:30`, `app_manifest.rs:115, 310`. Tests: each fault with its file and line; every code of `issue.rs:27` run once and no old word
  in the text; the tests of old pages unchanged.

**W4: publish, up to the check** (FA-R30 to R34)
- [x] `FA-2.10` **The path and the folder** (FA-R30, R31). `page_publish.rs:249-257`, `:561`, `:1076`. Tests: each path; a link, 257 KB, a file in `data/`,
  an edit and a new file in the same step, each from both kinds of saved step (`:1469`, `:1639`).
- [x] `FA-2.11` **Ask the core** (FA-R32, R33). New `small_app.rs`: one function for check, look and prepare, and the judge of each answer. Tests: an answer
  with foreign questions, bad names, over 256 KB; codes 12 and 13 at a publish; a long request to an old guest sends the short check first and nothing after
  it.
- [x] `FA-2.12` **Faults of the page** (FA-R34, vamd's part). `check_app` (`:571`) gets a sister for small apps. Test: all faults of one publish at once, 21
  faults.

**W5: publish, in the line** (FA-R35, R36, R38, R41, R50)
- [x] `FA-2.13` **The look, and changed tables** (FA-R35, R36). `page_publish.rs:1180-1290`. Tests: each line of the table with the old version still
  current; tables that differ only in comments; different tables with `needs: tables`, with unreadable data, with a look that gives no answer.
- [x] `FA-2.14` **The prepare and its permit** (FA-R38, R41). `app_data.rs:335-397, 636-697`: the permit carries a `Why`. Tests: a save after a look is
  refused; the history says "agent edit" by the run; a failing prepare; a background copy; vamd stopped between version and prepare, then a press.
- [x] `FA-2.15` **Two apps in one folder** (FA-R50). `:1294`. Test: both orders (trap 9).

**W6: presses** (FA-R33, R43 to R47)
- [x] `FA-2.16` **The request and the answer** (FA-R43, R44, R33 at a press). `app_call.rs:1041, 1068, 1145, 1348`. Tests: each row of FA-R44, codes 12 and
  13, an old app's request and answer unchanged.
- [x] `FA-2.17` **A publish while a press waits** (FA-R46). `app_call.rs:589`, `page_calls.rs`. Tests: same button and the version in the row, the answer
  and the page; no such button; one more value; `:free` that became `:ask`; the rate counted once.
- [x] `FA-2.18` **Whose data is on the page** (FA-R47, R45). `page_calls.rs:755`, `app_call_page.rs:36, 137`. Tests: a state of an older version is left out
  for a small app and kept for an old one; a save that fails is `durable: false` and the next press saves.

**W7: everyone else who reads the app** (FA-R39, R49, R50)
- [x] `FA-2.19` **Copies and other readers** (FA-R39). `page_publish.rs:898-988`, `:2309` with `session_end.rs:1215`, `app_retention/removing.rs:617-627`
  (question 3). Tests: a copy published again, share dialog, download, pin, a removed data folder, a workspace emptied and published again, the kept picture
  after a session.
- [x] `FA-2.20` **Agents** (FA-R49). `use_app/answer.rs:190`. Tests: a long list of buttons; `try_app` still refuses a small app (`try_app/mod.rs:302,
  320`).
- [x] `FA-2.21` **The texts.** `tool_words.rs:95, 299` with `skills.rs:2146`; `AGENTS.md:135`; `docs/src/content/docs/runtime/tools.md:466, 498`.

**W8: more rows** (FA-R48)
- [x] `FA-2.22` **`_more`.** `small_app::page_data`, used by the guest for the picture and by vamd for `state`; `blocks/render.rs:1305-1371, 1481`; a phrase
  in 12 languages in `blocks/format.rs:22-300`; `docs/api/openapi.yaml:13351` (`state._more`). Tests: a `Table`, a `List`, both in a `Filter`, 200 rows and a
  limit of 200, a chart says nothing, each language.
- [x] `FA-2.23` **Close.** The spec's `Proves` and `Status` lines, the rows in the changed specs, this tracker.

**Coverage.** R30: 2.2, 2.10. R31: 2.10. R32: 2.11. R33: 2.5 guest, 2.11 publish, 2.16 press. R34: 2.9, 2.12. R35, R36: 2.13. R37: 2.8. R38: 2.14. R39:
2.19. R40: 2.5. R41: 2.1, 2.6, 2.14. R42: 2.7. R43, R44: 2.16. R45: 2.5, 2.18. R46: 2.17. R47: 2.18. R48: 2.22. R49: 2.20. R50: 2.15 and the two old
scenarios.

### Waves

| Wave | Items | Model | Why | Needs | Size | Checks | Status |
|---|---|---|---|---|---|---|---|
| W0 | 2.0 | Sonnet low | Each has a scenario to copy | none | M, 600 lines YAML | B0, S | [x] |
| W1 | 2.1 to 2.4 | Sonnet medium | Small parts on both ends of one message | W0 | M, 600 | B, T1 | [x] |
| W2 | 2.5 to 2.7 | Sonnet high | The locks around code that agents write | W1 | M, 900 | B, T2 | [x] |
| W3 | 2.8, 2.9 | Sonnet medium | Pure text work with many cases | W1, beside W2 | M, 900 | B, T3 | [x] |
| W4 | 2.10 to 2.12 | Sonnet high | Distrusts what the machine answers | W2, W3 | L, 1,100 | B, T4 | [x] |
| W5 | 2.13 to 2.15 | Sonnet high | Order of line, version, data set and save | W4 | M, 900 | B, T5 | [x] |
| W6 | 2.16 to 2.18 | Sonnet high | A press and a publish cross each other | W5 | L, 1,000 | B, T6 | [x] |
| W7 | 2.19 to 2.21 | Sonnet medium | Many small readers, clear rules | W6 | M, 600 | B, T7 | [x] |
| W8 | 2.22, 2.23 | Sonnet medium | One function, one line on the page, the papers | W7 | S, 400 | B, T8 | [x] |

**Three pull requests into the lane, as the spec says.** PR 1 (message, guest, locks): W0, W1, W2. PR 2 (publish and press): W3 to W7. PR 3 (`_more`): W8.
The scenarios are the first commit of PR 1, all pending; they get no pull request of their own. W3 may start beside W2, but its commits wait for PR 2. The
default is one after the other, because all waves share one build folder. A read-only reviewer (Sonnet high) reads PR 1 and PR 2 against the spec, and
`core_run.rs`, `small_app.rs`, the part of `run` inside the line and `admit` in full. PR 3 gets a Sonnet medium. No CI runs on lane pull requests. Commits:
FA1 trap 22.

**Checks**, once per wave, then only what failed. First in every shell: `export CARGO_TARGET_DIR=/home/user/VAM/target CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`.

- **B0:** `cargo run -p vam-e2e -- check`. **S:** `scripts/e2e/run.sh --scenarios <names with commas>`.
- **B:** `cargo fmt --all --check`; `cargo check --workspace`; `cargo +1.97.0 clippy <-p for each crate changed> --all-targets -- -D warnings`; B0.
- **T1:** `cargo test -p vam-vsock`; `cargo test -p vam-spec --lib small_app`; `cargo check -p vam-spec --no-default-features`; `cargo test -p vam-app`;
  `cargo test -p vam-orchestrator --lib driver::`; `cargo test -p vam-runtime --lib app_handler`; `cargo test -p vam-runtime --features process-guest --test
  process_guest`; S with the two old scenarios of FA-R50.
- **T2:** `cargo test -p vam-runtime --lib -- core_run app_handler app_ask landlock exec try_app`; the `process_guest` test; S as T1 and `an-app-handler-`
  ones that need no KVM.
- **T3:** `cargo test -p vam-spec --lib`; `cargo check -p vam-spec --no-default-features`; `cargo test -p vam-orchestrator --lib page_publish`.
- **T4, T5:** `cargo test -p vam-orchestrator --lib -- page_publish small_app app_data data_sets driver::`; S with the mistakes scenario and the two old
  ones; T5 also `session_end`, `an-agent-that-deletes-the-data-folder-does-not-delete-the-data` and `a-template-copy-starts-with-an-empty-data-folder`.
- **T6:** `cargo test -p vam-orchestrator --lib -- app_call page_calls app_queue use_app small_app`; S with the seven that are green by then and the two old
  ones.
- **T7:** `cargo test -p vam-orchestrator --lib -- page_publish use_app app_retention session_end page_templates pins`; `cargo test -p vam-runtime --lib --
  skills tool_words try_app`; S with the nine and the two old ones.
- **T8:** `cargo test -p vam-spec --lib`; T6's list; S with all ten.
- **Never** `cargo test --tests` for `vam-orchestrator`, and not `scripts/ci/local.sh --fast` (FA1 trap 1). A name filter on `--lib` is one build and fits
  the disk.
- **Not run until the release:** `vam-orchestrator` integration tests, the smoke set, an image, a microVM. The PR bodies say so.

### Interfaces between the waves

**The message** (W1). For `argv == ["vam:app"]`: `cwd` is the app folder in the workspace (it may be missing), `stdin` a `CoreRequest` as JSON, `timeout`
its `limit_ms`, `snapshot_path` `data/screen.json`, `only_look` true for a check and a look. `data_folder` in the request is `<cwd>/data`; any other is
refused with code 3, and the guest replaces it by the real path.

```rust
// vam_spec::small_app (no default features needed, except `page_json`'s checks)
pub const COMMAND: &str = "vam:app";
pub fn app_name(page_path: &str) -> Option<&str>;                    // Some("todo") for apps/todo/app.blocks and nothing else (W1)
pub fn is_small_app(page_path: &str) -> bool;                        // the same rule; every reader asks this, nobody compares text
pub fn page_data(state: Map<String, Value>, more: &[String]) -> Value;   // W1: `state` as it is; W8: adds `_more`
pub enum Unseen { Failed, TookTooLong, TooMuchData }
pub fn unseen(core: &CorePart) -> Option<(String, Unseen)>;          // question and why, for a saved press without data
pub fn saved_but(question: &str, why: Unseen) -> String;             // the message of FA-R44
pub fn page_json(app: &App, columns: &BTreeMap<String, Vec<Column>>, timeout_secs: u64) -> Value;                  // W3
pub fn page_faults(files: &Files, app: &App, page_json: &Value) -> Result<Checked, Vec<Fault>>;                    // W3, at most 20
// blocks::CheckOptions gets `app: Option<&App>`; None keeps today's words
// vam-runtime, W2
pub(crate) async fn core_run::run(req: &RunAppHandlerRequest) -> Result<RunAppHandlerResponse, AppHandlerError>;
pub(crate) struct CorePolicy<'a> { program: &'a Path, data: Option<(BorrowedFd<'a>, bool /* writable */)> }
pub(crate) fn landlock::apply_for_core(policy: &CorePolicy<'_>) -> io::Result<()>;       // any rule that can't be set is an error
// vam-orchestrator small_app.rs, W4
pub(crate) enum NoAnswer { CantRun /* 12, 13: FA-R33's words */, Hung(String), Unreachable(String) }
pub(crate) struct Answered { pub answer: CoreAnswer, pub core: CorePart }
pub(crate) async fn ask(target: &Target, page_path: &str, files: Files, ask: CoreAsk) -> Result<Answered, NoAnswer>;    // short check first
pub(crate) fn trusted_columns(app: &App, core: &CorePart) -> Option<BTreeMap<String, Vec<Column>>>;
pub(crate) fn pinned_files(layout, space_id, manifest_hash) -> Result<Files, _>;           // the version's files, without page.json; W5, W6
// app_data.rs, W5
pub struct Permit { pub page_id: String, pub why: data_sets::saving::Why }                 // replaces `Press`; a press fills cause, caller, call id as today
gate.allow_save(session_id, permit);  gate.take_back(session_id);                          // `mark_handler_ran`, renamed; `take_back` when no save came
// page_calls.rs, W6
pub fn move_app_call_to_version(&self, call_id: &str, version: i64) -> Result<(), OrchestratorError>;
pub fn newest_call_state(&self, page_id: &str, only_version: Option<i64>) -> Result<Option<Value>, OrchestratorError>;    // Some for a small app
```

**Codes of the guest for `vam:app`:** 12 no program; 14 `machine_unavailable` a lock can't be set or the start failed; 3 a link or a broken request. It
never answers 13, so 13 always means an old runtime. **Order in the line** (W5): turn, page read again, look, tables compared, `store_files`,
`publish_page_version`, `settle_data`, permit, prepare, permit taken back if unused, turn given back, card. FA3 puts its trial after the look; FA6 calls
`ask` too. `use_app/press.rs:286` `own_machine` takes a session and a run in place of a `Call`, so W4 can use it.

### Traps

**The spec says one thing, the code another**

1. **The core of the scenarios can't start under its locks (FA-R42).** `run.sh` builds `vam-app` with shared libraries, and the locks hide them: start
   refused, `EACCES` (tested). Built static it does all four kinds inside 256 MiB (tested): `RUSTFLAGS="-C target-feature=+crt-static" cargo build -p
   vam-app --target <host>`, 23 s, no musl needed. The stand-in of `FA-2.7` must be static too.
2. **Our lock code hides its mistakes.** `landlock.rs` `add_path_rule` drops every error. A rule on a file with a right for folders is refused (`EINVAL`,
   tested), and `READ_ONLY_MASK` (`:57`) has one. So the rules for the program and `/dev/urandom` would be missing without a word. And `for_roots` (`:140`)
   opens `/` for reading: don't start from it.
3. **Three readers of `page.json` in the workspace, not one (FA-R39).** Besides the template copy: an emptied workspace is rebuilt from the pinned files,
   `page.json` too (`removing.rs:617-627`), and the kept last good picture reads the page's own path as `page.json` (`page_publish.rs:2309`), so for a small
   app it would never be renewed. Question 3.
4. **The words of FA-R34.** "Same words" fights with "no old word": today's warnings name `page.json` and `page.blocks` (`check.rs:397, 2837`), question 2.
   And a fault must give the line in `actions.sql`, but the reader keeps no line of a header, only that of each statement.
5. **An old runtime doesn't always answer 13 (FA-R33).** It looks for the app folder first and answers 3 when it is missing (`app_handler.rs:366`). So the
   short check goes with the workspace's root as `cwd`, which is always there. It must come before the first request that is over 64 KB, once for each
   machine: an old runtime just closes the connection on a `Stdin` frame, which looks like a crash.
6. **The press's version is noted when it begins,** before the line (`app_call.rs` `begin`), and `admit` (`:589`) only looks whether the page is still
   there. FA-R46 needs the row moved, or FA-R47 leaves its data out.
7. **`into_a_session` says `move_failed` for an app without a data set** (`data_sets/pressing.rs:63`), which a first publish is. Ask the register
   (`data_set_of_page`) for the state. `settle_data` tells nobody that it failed either, so ask again before the prepare: without a data set none is sent.
8. **A look that gives no answer** is in no line of FA-R35's table by name. It is "anything else", so it goes on, but "VAM can't tell" then holds for
   FA-R36: with changed tables it is refused. The same silence after a **check** refuses the publish (question 5).
9. **Both apps in one folder (FA-R50).** While `page.json` lies in the folder, a small app is refused by the reader first. So the words with the folder come
   mostly for an old app published second.

**Races and crash windows**

10. **A prepare that never saved leaves its permit open.** A later save that the machine asks for would then pass. Take it back, as
    `note_a_press_nobody_saved` (`app_call.rs:1272`) does, but don't mark the data `not_saved`: nothing of a person is lost.
11. **The save after the prepare saves every app of the machine.** Another app's unsaved change becomes "agent edit" by this run, as at the run's end
    (`session_end.rs:864`).
12. **vamd stopped between version and prepare:** the data set may lack too. The next start makes it (`data_sets/starting.rs:105`), and the first press
    makes the tables. Test it by calling the parts.
13. **The line is held while the machine is asked.** What can fail without it comes before the turn. A fifth that waits is refused.
14. **The core ends 250 ms after its time**, the guest kills it 1 s after, vamd waits 10 s more. `timeout` has parts of a second; `handler_request` sends
    whole ones. With a node maximum of 5 s, `limit_ms` is 5,000 for a press too.
15. **`run` may do the reading up to six times** (`read_from_image`, `:1639`). The core must not be asked inside that job.

**Easy to get wrong**

16. The data folder is walked from the workspace's root by descriptors, without links (`open_or_make_dir`, `app_handler.rs:519`). The lock is set on the
    opened folder, not on its path. The core refuses a link anywhere in its path, so give it the real one.
17. A person who isn't root runs the scenarios in CI. Then the user can't be changed; do as `spawn_and_capture` (`:631`) does.
18. A small app's `page.json` has a `schema`, so today's code needs no picture. The warnings about too many rows need data: give them the look's `state`,
    not a file of the folder.
19. `app_output::read_answer` cuts `appMessage` to 1,000 characters. FA-R4's faults may be longer: at a publish read `core.faults`, not the message.
20. `more()` in `render.rs:1359` answers nothing when all rows fit the limit, so ask for `_more` before it. Only a path of one part, `data.<question>`, has
    a question.

**A fault of today, found on the way, not FA2's**

21. **On a host without reflinks, such as plain ext4, a microVM gets files with the same content as one file.** The chunk cache is hard linked into the tree
    (`vam-storage/src/workspace.rs:819`, `cache.rs:138`) and `mke2fs -d` keeps the link. Tested with VAM's own `materialize`: two equal `app.db` in two
    folders are one inode with two names in the image; with the folder backend they are two. So a write into one changes the other, for any two equal files
    of any workspace. App data with a history is safe, because it is written in later, file by file. A background job's copy and data that was never
    published are not. Question 7.

### Open questions

Plan and all defaults approved by the coordinator under the owner's delegation, 2026-12-29 14:13Z. They are in the specs.
None touches a route or a locked decision. **One condition, on question 4:** if a person's change is or may be saved, the words must say so,
so that nobody presses twice. A bare "failed" is only right when nothing was kept. The saved-press words of FA-R44 begin with "Saved, but",
so they hold. W6 checks every other error that can follow a save in SQLite: a killed core, a machine that dies, a lost answer.

1. **Decide now. Changes FA-R12 of FA1 (class B).** A hard link from this app's `app.db` to another app's. Only the agent's own user can make one, by script
   in its own workspace. It leaks nothing: that user can read and copy both files, and going back, copies and new machines get plain files, because the
   history reads by name and holds the bytes. It does lose presses. Tested: app A is killed in a write, and its journal lies only beside A's name. B opens
   the half-written file and saves its press; A then repairs the file, and B's saved press is gone. No code that saves looks at link counts. **Default: the
   core refuses a file with more than one name as `damaged`** (`FA-2.3`, about 5 lines, no change in saving). Every look, prepare and press passes there,
   and its advice, "go back to older data", gives a file of its own. Trap 21 can make such a link without the agent; a refusal is better than mixed data
   there too.
2. **Changes approved words (FA-R34, class A).** Trap 4. **Default: warnings keep their sentences, but say `app.blocks`, `queries.sql` or `actions.sql`
   where they said `page.blocks` or `page.json`,** and "no old word" holds for them too.
3. **Widens FA-R39 (class B), "one reader changes".** Trap 3. **Default: yes, both.** An emptied workspace leaves `page.json` out like a template copy, and
   the kept picture goes by the published version. Else the next publish is refused, and the picture goes stale.
4. **Fills a gap (FA-R44).** A saved press can also miss its screen because the file is damaged or busy. **Default: "failed".** The core's answer keeps its
   shape; the texts become shared constants (`FA-2.2`).
5. **Fills a gap (FA-R32).** The machine gives no answer to the check. **Default: `page_not_saved: the app could not be checked; publish again in a few
   seconds`.** Nothing is stored.
6. **Fills a gap (FA-R46).** Is a press counted again for the rate when it is checked again after the wait? **Default: no,** and the agent and the owner are
   not looked up again either.
7. **Not FA2.** Who mends trap 21? **Default: a small fix of its own on `main`:** never hard link workspace files, copy them as the folder backend does
   (`workspace.rs:819`). It makes a machine's start slower there, so measure it.

## FA7 breakdown

Written 2026-12-29 against Squrell-App `ed557cf` and VAM `aa3ec499`. The contract is Squrell-App
`spec/features/full-apps/7-in-squrell-app.md`, with `7-typed-text.md` here for the page script; nothing here adds to it.
FA2 to FA6 are not built, so all of it is checked against a made-up node. Paths are in Squrell-App's `src/`. **Benchmark delta:** none.

### Scenario delta

The 13 scenarios of the spec, all new, in `e2e/full-apps.spec.ts` with `e2e/fixtures/fullAppsMock.ts`. W0 writes them as `test.fixme`,
runs each once without it and notes why it is red. The wave that turns one green takes the `fixme` off and never edits what it expects.

### Items

- [x] `FA-7.0` **Scenarios and made-up node.** The mock wraps `pageAppsMock.ts` and doesn't change what that answers. It has a count that is newer
  than its saved picture, an open that can be held back, one failure per call, rows with buttons, and a log of opens and stays with their bodies.
  The spec file goes into `E2E_SPECS` of `pr-tests.yml`. First run the unit tests and the four page suites once, as the base line.
- [x] `FA-7.1` **Typed text stays** (FA-R186). `pageframe/spec/runtime.js` and VAM `spec/page/runtime.js`, byte for byte the same; `specDigest.ts:13`;
  the hash in `nginx.conf` (3 places) and `tauri.conf.json`; dated rows for PL-R9 and PL-R11 in VAM `page-live-update/1`. Tests in `runtime.test.ts`: the spec's list.
  The trial is `full-app/fa7/tests` in the project files; run it again on the real file, with choices in a new order added.
- [x] `FA-7.2` **Calls** (FA-R197, R190 the answers). `services/pageApps.ts`: `openApp`, `stayAwake`, 90 s; `src-tauri/src/vamd.rs:3657` one more arm, `:3681` the limit.
- [x] `FA-7.3` **Words** (FA-R188 the table, R191 the texts, R196). `utils/appOpenText.ts` new, `utils/appFix.ts`, `services/appDataText.ts:62`. Pure functions.
- [x] `FA-7.4` **Permissions screen** (FA-R198). `AgentPermissionsCard.tsx`, both views of a row.
- [x] `FA-7.5` **The frame** (FA-R184, R192 the frame's part). `pageframe/PageFrame.tsx`.
- [x] `FA-7.6` **Which screen a read brings** (FA-R183). A pure function beside `usePageContent.ts`, each row of the table a test.
- [x] `FA-7.7` **Opening** (FA-R180, R181, R182, R185, R187, R189, R190). `components/pages/useAppOpen.ts` new, `PageView.tsx`, `usePageActions.ts`, `PageSidePanel.tsx`, `ChatPage.tsx`, `AppPane.tsx`.
- [x] `FA-7.8` **The line** (FA-R188). Beside `AppDataStatus.tsx`.
- [x] `FA-7.9` **Fix this, and a press without a screen** (FA-R191, R192). `AppErrorLine.tsx`, `usePageActions.ts`.
- [x] `FA-7.10` **Staying awake** (FA-R193, R194). In `useAppOpen.ts`.
- [x] `FA-7.11` **Widgets** (FA-R195). `PinTile.tsx`.
- [x] `FA-7.12` **Close.** `e2e/full-apps.live.spec.ts` (written, not run), all page suites, the specs' status and `Proves` lines, the rows in the changed specs.

### Waves

| Wave | Items | Model | Why | Needs | Checks | Status |
|---|---|---|---|---|---|---|
| W0 | 7.0 | Sonnet low | Scenarios are written out in the spec; copies an existing mock | none | T0 | [x] |
| W1 | 7.1 | Sonnet medium | Both repos and a hash in four places; the script has been tried | none, beside W0 | T1 | [x] |
| W2 | 7.2 to 7.4 | Sonnet medium | Several small parts, Rust and web, no shared state | W0 | T2 | [x] |
| W3 | 7.5, 7.6 | Sonnet high | Order of late answers in the frame; a mistake shows old data or loses typed text | W1, W2 | T3 | [x] |
| W4 | 7.7, 7.8 | Sonnet high | Presses, reads and opens cross each other | W3 | T4 | [x] |
| W5 | 7.9 to 7.11 | Sonnet medium | Builds on W4's hook, clear rules | W4 | T5 | [x] |
| W6 | 7.12 | Sonnet low | Runs suites and keeps the papers | W5 | T6 | [x] |

Three pull requests, as the spec says: VAM with W1, Squrell-App with W1, Squrell-App with the rest (one or more commits per wave).
A read-only Sonnet reviewer checks W1 (medium) and the last one (high, for the crossing answers) against the spec. No CI on the lane.

**Checks.** Every wave: `yarn tsc --noEmit` and the unit tests of the files it touched. Not after each edit: once when the wave is done, then only what failed.
- **T0:** all unit tests once; `page-apps`, `app-home`, `app-data-history`, `dashboard` and `page-frame` e2e once.
- **T1:** `src/pageframe` unit tests; the trial in Chromium; `page-apps` and `page-frame` e2e; `cmp` of the two files.
- **T2:** `cargo test page_apps` in `src-tauri`; the permissions scenario.
- **T3 to T5:** `src/pageframe`, `src/components/pages`, `src/components/pinboard` unit tests; the scenarios that turn green, with `page-apps`.
- **T6:** all unit tests; the five suites of T0 and `full-apps` once.
- **Not run:** CI, a real node, the desktop app, WebKit. The PR says so.

### Interfaces between the waves

```ts
// services/pageApps.ts (W2)
openApp(pageId): Promise<{ page?: RenderedPage }>            // body {}, page checked by renderedPageOf
stayAwake(pageId): Promise<void>                              // body {"stay": true}, 204
// AppErrorInfo also keeps errorCode, appCode, appMessage and VAM's own message; what is shown today stays
// services/pages.ts: isSmallApp(loaded): kind app, path ends in "/app.blocks", viewerMode "owner"
// utils/appOpenText.ts (W2)
openFailure(err): { kind: "line", words, details?, retry, broken } | { kind: "data" } | { kind: "gone" } | { kind: "no_route" }
// PageFrame (W3)
prop dataOnly: `actions` is no part of the look (small apps)
handle.offer(page: RenderedPage): "same" | "shown" | "waits" | "unusable"
ActionAnswer.keep: the held screen is the answer to the press (FA-R192)
// useAppOpen (W4): one place that decides when to read, open and stay
useAppOpen({ pageId, small, inView, ... }): { updating, failure, update(reason), pressSent(), pressDone(outcome) }
```

`unusable`: PageView loads the picture files as `loadPage` does, then hands the page over as a new one.

### Traps

1. **A read makes a new `clean` object each time,** and the frame swaps on a new object. For a small app hand it the old object unless FA-R183 says otherwise.
2. **`usePageContent` clears `loaded` when data is replaced,** but on "unsure" it keeps the old picture until the read answers. After "unsure" the read's screen counts.
3. **A page that waits for a loading frame** must survive a rebuild, and `pressesOff` turning on or off meanwhile. `skippedRef` is emptied when a build starts, but the build has already taken its body then.
4. **The saved picture that is "last known"** (FA-R183, last row) comes from a read or from a press's `page`, never from an open.
5. **`reloadKey` rises for several reasons** (`ChatPage.tsx:804`, `AppPane.tsx`, `PinDetailModal.tsx`). `setReread` is also used for sharing. Question 1.
6. **Beside a chat** the count of `useFinishedRuns` is there already (`finishedRuns`). Old apps must not start to read because of it, and it counts only for an app of the chat's own workspace.
7. **In view** is `visibilitychange`, not focus: a window beside another one is in view. On a phone the app view says it through `layout.appShown`. The hidden app stays mounted.
8. **An error line of `appError` also starts a toast** (`useErrorToastSync`). The line of FA-R188 must not go through it.
9. **"Fix this" shows only with `press`** (`AppErrorLine.tsx`), and `isBrokenApp` reads no `appCode`, for good reason. Pass `small` in; never loosen it for old apps.
10. **`useAppAsk` and the slides read `loaded.clean.body`.** An `Ask` button that comes only with new data would stay off, so give them the page the frame holds.
11. **The page script** uses only natives captured at boot (PP-R17). The trial's `Array.from`, `Set` and `JSON` are of the same kind as those already used there; check it.
12. **Dates and timers** of a sleeping computer: compare `Date.now()`, not a count of ticks.
13. **`npm ci` rewrites `yarn.lock`.** Use yarn, and never commit that file. Playwright needs `executablePath` `/opt/pw-browsers/chromium` through a temporary config.

### Open questions

Plan and all defaults approved by the coordinator under the owner's delegation, 2026-12-29 12:27Z. They are in the specs.
None touches a route, a message or a locked decision.

1. **Fills a gap (FA-R182).** The page is also read today when its pin goes, when its card is pressed again beside a chat, and when a dashboard sees a new version. Read only, or a full update? **Default: a full update.** After sharing or "Stop sharing" only a read.
2. **Narrows FA-R186.** Two forms can be exactly alike, with no hidden value to tell them apart. If their number changes, the text could land in the wrong one. **Default: drop it then.**
3. **Fills a gap (FA-R182, R185).** Is a refused or failed action of a connected tool "a press that failed"? **Default: no, nothing is read after it, as today.**

## FA3 breakdown

Written 2026-12-29 against `feat/full-apps` `5e2e7229`. The contract is `spec/features/full-apps/3-tables-that-change.md`; nothing here adds to it.
All is read in code; nothing was tried for this plan. "SQLite does" without a source is from its own code as known, so the first test of the item settles it.
**Benchmark delta:** none. Files without a crate are in `vam-orchestrator/src/`; "the line" is the Space's line.

### Scenario delta

New ones land `status: pending`, `needs: process`, with `expectFail: { step, class: product }`. Red today for the right reason: the reader answers
"changes/001-...: not in this part yet", the mocked run still ends well, and the page stays at version 1. So put a `GET` with the new version early.

| Scenario | Change | Proves (FA-R) | Copy from | Green in |
|---|---|---|---|---|
| `a-new-column-keeps-all-data-of-an-app-made-of-files` | new | 70, 74, 76 | `changed-tables-are-refused-...` (same app, `shop` column) | W6 |
| `a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays` | new | 62, 63, 71, 73 | the same | W6 |
| `an-app-with-changed-tables-starts-anew-after-its-data-was-deleted` | new | 77 | the same (its `DELETE .../data`) | W6 |
| `going-back-past-a-change-runs-it-again` | new | 75, 76 | `going-back-works-for-an-app-made-of-files` | W7 |
| `a-change-that-fails-on-older-data-leaves-it-as-it-was` | new | 68, 75 | the same | W7 |
| `changed-tables-are-refused-while-an-app-made-of-files-has-data` | goes, in W6 and not before | (36) | | |
| `an-app-made-of-files-works-on-a-microvm` | grows: publishes one change, both rows are still there | 72 | needs KVM | release PR |

The other FA2 scenarios stay as they are. No world piece is missing: the mock writes `apps/snacks/changes/001-shop.sql` with `write_file`.

### Items

**W0**
- [x] `FA-3.0` **Scenarios.** The five new ones, and the microVM one grown (its `expectFail.step` moves to the publish of the change). Run each of the five
  once and note the red step. The `not null` change makes the table anew: new table, copy, drop, rename.

**W1: the reader, the message, the shared copy**
- [x] `FA-3.1` **Change files are read** (R60, R61). `vam-spec/src/app_files/mod.rs`: `App.changes`, `check_names` (`:183`, "changes" leaves the list at `:188`),
  `too_large` (`:160`, counts them), `is_app_file`. `statement.rs:8` `Of::Change`: the check of `create` is that of `Of::Tables`. `page_publish.rs:984` asks
  `is_app_file`, else a change file is read as empty. Tests in `app_files/tests.rs`: the lists in R60 and R61; `tests.rs:156` and `page_publish/tests/small.rs:355` change.
- [x] `FA-3.2` **The types** (R63, R66, R67, R68, R69, R70: the words only). `app_core.rs:71-134`: see Interfaces. The limit of a kind and "only looks" move into
  `CoreAsk`, because three places have them now: `vam-app/src/lib.rs:34`, `core_run.rs:108`, `small_app.rs:131`. `app_output.rs:131` cuts `changes`. All
  `match` on `CoreAsk` get an arm; a trial is answered `refused` until W4, and a prepare has 10 s until W4 brings back its 5 s. Tests: a trial, `old` and `changes` as JSON; an old check reads as before.
- [x] `FA-3.3` **One way to copy** (R70). `vam-ask/src/files.rs:165` `copy` and the three tries of `lib.rs:66` become `private_copy`; `Clock::set_query_end`
  gets `pub`. `vam-ask` behaves as before: its tests stay unchanged. New test: a writer beside it, then the fourth try is not made.

**W2: what a change may do, and the check**
- [x] `FA-3.4` **The list for changes** (R65). `vam-app/src/rule.rs`: `Where::Change(Step)`. `alter`: altering, and reading and writing the schema and SQLite's own
  `quick_check`. `drop`: the four kinds. Rows: as in an action. `Names` is read anew after an `alter` or a `drop` (trap 6). `At.file` (`fault.rs:23`) becomes
  `&'a str`. Tests in `tests/rule.rs`: each allowed and refused statement, plain, behind a comment and in a trigger; a `check` column on rows.
- [x] `FA-3.5` **Comparing two sets of tables** (R64). New `vam-app/src/compare.rs`: SQLite's texts, cut by `app_files::sql::tokens`. Tests: each row of the spec's
  "Tested", an index missing, a table left over, a forgotten `check` and collation, `int` against `integer`, a column in the middle with its fix, trap 5.
- [x] `FA-3.6` **The check with `old`** (R63, R77). `check.rs:99`: a second connection in memory, old tables, the new change files, then the comparison, beside the
  faults of R7. Tests in `tests/check.rs`: no change file, a change that fails with its line, only a note changed, a change of rows alone, `old` missing.

**W3: running the changes**
- [x] `FA-3.7` **The number** (R66, R77). `prepare.rs:16` `CHANGE_FILES` becomes the count of files. New `changes.rs` `missing`, asked by `look.rs:32`, by `prepare`, and
  by `press.rs:33` after `ready`. Tests: a look and a press leave the file byte for byte; new tables with two files; a cut-off write and a missing change; -1, and 3 of 2.
- [x] `FA-3.8` **All in one transaction** (R67, R68). `changes::run`: foreign keys off, `BEGIN IMMEDIATE`, the number read inside, each statement, still in the
  transaction after each, `foreign_key_check`, no loss, questions and actions prepared, the number, `Run::commit_changes`. Tests: R67's list but the kills, R68's list.
- [x] `FA-3.9` **No data is lost** (R71). New `counts.rs`: rows of each table, values of each column, names followed at each `alter table`. Tests: R71's list.

**W4: time, the trial, the kills**
- [x] `FA-3.10` **Time and watchdog** (R69, R67). `end.rs:39` `watch` looks at the clock again and again, as `vam-ask/src/main.rs:50`, because the end of a prepare
  now moves (trap 7). Tests: both sides of each limit, 6 s from the node, one long step that ends at 5 s without a change, a time that ends around the commit.
- [x] `FA-3.11` **The trial** (R70, R71, R68). New `trial.rs`: the copy, then what a prepare does. Tests in a new `tests/trial.rs`: R70's list, no folder to copy into,
  a too slow change and a too slow question told apart, the hash of the data folder.
- [x] `FA-3.12` **The real program** (R67). `tests/program.rs`: killed at random moments, 8 at once, memory. Uses the way of `tests/between.rs` and `tests/watchdog.rs`.

**W5: the guest, and the word in the history**
- [x] `FA-3.13` **A trial under its locks** (R72, R70, R42). `app_ask.rs:198` `CopyFolder` is shared and hands out its opened folder. `core_run.rs:61` `run_with`: the
  data folder read-only and not made, `copy_folder` filled in by the guest. `landlock.rs:332` `CorePolicy.copy`. Tests in `core_run/tests.rs`: the folder is gone
  after a kill and after a dropped request, no folder, a write into the data folder is refused, nothing else is reached, no save call and no picture.
- [x] `FA-3.14` **The cause** (R76, DS-R12, R220, R300). `vam-storage/src/history_file.rs:110-138` `Cause::TablesChanged`; `page_data/looking.rs:127` `by` (trap 12);
  `docs/api/openapi.yaml:13128, 13184`; `npm run gen` in `sdk/typescript`. Tests: written, read, also in a copy elsewhere; `by` for an agent and for `vam`.

**W6: publishing**
- [x] `FA-3.15` **What was published** (R62, R63). `prepare_small_app` (`page_publish.rs:1028`) reads the published files before the check: refuses a changed file, sends
  `old`, and keeps the page row it saw, also none, in `Small.seen` for `run` (`:1530`). `app_version_of` (`in_the_line.rs:232`) moves to `small_app.rs`. Tests: R62's list, two publishes at once.
- [x] `FA-3.16` **The look, the trial and the table** (R73, R77). `in_the_line.rs:78` `look`; `tables_changed`, `statements` and `TABLES_CHANGED` go. Tests: each line
  of the table with and without new files, a published file that fails before a new one, a background copy. Take the old scenario out here. Question 1 too.
- [x] `FA-3.17` **The prepare** (R74, R76). `in_the_line.rs:247`: cause by what the look and the trial said, the new warning. Tests: a failing prepare, vamd stopped
  between version and prepare and then a press, no missing change stays "agent edit".

**W7: pressing**
- [x] `FA-3.18` **Prepare, then press** (R75, R76, R44, R45). `app_call.rs:1144` `forward` for a small app, with the new part in `app_call/core_press.rs`. Tests in
  `page_publish/tests/in_line/presses.rs`: one request for a normal press, a slow, a busy and a hanging prepare, a failed save, `needs` twice, an agent's press.

**W8: copies and papers**
- [x] `FA-3.19` **Copies** (R77, R62). Tests only: a template with a change file, copied and published with a second one; beside `small.rs:617`.
- [x] `FA-3.20` **Texts.** `vam-runtime/src/tool_words.rs:95, 299` (and `skills.rs:2146`), `AGENTS.md:135`.
- [x] `FA-3.21` **Close.** `Proves` and `Status` in spec 3; the rows in specs 1, 2 and `data-sets`; FA-R36 marked gone; the release note's line on older VAMs; this tracker.

**Coverage.** R60, R61: 3.1. R62: 3.15, 3.19. R63: 3.6, 3.15. R64: 3.5. R65: 3.4, 3.8. R66: 3.7. R67: 3.8, 3.10, 3.12. R68: 3.8. R69: 3.2, 3.10. R70: 3.3, 3.11,
3.13. R71: 3.9, 3.11. R72: 3.11 words, 3.13. R73: 3.16. R74: 3.17. R75: 3.18. R76: 3.14, 3.17, 3.18. R77: 3.6, 3.7, 3.16, 3.19.

### Waves

One after the other, each in a fresh agent. A wave edits only the files in its row; tests lie beside them.

| Wave | Items | Model | Why | Needs | Owns | Checks | CI | Status |
|---|---|---|---|---|---|---|---|---|
| W0 | 3.0 | Sonnet low | Each has a scenario to copy | none | `e2e/scenarios/` | T0 | `CI: none` (red run noted) | [x] |
| W1 | 3.1 to 3.3 | Sonnet medium | Crosses five crates, clear rules | W0 | `vam-spec` `app_files/`, `app_core.rs`, `app_output.rs`; `vam-ask/src/`; one arm each in `vam-app`, `vam-runtime`, vamd | B, T1 | `CI: none` | [x] |
| W2 | 3.4 to 3.6 | Sonnet high | SQL of an agent may now alter and drop | W1 | `vam-app` `rule.rs`, `compare.rs`, `check.rs`, `fault.rs`, `changes.rs` (`apply`) | B, T2 | `CI: none` | [x] |
| W3 | 3.7 to 3.9 | Sonnet high | Rewrites a person's data | W2 | `vam-app` `changes.rs`, `counts.rs`, `prepare.rs`, `look.rs`, `press.rs`, `run.rs`, `answers.rs` | B, T3 | `CI: none` | [x] |
| W4 | 3.10 to 3.12 | Sonnet high | Commit against watchdog, kills | W3 | `vam-app` `end.rs`, `run.rs`, `trial.rs`, `lib.rs`, `main.rs` | B, T4 | `CI: scenarios=an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` | [x] |
| W5 | 3.13, 3.14 | Sonnet high | The locks around code of an agent, a folder made as root | W4 | `vam-runtime` `core_run.rs`, `app_ask.rs`, `landlock.rs`; `history_file.rs`, `page_data/looking.rs`, openapi, SDK types | B, T5 | `CI: scenarios=an-agent-asks-an-apps-data-and-nothing-changes,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it lane=yes` | [x] |
| W6 | 3.15 to 3.17 | Sonnet high | Order of look, trial, version and save decides about data | W5 | `page_publish.rs`, `page_publish/in_the_line.rs`, `small_app.rs`, the old scenario | B, T6 | `CI: scenarios=` S6 | [x] |
| W7 | 3.18 | Sonnet high | Three requests and two saves for one press | W6 | `app_call.rs`, `app_call/core_press.rs` | B, T7 | `CI: scenarios=` S7 | [x] |
| W8 | 3.19 to 3.21 | Sonnet low | One test after a pattern, texts and papers | W7 | `tool_words.rs`, `skills.rs`, `AGENTS.md`, `spec/`, this tracker | B, T8 | `CI: scenarios=` the five new ones | [x] |

No wave is for Haiku: the small mechanical parts (3.14, 3.20) cost less inside a wave than as an agent of their own.

**Two pull requests into the lane, as the spec says.** PR 1 (the reader and the core): W0 to W4. PR 2 (guest, publish, press, history): W5 to W8. The scenarios
are the first commit of PR 1, all pending, and turn green in PR 2 (question 9). After PR 1 the lane still refuses changed tables (FA-R36).

**Reviews**, read-only, Sonnet high. Two parts need a **security review of their own**: in PR 1 `rule.rs`, `changes.rs`, `counts.rs` and `trial.rs` (what an agent's
SQL may do to the data), in PR 2 `core_run.rs`, `landlock.rs` and the copy folder (made as root beside the workspace). PR 2's reviewer also reads
`in_the_line.rs` and `forward` in full against R73 to R76. Commits: FA1 trap 22. No CI runs on lane pull requests.

**Checks**, once when the wave is done, then only what failed. Exports, **B** and **S** are those of FA2.

- **T0:** `cargo run -p vam-e2e -- check`; S with the five new ones, once.
- **T1:** `cargo test -p vam-spec --lib -- app_files app_core app_output`; `cargo check -p vam-spec --no-default-features`; `cargo test -p vam-ask --lib`;
  `cargo test -p vam-app --test limits`; `cargo test -p vam-orchestrator --lib -- page_publish::tests::small small_app`.
- **T2:** `cargo test -p vam-app --lib --test rule --test check --test faults`.
- **T3:** `cargo test -p vam-app --lib --test changes --test look --test prepare --test press --test between`.
- **T4:** `cargo test -p vam-app --lib --test trial --test limits --test watchdog --test program --test end`.
- **T5:** `cargo test -p vam-runtime --lib -- core_run app_ask landlock`; `cargo test -p vam-storage --lib history_file`;
  `cargo test -p vam-orchestrator --lib page_data`; `npm run check:gen` in `sdk/typescript`.
- **T6:** `cargo test -p vam-orchestrator --lib -- page_publish small_app`. **S6:** the three that turn green, `an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix`,
  `a-new-question-shows-right-after-publishing-again`.
- **T7:** `cargo test -p vam-orchestrator --lib -- page_publish::tests::in_line app_call use_app`. **S7:** the two that turn green, `going-back-works-for-an-app-made-of-files`,
  `a-refused-press-of-an-app-made-of-files-changes-nothing`, `an-agent-uses-an-app-made-of-files`, `an-owner-presses-an-app-button-and-the-data-changes`.
- **T8:** `cargo test -p vam-orchestrator --lib page_publish::tests::small`; `cargo test -p vam-runtime --lib -- tool_words skills`; `vam-e2e check`.
- **Never** `cargo test --tests` for `vam-orchestrator`, and not `local.sh --fast` (FA1 trap 1). **Not run until the release:** as in FA2. The PR bodies say so.

### Interfaces between the waves

```rust
// vam_spec::app_files (W1)
pub struct Change { pub file: String /* "changes/001-due-date.sql" */, pub statements: Vec<Sql> }     // App gets `changes: Vec<Change>`, by number
pub fn is_app_file(name: &str) -> bool;                        // a name of NAMES, or a right name in changes/
pub fn cut_tables(text: &str) -> Vec<Sql>;                     // the published tables.sql, cut and not judged again
pub fn same_statements(a: &str, b: &str) -> bool;              // comments and spaces don't count; from in_the_line.rs:192
// vam_spec::app_core (W1). A check without `old` stays {"kind":"check"}
pub struct OldTables { pub tables: String /* text */, pub changes: u32 }
enum CoreAsk { Check { old: Option<OldTables> /* serde default, left out when None */ }, Trial { data_folder: String, copy_folder: String /* default "" */ }, .. }
impl CoreAsk { pub fn limit(&self) -> Duration;                // look 5 s, all others 10 s
               pub fn only_looks(&self) -> bool;               // check, look, trial
               pub fn data_folder(&self) -> Option<&str>; pub fn data_folder_mut(&mut self) -> Option<&mut String>; }
pub enum Needs { Tables, Repair, Changes }                     // "changes"
CorePart.changes: Vec<String>                                  // files that ran; also with `too_slow` of a trial whose changes had passed (trap 9)
pub const code::CHANGE_FAILED: &str = "change_failed";
pub const CHANGE_LIMIT: Duration /* 10 s */;                   // LOOK_LIMIT stays 5 s, also for a prepare without a missing change
pub fn no_room(bytes: u64) -> String;                          // "this machine has no room to try the change on a copy of the app's data (180 MB)"
// vam_ask (W1)
pub fn private_copy(file: &Path, folder: Option<&str>, clock: &Clock) -> Result<PathBuf, Stopped>;     // three tries, then Stop::KeptChanging
impl Clock { pub fn set_query_end(&self, end: Option<Instant>); }
// vam-app, W2
pub enum Where { Question, Action, Sample, Tables, Change(Step) }     pub enum Step { Create, Alter, Drop, Rows }     // Step::of(&Sql), by its first word
pub fn changes::apply(conn: &mut Connection, list: &mut List, sql: &Sql) -> Result<(), rule::Stopped>;   // one statement; the check and the run use it
pub fn compare::differences(want: &Connection /* new tables.sql */, got: &Connection /* old and changes */) -> rusqlite::Result<Vec<Fault>>;
// vam-app, W3 and W4
pub fn changes::missing<'a>(conn: &Connection, app: &'a App) -> Result<&'a [Change], Box<CoreAnswer>>;   // Err: the number is wrong
pub fn changes::run(conn: &mut Connection, app: &App, run: &Run, real: bool) -> Result<Vec<String>, Box<CoreAnswer>>;     // empty: nothing was missing
pub struct counts::Kept;  Kept::of(conn) -> rusqlite::Result<Kept>;  // after and check, so that `busy` and `too_slow` keep their codes:
kept.after(conn, sql: &Sql) -> rusqlite::Result<Result<(), Fault>>;  kept.check(conn, file: &str) -> rusqlite::Result<Result<(), Fault>>;
pub fn prepare::ready_file(app: &App, file: &Path, run: &Run) -> Result<Connection, Box<CoreAnswer>>;    // the second half of `ready`, for the copy too
pub enum Phase { Working, Saved { what: Saved, question: Option<String> }, Answered }     pub enum Saved { Press(String), Changes(Vec<String>) }
impl Run { pub fn commit_changes(&self, conn: &mut Connection, files: Vec<String>) -> rusqlite::Result<()>; }   // real run only; a trial uses commit_tables
// vam-runtime, W5
pub(crate) struct CorePolicy<'a> { program: &'a Path, data: Option<(BorrowedFd<'a>, bool)>, copy: Option<BorrowedFd<'a>> }
pub(crate) struct app_ask::CopyFolder { pub(crate) folder: OwnedFd, pub(crate) path: PathBuf, .. }        // CopyFolder::new(workspace), as today
// vam-orchestrator small_app.rs, W6
pub(crate) struct Published { pub files: Files, pub changes: u32 /* its change files */ }
// page_publish.rs `Small` gets `published: Option<Published>` and `seen: Option<(String /* page id */, i64 /* current_version */)>`, None for a first publish
pub(crate) fn published(store, layout, space_id: &str, page: &PageRow) -> Result<Option<Published>, String>;    // None: no app version is kept
pub(crate) async fn prepare(store, target: &Target, path: &str, files: Files, has_data: bool, permit: Permit)
    -> (Result<Answered, NoAnswer>, Option<CheckpointOutcome>);                                           // allow, ask, take back; publish and press use it
struct Looked { warning, data, data_missing, changes: bool /* the prepare will run changes: cause tables_changed */ }
```

**The guest** fills `copy_folder`, whatever vamd sent; without a folder it stays empty and the core says `no_room`, as `vam-ask` does. **`change_failed`** has one
fault in `core.faults` and its words in `error.message`, or no fault for `no_room`. **Order in the line** (W6): turn, page read again and compared with `seen`,
look, trial, `store_files`, `publish_page_version`, `settle_data`, prepare, turn given back. **A press** (W7): press; on `needs: changes` `small_app::prepare` with
`Permit { cause: TablesChanged, who: "vam", press: None }`; then a new `allow_save` and the press again. FA4's `try_app` and FA6's `open` build on `trial` and `prepare`.

### Traps

**The spec says one thing, the code another**

1. **A version holds at most 40 files.** `page_publish.rs:76, 1480` counts all files of a small app, so the 35th change file is `too_large`. R60 allows 999. Question 1.
2. **`Fault` always prints `file: wrong. fix`** (`app_core.rs:157`), but the words of R62 and R66 begin "changes/001-... is published" and "data/app.db says that".
   Question 5. And `read_core` cuts a fix at 500 characters, so R62, with up to 4,000, must be made in vamd, which it is.
3. **No app version is kept** (`in_the_line.rs:232`): 20 cards or documents pushed the app's out. FA2 then refuses if there may be data (`002025cc`). R63 says "nothing is
   compared". Question 2.
4. **`page_refused` goes by lines, not by the message.** The message is cut at 1,000 characters (`app_output.rs`), and so is `appMessage`. The core must shorten the
   fault, never the end "Nothing was changed."; vamd adds "Go to newer data ..." after the cut.
5. **`default "Open"` is a text for SQLite** (FA1 trap 2), so its case matters, but R64 says that case outside `'...'` doesn't count. Question 3.

**The core**

6. **`Names::read_new` (`rule.rs:178`) reads only rows after the last one** and says that nothing takes a row away. An `alter` or `drop` does, and SQLite may use the row
   number again. Read all anew after those two; after a `create` the short way stays, or thousands of statements get slow.
7. **The watchdog sleeps once, for a time fixed at the start** (`end.rs:39`, `main.rs:52`). A prepare has 10 s only if a change is missing, which is known later. So
   the clock starts with 10 s and a nearer end at 5 s (`set_query_end`), `changes::run` takes that off, and the watchdog follows the clock. A trial sets half its time.
8. **What `alter` asks the list is not only `AlterTable`.** SQLite then also reads and updates `sqlite_master` of `main`, looks at `temp`, and reads a table called
   `pragma_quick_check`, which `allows` refuses by its name (`rule.rs:236`). Allow each of them in `Step::Alter` alone. Print what it asks before writing the rule.
9. **`too_slow` in a trial is in two lines of R73's table:** a slow question is always refused, a slow change only with new change files. `core.changes` tells them apart.
   The watchdog must give it too, so `Run` notes the files once the changes have passed.
10. **Foreign keys go off with `set_db_config` before `BEGIN`** (`open.rs:93` puts them on), also in the check, and on again after the commit. `raise(rollback)` and
    `insert or rollback` leave the transaction without an error of their own: ask `is_autocommit()` after each statement, or later ones are kept one by one.
11. **Before a `drop column` the values must be counted before the statement runs,** so look at its words. Only then: counting before each `alter` costs time on large
    data. Count virtual tables never, quote every name, and split a table of 2,000 columns, because a `select` holds 2,000 results.

**vamd and the history**

12. **`looking.rs:127` shows an unknown cause as a person's.** Without its own arm, "tables_changed" by a run would be `kind: user` with the run's id as a name.
13. **The cause is fixed before the request,** because the machine asks for the save before it answers. So it comes from the look or the trial. After `needs: repair`
    without new files nobody knows of missing ones; then it stays "agent edit".
14. **`note_a_press_nobody_saved` (`app_call.rs:1216`) marks the data `not_saved` when no save came.** Don't call it for an answer `needs: changes`: nothing was pressed.
    `after_successful_call` reads the newest outcome, so the last `allow_save` must be the press's.
15. **The guest asks for a save after every press that answered,** also after `needs: changes`. The data is the same then, so no version is added. Only when that first
    press repaired the file, the history gets one more "press". It holds no change of a person; leave it.
16. **A hanging prepare is not "Your change may have been saved".** The press never ran. Use `error_verdict` without `may_be_saved`.
17. **A save has 5 s** (`CHECKPOINT_TIMEOUT`, `app_data.rs:245`). A change that rewrites a large file may not fit. R75 covers it: the press goes on and saves both.
18. **`core_press::request` gives the files away** (`app_call/core_press.rs:55`). A press now needs them up to three times; read the version once, and keep `has_data`.
19. **A background job's Space gets no copy of the page** (read in code), so the first publish there has nothing to compare with, and all its change files count as new.
    The trial then runs them on that copy's data.
20. **A trial must not leave a permit open:** `take_back` before it, as before a look (`in_the_line.rs:150`). It is one more place for "only looks", never compare kinds by hand.

**The machine**

21. **`CopyFolder` removes every folder that is not in its list** (`app_ask.rs:277`), so both users must go through it, with one prefix. Bind it before the child starts,
    so that it is dropped after the child is dead. SQLite must never open the real `app.db` in a trial: read-only it still asks for `-shm` and locks.
22. **The files together may be 2 MiB as JSON.** A check now carries `old` too. Normal text fits by far; a file full of control letters doesn't, and ends as "could not be checked".

### Open questions

The coordinator, as the lane's approver, said yes to the defaults of 1 to 4 and 6 to 8 on 2026-12-29 22:12Z (spec 3, "Spec changes"); 5 and 9 follow the spec. Its yes to 6 rests on a
failed change being undone whole on the real data: if a test shows otherwise, stop and bring it back. None touches a route or a locked decision.

1. **Changes behaviour (class B; the spec and the code disagree, trap 1).** 40 files, or 999 change files? **Default: the limit of 40 files doesn't count change files.** The
   256 KB stay the only limit for them.
2. **Narrows FA-R63 (class B; trap 3), and a message.** No version of the app is left to compare with, and there may be data. **Default: refuse as FA2 does,** with new words,
   because those of FA-R36 go: "page_refused: no published version of this app is left to compare its tables with. Ask the owner to delete the app's data first."
3. **Narrows FA-R64 (class B; it contradicts FA-R10's exception, trap 5).** **Default: a word in double quotes right after `default` is a text, and its case counts.**
4. **Contradicts itself (FA-R72, R73): a message.** "The old app stays" is wrong when the publish goes on and only warns. **Default: the core says it without that
   sentence; vamd adds it only when it refuses.** `no_room` also has no "Nothing was changed.", which FA-R68 asks of every `change_failed`.
5. **Changes nothing but where words are made (FA-R62, R66; trap 2).** **Default: the approved words exactly.** vamd writes those of R62 as a line of its own; the core gives the
   wrong number as `app_faults` with the words in the message and an empty `faults`.
6. **Fills a gap (FA-R73, R74), and a message.** A trial failed on a published change and the publish goes on. Is the prepare still sent? **Default: yes, the one prepare of
   FA-R38, and only one warning:** its own words if it fails too, without "The change worked on a copy", which would be wrong.
7. **Fills a gap (FA-R67, R74): a message.** The prepare after a publish saved the changes, but a question failed. **Default: the answer has `ok` and no `result`, and the
   publish warns with the words of FA-R44:** "Saved, but the screen could not be updated: todos took too long". A press goes on.
8. **Fills a gap (FA-R73).** The machine has lost the app's data (DS-R238). **Default: as "can't be read":** refused with new change files, else it goes on, warns, and sends no prepare.
9. **Order only.** The spec puts the scenarios in PR 2, the playbook writes them first. **Default: written in PR 1 as pending, green in PR 2.**

## FA4 breakdown

Written 2026-12-30 against `feat/full-apps` `a8349c2d`. The contract is `spec/features/full-apps/4-agents-test-and-use.md`; nothing here adds to it. FA2 and FA3
are in the lane, so every "until FA3" of the spec is void and there is no third pull request. All is read in code, nothing was tried for this plan; what is only
guessed says "guess". **Benchmark delta:** none.

### Scenario delta

New ones land `status: pending`, `needs: process`, with `expectFail: { step, class: product }`. The first four are red today for the right reason: `try_app` answers
"path must name page.json" (`try_app/mod.rs:299`), and the mocked run still ends well. So put an `expect: thread` on the test's answer early.

| Scenario | Change | Proves (FA-R) | Copy from | Green in |
|---|---|---|---|---|
| `an-agent-tests-an-app-made-of-files-with-made-up-data` | new | 90, 93, 94, 95 | `an-agent-tests-an-app-it-has-just-written`; the app of `an-agent-publishes-an-app-made-of-files-...`, with a trigger and a `sample.sql` | W3 |
| `a-test-of-an-app-made-of-files-leaves-the-real-data-alone` | new | 93, 96, 97 | `an-app-test-leaves-the-real-data-alone` | W3 |
| `a-mistake-in-an-app-made-of-files-reads-the-same-in-a-test-and-at-publishing` | new | 91, 92 | `an-app-made-of-files-with-mistakes-is-not-published-...` | W3 |
| `a-change-to-the-tables-is-tested-on-a-copy-of-the-data` | new | 99, 100 | `a-new-column-keeps-all-data-of-an-app-made-of-files` | W3 |
| `an-agent-reads-the-guide-for-an-app-made-of-files` | new | 104 | `an-agent-reads-the-guide-for-the-new-pieces`. Red because `apps.md` has no `create table todo` | W4 |
| `an-app-made-of-files-works-on-a-microvm` | takes `agent-that-tests-apps`, tests with `sample` before it publishes | 97 | needs KVM; its `expectFail.step` stays the first that is new | release PR |

The three scenarios of FA-R107 and `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` stay as they are. No world piece is missing.

### Items

**W0**
- [x] `FA-4.0` **Scenarios.** The five new ones, and the microVM one grown. Run the five once and note the red step. Traps 10 and 11.

**W1: what both sides share, and the core's `sample`**
- [x] `FA-4.1` **One maker and one wording** (R91). To `vam-spec/src/small_app.rs`, unchanged in what they say: `CANT_RUN`, `Answered`, `CheckFound`, `judge_check`,
  `trusted_columns`, `saved_unseen` and the reading of an answer in `judge` (`vam-orchestrator/src/small_app.rs:40, 62, 69, 105, 210, 257, 276`); `NOT_CHECKED`, `TOO_BIG`,
  `WRITE_IT`, `refused`, the not-UTF-8 fault and the fix of a missing file (`page_publish.rs:880-886, 956, 1000-1028`); making, measuring and validating `page.json`
  (`:1155-1169`). vamd calls them. Tests: `small_app` in `vam-spec`: the same files give the same `page.json` and the same words by both ways in, a file that isn't
  text, one that is missing, a `page.json` over 256 KB; vamd's own tests stay unchanged.
- [x] `FA-4.2` **The page of an app made of files in `vam-doc`** (R92). `vam-doc/src/app_page.rs:14` gets `app` (Interfaces), `draw` (`:96`) then takes `page_faults` and a
  new `small_app::drawn`, which gives the faults of the drawing as `app.blocks, line N: ...` (trap 1). Without `app` all stays as it is. Tests in `app_page.rs`: a wrong
  column, `:free` with `confirm`, 201 rows with `_more`, a fault of the drawing without the words `page.json`, `page.blocks` or `snapshot`, an old request as before.
- [x] `FA-4.3` **The kind `sample`** (R94, R6). `app_core.rs:82` `CoreAsk::Sample` with its arms (`:117-160`; 5 s, writes); `vam-app/src/lib.rs:49`, `main.rs:35` (the folder must be
  there); new `vam-app/src/sample.rs`; `prepare.rs:68` `make` takes the sample rows, runs them after the tables under `Where::Sample` and before the number and the one
  commit. Refuses when `app.db`, `-journal`, `-wal` or `-shm` is there, also empty or a link. `core_run.rs:70` refuses the kind when vamd sends it. Tests in a new
  `vam-app/tests/sample.rs`: a file that is there, also with 0 bytes, stays as it was; a row that sets off a trigger; a row that fails leaves no table; an app with a
  change file, then a press; killed halfway (as `tests/program.rs`). One in `core_run/tests.rs`: vamd's `sample` is refused and nothing is made.

**W2: the machine's side of the real data and the locks**
- [x] `FA-4.4` **The files as they are now** (R90). `try_app/copy.rs:131` `AppFolder` gets `small_files`: names and sizes first, links and `data/` left out, at most what
  `app_files::too_large` lets through, then each file from its opened folder. Tests: a link, a folder in place of a file, 257 KB of which nothing is read, `page.json` in
  the folder, `screens/x.blocks` named, a folder with 10,001 files.
- [x] `FA-4.5` **The copy of the data** (R93, R98). `copy.rs`: `SmallCopy`, made by `AppCopy::empty` (`:236`), so the sweep, the name and the removal are today's. Only `app.db`, `-wal`,
  `-journal`; compared before and after by size, inode and both times, three tries; 64 MiB together; owned by the agent's user, in a real path (trap 3). Tests: no `app.db`, `empty`,
  a writer beside it, other files of `data/` not copied, a link and a hard link, 64 and 65 MiB (a file with holes), the hash of the real folder before and after.
- [x] `FA-4.6` **The core for a test** (R97, R98). `core_run.rs:360` `start` takes the file limit; new `run_for_test`, which shares only `start` and `capture` with `run_with` (`:63`: that one takes the
  data folder from the workspace, writes the picture and has 256 MiB for a file). Tests in `core_run/tests.rs` with the
  stand-in: the real `app.db`, the workspace, `/tmp` beside the copy, network and environment are out of reach; a check reaches no data; 101 MiB is refused in a test and
  allowed in a press; no lock and no program; `started` that says no ends it; killed when dropped.

**W3: the test itself**
- [x] `FA-4.7` **The two ways in** (R90, R102, R107). `try_app/mod.rs:241` `Args`: `path` is `app.blocks` by `small_app::app_name` or ends in `/page.json`, any other is refused with both
  forms; `data` is a word of three; `sample` with `page.json` is the error of R102. The enum of `INPUT_SCHEMA` (`:48`) grows here, or no agent could send `sample`. Tests: each path, the
  mounted and the `./` form, the test at `tests.rs:281` turns round.
- [x] `FA-4.8` **Check, start, press** (R91, R93, R95, R98, R100). New `try_app/small.rs`, called from `run_in` after the time check: files, `sample.sql` there, copy, core's check, `page.json`, first request, page,
  presses. A press: `check_input` with the made `page.json` as in `Test::press`, then the core. It keeps the lease, the wait for a real press and the test's time. Tests in a new
  `try_app/tests/small.rs`: each word of `data`, a cut-off write, a damaged file, a question that fails on the data, no `sample.sql`; each row of R95's table beside the words of
  `saved_unseen` and `read_answer`; two missing files, a change that fails, one that loses values; the time ends in a check, a prepare and a press; a stopped run; vamd's
  words for each kind of fault.
- [x] `FA-4.9` **The page and the answer** (R92, R96, R100). `draw` (`mod.rs:372`) takes the request ready made, `Report::new` (`report.rs:144`) the names from `app.actions`, because the time may end before
  there is a `page.json`. `Press` gets words of 1,000
  characters; `changes` in the answer (trap 5). After a press that saved without data, `page` holds the core's fault and `state` stays. Tests: no `vam-doc` gives
  `not_checked`, 1,000 characters, the 16 KiB with 40 long refusals and 200 change files, `_more` in `state`, the copy gone after success, error, timeout and stop.

**W4: the guide, the starter app, the texts**
- [x] `FA-4.10` **The guide** (R104, R105, R99). `skills/vam-pages/`: today's `apps.md` moves unchanged to `old-apps.md` (`git mv`); new `apps.head.md` from the draft; `SKILLS.head.md:93-101`,
  `recipes.md:13-14` and its note. `pages_skill.rs`: `APPS_MD` is put together from the head and the starter's files, `OLD_APPS_MD`, `seed`. Today's tests of `APPS_MD` go to `OLD_APPS_MD`
  (trap 8). New tests: each row of R105, the line of R99 with its five things, no step that writes in `data/`, sizes, the five files after a seed, each link leads to a file.
  The draft names only the comparison of files in its line on publishing; R99 has more.
- [x] `FA-4.11` **The starter app** (R106). `skills/vam-pages/starter/` with the five files of the draft (1,541 bytes). One test, `vam-app/tests/starter.rs`: reader, check, `page.json`, page
  without fault, warning or layout warning, drawn empty and with the sample rows, each button; the guide's change file and a table made anew, on rows, none lost. Trap 9.
- [x] `FA-4.12` **Tool texts** (R102, R101, R103). `DESCRIPTION` (`mod.rs:42`, at most 600 bytes), the words of `path` in the schema (`app.blocks` first), `tool_examples.rs:25`. Tests: length, example, one
  path rule on `apps/todo/app.blocks` beside `security.rs:8474`, one app named by `apps/todo/app.blocks` beside `use_app/tests.rs:434`.
- [x] `FA-4.13` **Close.** `docs/.../runtime/tools.md:93, 220-245`, `AGENTS.md:135`; `Proves` and `Status` in spec 4; the dated rows of its "Spec changes" in full-apps 1 and 2, `agent-apps`,
  `app-look`, `harness-pages`; this tracker.

**Coverage.** R90: 4.4, 4.7. R91: 4.1, 4.8. R92: 4.2, 4.9. R93: 4.5, 4.8. R94: 4.3, 4.8. R95: 4.8, 4.9. R96: 4.9, 4.5. R97: 4.6. R98: 4.5, 4.6, 4.8. R99: 4.10. R100: 4.8, 4.9. R101: 4.12.
R102: 4.7, 4.12. R103: 4.12. R104, R105: 4.10. R106: 4.11. R107: 4.7, by today's tests. Every scenario: 4.0.

### Waves

One after the other, each in a fresh agent. A wave edits only the files in its row; tests lie beside them.

| Wave | Items | Model | Why | Needs | Size | Owns | Checks | CI | Status |
|---|---|---|---|---|---|---|---|---|---|
| W0 | 4.0 | Sonnet low | Each has a scenario to copy | none | S | `e2e/scenarios/` | T0 | `CI: none` (red run noted) | [x] |
| W1 | 4.1 to 4.3 | Sonnet medium | Moves words without changing them; the kind only makes a new file | W0 | M | `vam-spec` `small_app.rs`, `app_core.rs`, `blocks/`; `vam-doc/src/app_page.rs`; `vam-app/`; vamd `small_app.rs`, `page_publish.rs`; one arm in `core_run.rs` | B, T1 | `CI: scenarios=` S1 | [x] |
| W2 | 4.4 to 4.6 | Sonnet high | Reads the person's data as root, and sets the locks around an agent's SQL | W1 | M | `vam-runtime` `core_run.rs`, `core_run/`, `try_app/copy.rs` and its tests | B, T2 | `CI: scenarios=` S1 | [x] |
| W3 | 4.7 to 4.9 | Sonnet medium | Joins finished parts by a table of the spec | W2 | L | `vam-runtime` `try_app/mod.rs`, `small.rs`, `report.rs`, tests | B, T3 | `CI: scenarios=` S3 | [x] |
| W4 | 4.10 to 4.13 | Sonnet medium | An agent learns the format from this text; a draft is there | W3 | M | `skills/vam-pages/`, `pages_skill.rs`, `vam-app/tests/starter.rs` and `Cargo.toml`, `tool_examples.rs`, the texts in `mod.rs`, docs, `spec/`, this tracker | B, T4 | `CI: scenarios=` S4 | [x] |

No wave is for Haiku: the small mechanical parts (moving `apps.md`, the papers) cost less inside W4 than as an agent of their own.

**Two pull requests into the lane.** PR 1: W0 to W3. PR 2: W4. The scenarios are the first commit of PR 1; the guide's stays pending until PR 2. **Reviews**, read-only: PR 1 Sonnet high, which reads
`core_run.rs`, `try_app/copy.rs` and `vam-app/src/sample.rs` in full (a security review); PR 2 Sonnet medium. Commits: FA1 trap 22. No CI runs on lane pull requests.

**Checks**, once when the wave is done, then only what failed. Exports, **B** and **S** are those of FA2.

- **T0:** `cargo run -p vam-e2e -- check`; S with the five new ones, once.
- **T1:** `cargo test -p vam-spec --lib -- small_app app_core app_output blocks`; `cargo check -p vam-spec --no-default-features`; `cargo check -p vam-runtime`;
  `cargo test -p vam-doc --lib app_page`; `cargo test -p vam-app --lib --test sample --test prepare --test press --test check --test program`;
  `cargo test -p vam-runtime --lib core_run`; `cargo test -p vam-orchestrator --lib -- page_publish small_app app_call`. **S1:** `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`,
  `an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix`, `an-agent-tests-an-app-it-has-just-written`.
- **T2:** `cargo test -p vam-runtime --lib -- core_run try_app app_ask landlock`.
- **T3:** `cargo test -p vam-runtime --lib -- try_app core_run app_handler`. **S3:** the four that turn green, the three of FA-R107, `an-agent-that-may-not-run-commands-is-not-offered-the-app-test`.
- **T4:** `cargo test -p vam-orchestrator --lib -- pages_skill try_app_path use_app`; `cargo test -p vam-app --test starter`; `cargo test -p vam-runtime --lib -- try_app tool_examples tool_words`;
  `vam-e2e check`. **S4:** the guide's, `an-agent-reads-the-guide-for-the-new-pieces`, `an-agent-tests-an-app-made-of-files-with-made-up-data`.
- **Never** `cargo test --tests` for `vam-orchestrator`, and not `local.sh --fast` (FA1 trap 1). **Not run until the release:** the microVM scenario, so R97 stays `pending` until then; an image,
  `vam-orchestrator`'s integration tests, the smoke set, macOS, arm64. The PR bodies say so.

### Interfaces between the waves

```rust
// vam_spec::small_app (W1). All but the last two build without `blocks`
pub const CANT_RUN: &str;  pub const NOT_CHECKED: &str;  pub const TOO_BIG: &str;
pub struct ReadApp { pub files: Files, pub app: Result<App, Vec<Fault>> }
pub fn read_app(raw: BTreeMap<String, Vec<u8>>) -> Result<ReadApp, Vec<Fault>>;        // Err: not text. The caller asks `too_large` before it reads. vamd uses `app` after R62
pub fn refused(faults: &[impl ToString]) -> String;                                    // "page_refused: ...", one fault per line
pub struct Answered { pub answer: CoreAnswer, pub core: CorePart }                     // as today
pub enum BadAnswer { Late, Exited(i32), Unusable(&'static str) }                       // vamd's `judge` maps it to NoAnswer
pub fn answered(resp: &RunAppHandlerResponse) -> Result<Answered, BadAnswer>;
pub enum CheckFound { Columns(BTreeMap<String, Vec<Column>>), Wrong(Vec<String>) }     pub fn judge_check(app: &App, answered: &Answered) -> Option<CheckFound>;
pub fn saved_unseen(core: &CorePart) -> String;
pub fn made_page_json(app: &App, columns: &.., max_secs: u64) -> Result<(AppManifest, Vec<u8>), NotMade>;     pub enum NotMade { TooBig, Broken(String) }
#[cfg(feature = "blocks")] pub fn drawn(checked: &Checked, data: &Value) -> Result<CleanPage, Vec<Fault>>;    // words of R34, no image files
// vam_spec::app_core (W1)
enum CoreAsk { Sample { data_folder: String }, .. }                                    // {"kind":"sample"}; limit LOOK_LIMIT; only_looks false
// vam_doc::app_page (W1). Only plain types: vam-runtime builds this crate without vam-spec
struct AppPageRequest { .., #[serde(default)] pub app: Option<SmallPage> }             // then dir, files and program are empty
pub struct SmallPage { pub files: BTreeMap<String, String> }                           // the child reads them with the shared reader again; columns are in `manifest.schema`
// vam-runtime core_run.rs (W2)
pub(crate) fn find_core() -> Option<PathBuf>;                                          // VAM_APP_BIN, beside the runtime, the image
pub(crate) async fn run_for_test(program: &Path, request: &CoreRequest, data: Option<&OwnedFd>, started: &(dyn Fn(u32) -> bool + Send + Sync))
    -> Result<RunAppHandlerResponse, AppHandlerError>;                                 // 100 MiB files; no picture, no save; time is request.limit_ms and 1 s
// vam-runtime try_app/copy.rs (W2)
impl AppFolder { pub(super) fn small_files(&self) -> Result<BTreeMap<String, Vec<u8>>, Vec<Fault>>; }
pub(super) struct SmallCopy { pub folder: OwnedFd, pub path: PathBuf /* real, <root>/app/data */, .. }        // gone when dropped
impl SmallCopy { pub(super) fn make(app: &AppFolder, with_data: bool, scratch: &Path, stop_at: Instant, hold: Hold) -> Result<Self, CopyStop>; }
enum CopyStop { .., KeptChanging, NotAFile(&'static str), SmallDataTooLarge }          // the words of the old DataTooLarge stay for old apps
// vam-runtime try_app/mod.rs (W3)
enum Data { Copy, Empty, Sample }     struct Setting { .., core: Option<PathBuf> }     // None: the text of FA-R33
```

**Order of a test** (W3): arguments, time, files read, reader, `sample.sql`, wait for a real press and copy, check, `page.json`, first request, page, presses. Each request to the core has the
smaller of its kind's limit and what is left of the test. The data folder of the request is the copy's real path, never the app's.

### Traps

**The spec says one thing, the code another**

1. **The drawing has the old words.** `page_faults` rewords the check (`blocks/app_words.rs:56`), but `draw_app_page` (`blocks/app.rs:41`) gives `Issue::to_text`, which begins
   `error page.blocks:3:7 / ...` (`issue.rs:159`), and texts such as "fix the value in the snapshot" (`render.rs:1231`). R92 forbids both. So `drawn` rewords and makes `Fault`s; `reword`
   is private to `blocks`. A page open keeps its words: it is not FA4's.
2. **A prepare can be `ok` without data.** When changes ran and then a question failed, the core says `ok`, `changes` and the fault, but no `state` (`prepare.rs:119`, `answers.rs:115`). R93 knows only
   failed or fine. Question 1.
3. **The core opens only a plain file in a path without links.** `open.rs:46` refuses a second name (a hard link), and SQLite a link anywhere in the path (`:121, 137`). So give it the canonical
   scratch path. And a copy of bytes would make a link or a hard link in the app look fine, though a real press answers `damaged`. Question 2.
4. **Over 100 MiB the core dies by a signal** (nothing in `vam-app` or in `core_run.rs` ignores SIGXFSZ; guess: exit code 153, `app_handler.rs:676`). In a press that is `handler_exit`, as R98 wants. In the first
   request there is no code or word of the core at all: question 3.

**The answer**

5. **`changes` can fill the answer.** `read_core` lets 200 names of up to 56 characters through, over 11 KB of the 16 KiB, and `fit` (`report.rs:229`) shortens presses only. Let `fit` cut the list to 5 names
   last, with one of `notes`, as `leftOut` has 5.
6. **`Press::message` and `failed` cut at 200 characters** (`report.rs:64, 79`), `long_message` at none. The core's words need a third way with 1,000; the app's own message stays at 200.
7. **`HandlerAnswer` calls every "no" of the core `Refused`.** R95 splits it by code; `needs_prepare` and an unknown code are `failed` with their code. `Worked` without `state` is not today's
   "worked with nothing new": ask `read_core` for the fault.

**The guide**

8. **Five tests read the old text through `APPS_MD`** (`pages_skill.rs`: the app example, list, effects, print, recipes): move them to `OLD_APPS_MD`. Those of pages, sizes and the seed need both; the count of pages goes from 9 to 10. `recipes.md:14` says that `page.json` and the handler are in `apps.md`: that is `old-apps.md` now. It has 824 bytes left for the note. `SKILLS.md` has 13,770 of 16,384.
9. **`vam-app` has `vam-spec` without `blocks`** (`Cargo.toml:18`), so the starter test needs it as a dev-dependency with `blocks`. The workspace has resolver 2, so the shipped program doesn't grow; check with
    `cargo tree -p vam-app -e normal`. `cargo test` of `vam-app` then also builds the page checker.

**Scenarios and tests**

10. **The same words in one thread.** For a fault in SQL both tools answer the same line after `page_refused:`, so `contains` can't tell them apart. Use `thread-records` with `contains` and `min: 2`, and pick a fault
    without a double quote or a line break: in `page` of the test it stands inside JSON.
11. **`try_app` and `page_publish` in one turn don't work:** a publish reads the saved step. Test in the step that writes, publish in the next chat, as the scenarios to copy do.
12. **`vam-runtime`'s tests have no real core** (it would pull in SQLite). They use `core_run/stand_in.rs`, built static at the test, because the locks hide shared libraries. It gets one more mark that prints a given
    answer. That the real core and the test fit together is shown by the four scenarios.
13. **A copy waits for more than presses now.** `run_app_handler` holds the press side for each `vam:app` request too, also a publish's check (`app_handler.rs:191`). The core of a test must not take that hold.

### Open questions

Each has a default that the waves take unless the approver says otherwise. **1 to 4 need the approver by name**, because they add a message or settle behaviour. None touches a route or a locked decision.
**All defaults were approved by the coordinator under the owner's delegation, 2026-12-30 02:47Z.** 1 to 4 have their dated rows in spec 4.

1. **Fills a gap (FA-R93, R100; trap 2). Behaviour.** With `copy` the changes ran, but a question fails on the data. **Default: the test ends as for any failed first request,** "app_faults" and the core's fault, "no button
   was pressed", because the trial of a publish refuses the same (FA-R73). The sentence about `changes/` is left out: the changes did run.
2. **Fills a gap (FA-R93; trap 3). Behaviour and a message.** `app.db` or a helper file is a link, a folder or has a second name. **Default: the test ends with the core's own words,** "damaged: app.db is a link or a folder, not a
   file; no button was pressed", as a real press says it. It is not left out silently, which would test an empty app.
3. **Fills a gap (FA-R93, R95; trap 4). Messages.** No answer of the core at the start. **Default:** for the check the text of a publish, `page_not_saved: the app could not be checked; publish again in a few seconds`,
   as R91 asks for the same text; for the first request `handler_exit`, `handler_bad_output` or `too_slow` with today's words and "no button was pressed". If the test's own time is over, today's answer
   with every press `not_run` (UA-R52), not an error.
4. **Fills a gap (FA-R93). A message.** The words after three tries. **Default:** "app_busy: the app's data kept changing while it was copied; try again later".
5. **Order only (Delivery).** The tool texts are in PR 2, but without `sample` in the schema no agent can send it. **Default: the word `sample` in the schema with W3, all other words in PR 2.**
6. **Changes nothing an agent sees (FA-R92).** The spec gives `vam-doc` "names, files and lines"; the types of the reader can't be written as JSON (`app_files/mod.rs:38`). **Default: it gets the files' text and reads them with the
   same shared reader,** which finds the same names and lines; the columns come in the `schema` of the made `page.json`. Also `changes` is left out of the answer when none ran, as every other empty part.

## FA5 breakdown

Written 2026-12-30 against `feat/full-apps` `dc8a0cbe`. The contract is `spec/features/full-apps/5-every-agent.md` (FA-R120 to FA-R134); nothing here adds to it, except
what "Open questions" names. All is read in code; nothing was tried. **Benchmark delta:** none; the added text is measured once (FA-5.18). Files without a crate are in
`crates/vam-orchestrator/src/`; `sec` is `security.rs`. **Own settings**, **app call** and "names" are as in the spec. Each wave stands alone: its agent reads this head, "Rules for every
wave", its own part, and the FA-R ids named there.

**The idea in three steps.** (1) At the session's start each of the nine tools that no rule names gets a mark in its row (`session_tool_targets`). The row's decision stays that of own settings.
(2) The offer reads the mark. (3) The check of a call reads the mark and the arguments: for an app call it goes on with a copy of the row that says "allow". So the platform's own policy
does the rest, and every `forbid`, guard, gate and path limit after it still wins, because none of them is touched.

### Scenario delta
`needs: process`, `org-admin`. New ones land as `status: pending` with `expectFail: { step, class: product }`. "To-do" is the app in `an-agent-tests-an-app-made-of-files-with-made-up-data`.

| Scenario | FA-R | Copy from | Red today, because | Written, green in |
|---|---|---|---|---|
| `an-agent-with-no-tool-rules-reaches-nothing-beyond-apps` | 123, 124, 134 | "not offered" from `an-agent-that-may-not-publish-is-not-offered-the-app-test`; calls with `alsoToolCalls` | no file tool is offered, and no refusal has the sentence | W1, W3 |
| `a-rule-that-blocks-an-app-tool-still-wins` | 121 | same | `use_app` is not offered to that agent | W1, W3 |
| `an-agent-that-asks-by-default-makes-an-app-without-a-card` | 122, 123 | to-do, the card of `an-ask-every-time-tool-asks-for-each-call` | the first write shows a card | W1, W3 |
| `an-agent-with-no-tool-rules-makes-tests-and-uses-an-app` | 120, 122, 127, 130, 131, 134 | the guide of `an-agent-reads-the-guide-for-an-app-made-of-files` (with `read_file`, not `run`), to-do, the card of `an-agent-press-asks-where-the-app-is-marked` | at the start of PR 2: no `try_app` | W5, W5 |
| `an-agent-that-may-not-run-commands-tests-only-apps-made-of-files` | 126 | replaces `...-is-not-offered-the-app-test`, same test agent; the old app of `a-broken-button-shows-its-error-in-the-app-test` | `try_app` is not offered | W5, W5 |

New test agents: the spec's two, `agent-with-no-tool-rules` and `agent-that-asks-by-default`, and one the spec forgot, `agent-that-may-not-use-apps` (default `deny`, `use_app`: deny). The rule
against `page_publish` is on `agent-that-tests-apps-but-may-not-publish`.

**Existing scenarios that lean on a default** (found by a script over all test agents and their scenarios, 2026-12-30). Rules are added in W1; no expectation changes:

| Test agent | New rules, all `deny` | Scenarios |
|---|---|---|
| `agent-that-tests-apps-but-may-not-publish` | `page_publish` | `an-agent-that-may-not-publish-is-not-offered-the-app-test` |
| `agent-that-only-edits-files` | `page_publish`, `write_file` | `every-agent-starts-with-an-introduction`, `a-tool-description-names-only-tools-the-run-has` |
| **`agent-that-remembers`: not in the spec** | the five file tools | `an-agent-without-file-or-shell-tools-reads-nothing-about-them` (its first system message must not name the workspace); 29 others use the agent and don't care |

They depend on it in another way, so they are in the CI line but need no change: `answer-only-offers-just-read-tools` and `a-shared-app-and-a-background-job-get-no-use-app` (FA-R128, FA-R120),
`a-plain-agents-capability-map-says-what-is-not-here` (`agent-plain` has no permissions at all, so it counts as old format and gets a "Make" line), `a-route-that-is-not-open-is-refused-with-the-open-routes`
(route `make` opens for it). **May move by size:** the text of each call grows by about 7 KB, and eight scenarios count bytes: `compaction-keeps-an-early-correction`, `follow-up-after-compaction`, the two
`a-cleared-...`, `a-result-summarized-by-compaction-...`, `the-helper-writes-the-compaction-summary`, `a-failing-helper-summary-...`, `too-many-images-wait-for-clearing`.

### Waves
One after the other in one worktree, each in a fresh agent.

| Wave | Items | Model | Why | Needs | Size | Status |
|---|---|---|---|---|---|---|
| **PR 1** W1 | 5.1 to 5.3 | Sonnet medium | YAML after patterns, two fixed lines in the CLI | none | M, 450, mostly YAML | [x] |
| W2 | 5.4 to 5.7 | Sonnet high | Which call is an app call: one wrong path form opens the workspace | W1 | M, 600 | [x] |
| W3 | 5.8 to 5.12 | Sonnet high | The permission check of every tool call | W2 | M, 650 | [x] |
| W4 | 5.13 to 5.15 | Sonnet high | Links, shared files and the core's locks in the machine | none | M, 450 | [x] |
| **PR 2** W5 | 5.16 to 5.20 | Sonnet medium | One need moves, one run input after a pattern, texts, two scenarios, papers | PR 1 | M, 750 | [x] |

No Haiku wave: the mechanical parts (rules on test agents, papers) are smaller than what a fresh agent reads first.

### Rules for every wave
- All of "Rules for every wave" in "FA6 breakdown", but its last point (FA4). `wave` = one agent; the commands there are the same.
- **FA6 (W2 to W5) is built at the same time, by someone else, on the same lane.** Both touch: `AGENTS.md:135` (one sentence at the end of the row), spec 2's table "Spec changes" (append), this tracker
  (own section, own log rows), and `e2e/scenarios/` (own files only). FA6 alone changes `app_queue.rs`, `app_idle.rs`, `app_open.rs`, `app_use.rs`, `app_call*`, `small_app.rs` of vamd, `workflow.rs`, `api/page_calls.rs`,
  `docs/api/openapi.yaml` and `crates/vam-e2e`. FA5 alone changes `security.rs`, `session_targets.rs`, `vam-spec`, `vam-security` and `vam-runtime`. FA5 needs one line in `lib.rs`. Nobody renames for the other.
- Two builds in one target folder wait for each other. If FA6 has its own worktree, ask the lane owner before you start a long build. Pull the lane before each wave and each pull request.
- **A name to keep apart:** `app_call.rs` is a press. FA5's module is `every_agent.rs`.

### W1: scenarios, test agents, the two CLI lines (PR 1)
- [x] `FA-5.1` **Test agents** (R120, R121): three new pieces in `e2e/world/`, after `agent-that-only-edits-files.yaml`; the rules of the second table above.
- [x] `FA-5.2` **Three scenarios**, pending (R121 to R124, R134). In the first: `read_file notes.md`; `write_file` for `notes.md`, `apps/todo/handler.py`, `apps/todo/data/app.db`; `glob` without `path`; `page_publish` of a card and of a
  `page.json`. Each refusal must hold a part of its own sentence (list in FA-5.7). `run`, `grep`, `view_page`, `todo_write` are not offered.
- [x] `FA-5.3` **CLI** (R132). `crates/vam-cli/src/cmd/permissions.rs`: `render_tool` (`:547`) prints the line of `text` that starts "Allowed for apps", if there is one, and no other line of `text` (the table shows the rest already).
  `render_effective` (`:639`) prints "Every agent may also make and use apps made of files, unless a rule names the tool." under the tool table, before `WEB`. Tests beside `:833`: both, and no line without the sentence.

**Trap:** the scenario checker wants the first step that fails; run each once red against the base build and write the class down. **T1:** `cargo test -p vam-cli --lib -- permissions` (the tests are in the library); `cargo run -p vam-e2e -- check`.

### W2: what an app call is, the mark, the views (PR 1)
- [x] `FA-5.4` **The judge** (R122, R124, R125). New `every_agent.rs`: `is_app_call(tool, args)`, no store, no policy. File tools: `path` if it is a string, else `filepath`; `glob`: only `path`, only a string. The text is cut at `/`,
  empty and `.` parts dropped, `..` or a null byte refused; a leading `/mnt/drive9/workspace` is dropped, any other absolute path must start with the parts `mnt, drive9, skills, vam-pages` (read and glob only). Read: first part `apps`; `glob`
  also `apps` itself. Write: `apps/<name>/<rest>`, `small_app::app_name("apps/<name>/app.blocks")` and `app_files::is_app_file(rest)`. `page_publish`: `kind` is `app` and the path after `normalize_entry_path` (`page_publish.rs:281`, make it
  `pub(crate)`) is `is_small_app`. `try_app`: `small_app::tested_app`. `load_skill`: `skill` is exactly `vam-pages`. `use_app`: always.
- [x] `FA-5.5` **One reader for the path of a test** (R125, R126). The text part of `app_dir` (`vam-runtime/src/try_app/mod.rs:356`) moves to `vam_spec::small_app::tested_app`; the guest keeps its message. Its tests at `try_app/tests.rs:312` stay unchanged.
- [x] `FA-5.6` **The mark** (R120, R121, R128, R129). `session_targets.rs`: field and column `for_app_calls` (`:125`, `COLUMNS` `:547`, `map_row`, the insert, `ALTER TABLE` after `:605`). Set in `assemble_session_targets` (`:894`) for a row of kind builtin
  with one of the nine targets, if `every_agent::here` and, with permissions, no rule names it (the test of `keep_outbox_tool`, `:408`, becomes `every_agent::names`). Without permissions every one of the nine is marked. Offered at once: `advertised_tool_names` (`sec:1057`) and
  `try_app_refusal` (`:1084`) ask `may_offer`, which looks at the row first and then at `row.as_app_call()`; old format: `nothing_permits` on both passes. `try_app` still needs `run` until PR 2.
- [x] `FA-5.7` **Sentences and `explain`** (R123, R132). `every_agent::limit_sentence(tool)`: one fixed sentence for each of eight tools (`use_app` has none), the write one as in the spec. `permissions_view.rs:339` `explain_one_tool` adds "\n  Allowed for apps made of files: part of VAM." to
  `text` if no rule names the tool; old format: unless the policy asks or forbids. `page_publish` and `use_app` get known to `explain` alone (question 5). Decision, `deciding` and `scopes` don't change.
  The eight sentences, fixed in W1 (the scenarios hold parts of them):
  - `read_file`: "Without a permission of its own, this agent may read only the files in apps/ and the app guide in /mnt/drive9/skills/vam-pages/."
  - `glob`: "Without a permission of its own, this agent may search only apps/ and /mnt/drive9/skills/vam-pages/, and must give path."
  - `write_file`: "Without a permission of its own, this agent may write only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/."
  - `edit_file`: "Without a permission of its own, this agent may edit only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/."
  - `delete_file`: "Without a permission of its own, this agent may delete only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/."
  - `page_publish`: "Without a permission of its own, this agent may publish only an app made of files: kind app with the path apps/<name>/app.blocks."
  - `try_app`: "Without a permission of its own, this agent may test only an app made of files: apps/<name>/app.blocks."
  - `load_skill`: "Without a permission of its own, this agent may load only the vam-pages skill."

Tests: `every_agent`: a table with every row of R122, inside and outside, and **each way out in the list below**; the mark for defaults `deny`, `ask`, `allow`, `bySideEffect`, a `tools:*` rule, each naming rule, a shared App's run, a run in its Space, a background job, a session without a run, a skill's and an MCP tool of
the same name; the exact list of offered tools of an agent with default `deny` (R134: the nine but `try_app`, and today's own).

```rust
// every_agent.rs
pub(crate) const TOOLS: [&str; 9];      pub(crate) const RULE: &str = "apps are part of VAM";
pub(crate) fn names(permissions: &AgentPermissions, tool: &str) -> bool;             // a rule's target is exactly builtin:<tool>
pub(crate) fn here(store: &SqliteWorkflowStore, session_id: &str) -> bool;           // false: shared App's run or Space, no run, no known agent, or not readable
pub(crate) fn is_app_call(tool: &str, args: &prost_types::Struct) -> bool;           pub(crate) fn limit_sentence(tool: &str) -> Option<&'static str>;
// session_targets.rs. The copy: agent_rule Allow, deciding_scope "platform", deciding_rule RULE. Source and org rules stay
impl SessionToolTarget { pub(crate) fn as_app_call(&self) -> SessionToolTarget; }
// vam-security pdp.rs. True only for "no permit matched": no policy named and the text is the engine's constant for it
impl DecisionOutcome { pub fn nothing_permits(&self) -> bool; }
// vam-spec small_app.rs. The folder's parts and whether it is an app made of files; None for any other path
pub fn tested_app(path: &str) -> Option<(Vec<String>, bool)>;
```
**Ways out to close, each a test here or in W3**
1. `apps/../notes.md`, `apps2/x`, `Apps/x`, ` apps/x`, `/apps/x`, `workspace/apps/x` (a file tool: another folder), `/mnt/drive9/workspacex/apps/x`, `/mnt/drive9/skills/vam-pages2/x`, `/mnt/drive9/skills`. `normalize_cedar_path` (`sec:631`) passes the seventh.
2. `path` empty or no string, `filepath` good; `glob` with only `filepath`, or with `path: 5`: the machine then searches the whole workspace (`primitives.rs:185`).
3. `apps/app.blocks`, `apps/todo/x/app.blocks`, `APP.blocks`, `changes/1-a.sql`, `changes/001-a.sql/x`, `page.json`, `data/app.db`, `handler.py`.
4. `kind: "App"`, `kind: card` with an app's path, a path that only `normalize_entry_path` makes good, `/mnt/drive9/workspace/apps/...` for `page_publish` (not taken there, taken by `try_app`).
5. Saved choices, a mark after "Always deny", other people's Spaces, a background job, a resumed run, `run_step` with a bound `page_publish` (it comes through the same check, `host_tools.rs:1962`): W3.

**T2:** `cargo test -p vam-orchestrator --lib -- every_agent session_targets permissions_view outbox security::`; `cargo test -p vam-spec --lib -- small_app`; `cargo test -p vam-security --lib -- pdp engine`; `cargo test -p vam-runtime --lib -- try_app`; `cargo check -p vam-orchestrator --tests`.

### W3: the check of a call (PR 1)
All in `handle_tool_intent_request_gated` (`sec:1289`), between `target_row` (`:1622`) and the record (`:2387`).

- [x] `FA-5.8` **App call or not** (R121, R122, R127, R128). After `:1622`: the row (read for both modes) is marked, and `is_app_call` holds for `request.arguments`. Then the saved choice (FA-5.9). If nothing stands against it, `as_app_call()` takes the row's place for `entities` (`:1679`), so that
  `ask_kind`, the evaluation, the shadow pass and `rule_asks` (`:2054`) all see "allow". Nothing after it changes: advanced `forbid`, guard, gates, path.
- [x] `FA-5.9` **"Always deny"** (R121). New `choice_use::app_call_choice`: asks `consult` (`:162`) with `Ask::Plain` also where own settings deny. A "deny" is today's saved deny, with its text and record. A saved deny that may stand but can't be used now (paused, not checked, not counted, not readable: `deny_may_stand`, `:223`)
  means own settings decide. A "deny for this run" counts too. An "allow" is not used up.
- [x] `FA-5.10` **Old format** (R129). Where the row isn't used: both passes of the evaluation are `nothing_permits`, so the outcome is allow. `gate_use_app` then gets `rule_asks: false`. `evaluate_fs_path_limb` (`:1142`) gets the same: on `nothing_permits` for an app call the path is judged by `PERMISSIONS_PATH_LIMB_POLICY`
  (`:375`) alone, so the 10 MiB limit and the ban on `/mnt/drive9/skills` stay.
- [x] `FA-5.11` **Record and refusal** (R123, R133). An allowed app call is recorded with the copied row (scope `platform`, rule `RULE`); a refused or asked one names the org, source or policy that refused or asked, and with none of those, also the copied row. A refusal by own settings of a marked tool that is no app call gets `limit_sentence` at the end of `d.text` (`:2337`), and keeps its `fix`. Also when the call was refused in the old format.
- [x] `FA-5.12` **An old app's folder** (R124; question 3). A write in `apps/<name>/` is no app call while an app with path `apps/<name>/page.json` is published in this Space.

Tests, in the test part of `sec` (`setup`, `:6791`): each limit of R121 once per kind of app call; default `ask` shows no card for an app call and one for `notes.md`; `:ask` button, someone else's words and another version still ask with default `ask` and `deny`; "Always deny" with default `deny`, `ask`, paused, unreadable, on a draft
run; the way outs of W2, point 5; the record of an app call and of the same tool with a rule; old format: no policy, one without the tools, a `forbid` on the tool, on the path, one that asks, one whose `forbid` has an evaluation error, 11 MiB. `try_app_is_not_offered_and_refused_...` (`:8442`) keeps its `run` half until PR 2.

**Traps**
1. **"Always" in the middle of a run writes a rule that names the tool**, but only into the row (`apply_agent_rule_to_session`, `session_targets.rs:839`). It must take the mark off too, or an "Always deny" on a draft would still let app calls through.
2. **An error in Cedar looks like a missing permission:** `engine.rs:205` answers "deny" with no policy named. So `nothing_permits` needs the text as well as the empty list, and every other answer counts as a `forbid`.
3. `consult` gives `Ok(None)` for "no choice" and for "choices don't count here". For an app call these differ, hence `deny_may_stand` after it.
4. In permissions mode the row is the only place to act. Don't add a permit to the policy: the platform's second statement forbids a denied tool, whatever permits it (`platform_policy.rs:22`).
5. `target_row_for` (`:903`) gives nothing in the old format, though the rows exist. Read the mark for both modes, and leave that function as it is for the entity.
6. `is_shared_app_space` (`app_spaces.rs:52`) answers "no" when the database can't be read. `here` must ask in a way that tells an error, and an error is "nothing of FA5". `use_app::place` (`use_app.rs:103`) shows the order.
7. `tests/legacy_permissions_tests.rs:737` lists what an old-format agent is offered, less `try_app`. Correct it by reading; it runs in the release PR.

**T3:** `cargo test -p vam-orchestrator --lib -- security:: every_agent choice_use session_targets denials use_app page_publish outbox playbook`; `cargo check -p vam-orchestrator --tests`.

### W4: the machine: links, shared files, the core's calls (PR 1)
- [x] `FA-5.13` **No link on the way** (R125). `crates/vam-runtime/src/primitives.rs`: `no_link_in_apps(path)`, first thing in `read_file` (`:459`), `write_file` (`:623`), `edit_file` (`:798`), `delete_file` (`:840`) and `glob_search` (`:858`, its `path`). If the first part is `apps`, each part down to the first missing one is looked at with
  `symlink_metadata`. "apps/todo/notes is a link. Use the real path". Before `missing_parent_dirs`, or folders are made behind the link. Tests: a linked file, folder and `apps`, for all five, and nothing made, changed or deleted.
- [x] `FA-5.14` **A file with two names** (R124; question 2). `write_file` (both ways) and `edit_file` in `apps/`: if the file has more than one name (`nlink`), its content goes to a new file of the same mode and owner beside it, which then takes its name. Tests: with a hard link, for write, append and edit, the other name keeps its content.
- [x] `FA-5.15` **The core's own list of calls** (FA-R42; question 1). `seccomp.rs`: `CoreFilter`, used at `core_run.rs:430` in place of `SocketFilter`. It refuses what that one does, and with `EPERM`: `kill`, `tkill`, `tgkill`, `rt_sigqueueinfo`, `rt_tgsigqueueinfo`, `pidfd_open`, `pidfd_send_signal`; `fork`, `vfork`, and
  `clone` without `CLONE_THREAD`; `setsid`, `setpgid`; the `chmod`, `chown`, `utime` and `setxattr` families; `unshare`, `setns`; `prlimit64` for another process; `bpf`, `perf_event_open`, `userfaultfd`, `keyctl`. `clone3` answers `ENOSYS`, so the C library takes `clone`. Tests in `core_run/tests.rs:236` with marks in
  `stand_in.rs`: no signal to a process of the same user, no new process, no `chmod` of a file outside; a thread starts; and every existing test of `core_run` and `try_app` with the real `vam-app`.

**Traps**
1. The filter is set before the change of user and before the start of the program, so `setuid`, `setgid`, `setgroups` and `execve` must pass. That is safe: Landlock lets it start its own program only.
2. SQLite calls `fchmod` on a new file when the umask took something away, and doesn't look at the answer. `EPERM` is fine there, killing the process is not.
3. Numbers differ: aarch64 has no `fork`, `vfork`, `chmod`, `chown`, `utime`. Jumps in such a program are at most 255 long: build it from a list, and test the built program's length and targets.
4. `delete_file` works on the resolved path today, so on a link it deletes what the link points to.

**T4:** `cargo test -p vam-runtime --lib -- primitives seccomp core_run app_handler try_app`; `cargo check -p vam-runtime --target aarch64-unknown-linux-musl` if the target is there, else say so.

### W5: the test tool, the texts, the papers (PR 2)
- [x] `FA-5.16` **`try_app` without `run`** (R126). `vam-spec/src/validation.rs:3792`: `TRY_APP_NEEDS` is `["page_publish"]`; the guest (`try_app/mod.rs:68`) follows by itself. `try_app_refusal` (`sec:1084`) gets the arguments: without `page_publish` as today; for a path that `tested_app` calls an old app, or can't read, and no `run`: "testing an app with
  page.json runs its program, and this agent may not use run", before any card. An ask for `run` counts as may. Tests: `:8442` split in two; both kinds, `run` denied by a rule and by default; `try_app/tests.rs:220`.
- [x] `FA-5.17` **`app_tools_only`** (R131, R130). `every_agent::only_for_apps(store, agent, shared) -> Vec<String>`: those of the seven file, publish and skill tools that own settings deny and no rule names; old format by `permissions_view::legacy_cedar` (`:1056`) and `classify_tools`. A JSON list as text, written in `api/run_start.rs` before the map (`:951`), taken from
  the caller at `:428`, named in `run_context.rs:56`. `capability_map.rs:89`: `page_publish_rule: bool` becomes `make: Make { No, Apps, All }`. Tests: a caller can't set it; it is in the stored spec, so a resumed run says the same; both forms of the line with each default; shared App.
- [x] `FA-5.18` **The guest's words** (R131). `vam-runtime/src/tool_words.rs:241` `settle` ends the texts with the three sentences; the names are kept for the task as `set_delegate_agents` does (`agent.rs:104`) and are empty without the input. `instruction.rs`: question 4. Measure: bytes of name, text and schema of the eight tools, in a test's output, and the number into the spec's
  "Cost". Tests: each sentence and at most 120 characters, none without the input, none on a skill's tool of the same name; `vam-pages` is listed with both tools and not without one.
- [x] `FA-5.19` **Two scenarios**; the old one goes, and its name in specs `agent-apps/3-try-app.md` and `4-agents-test-and-use.md` is noted there as replaced (R120, R126, R127, R134).
- [x] `FA-5.20` **Papers.** `docs/src/content/docs/security/permissions.md` "Defaults" (`:60`) and its `proves`; `runtime/tools.md:93, 250, 468`; `AGENTS.md:135`; the head of `keep_outbox_tool`. `Status` in spec 5; the rows of its table "Spec changes" in the changed specs, and FA-R42 in spec 2. This tracker: items, waves, the log, "The core's locks" in Follow-ups goes.

**Traps:** `settle` sets the text of 12 tools anew, and `write_file` is not one of them, so end its text from the candidate's and never twice. A warm machine serves one run after another: set the names also when the list is empty. An older machine ignores the input and still hides `try_app` without `run`: say so in the pull request.

**T5:** `cargo test -p vam-orchestrator --lib -- every_agent capability_map run_start run_context security:: pages_skill`; `cargo test -p vam-runtime --lib -- try_app tool_words instruction skills agent::`; `cargo test -p vam-spec --lib -- validation small_app`; `cargo run -p vam-e2e -- check`.

**Coverage.** R120: 5.6. R121: 5.6, 5.8, 5.9. R122: 5.4, 5.8. R123: 5.7, 5.11. R124: 5.4, 5.12, 5.14. R125: 5.4, 5.13. R126: 5.5, 5.16. R127: 5.8, 5.10. R128: 5.6. R129: 5.6, 5.10. R130: 5.17, 5.18. R131: 5.17, 5.18. R132: 5.3, 5.7. R133: 5.11. R134: 5.6, 5.19.

### Reviews and runs
**Approved** by the coordinator 2026-12-30 05:46Z, yes to all open questions. W2, W3 and W4 each get their own security review, right after the wave.
**Reviews**, read-only, Sonnet high, and one per pull request against the spec. PR 1, in full: `every_agent.rs`, `session_targets.rs:1-545`, `sec:1289-2420`, `choice_use.rs`, `seccomp.rs`, `core_run.rs`, `primitives.rs:34-315` and the five tools; the reviewer tries each way out. PR 2: `try_app_refusal`, `run_start.rs:400-970`, `capability_map.rs`, `tool_words.rs`.

**CI lines** (nothing runs on lane pull requests; the body also says what ran and what did not):
- PR 1: `CI: scenarios=` the three of W1 and `an-agent-that-may-not-publish-is-not-offered-the-app-test,every-agent-starts-with-an-introduction,a-tool-description-names-only-tools-the-run-has,an-agent-without-file-or-shell-tools-reads-nothing-about-them,answer-only-offers-just-read-tools,a-shared-app-and-a-background-job-get-no-use-app,a-plain-agents-capability-map-says-what-is-not-here,always-deny-on-a-released-agent-blocks-later-calls,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`
- PR 2: `CI: scenarios=` the two of W5, the three of W1 and `an-agent-that-may-not-publish-is-not-offered-the-pages-skill,an-agent-tests-an-app-made-of-files-with-made-up-data,a-broken-button-shows-its-error-in-the-app-test,the-capability-map-rides-in-the-per-run-block,an-agent-without-file-or-shell-tools-reads-nothing-about-them,compaction-keeps-an-early-correction lane=yes`

**Once per pull request, by the lane owner:** as in "FA6 breakdown" (`check:gen` is not needed: no contract changes). **Once for the phase:** all process scenarios (899 files today), as the spec asks, on the finished PR 2; a new one of the kind above gets a rule on its test agent. **Not run until the release:** `vam-orchestrator`'s integration tests, a microVM. So FA-5.13 to
FA-5.15 are shown by unit tests only until then.

### Open questions
A: no behaviour change. B: it changes behaviour or a text. Nothing here adds a route or touches a locked decision.

1. **The core's list of calls (A; FA-R42 gets a dated row).** The tracker wants this decided here. *What a hostile author of SQL can reach:* by SQL alone, nothing: the authorizer, no `ATTACH`, no extensions. Only with a memory bug in SQLite does he run code, as the agent's user, with no network and no file but the app's data. From there he could end the agent's own processes and other presses in the same machine
   (not VAM's runtime, which is root), start processes that outlive the request and fill the machine, change modes and times of the agent's files (Landlock doesn't cover that), and try the guest's kernel. Not: read other files, reach the host or another workspace. *Why now:* before FA5 every such author could run commands anyway; after it, an agent that reads mail and may do nothing else writes this SQL. *Size:* about 150 lines and 80 of tests, one file and one line. **Default: yes, in PR 1
   (FA-5.15).** An allow list would be tighter, but breaks with each new C library; not now.
2. **Two names for one file (A; the spec missed it, FA-R124).** On a host without reflinks, equal files of a workspace are one file in a microVM ("Follow-ups", reproduced 2026-12-29). An agent may read `apps/old/handler.py`, save the same text as `apps/x/queries.sql`, and edit that in a later run: the old app's program changes, and runs at the next press. Without any ill will, two apps begun from the guide's starter share files too. **Default: FA-5.14,
   in the two tools.** The owner's fix, copy and never link (`workspace.rs:819`), is better and stays in Follow-ups.
3. **An old app's folder (B, narrows FA-R124).** An old app runs in its live folder. If its program reads `actions.sql` or `queries.sql` there, an agent with FA5's rights alone could change what it runs. **Default: no writes there as app calls while the old app is published.** Nothing is lost: a small app can't be published beside a `page.json` (FA-R2).
4. **The general rules on files (B, a text).** An agent that has the file tools only for apps would now read "Your workspace is ...", "Keep your plan in `PLAN.md`", "Put your work in the workspace", which it may not do (TU-R101 to TU-R112). **Default: `instruction.rs` leaves tools of `app_tools_only` out when it picks these lines,** so such an agent's text stays as today and shorter.
5. **`explain` doesn't know `page_publish` and `use_app` (B, small; FA-R132 can't be met as it is).** `visible_tools` (`permissions_view.rs:800`) lists 12 tools without them, so the answer is 404. **Default: `explain` knows both; the list that Squrell App reads stays as it is.**
6. **A paused "Always deny" (A, FA-R121 is unclear).** "Counts as today" could mean "not there". Today a paused one still makes a call ask. **Default: the strict reading: own settings decide,** so a default `deny` refuses and a default `ask` shows its card.
7. **Who gets nothing besides shared Apps (A).** A session without a run, or whose agent isn't known (`brokers.rs:768`), can't be judged. **Default: nothing of FA5.**
8. **Which file tools refuse links (A, FA-R125).** `grep` and `view_page` also read files. **Default: the five of the table;** the two follow own settings, as today.
9. **Order (A).** The spec puts all scenarios into PR 2, but then PR 1 breaks three and shows nothing. **Default: three new ones and the rules on test agents in PR 1.** All process scenarios run once, at the end of PR 2.

## FA6 breakdown

Written 2026-12-30 against `feat/full-apps` `a8349c2d`. The contract is `spec/features/full-apps/6-open-and-wake.md`; nothing here adds to it. All is read in
code; nothing was tried for this plan. **Benchmark delta:** none (FA8). Files without a crate are in `vam-orchestrator/src/`; "the line" is the Space's line
(`app_queue.rs`). Each wave below stands alone: its agent reads this head, "Rules for every wave", its own part, and the FA-R ids named there.

### Scenario delta
All new, `needs: process`, `org-admin` and `agent-that-builds-apps`, landed as `status: pending` with `expectFail: { step, class: product }`. "Snacks" is the app
in `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`. Red today: PR 2's at the first open (404, no such route), PR 1's as the table says.

| Scenario | Proves (FA-R) | Copy from | Written, green in |
|---|---|---|---|
| `a-handed-over-task-starts-while-an-app-is-open` | 164 | `a-delegation-to-a-busy-space-waits-its-turn`, snacks, `agent-that-delegates-without-asking`; red: the child stays PENDING | W1, W1 |
| `a-file-is-added-while-an-app-is-open` | 164 | snacks, the `PUT` of `an-upload-into-an-apps-data-folder-is-refused`; red: the `PUT` answers 409 | W1, W1; open in W4 |
| `opening-an-app-wakes-it-and-shows-the-newest-data` | 152, 154 | snacks, `VAMD_APP_IDLE_SECS: "5"` and `sleep: 25` | W2, W4 |
| `opening-an-app-changes-nothing-and-leaves-no-trace` | 157, 158 | `an-app-made-of-files-says-that-there-are-more-rows` (agent with shell) | W2, W4 |
| `opening-a-copy-of-an-app-makes-its-tables` | 153 | `a-copy-of-an-app-made-of-files-starts-empty-and-works` | W2, W4 |
| `opening-an-app-after-going-back-runs-the-change-again` | 153, 169 | `going-back-past-a-change-runs-it-again` | W2, W4 |
| `opening-an-app-whose-change-fails-says-so-and-keeps-the-data` | 155 | `a-change-that-fails-on-older-data-leaves-it-as-it-was` | W2, W4 |
| `only-the-owner-opens-an-app-and-an-old-app-says-so` | 150 | snacks, `org-member`; the old app of `an-owner-presses-an-app-button-and-the-data-changes` | W2, W4 |
| `a-press-right-after-opening-waits-and-works` | 160 | snacks and the new step `together` | W2, W4 |
| `an-open-app-stays-awake-and-sleeps-after-it-is-closed` | 165, 166 | `an-idle-app-machine-ends-and-the-workspace-is-committed`, `VAMD_APP_IDLE_SECS: "10"` | W2, W4 |
| `opening-an-app-while-its-agent-works-uses-that-machine` | 158, 162 | `a-press-while-a-run-waits-for-approval-is-kept` | W2, W4 |
| `an-agent-starts-work-while-its-app-is-open` | 163 | snacks | W2, W4 |
| `an-app-made-of-files-works-on-a-microvm` (grows) | 152, 156 | open right after a press, and after a sleep; KVM only | W2, release PR |

FA-R151, 156, 159, 161, 167 and 168 have unit tests only, as the spec says. No world piece is missing.

### Waves
One after the other in one worktree, each in a fresh agent.

| Wave | Items | Model | Why | Needs | Size | Status |
|---|---|---|---|---|---|---|
| **PR 1** W1 | 6.1 to 6.5 | Sonnet high | Order of line, save and files: a mistake loses an upload or starts two machines | none | M, 700 | [x] |
| **PR 2** W2 | 6.6, 6.7 | Sonnet medium | One runner step, ten scenarios with one to copy each | PR 1 | M, 700, mostly YAML | [x] |
| W3 | 6.8 to 6.11 | Sonnet high | Opens, presses, runs and the sweep cross in one line | W2 | M, 700 | [x] |
| W4 | 6.12 to 6.15 | Sonnet high | New route; look, repair and save on a person's data | W3 | L, 1,000 | [x] |
| W5 | 6.16, 6.17 | Sonnet low | Contract text and papers after a pattern | W4 | S, 300 | [x] |

No Haiku wave: the small mechanical parts cost less inside W5. W2 and W3 share no file, but they share the build folder, so not side by side.
**Reviews**, read-only, Sonnet high, one per pull request against the spec. PR 1: `app_queue.rs`, `app_idle.rs` and the four callers in full. PR 2: `app_open.rs`,
`app_queue.rs`, `app_use.rs`, and the gate that a press and an open now share (who may open).

**CI lines** (nothing runs on lane pull requests; the body also says what ran and what did not):
- PR 1: `CI: scenarios=a-handed-over-task-starts-while-an-app-is-open,a-file-is-added-while-an-app-is-open,a-delegation-to-a-busy-space-waits-its-turn,an-upload-into-an-apps-data-folder-is-refused,space-upgrade-waits-for-the-live-task,a-background-job-waits-for-the-main-task-before-applying,an-idle-app-machine-ends-and-the-workspace-is-committed`
- PR 2: `CI: scenarios=` the ten of W2 and `a-file-is-added-while-an-app-is-open,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,an-owner-presses-an-app-button-and-the-data-changes,going-back-past-a-change-runs-it-again,app-calls-over-the-queue-are-refused-as-busy,a-press-while-a-run-waits-for-approval-is-kept,an-idle-app-machine-ends-and-the-workspace-is-committed lane=yes`

**Once per pull request, by the lane owner and not by a wave agent:** `cargo test --lib` of each touched crate, `cargo +1.97.0 clippy -p <crate> --all-targets -- -D
warnings`, fmt, `npm run check:gen` in `sdk/typescript` (PR 2), one `scripts/e2e/run.sh` build, then the scenarios of the CI line with 4 `vam-e2e` side by side.
The new scenarios are also run once red, on the commit that adds them, and lose `pending` when they are green. **Not run until the release:** `vam-orchestrator`'s integration tests, a microVM.

### Rules for every wave
- `export CARGO_TARGET_DIR=/home/user/VAM/target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`. At the end of the wave:
  `cargo fmt --all --check`, `cargo check --workspace`, the wave's **T** line; then only what failed.
- **Never** `cargo test --tests` for `vam-orchestrator` (fills the disk), nor `scripts/ci/local.sh --fast` (FA1 trap 1).
- Never edit a scenario's `then` to make it pass. No phase or wave names in scenario ids. Commits have `Signed-off-by` and no AI lines (`AGENTS.md:259`).
- The spec wins over this plan. Where the code makes a requirement impossible, stop and report; don't choose a new behaviour.
- **FA4 is built beside this, on the same lane.** Both touch: `an-app-made-of-files-works-on-a-microvm.yaml` (add steps at the end of `when`/`then`, move none);
  `small_app.rs` and `app_call/core_press.rs` (FA4 may take the words of an answer to `vam-spec`: add functions, don't move or rename any); `AGENTS.md:135` (one
  sentence at the end of the row); this tracker (own section, own log rows); spec 2's table "Spec changes" (append). `vam_spec::app_core`, `vam-app`, `vam-runtime`,
  `vam-doc` and `skills.rs` are FA4's: FA6 changes none of them. Pull the lane before each wave and before each pull request.

### W1: an awake app is no working agent (PR 1; FA-R164)
- [x] `FA-6.1` **Scenarios**, first commit: the two of W1. The app is woken by a press, because the route comes in PR 2 (question 1).
- [x] `FA-6.2` **A hold for one alone.** `app_queue.rs`: `hold_alone`. It blocks the line at once like `run_start` (`:216`), waits for the turn, and takes it too.
  Tests: beside `:402`: two holds go one after the other, before four waiting presses; a run start waits for a hold; a dropped or timed-out hold frees the line.
- [x] `FA-6.3` **Putting the machine away.** `app_idle.rs:278`: the part after the guard becomes `put_app_away`, for a run start and the four callers. Tests with a
  made-up `EndAppSession` (`page_data/turn.rs:163`) and `SpaceQueues::default()`: nothing live, an app, a run, an end that fails, a press running meanwhile.
- [x] `FA-6.4` **Who counts as working.** `api/inbox.rs:104` `busy_run_on`: a live session with origin `app` and no live run on it is skipped (question 2). That frees
  queued messages (`api/queue.rs:239`), tasks (`delegation.rs:1058, 1371`) and reports (`delegation/report.rs:492, 1164`, `requests.rs:918, 1182`). Tests: each kind
  starts, and a live run, a parked run and a run to resume still hold each.
- [x] `FA-6.5` **The three writers.** Each: today's refusals first, then `put_app_away`, the checks again, the write, and only then the hold is dropped.
  *File:* `put_workspace_file` (`api/workspace_files.rs:338`; refusal `:350`). *Version:* `set_space_agent_version` (`api/space_upgrade.rs:236`) becomes async, the
  hold right before `while_no_run_starts` (`:313`); so do `move_space_to_version` (`:364`) and `decide_denial` (`api/change_requests.rs:404`). *Background job:*
  `apply_pending` (`background/apply.rs:184`, called at `api/queue.rs:52`) becomes async and takes the machines; `apply_one` stays sync and runs under the hold, so its
  tests stay. Tests: each stores with an app awake; a press that comes between putting away and storing runs on the new files; an end that fails gives
  today's 409 (a job: `Waiting`) and stores nothing; a live run still refuses each.

```rust
// app_queue.rs
#[must_use] pub struct Hold { .. }                                     // drop: gives the turn and the block back
impl SpaceQueues { pub async fn hold_alone(&self, space_id: &str, max_wait: Duration) -> Result<Hold, Busy>;
                   pub fn is_held(&self, space_id: &str) -> bool; }    // busy, blocked or someone waits
impl Hold { pub fn into_run_start(self) -> RunStartGuard; }            // gives the turn back, keeps the block
// app_idle.rs
// Working: a run's machine, or an app's with a live run on it (question 2), which only `for_a_run` ends, as today. Stuck: its end failed. Both give the hold back
pub(crate) enum PutAway { Free(Hold), Working(LiveSession), Stuck(LiveSession) }
pub(crate) async fn put_app_away<E: EndAppSession>(store: &SqliteWorkflowStore, queues: &SpaceQueues, machines: &E, space_id: &str,
    max_wait: Duration, for_a_run: bool) -> Result<PutAway, OrchestratorError>;    // Err(AgentRunning) when the press in it did not end in time
pub enum RunHold { Free(Option<RunStartGuard>), Stuck(OrchestratorError) }          // hold_space_for_run_start: Result<RunHold, OrchestratorError>
```
**Traps**
1. **Two `run_start` guards can be held at once** (`app_queue.rs:216`: it only counts). Several files dropped into a chat come in parallel, so each would end the same
   machine and store in the middle of it. Hence `hold_alone`. `hold_space_for_run_start` uses it while it ends the machine, then `into_run_start`.
2. **An end that fails must still refuse the run.** Today the run goes on and `admit` finds the app's session "busy". After 6.4 it doesn't, and a second machine would
   start on the same files. So `Stuck` becomes `StartError::Busy { kind: Live, refusal: AgentRunning }` in `api/run_start.rs:554`: today's 409, try again later.
3. **The daily tidying leans on the old rule.** `data_sets/daily.rs:205` asks `holding_run_on`. Add `live_session_on_workspace(..)?.is_some()` there, or it moves data
   under an awake machine. Test it. The other callers are right as they are: `app_call.rs:886` asks after it looked for a live session, `hold_if_free` looks itself.
4. **`apply_one` looks twice whether the Space is free** (`:259, 276`), and the second look caught a press that had started a machine. After 6.4 it can't, so an apply
   without a hold must not write: `Working`, `Stuck` and a time-out are `Waiting`.
5. **The queue pass is one for the whole node** (`api/queue.rs:47`). Before 6.4 it skipped a Space with an awake app; now it would wait up to 90 s for a press there, and
   all other starts with it. So skip a Space whose line `is_held` until the next pass (2 s), in `prepare_queued` and in `api/delegate_start.rs`, and give an apply 2 s.
6. Keep the early way out of `hold_space_for_run_start` (`:285`: a run's machine is live, so no wait), and its loop while the daily move has the Space. A file and a
   version wait the same 90 s (`RUN_START_WAIT`). When that fails they answer in their own words of today: `AgentRunning` for a file, `SpaceBusy` for a version.
7. A file is refused for its type, size, path or a job's reservation **before** the machine is put away. Only the check under the head lock (`put_file`, `:210`) comes
   after it (question 3). `put_file` takes the head lock and not the workspace's, so nothing but the hold keeps a press out.

**T1:** `cargo test -p vam-orchestrator --lib -- app_queue app_idle inbox queue delegation requests background workspace_files space_upgrade change_requests
data_sets::daily page_data`; `cargo run -p vam-e2e -- check`.

### W2: the runner's step and the scenarios (PR 2)
- [x] `FA-6.6` **`together`** (spec, "Scenarios"). `crates/vam-e2e/src/`: a variant beside `Flood` (`scenario.rs:269, 673`), a match arm (`engine.rs:3400`), the run in
  `steer.rs` after `decide_together` (`:394`: one client per request, threads), one entry in `e2e/README.md` beside `flood`. It sends 2 to 8 different requests at
  once and judges each answer; `oneOf` names fields that exactly one answer has, so either order passes. Tests: it parses; one request, nine, or an unknown field fail
  `check`; `oneOf` with none, one and two matches.
- [x] `FA-6.7` **The ten scenarios**, pending, and the microVM one grown: rows of W2 in "Scenario delta", what each shows in the spec's table. The last step of
  `only-the-owner-...` presses the old app's button.

```yaml
- together: { as: org-admin, requests: [ { path: "/v1/pages/{{pg}}/open", body: {}, status: 200, fields: { status: ok } },
    { path: "/v1/pages/{{pg}}/calls", body: { action: add, input: { title: Tea, cost: "12" } }, status: 200, fields: { state.items.0.title: Tea } } ],
    oneOf: { coldStart: true } }          # method: post unless given; each write gets a fresh Idempotency-Key
```
**Traps**
1. The answer of an open is `status`, `page` (`version`, `clean`), `coldStart`, `durationMs`; it has no `state`, so look for a row in `page.clean.body`. A stay is
   `body: { stay: true }`, `status: 204`, and no `fields`.
2. An app's machine sleeps up to `VAMD_APP_IDLE_SECS` + 10 s after its last use, plus its end. With 5 use `sleep: 25`, as the other scenarios do. `sleep` takes 1 to 60 s.
   For the 30 s of stays: a stay, `sleep: 6`, five times.
3. A client waits 10 s for a plain answer (`api.rs:53`). `together` needs 90 s, as `flood_send` has (`:450`).
4. "The history is the same before and after": `currentVersion` and `versions.0.cause` of `GET .../data`, after the run has ended and its "agent edit" is there.
5. A copy's data page may count its first version otherwise than the snacks app's. Assert `versions.0.cause: tables_changed` and `by.kind: vam`, and remember
   `currentVersion` for the second open, instead of fixed numbers.

**T2:** `cargo test -p vam-e2e --lib -- scenario steer check`; `cargo run -p vam-e2e -- check`.

### W3: the line, the clock and the machine for an open (PR 2)
No route yet: everything here is called by unit tests only, so allow dead code on the new functions until W4 and say so in the commit.

- [x] `FA-6.8` **An open goes last** (R159, R160, R163). `app_queue.rs`: `State.open` and `open_turn`, which takes the turn only if nobody holds, blocks or waits, and
  never joins `waiting`. While an open has the turn, `call_turn` (`:161`) lets 5 wait and the first one's 15 s have not begun; they begin when the open ends. `run_start` and
  `hold_alone` wait for it as for a press. The 10 old tests stay unchanged. Tests: R159's and R160's lists, the rows of the spec's "Tested" about the line, a dropped open.
- [x] `FA-6.9` **The clock** (R165, R166, R167). New `app_use.rs`, a field of `SqliteWorkflowStore` (beside `use_app`, `workflow.rs:438`), in memory, by session id.
  `app_idle.rs:60` `idle_app_sessions` leaves out a session whose newest open or counted stay is younger than the limit; it is asked before and under the turn, so both
  see it. `forget` beside `app_data.forget` (`workflow.rs:3578`). Tests, with `now` given: R165 to R167's lists.
- [x] `FA-6.10` **A machine for an open** (R161, R162). `app_call.rs:839` `SessionNeed.cap` (64 for the two users of today, `:853` and `outside_action_confirm.rs:818`), used
  at `:1007`; `OPEN_CAP` 56; `machine_for_open`, which never waits. Tests: R161's and R162's lists, with `MockVmm` as at `:2441`.
- [x] `FA-6.11` **Time** (R156). `small_app.rs:151` `request` and `:115` `ask` get the time that vamd waits after the guest: `GUEST_GRACE` (10 s) for all of today, 2 s for
  the look of an open. Tests: 8 s for a look of an open, 16 s for that of a publish, 21 s for a prepare.

```rust
// app_queue.rs. Both drop like Turn; there is no Busy::Full for an open
#[must_use] pub struct OpenTurn { .. }
impl SpaceQueues { pub async fn open_turn(&self, space_id: &str, until: tokio::time::Instant) -> Result<OpenTurn, Busy>; }     // Busy::Timeout alone
// app_use.rs
#[derive(Default)] pub(crate) struct AppUse { .. }                     // session id -> (last open, last counted stay), unix seconds
impl AppUse { pub(crate) fn opened(&self, session_id: &str, now: i64);  pub(crate) fn last(&self, session_id: &str) -> Option<i64>;  pub(crate) fn forget(&self, session_id: &str); }
impl SqliteWorkflowStore { pub(crate) fn note_stay(&self, space_id: &str, now: i64) -> Result<bool, OrchestratorError>; }      // true: it counted
pub(crate) const STAYS_COUNT_FOR_SECS: i64 = 30 * 60;
// app_call.rs
pub(crate) const OPEN_CAP: usize = 56;
pub(crate) enum NotNow { Later, No(Reply) }                            // Later: give the turn back and try again
pub(crate) async fn machine_for_open(need: &SessionNeed<'_>) -> Result<Target, NotNow>;       // the caller holds the OpenTurn
// small_app.rs
pub(crate) const OPEN_LOOK_GRACE: Duration = Duration::from_secs(2);
pub(crate) async fn ask_within(target: &Target, page_path: &str, files: Files, ask: CoreAsk, has_data: bool, grace: Duration) -> Result<Answered, NoAnswer>;
```
**Traps**
1. `ensure_session_for` (`:866`) waits up to 15 s for a run that ends and 15 s for one that boots, **inside the turn**. An open must not. By what is there now: an
   app's machine that runs is taken; a run's machine that runs is taken; a run's machine that is made, boots or ends, a run that ends, or files that settle (`:982`) are
   `Later`; a run's machine in any other state, and `holding_run_on` without a machine, are `No(app_busy)` at once. Check `app_sessions_stopping` before a start.
2. An open that waits is not in `waiting`, so `try_idle_turn` may take a free turn before it. That is right: the open then waits for the sweep.
3. The clock of a front waiter is `front_since` (`:182`). While an open holds, wait without a time limit and set it back to `None`; the open itself is bounded.
4. **Two clocks.** `page_app_calls` and `sessions` keep unix seconds, the line uses `tokio` time. `app_use` takes unix seconds as `now`, never reads a clock itself.
5. `note_stay` counts only for a session with origin `app`, state `RUNNING` and `desired_state` not `TERMINATED` (`LiveSession` lacks the last one, so ask in SQL as
   `live_app_sessions` does). Age is that of the newest press on this session (`finished_at`, else `created_at`) or open; without either, of the machine (question 4).

**T3:** `cargo test -p vam-orchestrator --lib -- app_queue app_idle app_use app_call small_app outside_action page_publish::tests::in_line`.

### W4: the route and the open (PR 2)
- [x] `FA-6.12` **The route** (R150, R151, R165, R168). `api/page_calls.rs`: `POST /v1/pages/{id}/open` beside `:24`, with `packed()`. The gate of a press
  (`app_call.rs:335`) gives its first part, owner to agent, to a function that both use; the order and words of a press stay. A limiter of its own, 120 a minute and a
  burst of 20, for opens and stays together. A stay: gate, rate, `note_stay`, 204 without a body. Tests: R150, R151 and R168's lists; `/open` in the refused routes
  for App keys (`tests/apps_api.rs:608`, compiled only).
- [x] `FA-6.13` **An open** (R152, R156, R157, R158, R159, R162, R166, R169). New `app_open.rs`, in a task of its own so that it ends when the caller hangs up. Until 15 s are
  over: `open_turn`; page, Space and gate read again; is the data usable; `machine_for_open` (`Later`: give the turn back, 100 ms, again); is the data in the machine; `take_back`; one look
  with the files of `current_version`. Then `opened`, the turn back, the drawing (`app_call_page::with_page`), and `opened` again. No `page_app_calls` row anywhere. Tests in a new
  `page_publish/tests/in_line/opens.rs` on the `World` of `presses.rs`: R152, R158, R159 (a run's machine that starts), R162, R163 and R169's lists.
- [x] `FA-6.14` **What a look asks for** (R153). On `needs`: one `small_app::prepare` in the same turn, `Permit { who: "vam", press: None }`, cause `TablesChanged` for
  `Tables` and `Changes`, `AgentEdit` for `Repair`. Its `state` is the screen. A save that fails is logged, and the open answers. Tests: R153's list, one version at most.
- [x] `FA-6.15` **The answers** (R154, R155). The words of `core_press::not_run` (`:176`) and `not_prepared` (`:208`) go into functions that give a `Reply`, used by both; an open says
  `app_change_failed` for `change_failed`, a press stays `app_error`. Tests: each row of R155, a page that can't be drawn, a press's answers unchanged. `a-file-is-added-...` gets its
  open.

```rust
// app_call.rs, for a press, an open and a stay
pub(crate) fn may_press(store: &SqliteWorkflowStore, page: &PageRow, caller: &str, is_app: impl Fn(&PageRow) -> bool) -> Result<(String /* owner */, AgentSpec), Reply>;
// app_open.rs
pub(crate) struct OpenJob { pub store: Arc<SqliteWorkflowStore>, pub manager: SessionManager, pub page: PageRow, pub caller: String }
pub(crate) async fn open(job: OpenJob) -> Reply;       pub(crate) fn stay(store: &SqliteWorkflowStore, page: &PageRow, caller: &str, now: i64) -> Option<Reply>;   // None: 204
```
**Traps**
1. From W3: `open_turn` gives `Busy::Timeout` after the given time; `NotNow::Later` means "drop the turn, sleep, try again until the same time"; `ask_within(.., OPEN_LOOK_GRACE)` is
   for the look alone, the prepare keeps its 10 s; `store.app_use.opened(session, now)` is for an app's machine (a run's is harmless).
2. **`take_back` before the look,** as `page_publish/in_the_line.rs` `ask` does: a run's machine may still hold a permit from before, and nothing may be saved after a look.
3. `has_data` (`app_call.rs:705`), `data_before_a_start` (`:737`) and `data_folder` take a `CallContext`, which an open has not. Give them the page, the Space and the
   manifest instead; `data_in_the_session` already works so. Don't make a made-up `CallContext`.
4. **Two failures look like success.** `answer.ok` without `state` after a prepare: the changes are saved and a question failed, so 422 `app_error`, `appCode` `app_faults`, words
   of `small_app::saved_unseen`. And `needs` in the answer of a prepare is 422 `handler_bad_output`, never a second prepare.
5. No answer of an open says "Your change may have been saved" (`MAY_BE_SAVED`): nobody pressed. `change_failed` gets `GO_NEWER` after the core's words, cut as in `not_run`.
6. `ask` greets a machine once, with a check of up to 21 s (`small_app.rs:132`). It counts as starting the machine, before the 5 s of the look (question 5).
7. The version drawn is the one looked at, not the newest one: keep the row that was read in the turn, and pass its data as `AppData::Call`. `attach_page` finds the version through a call's row,
   which an open has not, so call `with_page` yourself. `state` goes through `vam_spec::small_app::page_data` first, for "There are more rows".
8. `needs: tables` also comes from an app whose data was deleted, where `has_data` is false. Send `has_data` as it was read; the prepare makes the file.
9. Authorize as a press does, `CallApp` with `sessions:write`: "whom a press lets in". A Space that is being deleted is 503 `app_data_unavailable`, one that is gone 404.

**T4:** `cargo test -p vam-orchestrator --lib -- app_open app_call page_calls app_use app_idle small_app page_publish::tests::in_line`; `cargo check -p
vam-orchestrator --test apps_api`; `cargo run -p vam-e2e -- check`.

### W5: the contract and the papers (PR 2)
- [x] `FA-6.16` **The contract.** `docs/api/openapi.yaml`: the path after `/v1/pages/{id}/calls` (`:1274`), `AppOpenRequest` (`stay`, no other field), `AppOpenResult` (`status`, `coldStart`,
  `durationMs`, `page` that may be missing; its shape is that in `AppCallResult`, `:13340`), 204 for a stay, the codes of FA-R155 with `Retry-After`; `appCode` and `appMessage` of
  `AppCallError` (`:13413`) also come with `app_change_failed`. The 409 of a file and of a version no longer come from an awake app: change their text if it says so. `npm run gen` in `sdk/typescript`.
- [x] `FA-6.17` **Papers.** The note of `VAMD_APP_IDLE_SECS`: under 120 an open app sleeps between two stays (`app_idle.rs:36, 44`, `design/pages-apps.md:91`). `AGENTS.md:135`. The head of
  `app_queue.rs`, `app_idle.rs`. `Status` in spec 6; its dated rows in the changed specs: AP-R17, 22, 23, 25, 26 (`page-apps/1`), DS-R220 (`data-sets`), FA-R39, 42, 44 (spec 2), FA-R69, 76
  (spec 3). This tracker: items, waves, the log row, "From FA6's build, for FA8" in Follow-ups.

**Trap:** FA-R152 and FA-R156 are not shown on a microVM until the release PR: say so. Spec 6's text stays as approved. **T5:** `cargo test -p vam-spec --test openapi_yaml`; `npm run check:gen && npm run typecheck` in `sdk/typescript` (commit the types first); `cargo run -p vam-e2e -- check`.

**Coverage.** R150, 151, 168: 6.12. R152, 158: 6.13. R153: 6.14. R154, 155: 6.15. R156: 6.11, 6.13. R157: 6.13. R159, 160, 163: 6.8, 6.13. R161: 6.10. R162: 6.10, 6.13. R164: 6.1 to 6.5.
R165, 166, 167: 6.9, 6.12, 6.13. R169: 6.13, 6.14.

### Open questions
None touches a route, a message or a locked decision, so "changes" below is about behaviour alone. **The coordinator approved the waves and each default, 2026-12-30 02:49Z**
(as the lane's approver).

1. **Order only (changes: no).** The spec's `a-file-is-added-...` opens the app, but it proves FA-R164, which is in PR 1 without the route. **Default: PR 1 wakes the app with a press and is
   green; W4 adds the open to it.** `a-handed-over-task-...` keeps the press.
2. **Fills a gap in FA-R164 (changes: no, it stays as today).** An outside action that waits for a yes keeps a run of vamd's own on the app's machine
   (`outside_action_confirm.rs:837`), and an end loses the approval. Is that "only the app's machine"? **Default: no. A queued message, a file, a version and a job wait or are refused as today;**
   a message in the chat still ends it, as today.
3. **Follows from FA-R164 (changes: yes, small).** A file for an app's data folder is refused under a lock that comes after the machine was put away, so a refused upload
   may put the app to sleep. **Default: accept it.** The next open or press wakes it, and all other refusals come first.
4. **Fills a gap in FA-R167 (changes: yes, small).** A machine that an outside action started has no press and no open. **Default: the 30 minutes count from its start.**
5. **The spec did not know it (FA-R156; changes: no).** The first request to each machine is a short check that finds out if it has the core (FA-R33), up to 21 s if the guest hangs. **Default: it is part
   of starting the machine,** so the 8 s and 21 s of FA-R156 hold for the look and the prepare alone.
6. **Fills a gap in FA-R164 (changes: no).** The one starter of queued work on the node must not wait for a press (W1, trap 5). **Default: it skips that Space and looks again after 2 s,** so "starts"
   means within about 2 s after the press or open ended.

## FA9 breakdown

Written 2026-12-30 against `feat/full-apps` (VAM `e97ff286`, Squrell-App `fef76f2`). The contract is `9-company-rules.md` in both repos. Read in code, not run.
Files without a crate are in `crates/vam-orchestrator/src/`. A wave's agent reads "Rules for every wave", its own part, and the FA-R ids named there.

### Scenario delta
VAM, both new, `needs: process`, first `status: pending` with `expectFail: { step, class: product }`:

| Scenario | FA-R | How | Red today, because |
|---|---|---|---|
| `an-admin-writes-the-companys-rules-for-apps` | 200, 201 | After `an-org-admin-picks-a-look-and-every-member-reads-it`. A body may be `{ appRules: "..." }` alone: the rest has defaults | `GET` has no `appRules` |
| `every-agent-gets-the-companys-rules-with-the-guide` | 204 to 207 | `cat` as in `an-agent-reads-the-guide-for-an-app-made-of-files`, app of `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` | the `PUT` is 400 |

The second: write in one message, publish twice in the next (`alsoToolCalls`). "Not of the second" is `thread-records` with `contains: companyRules, min: 1, max: 1`, before the change.

**Expectations that move:** none. `a-theme-that-breaks-the-rules-is-refused` (202) gets a `PUT` with `appRules: 5`, and its last `GET` also expects `appRules: ""`.
Squrell App (`e2e/look-screen.spec.ts`): `an-admin-writes-rules-for-apps` (220, 222, 223, 225, 226), `saving-a-look-leaves-the-rules-alone` (222, 224), `rules-that-are-too-long-cant-be-saved` (221). The others stay as they are.

### Waves

| Wave | Items | FA-R | Model | Why | Pull request | Needs | Status |
|---|---|---|---|---|---|---|---|
| W1 | 9.1 to 9.4 | 200 to 203 | Sonnet medium | One field like `look`, the contract, scenarios | VAM | none | [x] |
| W2 | 9.5 to 9.9 | 204 to 209 | Sonnet high | Security: who gets the company's text | VAM | W1 | [x] |
| W3 | 9.10 | none | Haiku | Rows and status lines to copy | VAM | W2 | [x] |
| W4 | 9.11 to 9.14 | 220 to 226 | Sonnet medium | One form, one hook, a mock | Squrell-App | none | [x] |

W4 runs beside W1 to W3. VAM's line (nothing runs on the lane; the body says what ran): `CI: scenarios=` the two new ones and `a-theme-that-breaks-the-rules-is-refused,an-org-admin-picks-a-look-and-every-member-reads-it,an-org-admin-sets-the-theme-and-every-member-reads-it,an-agent-reads-the-guide-for-an-app-made-of-files,an-agent-with-no-tool-rules-makes-tests-and-uses-an-app,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,a-shared-app-and-a-background-job-get-no-use-app,refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version`. Squrell App has none. **Release order:** Squrell App first.

### Rules for every wave
- VAM: the first four points of "Rules for every wave" in "FA6 breakdown" (build settings; never `cargo test --tests`; no AI lines in commits; the spec wins, stop if it can't be met).
- Squrell App: `yarn install --frozen-lockfile`, never `npm ci`. Playwright as in FA7, trap 13.
- **Line ends and edges, the same in both repos** (question 1): `\r\n`, `\r`, U+000B, U+000C, U+0085, U+2028 and U+2029 become `\n`; then Unicode White_Space goes at both ends; then count and check. Rust: `trim()`. TypeScript: `/^\p{White_Space}+|\p{White_Space}+$/gu`, as JS `trim()` differs on U+0085 and U+FEFF.

### W1: the field (VAM)
- [x] `FA-9.1` **Scenarios**, first commit; run red once. In `cleanup_node_theme` (`crates/vam-e2e/src/engine.rs:1072`) add `"appRules": ""` to the default theme.
- [x] `FA-9.2` **The text** (202). New `app_rules.rs`, one line in `lib.rs`. Messages: "`appRules` must be text", "`appRules` has 4,097 bytes; at most 4,096 fit", "`appRules` holds a control character".
- [x] `FA-9.3` **Store and route** (200, 201, 203). `node_theme.rs:482` `initialize_schema`: `crate::spaces::add_column_if_missing(connection, "node_theme", "app_rules", "TEXT NOT NULL DEFAULT ''")`. `put_node_theme` gets the rules and writes both in its one `INSERT ... ON CONFLICT`, with `app_rules = COALESCE(?, node_theme.app_rules)`; the insert takes `COALESCE(?, '')`.
  If they changed, `appRules` ends the list `changed`. `api/node_theme.rs`: `theme_view` always adds `appRules`; `put_theme` takes the key out of `raw` before `from_value`.
- [x] `FA-9.4` **Contract and API page.** `docs/api/openapi.yaml:12989` (optional) and `:13019` (`required` too), the texts at `:2022`; `npm ci && npm run gen` in `sdk/typescript`; `docs/src/content/docs/orchestrator/api.md:481` (field, limit, who reads it, "left out, it stays" at `:500`, `proves`).

```rust
// app_rules.rs
pub const MAX_BYTES: usize = 4096;
pub(crate) fn tidy(raw: &serde_json::Value) -> Result<String, OrchestratorError>;            // InvalidContract
// node_theme.rs
pub fn app_rules(&self) -> Result<String, OrchestratorError>;                                 // "" when none
pub fn put_node_theme(&self, actor: &str, theme: &Theme, rules: Option<&str>) -> Result<i64, OrchestratorError>;  // None: stays
```
**Traps**
1. `Theme` refuses unknown fields (`node_theme.rs:162`) and is what pages are drawn with (`app_call_page.rs:83`, `outbox.rs:612`). Never put the rules into it.
2. `appRules: 5` is 400 today too, and serde's message names the field. So the scenario looks for "must be text".
3. `read_theme` (`:514`) falls back to the default when the JSON is broken. Read the rules in a query of their own.
4. Don't pass on serde's error for this field: it may hold the text.

**Tests** beside `look_and_motion_are_saved_answered_and_refused_by_name` (`:1026`) and `default_when_row_unreadable`: the unit tests that FA-R201 to FA-R203 name, each line end, `null`, a bad theme with good rules stores neither, an old table without the column.
**T1:** `cargo test -p vam-orchestrator --lib -- node_theme app_rules`; `cargo test -p vam-e2e --lib`; `cargo run -p vam-e2e -- check`; `npm run check:gen` after the commit.

### W2: to the agents (VAM)
- [x] `FA-9.5` **Who gets them** (208, 209). `app_rules::for_session`: `""` when there are none, when the session has no run, when the run is a shared App's (`run_shared_app_id`), when the workspace it holds or the Space its run names is a shared App's (`is_shared_app_workspace`), and when any of this can't be read (logged, without the text).
  Take the shared part of `every_agent::judged_here` (`every_agent.rs:356`) into a function that both use.
- [x] `FA-9.6` **The guide** (204, 207). `pages_skill.rs`: `seed` and `seed_or_log` get `rules: &str`; `with_rules(guide, rules)` puts the part after the title and its empty line, in `apps.md` and `old-apps.md` only. The part is the fixed text of FA-R204 word for word, then each line after `> `, an empty line too, then an empty line.
  `manager.rs`: read the rules **once** before `:2310` and give the same text to `:2322` and, moved into the closure, `:2526`. `outside_action_confirm.rs:640` gives `""`: no agent reads that folder.
- [x] `FA-9.7` **The sentence** (205). `skills/vam-pages/SKILLS.head.md:97`, after "and follow it.": "Read it also before you change an app: if your company has rules for apps, they stand at its top."
- [x] `FA-9.8` **The answer** (206). End of `page_publish::run` (`page_publish.rs:1697`): for `kind` `app`, not in a refresh run, if `store.is_first_app_of_run(..)` and the rules aren't empty: `answer["companyRules"]`, the text of FA-R206 word for word, `\n\n`, the rules. New in `pages.rs`: no other version of an app page with this `run_id` has a smaller `rowid` (index at `:58`).
- [x] `FA-9.9` **A machine kept from the last run** (207; question 2, closed by 984407a4: a run back on its own parked machine with older rules does not keep that machine, and no disk template is made from it). Column `app_rules_digest` on `sessions`, written in `manager.rs` where the rules are read (sha256, or null for none). `suspend.rs:1351` `check_kept_skills` also compares it: a difference is `DifferentSkills`, so the run boots a machine of its own.

```rust
pub(crate) fn for_session(store: &SqliteWorkflowStore, session_id: &str) -> String;           // app_rules.rs
pub(crate) fn with_rules<'a>(guide: &'a str, rules: &str) -> std::borrow::Cow<'a, str>;       // pages_skill.rs
pub(crate) fn is_first_app_of_run(&self, run_id: &str, page_id: &str, version: i64) -> Result<bool, OrchestratorError>;  // pages.rs
```
**Traps**
1. `every_agent::here` is not the test for FA-R208. It also says no for an agent whose old-format policy is missing (`:372`), and that agent still gets the rules.
2. `is_card_refresh` (`page_publish.rs:1400`) says "no refresh" when the source can't be read. Here an unreadable source means: leave the rules out.
3. `old-apps.md` has 2 bytes left of its 8 KiB. The size test (`pages_skill.rs:688`) counts the constants, so it stays as it is.
4. The skills folder is part of the key of a workspace's disk template (`vam-storage/src/workspace.rs:953`). So the first start after a change builds the disk anew, and a woken app (a session without a run, so no rules) has another key than its agent. Measure it in FA8.

**Tests:** the unit tests that FA-R204 to FA-R209 name. Also `app_rules`: a run in a shared App's Space, a background run, no run, a missing old-format policy; `page_publish/tests/small.rs`: two apps in one run, an old app, an unreadable source; `suspend.rs:3590`: other rules, the same, none. "Both places get the same text": `seed` twice with the one variable, the stored text changed in between.
**T2:** `cargo test -p vam-orchestrator --lib -- app_rules pages_skill page_publish every_agent suspend pages::`; `cargo run -p vam-e2e -- check`; then the two scenarios lose `pending`.

### W3: papers (VAM)
- [x] `FA-9.10` `docs/src/content/docs/runtime/tools.md:238`: where the rules stand, not for shared Apps, `proves`. `runtime/workflow.md` "Suspend between runs": other rules, another machine; the parked-machine case, closed by 984407a4 (see FA-9.9). Spec 9: `Status` and the pull request's number.
  The rows of its "Spec changes" also go, dated, into the same table of `app-look/7-company-look.md`, `page-protocol/2-page-protocol.md`, `full-apps/4-agents-test-and-use.md`, `harness-pages/1-built-in-pages-skill.md` and `artifacts-dashboard/1-store-viewer.md`. Squrell App's rows go into `app-look/7-company-look.md`. This tracker: items, waves, phase, log.

**T3:** `cargo run -p vam-e2e -- check`; read the diff.

### W4: the Look screen (Squrell App)
- [x] `FA-9.11` **Mock and scenarios.** `e2e/fixtures/lookMock.ts`: the theme starts with `appRules: ""` (`setup` may delete it: an older node); `wrong` allows and checks it as VAM does; a `PUT` without it keeps it (the handler deletes every key first). Three scenarios, red once.
- [x] `FA-9.12` **The form's rules** (221, 222, 224). `pageframe/types.ts`: `appRules?: string`. `look/lookForm.ts`: below. What `themeToSave` does today becomes `lookToSave`, without `appRules`; `previewTheme` and `lookChanged` use it.
- [x] `FA-9.13` **The screen** (220, 221, 223 to 225). `OrgSettingsLookWorkspace.tsx`: the part under Motion only if `saved.appRules !== undefined`, a labelled `textarea`, the text of FA-R220, the count. Over the limit: `aria-invalid`, and Save and Enter are held back. "Back to the default" keeps `rules`. The texts of question 3.
- [x] `FA-9.14` **Not into pages** (226). `pageframe/usePageTheme.ts`: `appRules` and `updatedAt` are dropped before the comparison and from the object.

```ts
// lookForm.ts. LookForm gets `rules: string | null`; null: not touched here, so the saved text shows and is never sent
export const MAX_RULES_BYTES = 4096;
export const tidyRules = (text: string): string => ...;   export const rulesBytes = (text: string): number => ...; // of the tidied text
export const rulesChanged = (saved: PageTheme, form: LookForm): boolean => ...;  // touched, and the tidied texts differ
export const lookChanged = ...;                           // today's isChanged. isChanged: one or the other
// themeToSave: look or nothing changed: as today, plus appRules if changed. Only the rules changed: every other field as read, so no `look` where none was
```
**Traps**
1. `themeToSave` sends every field it read (`...kept`), so today it sends the old rules back.
2. **After a save, set `rules` to `null` if it is still what was sent**, also when the rest of the form changed meanwhile (`OrgSettingsLookWorkspace.tsx`, `latest.current === form`). Else another admin's newer text looks like a change made here, and the next save puts the older one back.
3. A save of only the rules moves `updatedAt`. `usePageTheme` compares it too, so every widget would draw again. Nothing reads the date from the hook.
4. With no look saved, Save is on without a change and sets Clean (AL-R760). That stays.

**Tests.** `lookForm.test.ts`: the cases of FA-R221 and FA-R222, and an unknown look left as read. New `OrgSettingsLookWorkspace.test.tsx`: typing during a save, trap 2. New `usePageTheme.test.tsx`: the same object.
**T4:** `yarn tsc --noEmit`; `yarn vitest run src/components/org/look src/components/org/OrgSettingsLook src/pageframe src/services/pageTheme`; `npx playwright test --project='Desktop Web' e2e/look-screen.spec.ts`. The spec's `Status` lines.

### Reviews and the one full run
- W2: a security review right after the wave (Sonnet high, read-only): who gets the text, and a rule's line that looks like the guide. One review per pull request against the spec (Sonnet medium).
- **VAM, once, by the lane owner:** `cargo test --lib` of `vam-orchestrator` and `vam-e2e`; clippy as in FA6; fmt; `check:gen`; one `scripts/e2e/run.sh` build; the CI line. The rules hold for the whole node: two `vam-e2e` side by side need a node each.
- **Squrell App, once:** `yarn build`, `yarn test`, and `look-screen`, `page-apps`, `app-home`, `dashboard` and `page-frame` in the browser.
- **Not run until the release:** integration tests, a microVM (FA-9.9 has unit tests only), a text pasted from Word in the Mac app.

### Open questions
**Approved by the coordinator under the owner's delegation, 2026-12-30 10:55Z: yes to all six, by name.** None changes a route or a locked decision. A: no behaviour change. B: it settles a behaviour or a text that the spec leaves open.

1. **What is a line end? (B, small)** FA-R202 says "all line ends"; FA-R221 also names the vertical tab. **Default: the seven above, in both repos.** So no line hides a second one from the `> `.
2. **A kept machine has the old guide (A).** With `VAMD_SUSPEND_BETWEEN_RUNS` (off by default) the next run of a thread starts on the last run's machine, against FA-R207. **Default: FA-9.9.** One case stays: a run that came back on its own parked machine and then leaves it to the next.
3. **Texts the spec doesn't give (B, texts).** **Default:** "1,234 of 4,096 bytes used"; "The text is 12 bytes too long."; when look and rules changed, "Saved." once, then the look's sentences, then "Agents follow the new rules from their next run."; the question on leaving says "Your changes aren't saved."
4. **"Once per run" (A).** **Default: from the stored versions, not from memory,** so it also holds after a restart. It can come again if that app was deleted or its version was pruned.
5. **A session without a run (A).** **Default: no rules** ("VAM can't tell"). These are woken apps.
6. **The sentence in `SKILLS.md` (B, a text).** FA-R205 gives only its content. **Default: the one in FA-9.7.**

## FA11 breakdown

Contract: `spec/features/full-apps/11-logic-and-lists.md`. Waves W0 (scenarios) to W7 (papers), one PR into `feat/full-apps`.
W6 (`app.go`, route values) waits for FA10's reader, places and steps in the core.

| | Wave | FA-R |
|---|---|---|
| [x] | W0 Scenarios, pending | all nine |
| [x] | W1 Engine, `app`, limits, then a security review | 282 to 286, 297 |
| [x] | W2 The reader | 280, 281 |
| [x] | W3 Action logic in a press, then a security review | 283, 287, 288 |
| [x] | W4 Lists as values | 295, 296 |
| [x] | W5 Reading logic and the check | 290, 292 to 294 |
| [ ] | W6 After FA10: `app.go`, route values, steps, then a security review | 289, 291, rest of 284 and 290 |
| [x] | W7 Papers | |

W1 to W5 and W7 are in the first pull request; W6 is the second.
Scenarios of W0: nine pending, each run red at its step, class product. Screen scenarios (`a-screen-shows-what-reading-logic-works-out`,
`logic-opens-the-new-record`) use FA10's grammar, which is not built: check them red again after FA10 lands. They turn green after
W3 (four of them), W4 (the many rows one), W5 (the reading and the mistake ones) and W6 (the two with screens).

## FA10 breakdown

Written 2026-12-30 against `feat/full-apps` `b2db45cd`. The contract is `spec/features/full-apps/10-screens.md` (W0 commits it). Read in code, not run. **Benchmark delta:** none (FA8). **Plan approved 2026-12-30 by the coordinator,** with the defaults of its open questions.
Files without a crate are in `crates/vam-orchestrator/src/`. Each wave is one fresh agent with a short brief; it reads "Rules for every wave", its items, and the FA-R ids named there.

### Scenario delta
18 scenarios, all `needs: process`, `org-admin` and `agent-that-builds-apps`. 17 land as `status: pending` with `expectFail: { step, class: product }`. "Club" is one small app that all but three copy: a frame with `Nav([people, notes])`,
screens `people` (search, `:page 2`), `person` (`id` without a default) and `notes`, five people. The others use the one-screen app of `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` ("snacks").

| Scenario | FA-R | App | Red today, because | Green in |
|---|---|---|---|---|
| `a-one-screen-app-is-drawn-as-before` | 243 | snacks | It is green from the start and guards every wave | W0 |
| `a-deal-can-not-skip-a-step` | 263 | snacks with a `-- moves:` line | The press answers 200: the line is a comment | W5 |
| `an-app-with-many-screens-is-published-and-every-screen-opens` | 240, 242, 256 | club | Publish refuses `screens/`, so the first look for the page finds none | W6 |
| `the-menu-marks-the-entry-you-came-by` | 244 | club | The same | W6 |
| `moves-carry-the-values-of-their-row` | 246 | club | The same | W6 |
| `a-move-is-never-a-press` | 246 | club | The same | W6 |
| `a-wrong-move-is-refused-with-file-line-and-fix` | 247, 253 | club, two faults in two screens | The refusal names no line of a screen | W6 |
| `a-search-keeps-its-words-in-the-field` | 248 | club | No page | W6 |
| `a-screen-asks-only-its-own-questions` | 249 | club | No page | W6 |
| `a-search-finds-only-what-you-typed` | 250 | club | No page | W6 |
| `a-long-list-comes-page-by-page` | 251 | club | No page | W6 |
| `a-deleted-record-says-that-it-is-gone` | 252, 257 | club | No page | W6 |
| `an-unknown-place-is-refused-with-its-field` | 255 | club | No page | W6 |
| `opening-a-place-saves-nothing` | 256 | club | No page | W6 |
| `a-press-brings-back-the-screen-it-came-from` | 258 | club | No page | W7 |
| `deleting-the-open-record-says-so-and-keeps-the-message` | 259 | club | No page | W7 |
| `the-saved-picture-stays-the-first-screen` | 261 | club | No page | W7 |
| `an-old-page-can-not-press-a-button-that-now-asks` | 260 | snacks and an old app | The press answers 200: `version` is ignored | W7 |

**Expectations that move:** none. Unit tests only, as the spec says: FA-R241, 245, 254, 262, 264, 265, 266.

### Waves

| Wave | Items | FA-R | Model | Why | Needs | Budget: lines, context | Status |
|---|---|---|---|---|---|---|---|
| **PR 1** W0 | 10.1, 10.2 | all 18 scenarios | Sonnet medium | YAML with patterns to copy, but each must be red for its reason | none | 1,200 YAML, 200K | [x] |
| W1 | 10.3 to 10.7 | 240 to 242, 249 to 251 (reading), 254, 255 (rule), 263, 265 (reading) | Sonnet medium | One reader, many small rules, all in `vam-spec` | W0 | 1,200, 250K | [x] |
| W2 | 10.8 to 10.11 | 243 to 248, 253 (screens) | Sonnet medium | The page check over frame and screen | W1 | 1,000, 250K | [x] |
| W3 | 10.12 to 10.14 | 243, 244, 246, 248, 262 | Sonnet medium | Drawing after today's pieces | W2 | 800, 200K | [x] |
| W4 | 10.15 to 10.18 | 249 to 253, 259, 261 (core) | Sonnet high | Bound values from the page, and work after a commit | W1 | 1,000, 250K | [x] |
| W5 | 10.19, 10.20 | 263 to 265 | Sonnet high | A rule on a person's data that must have no way around | W4 | 500, 150K | [x] |
| **PR 2** W6 | 10.21 to 10.24 | 241, 253 to 257, 261 (guest), 266 | Sonnet high | Untrusted place in, untrusted answer out, the saved picture | PR 1 | 1,100, 250K | [ ] |
| W7 | 10.25 to 10.28 | 258 to 261, 266 | Sonnet high | A press on a person's data, and what a stricter button allows | W6 | 900, 250K | [ ] |
| W8 | 10.29, 10.30 | contract and papers | Sonnet low | Text after a pattern | W7 | 400, 120K | [ ] |

One after the other, one agent at a time. No Haiku wave: the mechanical rows are less than an agent's start and stand in W8. A wave that reaches its context budget stops at a green commit and reports; the rest goes to a new agent.
**Reviews**, read-only, Sonnet high, one per pull request against the spec. PR 1: binding, paging, the time after a commit, the allowed steps. PR 2: `at`, `version`, what of the machine's answer is believed, who may open.

**CI lines** (nothing runs on lane pull requests; the body says what ran and what did not):
- PR 1: `CI: scenarios=a-one-screen-app-is-drawn-as-before,a-deal-can-not-skip-a-step,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,an-app-made-of-files-says-that-there-are-more-rows,a-change-that-fails-on-older-data-leaves-it-as-it-was,an-app-with-a-menu-is-published-and-opens`
- PR 2: `CI: scenarios=` the 18 and `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,an-owner-presses-an-app-button-and-the-data-changes,opening-an-app-wakes-it-and-shows-the-newest-data,opening-an-app-changes-nothing-and-leaves-no-trace,opening-a-copy-of-an-app-makes-its-tables,going-back-past-a-change-runs-it-again,an-app-with-a-menu-is-published-and-opens lane=yes`

**Once per pull request, by the lane owner:** lib tests of each touched crate, all tests of `vam-app`, `vam-spec` also with `--no-default-features`, clippy 1.97.0 of the touched crates, fmt, `npm run check:gen` (PR 2), one `scripts/e2e/run.sh` build and the CI line.
Not run before the release: `vam-orchestrator`'s integration tests, a microVM.

### Rules for every wave
- The build settings, "never `cargo test --tests`", "never edit a `then`" and "the spec wins, stop if it can't be met" of "Rules for every wave" in "FA6 breakdown". Commits have `Signed-off-by` and no AI lines (`AGENTS.md`, section 7).
- Only the affected tests, by name filter. A set over about 5 minutes runs detached (`setsid nohup ... > /tmp/fa10-<wave>.log 2>&1 &`), and only its last lines are read.
- An app without `screens/` stays byte for byte the same in page, `page.json`, request and answer. New fields are left out when empty.
- **FA11 and FA12 are built beside this, on the same lane.** Pull the lane before each wave. New code goes into new files; in the files below only add lines, at the end of a list, and move or rename nothing:

| File | Also touched by | FA10's part |
|---|---|---|
| `vam-spec/src/app_files/mod.rs` (`check_names`, `read`, `Action`), `header.rs` | FA11 | Thin calls into `screens.rs`, `folders.rs` and `steps.rs`; `ValueKind` is FA11's |
| `vam-spec/src/app_core.rs`, `app_output.rs` (`read_core`) | FA11 | Fields at the end of each struct |
| `vam-spec/src/app_manifest.rs`, `small_app.rs` (`page_json`) | FA11 | The limit of 64, `screens`, `first` |
| `vam-app/src/press.rs`, `check.rs`, `rows.rs` | FA11 | FA11's logic runs in the same transaction |
| `vam-spec/src/blocks/render.rs`, `style.rs`, `blocks.css`, `catalog.json`, `blocks/golden/` | FA12 | Go, Back, Pages, Nav in new `render/moves.rs`; own block at the end of `blocks.css`. The digest of the catalog: whoever merges second makes it anew |
| `docs/api/openapi.yaml`, `sdk/typescript/src/generated/openapi.d.ts` | FA11 | W8 alone. On a clash keep both texts and run `npm run gen` |
| `crates/vam-orchestrator/skills/vam-pages/*`, `spec/page/blocks/reference.md` | FA11, FA12, FA16 | Untouched (question 5) |
| `AGENTS.md` (row `vam-app`), this tracker | all | One sentence; own section and own log rows |

### W0: the contract and the scenarios (PR 1)
- [x] `FA-10.1` The approved spec as `spec/features/full-apps/10-screens.md`, its `@@` fields filled, and its three wrong references mended (question 8).
- [x] `FA-10.2` The 18 scenarios. 17 are run once, red at the step that the table names.

### W1: the reader (PR 1, `vam-spec`)
- [x] `FA-10.3` **One parser for both ends** (R249). `blocks/{lex,parse,model,issue}.rs` also build without the feature `blocks`; the rest of `blocks` stays behind it. `vam-app` must not pull `vam-page`.
- [x] `FA-10.4` **Files and limits** (R240, R241). `queries/` and `actions/`, names once over all files, each fault with its own file; 64 actions, 100 files, 40 screens. An old app keeps 32 and 40.
- [x] `FA-10.5` **Routes** (R242): the first statement of a screen, reserved names, the first screen from `Nav`.
- [x] `FA-10.6` **Questions and screens** (R248 to R251): which questions a screen and the frame name, `:value` in questions, `:page N`; the faults and warnings of each.
- [x] `FA-10.7` **What is pinned, and the rule of a place** (R254, R255), new `app_place.rs`; the line `-- moves:` as data (R263, R265). Until W6 a publish still refuses `screens/` with today's words (question 7).

**Refusals of 10.7:** both are gone. W5 holds a `-- moves:` line, and W6 reads the files of `screens/`.

### W2: the page check (PR 1, `vam-spec`)
- [x] `FA-10.8` **Frame and screen as one program** (R243), new `blocks/screens.rs`: names apart, lines that lead back to the file, today's limits for both together.
- [x] `FA-10.9` **`Nav` of routes** (R244) and screens that nothing leads to (R245).
- [x] `FA-10.10` **Moves** (R246, R247): `Go`, `Back`, `Pages` in the catalog, a `Form` named `go_...`, and their faults.
- [x] `FA-10.11` **`data.here`** (R248), and all faults of all screens in one answer, each once, at most 20 (R253).

### W3: the drawing (PR 1, `vam-spec`)
- [x] `FA-10.12` **Place in, page out:** `data.here`, `Go`, `Back`, `Pages`, a form's move, drawn with today's messages of a press (R246, R248).
- [x] `FA-10.13` **The menu** (R244): today's markup and CSS, entries as moves (question 1).
- [x] `FA-10.14` **Widget** (R262), style per piece, golden pages for the new pieces; the old ones unchanged (R243).

### W4: the core (PR 1, `vam-app`)
- [x] `FA-10.15` **A place in look, prepare, press and trial** (R249, R250): only its questions, on one state; its values bound by type.
- [x] `FA-10.16` **Pages of a list** (R251) and **a record that is gone** (R252, R257, R259).
- [x] `FA-10.17` **The check** runs every question with the defaults (R253).
- [x] `FA-10.18` **The picture** (R261): the first screen after the commit, and the answer that stays when it fails or is late.

### W5: allowed steps (PR 1, `vam-app`)
- [x] `FA-10.19` **The rule on the connection** (R263, R264), new `steps.rs`.
- [x] `FA-10.20` **The check** of the line and of every `replace` (R265).

W5 found two ways around the temporary trigger, and the check and a press (on the data's own tables) refuse both:
`replace` on any table whose triggers lead to a ruled one (`or replace` holds for them too), and a trigger before an
update of a ruled table that writes rows (it can change the row between the look and the write).

### W6: publish, open and the guest (PR 2)
- [x] `FA-10.21` **The guest** (R261): reads up to both parts, writes `picture`, takes it out of the answer.
- [x] `FA-10.22` **Publish** (R241, R253, R254): 100 files, every screen, warnings; the refusal of 10.7 goes.
- [x] `FA-10.23` **Drawing a place** from the pinned files, for an open, a page read and a widget; `try_app` stays on the first screen.
- [x] `FA-10.24` **An open with `at`** (R255 to R257), its prepare, and what of the answer is believed (R266).

### W7: a press with `at` and `version` (PR 2)
- [x] `FA-10.25` **`at`** (R258): the check before the action, the fall back to the first screen, `use_app` without a place.
- [x] `FA-10.26` **`version`** (R260), for both kinds of app, right before the press runs.
- [x] `FA-10.27` **Gone after a press** (R259), and the page of the place on the answer.
- [x] `FA-10.28` **The first screen everywhere else** (R261): `open_data` never takes the state of another place (question 3).

### W8: the contract and the papers (PR 2)
- [x] `FA-10.29` `docs/api/openapi.yaml` (`at`, `version`, `gone`, codes) and the made types.
- [x] `FA-10.30` `AGENTS.md`, the text of `page_publish`, the `Status` lines, the dated rows of the changed specs, "From FA10's build" in Follow-ups, the release note, the log row.

### After the build: one look for every screen
- [x] `FA-10.31` **One look** (R267), its own small pull request: an open and a press give each screen the style, actions, pictures and fonts of all screens (`blocks/look.rs`). A page read, and so a widget, keeps the first screen's own.

**Coverage.** R240, 242: 10.4, 10.5. R241: 10.4, 10.22. R243: 10.8, 10.14. R244: 10.9, 10.13. R245: 10.9. R246, 247: 10.10, 10.12. R248: 10.6, 10.11, 10.12. R249, 250: 10.6, 10.15. R251, 252: 10.6, 10.16.
R253: 10.11, 10.17, 10.22. R254: 10.7, 10.22. R255: 10.7, 10.24, 10.25. R256: 10.24. R257: 10.16, 10.24. R258: 10.25. R259: 10.16, 10.27. R260: 10.26. R261: 10.18, 10.21, 10.28. R262: 10.14. R263, 264: 10.19. R265: 10.7, 10.20. R266: 10.24, 10.25.

### Open questions
None changes a route or a locked decision. A: no change of behaviour. B: it settles something that the spec leaves open or contradicts. **Approved 2026-12-30 by the coordinator, with every default below.**

1. **What does a menu entry send? (B, a message; FA15 needs it)** FA-R246 has no row for it, and an entry must differ from a `Go` to the same screen. **Default: `go_<screen>` with the one value `menu: "<screen>"`.** The page script sends a button's `name` and `value` already, and `menu` can't be a route value (FA-R242).
2. **The guest can't tell "this is the first screen" from "the picture failed" (B, an internal message).** Without it, it would save another screen as the picture. **Default: one more field in the core's answer, `old_picture: true`: write nothing.**
3. **`GET /v1/pages/{id}` while the machine is awake (B).** Today it takes the state of the newest press, which may now be another screen, and VAM never gets the picture. **Default: skip a state whose answer has `at`, and use the last saved picture.** After a press that could not be saved it is one press old.
4. **A press that is saved, but whose screen's question failed (B).** The spec is silent. **Default: the message of FA-R44, without `at`, `state` and `page`,** so the screen stays. The first screen would look like a jump.
5. **Where are the new pieces described? (B)** The spec names `blocks/grammar.md`, which is gone, and wants the guide unchanged. Its successor `reference.md` goes to agents word for word, and a test asks for every piece of the catalog there. **Default: new `spec/page/blocks/screens.md`, and a mark `screens` in the catalog that the test skips.** FA16 joins them.
6. **`page`, `last` and `total` of a `:page` question (B).** `data.people` is the list, so it can't have fields. **Default: only `Pages(data.people)` shows them;** they travel as `_pages`, like `_more`.
7. **Between the two pull requests (A).** The lane could publish what it can't draw. **Default: a publish refuses `screens/` with today's words until W6.**
8. **Three wrong references in the spec (A).** `app-look/2-look-and-pieces.md` is `2-look-and-layout.md`; FA-R262 means AL-R220, not AL-R230 (`Card`); `grammar.md` as in question 5. **Default: mend them in W0,** no row in "Spec changes".
9. **The same `Idempotency-Key` with another place or version (B).** **Default: 409 `idempotency_conflict`,** as for another input. Without `at` and `version` the key's hash stays as it is.
10. **A route value with the default `null` (B).** Actions may have one, but FA-R250 says a value is never null. **Default: a fault at publish.**
11. **"All faults come together" (A).** Today the reader's faults come first, then the core's, then those of the page. **Default: it stays,** and each of the three gives all of its own, of all screens.

## FA13 breakdown

Written 2026-12-30 against `feat/full-apps` `b1ba3157`. The contract is `spec/features/full-apps/13-own-blocks.md` (approved); it wins. **Plan approved 2026-12-30 by the coordinator,** with the defaults of its open questions.
Short paths: **spec** = `crates/vam-spec/src/`.

### Scenario delta
The five of the spec, all new, `needs: process`, `org-admin` and `agent-that-builds-apps`, `status: pending` with `expectFail: { step: then.0, class: product }`. Only the first needs `screens/` ("Club" of FA10); the others use a one-screen app ("snacks").

| Scenario | FA-R | App | Red today, because | Green in |
|---|---|---|---|---|
| `an-own-block-is-written-once-and-used-everywhere` | 310, 311, 315 | club, `PersonCard` on two screens and in the frame | Publish refuses `parts/` ("not in this part yet"), so there is no page | W7 |
| `a-mistake-in-an-own-block-names-both-places` | 314, 322 | snacks, a wrong field in a block and one in a hole | The refusal does not name both places | W7 |
| `an-html-part-draws-the-data-of-its-screen` | 316 | snacks with `stage_bar.html` | Publish refuses `parts/` | W7 |
| `text-from-the-data-can-not-become-html` | 317, 318, 319 | snacks, a row named `<b>x</b>`, a second publish with `safe` | The same | W7 |
| `a-button-in-html-still-asks-first` | 320 | snacks, an HTML form on an `:ask` action, a second publish with an unknown action | The same | W7 |

They turn green only in W7, because publish and `try_app` refuse `parts/` until then. Before that the unit tests prove each wave. The fifth reads the question in the drawn page; the pressing is a browser test.
**Expectations that move:** none. W3 checks `an-agent-with-no-tool-rules-makes-tests-and-uses-an-app` and `an-agent-that-may-not-run-commands-tests-only-apps-made-of-files`, which press through the API.

### Waves

| Wave | Items | FA-R | Model, effort | Why | Needs | Status |
|---|---|---|---|---|---|---|
| **PR 1** W1a | 13.2 | 320 (script) | Sonnet high | The page script | none | [x] #640 |
| **PR 2** W0 | 13.1 | all five scenarios | Sonnet medium | Known pattern | none | [x] |
| W1 | 13.3 to 13.5 | 310, 312, 316 (first line) | Sonnet medium | Reader, many small rules | W0 | [x] #641 |
| W2 | 13.6 to 13.9 | 311, 313, 314, 315 | Sonnet medium | One clear module, much testing | W1 | [x] #641 |
| **PR 3** W3 | 13.10 | 320 (drawing) | Sonnet high | Security-critical, small | none | [x] #646 |
| W4 | 13.11, 13.12 | 318, 319 | Sonnet high | Security-critical: strangers' text | W1 | [x] #646 |
| W5 | 13.13 to 13.15 | 317, 321, 322, 325 | Sonnet high | Security-critical: an engine on the host | W4 | [x] #646 |
| W6 | 13.16 to 13.18 | 316, 320, 323, 324 | Sonnet high | Security-critical: buttons in an agent's HTML | W2, W3, W5, W1a | [x] #646 |
| **PR 4** W7 | 13.19 to 13.21 | 310, 315, 321, 322 (wiring) | Sonnet medium | Joins what is checked already | W6, FA10 W2 to W7 | [x] |
| W8 | 13.22 | none | Sonnet low | Text after a pattern | W7, FA10 W8 | [x] |

W3 can run beside W1 and W2 in its own worktree. All others go one after the other.
**Reviews** (read only): PR 1 its own; PR 2 Sonnet medium against the spec; PR 3 Sonnet high, security: FA-R317 to FA-R321; PR 4 Sonnet medium.

**CI lines** (once per pull request):
- PR 1: `CI: scenarios=a-one-screen-app-is-drawn-as-before`
- PR 2: `CI: scenarios=a-one-screen-app-is-drawn-as-before,an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix`
- PR 3: `CI: scenarios=a-one-screen-app-is-drawn-as-before,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,an-agent-with-no-tool-rules-makes-tests-and-uses-an-app,an-agent-that-may-not-run-commands-tests-only-apps-made-of-files`
- PR 4: `CI: scenarios=` the five and `a-one-screen-app-is-drawn-as-before,an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it,an-agent-tests-an-app-made-of-files-with-made-up-data,an-app-with-many-screens-is-published-and-every-screen-opens,a-screen-asks-only-its-own-questions lane=yes`

### Rules for every wave
- Pull the lane first. The build settings, "never `cargo test --tests`", "never edit a `then`" and "stop if the spec can't be met" of "Rules for every wave" in "FA6 breakdown".
- At the end: `cargo fmt --all --check`, `cargo check --workspace`, the wave's **T** line. Only affected tests, by name filter.
- Commits have `Signed-off-by` (`AGENTS.md`, section 7). Text on FA-R320 says what the page does: a form asks before it sends.
- An app without `parts/` and own blocks stays byte for byte the same, except for the question of an `:ask` action (W3).
- `app_files/` and the blocks parser also build without the feature `blocks`, because the core reads them. Nothing there may use the catalog, vam-page or minijinja.
- Until W7, `small_app::read_app` refuses `parts/` and own blocks with today's words ("not in this part yet").
- New code goes in new files. In shared files only add lines; move or rename nothing:

| File | Also touched by | FA13's part |
|---|---|---|
| `app_files/mod.rs` (`App`, `check_names`), `folders.rs`, `screens.rs` | FA10, FA11 (`logic/`) | A fourth folder; `App.blocks` at the end; one call in `screens::read` |
| `blocks/parse.rs`, `model.rs` | FA10 | A second entry point; `Program` keeps its shape |
| `small_app.rs` (`read_app`, `page_faults`, `drawn`) | FA10, FA11 | One call each |
| `blocks/check.rs`, `render.rs`, `style.rs` | FA10, FA11 | One branch each |
| `vam-app` `check.rs`, `rows.rs`, `spec/app_core.rs` | FA10, FA11 | W7 only, fields at the end |
| `page_publish.rs` (`read_app_rendered`), `try_app/small.rs` | FA10, FA11 | W7 only |
| `spec/page/runtime.js` | FA14 | W1a only |

### W0: scenarios (PR 2)
- [x] `FA-13.1` The five YAML files, pending. **T:** `cargo run -p vam-e2e -- check`. Not yet run red.

### W1a: the page script (PR 1, two repos)
- [x] `FA-13.2` A form that holds a question (`.vam-b-confirm`) sends only by the button of that open question. Enter or another submit button opens the question. Files: `spec/page/runtime.js`, Squrell App's copy with digest and headers, `runtime.test.ts`. A question stands inside its form, so W6 needs no second change of the script.

### W1: the reader (PR 2)
- [x] `FA-13.3` **Files** (R310): `parts/<name>.blocks` and `.html` in `folders.rs`; they count as files. **Tests:** names, 100 files.
- [x] `FA-13.4` **`Name(a, b) = Piece(...)`** (R310, R312) in a part, a screen and `app.blocks`: new `app_files/parts.rs`, new entry point in `parse.rs`. **Tests:** a name twice, 61 blocks, 9 parameters, a plain statement in a part, `data`, `item` and `here` as a parameter; what a body may name.
- [x] `FA-13.5` **The first line of an HTML part** (R316). **Tests:** none, two, wrong name.

**Traps.** A name of a piece or of its other names (`Card`, `Chart`) is refused in the page check, not in the reader, because the catalog is behind the feature. Each source file keeps today's 64 KB.
**T:** `cargo test -p vam-spec --lib -- app_files blocks`; the same with `--no-default-features`.

### W2: blocks in place (PR 2)
- [x] `FA-13.6` **Replace** (R311, R312): new `blocks/own.rs`, on the read program. **Tests:** each kind of value, `{` and a quote in a text, `p.a.b`, a parameter as action, tool button or screen, `Html` with `{p}`, wrong number, by name, `when` on both.
- [x] `FA-13.7` **Limits** (R313). It takes frame and screen as a list of programs. **Tests:** 300 and 301, 8 and 9, A-B-A, 60 blocks that double, under 1 s.
- [x] `FA-13.8` **Both places in a fault** (R314), once per fault; an unused block warns.
- [x] `FA-13.9` **Same as written out** (R315): questions and moves inside blocks count (`screens::questions_of` after the replacing); the page is byte for byte equal. Wired into the check of the one-screen app.

**Traps**
- Uses alone don't stop growth: a parameter that is a list of blocks and used 100 times in each of 8 blocks grows to 100^8 with 8 uses. Count copied pieces too and stop at today's 2,000 pieces.
- `Expr` has a line but no file. FA10 W2 needs the same. Whoever is first makes one small table (`blocks/origin.rs`); the other uses it.
- `check.rs` remembers judged `Html` by line and column only, so two files must not give the same pair.
- A path or a text goes into `{...}` of a text: escape `{` and `}` there.

**T:** `cargo test -p vam-spec --lib -- own app_files small_app blocks`; the same with `--no-default-features`.

### W3: the question in VAM's own pieces (PR 3)
- [x] `FA-13.10` **The question of an `:ask` action** (R320): in `render.rs` `submit`, for a `Button`, a row button and a `Form` of an app made of files. `confirm` gives the words; else "Are you sure?" in the page's language. `Checked` carries which actions are `:ask`. **Tests:** each piece, with and without words, `:free`, tone `danger`, an old `page.json` app unchanged, a widget.

**Trap.** Decide at drawing, not at the check: the words can come from the data. The class list in `style.rs` must bring the look of the question.
**T:** `cargo test -p vam-spec --lib -- blocks small_app`; `cargo test -p vam-app --test starter`.

### W4: what HTML may hold (PR 3)
- [x] `FA-13.11` **Where a hole may stand** (R318): new `blocks/holes.rs`, a reader of the part's text. It allows only `{{ }}`, `for`, `if`, `elif`, `else`, `set x =` and comments, and no `name(` outside a filter. **Tests:** each place, `x onclick=`, `1;color:red`, `"`, a tag split by `{% if %}`, `autoescape`, `raw`, `filter`, `with`, `do`, the long `set`.
- [x] `FA-13.12` **What the page check refuses beyond today** (R319): new `page/part.rs`, a strict mode only for parts, run on the agent's text and on the result. **Tests:** the whole list, an SVG, a form, an open tag at the end, `vam-b-confirm` as a class.

**Traps.** This mode never uses `drawn: true`. Other pages keep today's rules. Each filling is cleaned alone, so an open tag ends with it.
**T:** `cargo test -p vam-page`; `cargo test -p vam-spec --lib -- holes`.

### W5: the filler (PR 3)
- [x] `FA-13.13` **First:** add `minijinja` to `vam-spec`, optional, under `blocks`; run `cargo deny check licenses` and build `vam-doc` for musl (R325). Two failed tries: stop and report. `cargo tree -p vam-app` must not show it.
- [x] `FA-13.14` **Fill** (R317, R322): new `blocks/fill.rs`, from `Environment::empty()` with only the named filters; VAM's five use `format.rs`. Own printing of values by place: text, `style` number, `class` letters. Null is nothing. A missing field is a fault in strict mode, nothing in open mode. `~` is refused in a hole, and `+` and `*` work on numbers only; the filters stop at 64 KB. If that can't be done safely, stop and report. **Tests:** each filter and refused word, `s.stgae`, null, an empty list.
- [x] `FA-13.15` **Limits** (R321): steps, 64 KB and 256 KB, 4 loops, `catch_unwind` around each filling. **Tests:** each limit, a huge text by filter, by `~`, `+` and `*`, 200 rows, under 200 ms in a release build.

**Traps.** The limit of steps does not limit memory. A page that is too big is drawn up to 9 times to find how many rows fit: keep each filling and use it again. The page's limits count for one drawing.
**T:** `cargo test -p vam-spec --lib -- fill holes`.

### W6: HTML parts in the page (PR 3)
- [x] `FA-13.16` **A use in the page** (R316, R323, R324): one branch in `check.rs` and `render.rs`; also `style.rs`, `fit.rs` and `layout.rs`. The wrapper is a new class, not `vam-b-html`: that one brings the light panel, and the script ignores questions inside it. **Tests:** a list as a value, a block as a value (fault), a widget, old `Html` golden pages.
- [x] `FA-13.17` **Buttons** (R320): the action, move and fields are checked as for a `Form`; for `:ask` VAM puts its question into the form after the page check, and draws such a button only there. A button with `data-vam-action` outside a form, on an `:ask` action, gets a small form of its own with the question (only the open question's own button sends); inside another form it is a fault. **Tests:** unknown action, missing field, `go_x`, a widget, a second submit button. **Browser** (throwaway Chromium script): Enter and two submit buttons in a `Form` and in a part; light and dark.
- [x] `FA-13.18` **Strict and open drawing** (R321, R319): a fault in `try_app` and at publish; an empty place and one log line at an open.

**T:** `cargo test -p vam-spec --lib -- blocks small_app fill`; `cargo test -p vam-doc`.

### W7: wiring (PR 4)
- [x] `FA-13.19` **The refusal goes** in `read_app`; frame and screen of FA10 go through W2 together; publish pins and reads `parts/`; layout, size and warnings name the right file. The five scenarios go to `active`.
- [x] `FA-13.20` **Rows at publish** (R322): a new field in the answer of the core's check, only for apps with HTML parts, with the first 20 rows of each question of its two rounds (empty and sample), inside today's 256 KB; publish draws both in strict mode.
- [x] `FA-13.21` **Every open** (`read_app_rendered`, FA10's place, a press's answer, a widget) draws in open mode from the pinned files; `try_app` through `vam-doc` in strict mode.

**T:** `cargo test -p vam-app --test check --test look`; `cargo test -p vam-spec --lib -- small_app app_core`; `cargo test -p vam-runtime --lib -- try_app`; `cargo test -p vam-orchestrator --lib -- page_publish small_app app_open every_agent`.

### W8: papers (PR 4)
- [x] `FA-13.22` `spec/page/blocks/screens.md` (FA10 W8 makes it), `AGENTS.md`, the text of `page_publish`, `limit_sentence` in `every_agent.rs`, the spec's `Status`, `Proves` and "Spec changes", the tracker. The guide waits for FA16.

**Before each pull request, once:** clippy 1.97.0 of the touched crates, lib tests of the touched crates, `vam-spec` also with `--no-default-features`, the CI line.

### Where the spec and the code don't agree
1. **`data-vam-ask` in the spec's `depends_on_specs`** is another thing: the `Ask` button that opens a chat (TD-R50). The question is `.vam-b-confirm`. Mend the reference in W8.
2. **"A list inside a part that is used in a list" (FA-R312's test).** `Table`, `List` and charts are refused inside a row today. FA-R315 wants the same as written out, so the test expects that same fault.
3. **"A tool button" (FA-R320, FA-R311)** doesn't exist in an app made of files before FA16 (`tools.json`). The check reads `effects` of `page.json`, as for a `Form`. Tested with a made `page.json`.
4. **"Starts when FA10's reader is in the lane"** holds for PR 1 to 3 only. PR 4 needs FA10 W2 to W7.

If FA10 is late, PR 1 to 3 are finished and merged, since `parts/` is still refused; PR 4 waits.

## FA14 breakdown

The contract is `spec/features/full-apps/14-design.md` (approved); it wins. The six scenarios of its table are written first, `pending`.

| Wave | What | Status |
|---|---|---|
| W0 | The six scenarios | [x] |
| W1 | The app's colour: `look.json` and the admin's list (turns `an-app-has-its-own-colour-until-an-admin-says-no` green) | [x] |
| W2 | Design files and class names | [x] |
| W3 | House names | [x] |
| W4 | Style checker | [x] |
| W5 | The question and the page | [x] |
| W6 | Wiring (turns the other five green) | [x] |
| W7 | Papers | [x] |

## FA8 breakdown

Written 2026-12-31 against VAM `d53e766f` and Squrell-App `f9649aa6`, both `feat/full-apps`. The contract is `spec/features/full-apps/8-proof.md` (approved); it wins. Read in code, not run.
This phase builds scripts and scenarios and runs them. It changes no behaviour, unless FA-R421 needs a step. **No call to a paid or Token Pass model before the coordinator says so** (the gateway answers 402). A cloud session has no `/dev/kvm` (looked 2026-12-31), so everything on a microVM runs on GitHub.

**Plan approved 2026-12-31 by the coordinator, with three changes:** (1) the image fixes are taken over from the rc.12 release branch (`cad82a6c`, `7e0364c1`, `5d0fae3c`, `f5872d92`, cherry-picked); (2) no full VAM suite for this lane, it runs once on the joined release branch in the rc.12 thread, so 8.9 keeps only what nobody has run and GitHub run 1 takes only the microVM, speed and free run; (3) a new wave W3b writes browser tests for the FA14 requirements that protect the "Are you sure?" question or keep an app's style inside the app.

### Scenario delta
All `needs: firecracker`. What they show is built already, so they can't be red first; they are written `active` and checked with `vam-e2e check`. A scenario that fails on GitHub is a finding: mend the code, or say so (FA-R433). Never loosen a `then`.

| Scenario | FA-R | How |
|---|---|---|
| `an-app-made-of-files-works-on-a-microvm` (grown, `pending` to `active`) | 424, 425 | New steps at the end of `when` and `then`, for a second app with two screens and one `logic/*.js` action: publish, open at a place, press with JavaScript, asleep and awake. Then SQL (`attach`) and JavaScript (`fetch`, `process`, `import`) that try to leave: refused, and the data is as before |
| `a-kept-machine-gets-the-new-rules` (new) | 424 | `nodeEnv` as in `a-follow-up-runs-on-the-machine-the-last-run-left`. Rules A, a run reads the guide, `wait-suspended`, rules B, a second message: it reads B and never A |
| `a-waiting-run-gets-the-new-rules` (new) | 424 | The same `nodeEnv`, and a run that waits for a yes as in `a-parked-run-resumes-on-its-own-machine`. Rules B while it waits, then yes: the run succeeds, and the next message reads B (FA-R207) |
| `a-crm-with-many-people-is-measured` (new, only when named) | 420 to 422 | The CRM files, the made-up data, then `node-script` with `scripts/bench/apps-speed.mjs` |
| `a-model-builds-a-crm-from-one-message` (new, `model` block, set `0.9.0`) | 428 to 430 | The one message of FA-R428, then `node-script` with the judge. Its mock is the CRM grown by a report, for the free run |

**Expectations that move:** none.

### Items

- **8.1** (FA-R424, R425) The first three scenarios above.
- **8.2** (FA-R420) `vam-e2e`: a scenario field `onlyNamed: true` keeps it out of `--all`, `--smoke`, `--tags` and the microVM lane; `--firecracker --scenarios a,b` runs exactly those (today it runs the whole lane too). `node-script` also gets `VAM_OUT` (the run's folder) and `VAM_LOG` (vamd's log). `catalog.rs` and `run_cmd.rs` tests.
- **8.3** (FA-R420, R422) `apps-speed.mjs`: Node without packages. It measures each step 40 times and writes `apps-speed.json` and `.md`: middle, slow end, goal, met or not, machine size, commit. The counted time is that of the caller on the same machine, from the request to the last byte; `durationMs` stands beside it.
  - Data: the agent's `run` fills `apps/crm/data/app.db` with Python's `sqlite3` (5,000 people, 20,000 notes, fixed seed), and the next publish keeps it. If that isn't kept, stop and report.
  - Steps: open awake (`POST /open`); change the screen (open with `at`); a press with SQL (`add_note`) and with JavaScript (`add_person`), each with `at`; first click after sleep.
  - Asleep: `nodeEnv` `VAMD_APP_IDLE_SECS=5`; the sweep runs every 10 s. Only answers with `coldStart: true` count there, and only `false` in the others.
  - Limits of the node: 30 presses a minute (10 at once) and 120 opens. The script keeps under them, and a 429 is no measurement.
  - Then the seven of FA-R422, 5 times each, without goals. Memory: what the host holds for the Firecracker process (`smaps_rollup`).
- **8.4** (FA-R421) With `VAM_TIMING=1`, one line per open and press with the parts: line, machine, core, drawing, checking (`timing.rs` and its callers in `app_open.rs`, `app_call.rs`, `small_app.rs`). Numbers only, no names or values of an app. The script joins them to its rows. Without the switch nothing changes.
- **8.5** (FA-R420, R424, R426) `rust.yml`, input `apps_speed` (off): the `firecracker` job gets 120 minutes instead of 60, runs the guest tests of `core_run` and `landlock` as root, then the speed scenario with `VAM_SNAPSHOT_RESTORE=1` in its own step (never beside others), the free run of 8.8, and prints the results between `APPS-SPEED-BEGIN` and `-END`, as `bench.yml` does. Uploads them too. Off, the job is as today; no new trigger, no secret.
  - The image and its cache are done (W0, cherry-picks): `vam-app` and `vam-ask` are in every test image, so no `VAM_ASSETS_DOC`; the keys and the stamp cover every crate the guest links (`scripts/ci/check-guest-crates.sh`).
  - Give the speed step `--budget 60m` and its own `--scenario-budget`; the runner's defaults (15 minutes, 120 s) would cut it off.
- **8.6** (FA-R423) `scripts/apps-speed.sh --kit DIR`: a throwaway node from an installed kit, as `scripts/live-check.sh` does, no model and no key. The runbook in `docs/src/content/docs/orchestrator/` (an existing page, else also `astro.config.mjs`).
- **8.7** (FA-R428, R429) The task `fa8-crm-from-one-message` in a new set `0.9.0` (0.8.0 and this), and `scripts/bench/crm-judge.mjs`: the nine points of FA-R429, each with yes or no and what was seen. It finds screens, search, note and deal by what the app offers (`page.json`, the answers), not by the names in our CRM. It saves the model's files and each screen as drawn. Pictures in light and dark come from these files in a cloud session with Squrell-App's Playwright, so GitHub needs no browser.
- **8.8** (FA-R430, R434) `vam-e2e run --bench`: `--stop-run-usd 0.90` adds up the run's `inference.completed` events every 10 s and stops the run through `POST /v1/runs/{id}/stop`; a call without a known cost also stops it. `--reserve-usd 1` starts no trial unless that much is left of `--max-usd`. `bench.yml` gets both as inputs; the key steps stay as they are. The second round gets what the first counted as `spent_usd`. Tests with made-up events: 0.89, 0.90, unknown cost, left 0.99.
  - `bench/prices.json` has no Claude Sonnet 5.6, so today its cost would be unknown. Add the gateway's public list price with its source, and check that the node accepts the id.
- **8.9** (FA-R426) Once on the finished lane, only what nobody has run; here, detached: the static build of `vam-app` for both processors (flags as in `scripts/release/build-reader.sh`; the container needs `musl-tools` and the two musl targets first), and Squrell-App's browser tests; the live specs are 8.10. `vam-orchestrator`'s integration tests, clippy and the process scenarios run once on the joined release branch, in the rc.12 thread. FA-R426 is met only with that run's log.
- **8.10** (FA-R427, and the browser's part of FA-R420) The two live specs against a node with process guests, as their headers ask, with the counter app and the four-screen app published by the scripted model. From the same run: the time from the answer to the drawn screen, apart.
- **8.12** (FA-R334, R344) Browser tests in Squrell-App for what `14-design.md` leaves unshown about the "Are you sure?" box (a rule of the app can't hide, recolour or move it) and about an app's design staying inside its own box (frame, widget, share page). The other open browser tests of FA14 stay pending and go into the release note.
- **8.11** (FA-R432, R433) Every line of "Follow-ups" with "decide before", "for FA8" or "for the release", and the hand-offs to FA8 in the specs, in one table: answer or owner, and the text for the release note. What is kept in the project's memory stays there; the table only says who answers it. Then the statuses of FA-R42, R72, R97, R152, R156 and of FA8, and what stays unshown (the browser tests of `14-design.md`, WebKit, FA-R405, FA-R406).

### Waves

| Wave | Items | FA-R | Model, effort | Why | Budget | Needs | Status |
|---|---|---|---|---|---|---|---|
| **PR 1** W0 | 8.1 | 424, 425 | Sonnet medium | The parked and kept machines can't be tried here | 1 h | none | [x] |
| W1 | 8.2 to 8.6 | 420 to 423 | Sonnet medium | Runner, timers, workflow and script; must be right before a GitHub run | 3 h | W0 | [x] |
| W2 | 8.7, 8.8 | 428 to 430, 434 (building) | Sonnet medium | The stop guards money; same crate as W1 | 2 h | W1 | [x] |
| W3 | 8.9 (static builds, browser tests), 8.10 | 426, 427 | Sonnet low | Runs what exists, mends nothing | 1 h, runs detached | PR 1 merged | [x] |
| W3b | 8.12 | 334, 344 | Sonnet medium | New browser tests for what protects the question and the frame | 1 h | PR 1 merged | [x] |
| **PR 2** W4 | GitHub runs 1 and 2 | 420 to 426, 430 (free run) | Sonnet medium | Reads the numbers, finds a cause | 2 h | PR 1 merged | [x] |
| W5 | 8.11, results | 423, 432, 433 | Sonnet low | Text from given answers | 1 h | W3, W4, the coordinator's answers | [x] |
| **Later** W6 | GitHub run 3, pictures, one mend of the guide | 428, 429, 431, 434 | Sonnet medium | Judges a model's app | 1 h | The coordinator's word, the keys | [ ] |

W0, W1 and W2 share PR 1, one after the other. W3 and W4 run side by side (W3 in this container, W4 mostly waits); W3b follows W3, in Squrell-App. W4 and W5 share PR 2. W6 has its own small PR and doesn't hold up the release (FA-R434).
A step of FA-R421 that is needed gets its own wave in PR 2: Sonnet medium for the first two; the third and fourth wait for the coordinator's yes and are planned then.
**Reviews** (read only): PR 1 against the spec, Sonnet medium; `bench.yml` and 8.8 once by Sonnet high, because they touch a key and money. PR 2 Sonnet low.

**CI lines** (nothing starts on a lane pull request; the body says what ran here):
- PR 1: `CI: scenarios=a-crm-with-many-people-is-measured,a-model-builds-a-crm-from-one-message,an-agent-builds-a-crm-from-the-guide lane=yes`. Here the first two run with process guests, the first with 3 rounds.
- PR 2: `CI: none`, or the scenarios of a fix.

### GitHub, in this order
`workflow_dispatch` uses the workflow file of the ref it is started on, and only asks that a file of that name is on `main`. `rust.yml` and `bench.yml` are, so new inputs on the lane work at once. **No push trigger and no scratch branch are needed**; another lane started `rust.yml` so on 2026-12-30 (27 minutes, microVM job only).

1. **Run 1, the microVM job only:** after PR 1 is merged, on the lane's head:
   `gh workflow run rust.yml --repo squrell-inc/VAM --ref feat/full-apps -f lane_only=true -f skip_vm_tests=true -f apps_speed=true`. The microVM scenarios, the guest tests of `core_run` and `landlock` (part of `apps_speed`, not of the skipped steps), speed, the free run. About 30 to 60 minutes, guessed.
2. **Run 2, only after a fix or a step of FA-R421:** the same. A third needs a new thought about the cause, written in the log row first.
3. **Run 3, paid, later:** `gh workflow run bench.yml --ref feat/full-apps -f task_set=0.9.0 -f scenarios=a-model-builds-a-crm-from-one-message -f k=1 -f models=zai/glm-5.3 -f key=token-pass -f max_usd_per_job=3 -f spent_usd=0`; then, when the credits key works, `models=anthropic/claude-sonnet-5.6`, `key=credits`, `k=2` and `spent_usd` as the first run printed it (the guards: `e2e/README.md`). Two starts, because a run takes one key.

Before run 1: `scripts/ci/test/run.sh`, `scripts/release/check-workflow.sh`, actionlint if it is there, and both scripts green with process guests.
**Waiting:** the agent that starts a run writes its id here and ends. One check-in at 90 minutes (run 2: 60) by a fresh agent, which reads only the job list and the lines between the markers.

### Rules for every wave
- The build settings, "never `cargo test --tests`", "never edit a `then`" and "the spec wins, stop if it can't be met" of "Rules for every wave" in "FA6 breakdown". Commits have `Signed-off-by` and no AI lines (`AGENTS.md`, section 7).
- **Detached, always** (`setsid nohup … > /tmp/fa8-<name>.log 2>&1 &`, read with `tail -n 20`): the first `scripts/e2e/run.sh` build, clippy, each static build, the four slow scenarios, `yarn install`, the browser tests, the live specs. An agent with nothing else to do ends its turn, and a fresh one reads the log.
- One cargo build at a time in one target folder. `yarn install --frozen-lockfile`, never `npm ci`.
- Results go to `e2e/results/full-apps/`, made-up data only. Numbers are copied from the run, never rounded to a goal. What didn't run is written as not run.
- The repository is public: a safety fault that a run shows goes to the coordinator, not into this file, a commit or a log.

**After W1 (2026-12-31).** Built and tried with process guests (speed scenario green with 3 rounds, debug build, so its
times say nothing; the three W0 scenarios green). Not tried: anything on a microVM, `scripts/apps-speed.sh` with a real
kit, the new `rust.yml` steps on GitHub. Three things differ from the plan: the three W0 scenarios are `needs:
firecracker` again (they were `process`, so the microVM lane would have skipped them); `apps_speed` alone leaves only the
microVM job, without the VM test steps and mock benches; the speed step measures a release build of `vamd`. The free run
step warns and passes until W2 adds its scenario.

### Open questions
1. **The guest tests of FA-R425 run on GitHub's machine as root, not inside the small machine.** **Default: yes.** The spec says "on the same machine"; the scenario shows SQL and JavaScript inside it. The results say which is which.
2. **Is a process node "a real node" for FA-R427?** **Default: yes,** as both files say in their headers. The microVM is shown by FA-R424.
3. **Roshan's one command (FA-R423) needs the runner `vam-e2e`, which the kit doesn't have.** **Default: he builds it once in a checkout** (`cargo build -p vam-e2e`), as for the live check; the runbook gives both lines. Putting it into the kit would be new.
4. **GitHub's numbers miss a goal only a little.** **Default: under twice the goal nothing is built before rc.12;** the number goes into the release note (FA-R421).
5. **When is the lane finished for FA-R426?** **Default: after PR 1.** The full suite runs on the joined release branch (approval above).
6. **The browser tests that `14-design.md` leaves open (ten requirements).** **Answered 2026-12-31:** W3b writes those for the question and the frame (8.12); the others stay pending and the release note says so.
7. **Room to try a change, and testing on a large app** ("decide before any release"). **Default: rc.12 goes with today's limits** (about 60 MiB, and 64 MiB of real data) in the release note. FA8 writes the answer, it builds nothing.

## Follow-ups

- **Open from FA2, for the release PR:** `an-app-made-of-files-works-on-a-microvm` (FA-R42 stays `pending` until it is green) and
  vam-orchestrator's integration tests. Neither was run on the lane.
  The microVM scenario passed in FA8; the integration tests wait for the joined release branch.
- **From FA2's build, for FA3:**
  - FA-R36 is `tables_changed` in `page_publish/in_the_line.rs`; the same file has `look` (FA-R35) and `prepare` (FA-R38). Replace it there.
  - A look's answer is read by `in_the_line::judge`; `needs` (`Needs::Tables`, `Needs::Repair`) comes in `core.needs`.
  - A version's files: `small_app::pinned_files(layout, space_id, manifest_hash)` in vam-orchestrator (all but `page.json`).
  - The save permit is `app_data::Permit { page_id, why }`; `has_data` goes with a look, a prepare and a press, and code 9 is `NoData`.
  - A request up to 2 MiB goes in pieces; `small_app::greet` sends a short check first to each machine.
- **From FA2's build, for FA4:**
  - `try_app` refuses any path but `page.json`: `vam-runtime/src/try_app/mod.rs`. A small app's pinned `page.json` is `vam_spec::small_app::page_json`.
  - Faults of the screen: `vam_spec::small_app::page_faults(files, app, page_json)`, at most 20; old words are replaced in `blocks/app_words.rs`.
  - The core is asked from vamd with `small_app::ask(target, page_path, files, CoreAsk, has_data)`; codes 12 and 13 are `NoAnswer::CantRun`.
  - The guest starts the core only for `argv == ["vam:app"]` (`vam_spec::small_app::COMMAND`), in `vam-runtime/src/core_run.rs`.
  - Data with cut lists has `_more` (`small_app::MORE`), added by `small_app::page_data`; the page honours it only for that command.
- **From FA2's build, for FA5:**
  - `vam_spec::small_app::is_small_app(path)` is the one rule for which page is an app made of files; nothing compares path text.
  - `page_publish` and `use_app` take such an app today; the guest runs only its own `vam-app`, never a file of the workspace.
  - A node without it says `small_app::CANT_RUN`: publish refused, press 503 `machine_unavailable`.
- **From FA2's build, for FA6:**
  - A look: `small_app::ask` with `CoreAsk::Look`; a prepare that saves needs a `Permit` given by `allow_save` and taken back if unused.
  - Kept data of a screen is `vam_spec::small_app::page_data(state, &core.more)`; use it for any `state` that open hands out.
  - `newest_call_state(page_id, only_version)` in `page_calls.rs`: a small app takes a `state` of the current version only (FA-R47).
  - `look`, `prepare` and `turn` in `page_publish/in_the_line.rs` show the order in the line; the core is never asked in the reading job.
- **From FA4's build, for FA5 and FA9:**
  - The guide is `skills/vam-pages/apps.head.md` and the files of `starter/`, joined in `pages_skill.rs` (`APPS_MD`); about 1.6 of its 8 KiB are free. A test
    there holds the order of its parts, and `vam-app/tests/starter.rs` runs the starter app and its two table changes. `old-apps.md` is at its limit.
- **From FA3's build, for FA4:**
  - Changes run only in the core. `CoreAsk::Trial` (`vam_spec::app_core`) tries them on a private copy and leaves `app.db` as it is;
    `changes::run` in `vam-app` is the run itself. `try_app` can use either on its own copy.
  - A change has 10 s (`CHANGE_LIMIT`), in a trial and in a prepare.
  - The guide says: a new column comes last, a published change file can't change, keep columns that have values (spec 3, "Hand-offs").
- **From FA3's build, for FA6:**
  - `needs: changes` (`Needs::Changes`): send `small_app::prepare` with `Permit` cause `TablesChanged`, as `run_changes` in
    `app_call/core_press.rs` does; `core.changes` names what ran.
  - A saved prepare whose screen can't be given: the words are `small_app::saved_unseen(&core)`.
  - `change_failed` becomes `app_change_failed`; settle open's 5 s against the 10 s of FA-R69.
- **FA1: an app with some 10,000 tables** passes a check, but a prepare may run out of its 5 s. Nothing is lost.
- **Not this lane, for the owner: how a workspace is written out on a host without reflinks.** Details are in the
  project's memory.
- **From FA6's build, part 1:**
  - Queued work skips a Space whose line is held. Presses without a pause could so keep it waiting. Not seen, and a person can't press that fast for long.
  - A run start that finds a live run takes no hold. If that run ends in the middle of it, a file could be stored between. As before FA6.
- **FA7: a check on a real node.** Once FA2 to FA6 are in the lane, run `e2e/full-apps.live.spec.ts` of Squrell-App, and look at the desktop app by hand.
- **Not this lane, small: a message sent within 400 ms of the last one is lost.** Squrell-App takes it as a double click and sends nothing, but
  the box is emptied already (`WorkspaceChatContext.tsx`, `sendMessage`). Found while mending an App home scenario; hardly possible by hand.
- **Not this lane's, small:** a copy of an app's data that a stopped machine left stays until the next question or trial (sweep at the guest's start).
- **Not this lane's, small:** a trial whose request was dropped runs to its end (`bin/vam-runtime.rs`: `RunAppHandler` doesn't watch the stream).
- **Not this lane's, small:** `vam-ask` limits each of the three copied files to 256 MiB, so files that grow meanwhile can fill more.
- **For FA8, from FA7's build:** the app sends the open only after its read has answered, so the time to new data is both together.
- **Before any release: FA3.** Done: built in waves W0 to W8 (FA-R36 is gone). Its reviews and pull requests are open.
- **For the release note:** an older VAM calls a history with the cause `tables_changed` damaged. There is no way back to an older VAM
  already, so the history's format number stays 1; the note says it again (spec 3, "Delivery").
- **Decide before any release: room to try a change.** A microVM's disk starts with about 64 MiB free (read in code), so a change
  works on up to about 60 MiB of data, or 30 MiB if it rewrites every row. An app may hold 255 MiB (FA3 question 6).
- **Decide before any release, together with that room: testing on a large app.** `try_app` copies at most 64 MiB of real data, because
  the copy lies in the machine's memory (FA4 question 4).
- **Decide before any release: the recipes.** `recipes.md` still writes buttons as JSON, with a note that translates it. Write them in the
  new format (FA4 question 6).
- **Decide before any release: Squrell PA's own guide.** It teaches the old format, so Squrell PA may still make old apps. It must teach
  the new one or go (FA4 question 7).
- **A change that fails on older data** can't be mended, so presses wait there (FA3 question 7).
- **Folding old change files** before an app reaches 256 KB (FA3).
- **Local time in SQL.** `date('now')` is UTC, so in India "today" is wrong until 05:30. FA1 leaves it so, and FA4's
  guide says it. Later: give an app the person's own date (FA1 question 4).
- **An older screen on a dashboard**: an open does not refresh the saved picture (FA6 question 5).
- **Virtual tables**, such as full-text search, are refused for now (FA1 question 1).
- **Decide before any release: a press from a page that was opened before a publish.** Details are in the project's
  memory.
- **From FA6's build, for FA8** (spec 6, "Hand-offs"):
  - Measure an open asleep and awake, a press during a wake, a message and an upload with the app open, and four apps at once.
  - If a goal is missed: stop a look when a press comes, and end a machine that only looked without a new HEAD. The second also matters
    for `VAMD_SUSPEND_BETWEEN_RUNS`.
  - A machine's first check can take up to 21 s. It counts as starting the machine, not as part of the look.
  - An open takes back a save that an earlier press with a broken link still had open on a run's machine; the data is kept by the next save or the
    machine's end.
- **From FA9's build, for the release check:** in a real microVM with `VAMD_SUSPEND_BETWEEN_RUNS` on, change the rules between two messages, and while a run waits for an approval. The parts have unit tests, their wiring in `manager.rs` has none.
- **From FA9's build:** a skill other than the rules for apps that changed while a run was parked can still get into the workspace's disk template through the parked disk (read in code, not tried). The mark `no-template` closes it for the rules; widen it when suspending between runs is switched on by default.
- **From FA10's build:**
  - FA11: once `app.go` exists a press or look may answer another place than asked for; FA-R266 then allows any place that passes
    FA-R255. Files in `logic/` count for the 100.
  - FA13: questions inside own blocks count for the screen that uses them (FA-R249).
  - FA15: `at`, `version`, `gone`, `not_there`; the names `go_…` and `back` in the action message; a menu entry sends `menu: "<screen>"`.
  - FA16: `try_app` and `use_app` get a place; join `spec/page/blocks/screens.md` to the guide and drop the mark `screens` in the catalog.
  - Team apps: share an answer only for the same place (add it to the key of TA-R56).
  - A button that gains only a page `confirm:`, its action still `:free`, still runs from an older page version.
  - Only 20 versions of a page are kept: a press from an older one gets 400 `input_invalid`, field `version`.
  - Not run for FA10: clippy 1.97 (the pinned toolchain), a microVM, the smoke set, macOS and arm64.
- **For the release note:** a press that names a `version` can now be refused, also in old apps.
- **From FA13's build:**
  - Not tried in WebKit.
  - Light and dark of HTML parts: only the colour of a part's SVG was looked at, in Chromium with a throwaway script (2026-12-31). Print was not.
  - At publish, a question that finds no row is tried once more with a row made from its columns (FA-R322). Reading logic has no columns: what it returns only for some route value is not checked. In that made-up row a filling stops at its first fault, so a value that can't be used so can hide a later name.
  - `cargo deny --offline check licenses` panics in cargo-deny 0.22.3 (FA-R325's test). With `--exclude-dev` it passes: `licenses ok`.
  - The question's wording in languages other than English is unchecked.
  - FA16: the app guide does not teach own blocks or HTML parts yet.

## FA8: follow-ups and the release note

Every line of "Follow-ups" marked for FA8 or the release, and the hand-offs to FA8 in the specs (FA-R432).

| Line | Answer or owner |
|---|---|
| FA2: the microVM scenario for the release PR | Passed on GitHub's microVMs |
| FA2: `vam-orchestrator`'s integration tests | Owner: the rc.12 thread, on the joined release branch |
| FA3 before any release | Built. Nothing left here |
| Room to try a change | rc.12 goes with today's limits (about 60 MiB of data). Release note |
| Testing on a large app | The same: at most 64 MiB of real data is copied. Release note |
| The recipes in the old format | Done in FA16: `recipes.md` shows whole apps of files |
| Squrell PA's own guide (FA-R405) | Owner: the `vam-marketplace` pull request, merged after nodes run this VAM. Open |
| The Today app (FA-R406) | Stays in the old format. That it opens was not tried here. Open |
| A press from a page opened before a publish | Owner: the coordinator; the details are not kept in this repository |
| History cause `tables_changed` and older VAM | Release note |
| A press that names a `version` can be refused | Release note |
| FA7: time to new data is the read and the open together | Noted. The browser's time was not measured |
| FA6: open asleep and awake, press during a wake, message and upload, four apps | Measured, `e2e/results/full-apps/speed.md` |
| FA6: stop a look, or end a machine that only looked | Not taken: no step of FA-R421 is needed |
| FA6: keeping the core running | No: only the slow end of one step misses, by less than twice |
| FA6: a first check of up to 21 s; an open that takes back an open save | No change. The data is kept by the next save or the machine's end |
| FA9: new rules between messages and while a run waits, on a microVM | Both passed |
| FA2 spec: what look and prepare add to a publish | Only the whole publish was measured (40 screens) |
| FA10 and FA11 specs: screens and logic on a real machine | The microVM scenario and the speed run passed |
| FA16: a real model writes the CRM | Not run. Owner: Roshan, with his own models |

FA-R42, FA-R72, FA-R97, FA-R152 and FA-R156 are met. FA8 stays open: FA-R420 (the browser's time), FA-R423
(`scripts/apps-speed.sh` was not run with an installed kit), FA-R426 (the joined branch's run), FA-R428 to FA-R431 and FA-R434 (paid and Token Pass runs). Not shown: the browser tests of FA-R337 to FA-R343
and FA-R345, WebKit, FA-R405, FA-R406. `a-killed-microvm-keeps-every-press-that-said-saved` was mended after the last run
and has not run on a microVM.

### Text for the release note

> **Apps with many screens**
>
> - Update Squrell App together with the node. With an older app, the confirm buttons of new pages do nothing.
> - Speed, measured on one of GitHub's machines (4 cores, 15.6 GiB; yours may differ): all goals are met but one. The first
>   click after an app's machine slept takes 0.26 s in the middle, and 1.23 s at the slow end against a goal of 1 s.
> - Changing tables of a large app: a change works on up to about 60 MiB of data (30 MiB if it rewrites every row), and a
>   test of an app copies at most 64 MiB of real data. An app itself may hold 255 MiB.
> - There is no way back to an older VAM. An older VAM calls a history entry with the cause `tables_changed` damaged.
> - A button press that names an older version of a page can now be refused, also in old apps.
> - After a lost answer, a `page.json` app does not say that the press "may have been saved", so a person may press
>   again, which counts as a new press.
> - Not tried: a real model building an app (the test is built, not run), WebKit, the desktop app, mobile. Some design
>   features have no browser test yet (FA-R337 to FA-R343, FA-R345).
> - Squrell PA still has its old page guide until its marketplace listing is updated.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-29 | FA1 | Spec approved by the coordinator under the owner's delegation; tracker opened. Nothing built |
| 2026-12-29 | FA1 W1 | Types, the SQL cutter, shared locks and near names, and `vam-app` answering a look. Static musl `vam-app`: 1,626,608 bytes. B and T1 green (vam-spec 912, vam-ask 20 + 1, vam-app 9); scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA2 | Spec approved by the coordinator under the owner's delegation. Nothing built |
| 2026-12-29 | FA1 W2 | The whole reader in `vam-spec` (`app_files`): files, grammar, notes and faults; FA-R1, R2, R3 and R5 met. `MAX_DATABASE_BYTES` is 255 MiB, so that the saved screen fits in VAM's 256 MiB too. B and T2 green (vam-spec 931, vam-app 1 + 2 + 6); scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA1 W3 | The list of what SQL may do per place (`rule.rs`), a check, and SQLite's errors as faults; a `/*` that is not closed is now a fault (lane approver). The list also refuses `fts3_tokenizer`, which takes an address in memory as a bound value. FA-R4, R7 and R10 met; R9's way back is W4. B and T3 green (vam-app 69, vam-spec `app_` 84); scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA1 W4 | A press's values, a look, a prepare and a press (`values.rs`, `look.rs`, `prepare.rs`, `press.rs`); a column name is now ASCII only. A link or folder in place of `app.db-journal` or `-wal` is `damaged` too. FA-R8, R9, R11 to R14 met; FA-R15 waits for W5 (too slow, too much). B and T3 green (vam-app 121, vam-ask 20 + 1, vam-spec `app_` 84); scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA1 W5 | The limits of a request, and the watchdog with its lock on the commit (`run.rs`, `end.rs`). A panic ends with code 2 and a fixed line, or answers as saved after the save. FA-R6, R15, R16 and R17 met. Static musl `vam-app`: 1,954,368 bytes, a look and a press tried by hand, about 65 MiB at most for large questions. B, T3 and T5 green (vam-app 152; `vam-ask` unchanged); of the 400 presses of one run 212 were saved (36 answered by the watchdog) and 188 cut off; scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA3 | Spec approved by the coordinator under the owner's delegation. Nothing built |
| 2026-12-29 | FA4 | Spec approved by the coordinator under the owner's delegation. Nothing built |
| 2026-12-29 | FA6 | Spec approved by the coordinator under the owner's delegation. Nothing built |
| 2026-12-29 | FA1 W6 | `vam-app` goes to the machine the way of `vam-ask`: image, release bundle, `vam node init`, the base manifest and the `app core` row of `vam node check`. FA-R18 met. B and T6 green (package 57, rootfs-reader 39, workflow 116 with actionlint skipped, vam-cli `node_` 68, vam-orchestrator `node_base` 25, 7 scenarios, `cargo deny --exclude-dev check`, because plain `cargo deny check` panics on the self dev-dependency of `vam-orchestrator`, as `guards.sh` notes); not run: an image build with Docker, a microVM; fix cycles 0 |
| 2026-12-29 | FA5 | Spec approved by the coordinator under the owner's delegation. Nothing built |
| 2026-12-29 | FA7 | Spec approved by the coordinator under the owner's delegation, in Squrell-App and one part here. Nothing built |
| 2026-12-29 | FA7 | Wave plan approved by the coordinator under the owner's delegation, with three answers. Waves start |
| 2026-12-29 | FA9 | Spec approved by the coordinator under the owner's delegation, in both repos. Nothing built |
| 2026-12-29 | FA1 review | The findings of a review fixed, each test first: a `tables.sql` that ends with no table, every parameter as SQLite reads it (with a second look in a check), the message filled only to its limit, quadratic work in the list, the faults and the reader, the wait for a writer, the columns of every question, and an app's own `pragma_` tables (one named as a `pragma_` function stays refused). B and T3 green (vam-app 164, vam-spec 936, vam-ask 21); static musl `vam-app`: 1,962,560 bytes, a prepare, press and look tried by hand. Open: some 10,900 tables, the most that 256 KB hold, pass a check but a prepare takes about its 5 s, which is SQLite's own work; scenarios: none in FA1; fix cycles 0 |
| 2026-12-29 | FA2 | Wave plan approved by the coordinator under the owner's delegation, with six answers. Waves start |
| 2026-12-29 | FA2 W0 | 11 scenarios, all pending. The ten process ones run red at their first look at the published page, class product; the microVM one not run (no KVM). The apps' SQL was tried on the real core. Scenarios: 0 green, 10 red; fix cycles 0 |
| 2026-12-29 | FA2 W1 | FA-2.1 to 2.4: the `only_look` mark, long requests in pieces, `vam_spec::small_app`, a hard linked `app.db` is damaged, a static core in `run.sh`. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for the four changed crates, e2e check (930); vam-vsock 14, `small_app` 4, vam-spec without features, vam-app, `driver::` 22, `app_handler` 26, `process_guest` 3 (after mending one old assertion that also failed without this wave: the picture is written pretty). Not run: the rest of the orchestrator's tests, a microVM, macOS and arm64. The two old app scenarios green. One fix cycle (a wrong expected bytes literal in a new test). |
| 2026-12-29 | FA2 W2 | FA-2.5 to 2.7: `core_run.rs` starts the guest's `vam-app` for `vam:app` (program only from the runtime's own places), saves nothing after a marked request and refuses a mark that doesn't fit, and locks the core (`landlock::apply_for_core`: its program, `/dev/urandom` and the opened data folder; no TCP, no socket, no environment, 256 MiB, 256 MiB files; any lock that fails stops the start). No process limit for the core: it would count the threads of a live run. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-runtime` (also with `process-guest`), e2e check (930), lib `core_run app_handler app_ask landlock exec try_app` 113, `process_guest` 3, scenarios: the two old app ones and `an-app-handler-that-fails…`, `…runs-too-long…` green. The real static `vam-app` tried once under the locks (check, look, prepare, press, a refused one, a WAL repair), not kept as a test. Not run: `an-app-handler-cannot-reach…` (KVM), a microVM, a kernel without Landlock, a runtime that is not root, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA2 W3 | FA-2.8 and 2.9, all in `vam-spec`: `small_app::page_json` and `page_faults`, `CheckOptions.app` with the words of the check for an app made of files (`blocks/app_words.rs`), `Action.line`, `layout::warnings_in`, `small_app::risky_name_warnings`. vamd only got `app: None`. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-spec` and `vam-orchestrator`, e2e check (930), vam-spec lib 953, vam-spec without features, `page_publish` 83, `pages_skill` 17. Not run: scenarios (vamd does not use the new code before W4), the rest of the orchestrator's tests; fix cycles 0 |
| 2026-12-29 | FA2 W4 | FA-2.10 to 2.12: `page_publish` takes `apps/<name>/app.blocks`, reads its folder from the saved step, has the shared reader judge it, asks the run's machine for a check (`vam-orchestrator/src/small_app.rs`: one short check per machine first, the answer bounded and compared with the files), then checks the page against the `page.json` VAM makes and stores the files as they are. No look and no prepare yet (W5). One new refusal for a `page.json` over 256 KB (spec change, approval pending). Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-spec` and `vam-orchestrator`, e2e check (930), lib `page_publish small_app app_data data_sets driver:: use_app` 300, vam-spec lib 953, vam-spec without features, vam-app 165, scenarios: the mistakes one now green and active, the two old app ones green. Not run: the rest of the orchestrator's tests, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA2 W5 | FA-2.13 to 2.15: after the check, a publish of an app made of files takes its place in the Space's line, sends a look and follows FA-R35 and FA-R36, stores the version and sends one prepare that saves (`page_publish/in_the_line.rs`). The permit to save is now `app_data::Permit` with its `Why`, so the prepare's save is an "agent edit" by the run and a press is as before; it is taken back when its request ends. An app and an old app in one folder: the refusal names the folder. From W4: a check without the columns of every question is no answer. FA-R35 and R50 met. **Open:** an agent that removes the data folder and publishes gets other tables through, and the prepare saves an empty database as the newest version (the older ones stay in the history); tried with the stand-in, left as the table of FA-R35 says until the approver decides. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-orchestrator`, e2e check (930), lib `page_publish small_app app_data data_sets driver:: session_end turn_commit app_call use_app` 442, scenarios: the mistakes one, the two old app ones, the deleted-data-folder one and the template copy green; the publish and the changed-tables ones (pending) now get past the publish and stop at the first press (W6). Not run: the rest of the orchestrator's tests, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA2 W6 | First, a commit of its own, the gap W5 left open: vamd says with a look, a prepare and a press whether the app has data (`has_data`), and the guest starts nothing without a non-empty `app.db`; a publish warns and sends no prepare, a press answers 503 `app_data_unavailable`, reason `missing` (seven class B spec rows, approval pending). Then FA-2.16 to 2.18: a press of an app made of files asks the core with the files of the version (`app_call/core_press.rs`), answers as FA-R44 says, and says after every failure that may follow a save that the change may have been saved (also after a stop of vamd); a press that waited while the app was published runs the new version or is refused (FA-R46); only a `state` of the current version is drawn (FA-R47). FA-R30, R31, R33, R36, R38, R40, R43 to R47 met. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-orchestrator`, `vam-runtime` and `vam-spec`, e2e check (930), vam-runtime lib `core_run` 17, lib `app_call page_calls app_queue use_app small_app page_publish` 271, scenarios: the six of this wave now green and active, the mistakes one and the two old app ones green. Not run: the rest of the orchestrator's tests, a microVM, macOS, arm64; fix cycles 0 on the code (three mistakes in the new press tests mended: the caller was not the owner, one value declared and not used, one test over the rate limit) |
| 2026-12-29 | FA2 W7 | FA-2.19 to 2.21: a template copy, an emptied workspace and a restored one get no `page.json` of an app made of files; the kept picture goes by the published version; a long button list names `actions.sql`; `page_publish`'s description and the papers name `app.blocks`. One new scenario and world piece for a removed data folder. FA-R39 and R49 met. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-orchestrator` and `vam-runtime`, e2e check (931), lib `page_publish use_app app_retention session_end page_templates pins` (361, after two mistakes in new tests), vam-runtime lib `skills tool_words try_app` 85, scenarios: the uses one, the copy one, the new one and the two old app ones green and active. Not run: the rest of the orchestrator's tests, a restore with such an app, a microVM, macOS, arm64; fix cycles 0 on the code (one mock rule added to the new scenario) |
| 2026-12-29 | FA2 review, part 2 | An app published as a card or a document in between can be published as an app again, and its tables are still held against its last version as an app; the save of a press that never ran is taken back, and a publish's check takes an open one back unless a press holds the line; a prepare that ends without a saved version warns, with its own words for lost data and for a machine without the core; the data folder and the page cap are judged again after the wait for the line; tests for the other readers through the page and pin routes and for a node restore. DS-R716 and TU-R201 approved. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-orchestrator`, e2e check, lib `page_publish small_app app_data data_sets app_call page_calls use_app app_retention session_end restore pins driver::` 620 (619, then one test that expected no warning was set right and its module run again, 16), 14 scenarios green. Not run: the rest of the orchestrator's tests, other crates' tests, a microVM, macOS, arm64; fix cycles 1 |
| 2026-12-29 | FA7 | Built and verified against a made-up node, all seven waves: VAM #616 (the page script), Squrell-App #176 (the same script) and #177 (the rest). FA-R180 to R198 met. Ran: `tsc`, vitest 3179 passed and 2 skipped, `cargo test page_apps` 3, `vite build`, the page, app and dashboard suites on Desktop Web 182 of 184, then one more passed alone; the last fails before FA7 too, see the follow-ups. Not run: a real node, the desktop app, Mobile Web, WebKit, the other `src-tauri` tests, CI |
| 2026-12-29 | FA7 | The App home scenario `a-chat-from-an-app-has-the-item-as-its-name` mended (Squrell-App #178, the test only): its second message came within the app's 400 ms limit for double sends. The scenario 6 of 6, `app-home.spec.ts` 32 passed. All 184 page tests of FA7 have now passed |
| 2026-12-29 | FA2 W8, part 3 | FA-2.22 and 2.23: `small_app::page_data` adds `_more`; a `Table` or `List` of a cut question of an app made of files ends with "There are more rows" in the 12 languages, also in a `Filter`; the data of an old app is not read for it (`Checked::made_of_files`). The spec is `verified`: FA-R30 to R50 met but R42, whose microVM scenario runs in the release PR. Dated rows in the changed specs. Ran: fmt, `cargo check --workspace`, clippy 1.97.0 for `vam-spec`, vam-spec without features, e2e check (931), vam-spec lib 959, lib `app_call page_calls app_queue use_app small_app page_publish` 280, 13 scenarios green (11 of apps made of files, the two old app ones). Not run: the rest of the orchestrator's tests, other crates' tests, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA3 | Wave plan approved by the coordinator under the owner's delegation, with seven answers. Waves start |
| 2026-12-29 | FA3 W0 | Five scenarios, all pending, and the microVM one grown. The five run red at `then.0`, class product: the page stays at version 1. The microVM one not run (no KVM); fix cycles 0 |
| 2026-12-29 | FA3 W1 | FA-3.1 to 3.3: change files are read (`App.changes`, `is_app_file`, `cut_tables`, `same_statements`), the types of `old`, `trial`, `changes` and `change_failed`, `CoreAsk` says its own time and whether it only looks, and `vam_ask::private_copy` does the copying. FA-R61 met. Until W4 a trial answers `refused` and a prepare has 10 s; a look that needs changes counts as one that needs a repair until W6. R60's "not towards the 40 files" is not built: `page_publish.rs` still counts them (W6). Ran: fmt, check of the workspace, clippy 1.97.0 for spec, ask, app, runtime, orchestrator, vam-spec without features, vam-spec lib 970, vam-ask 22, all of vam-app, runtime `core_run` 17, orchestrator `page_publish::tests::small` and `small_app` 25, `in_line` and `app_call` 86. Not run: other tests of the orchestrator and runtime, scenarios, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA3 W2 | FA-3.4 to 3.6: the list for change files (`Where::Change(Step)`, `changes::apply`), `compare::differences`, and the check with `old`. What SQLite asks was printed first: an `alter` also writes `sqlite_temp_master` and `sqlite_sequence` and runs `quick_check`; a `drop` also deletes from the `sqlite_stat` tables; `add column ... unique` asks to write the schema first, so it has words of its own; `create table ... as` asks nothing about its rows, so only the reader refuses it. FA-R64 met. For W3: the caller of `apply` switches foreign keys off before `begin`, stops at the first failure and asks `is_autocommit()`; a failed statement can end the transaction. Open: SQLite also reads `default Open`, `[Open]` and the backtick form as texts, and FA-R64 counts the case of the double-quoted form only. Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-app`, e2e check (936), all of `vam-app` (T2: lib 11, check 24, rule 36, faults 15). Not run: other crates' tests (unchanged), scenarios; fix cycles 0 |
| 2026-12-29 | FA3 W3 | FA-3.7 to 3.9: `changes::missing` for a look, a prepare and a press, `changes::run` (foreign keys off, one `BEGIN IMMEDIATE`, loss, references, questions and actions before the commit), `counts.rs`, `Run::commit_changes`, `prepare::ready_file`. First a commit of its own: a bare word after `default` is a text in the comparison (FA-R64, dated row, approval pending). FA-R65 and R68 met; R66, R67 and R71 wait for the trial and the kills. A wrong number answers `app_faults` with the words and no fault list. For W4: a trial is `ready_file` on the copy, then `run(.., false)`, which answers `change_failed` also for a question that can't be prepared; SQLite's 64 MiB of memory is one limit for the whole process, so a test that runs out of it goes through the program; `program.rs` `a_folder_without_the_right_to_write...` failed once with `Text file busy` and passed again. Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-app`, e2e check (936), T3 (lib 12, changes 21, look 15, prepare 6, press 11, between 8), the rest of `vam-app` once (check 25, cut 4, end 3, faults 15, limits 15, program 15, rows 6, rule 36, values 9, watchdog 7). Each main guard was removed once and a test failed. Not run: other crates' tests (unchanged), scenarios, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA3 W4 | FA-3.10 to 3.12: the watchdog looks at the clock again and again, a prepare stops at 5 s until `changes::run` finds a change missing, `trial.rs` (the copy, the changes in half of the time, the questions), and the kills. FA-R66, R67, R69, R70 and R71 met; R72 has its words only. A trial gives no data, only `core.changes`; it opens its copy with `open::repaired`, not `ready_file`, which would make tables. `Text file busy` came from the test copying the program while another test started a child: `cp` copies it now. For W5: the guest must give `copy_folder` as an absolute path through no link, or an empty one (`main.rs` ends with code 2 on a relative one). For W6: `too_slow`, `app_faults` and `too_much_data` of a trial have `core.changes` when its changes passed. Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-app`, e2e check (936), all of `vam-app` 224 (T4: lib 12, trial 9, limits 15, watchdog 11, program 18, end 3; 200 prepares around the commit 130 saved and 70 cut off), the scenario `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` 1 of 1. Four of the new parts were removed once each and a test failed. Not run: other crates' tests (unchanged), the other scenarios, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA3 review, part 1 | Four findings mended in `vam-app`, each with a test that failed first. A table or column renamed onto a name that is still held (of what was dropped) is added up with it, so rows and values are not lost unseen. A trial whose disk fills answers with the words of `no_room`; SQLite says the same for its size limit, so it is the disk when that of the copy has less free than the limit and a journal need (new dependency `rustix`, already in the lock file). A trial refuses a data folder that goes through a link, as a prepare does. FA-R71 says that the counts are held after each change file (dated row, approval pending). Ran: fmt, check, clippy 1.97.0 for `vam-app`, all of `vam-app` 230. The full-disk test needs user namespaces and passes without running where there are none. Not run: other crates' tests (unchanged), scenarios, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-29 | FA3 W5 | FA-3.13, 3.14: `app_ask::CopyFolder` is shared and hands out its opened folder; for a trial `core_run.rs` fills `copy_folder` whatever vamd sent (empty without a folder, so the core says `no_room`), locks the data folder read-only and the copy folder to write (`CorePolicy.copy`), and removes it after success, a crash, a kill and a dropped request. `Cause::TablesChanged` ("tables_changed"), `by` for an agent and for `vam`, openapi and SDK types (the types also pick up three older comments of `openapi.yaml`). The real static `vam-app` tried once as root under the locks: a trial passed on plain, `-wal` and cut-off data with the data folder byte for byte as before and no copy left; a lost column and no folder answered `change_failed`; on 110 MB a new column passed, and an index over 500-character texts ran out of the core's memory, the same without the locks. For W6: a trial is `only_look`; with `has_data` and no `app.db` the guest answers code 9, not a trial. Ran: fmt, check of the workspace, clippy 1.97.0 for runtime, storage, orchestrator, e2e check, vam-runtime `core_run app_ask landlock` 38, vam-storage `history_file` 80 and `copy_format` 15, vam-orchestrator `page_data` 50, SDK gen and typecheck, the two scenarios of the wave 2 of 2. The four new trial tests of `core_run` fail when the guest is broken on purpose. Not run: the rest of the orchestrator's tests, a microVM, macOS and arm64; fix cycles 0 |
| 2026-12-30 | FA3 W6 | FA-3.15 to 3.17: a publish compares with the published app (a published change file can't change, the check gets `old`, a publish that another came before says so), change files don't count towards the 40 files, the table of FA-R73 with its trial, and the one prepare saved as `tables_changed`. FA-R36's code and scenario are gone. `Looked` has `runs { changes, tried }`; `small_app` has `published`, `prepare` and `saved_unseen`. The reader's faults now come after those of the published files, so a removed middle file is told as FA-R62. A scenario's set-up mended: its `add` gives one more row a shop, so the dropped column has 2 values (`would lose them`; with 1 the core says `it`). FA-R60, R62, R63, R72 and R73 met; R74, R76 and R77 wait for W7 and W8. FA-R36 in spec 2 still names what is gone (W8). Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-orchestrator`, e2e check (935), lib `page_publish small_app app_call` 215, S6 and the press scenario 6 of 6; 25 parts broken on purpose, a test failed for each. Not run: the rest of the orchestrator's tests, other crates' tests (unchanged), a microVM, macOS, arm64; fix cycles 0 on the code (one scenario set-up mended) |
| 2026-12-30 | FA3 W7 | FA-3.18: a press that answers `needs: changes` gets one prepare that saves (`tables_changed`, by `vam`) and is then sent again with a permit of its own, an agent's press too. A failed prepare: the press does not run, `change_failed` is 422 `app_error` with "Go to newer data in the history, or delete the data.", and no words say that it may have been saved; an agent's row then names no machine, except for the app's own error. Asked again: 422 `handler_bad_output`. `NoAnswer::Bad` tells a core that ran and gave no usable answer (422 `handler_exit` or `handler_bad_output`) from a machine that was not reached. FA-R74, R75 and R76 met; R77 waits for W8, as do the rows of FA-R44 and R45 in spec 2. Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-orchestrator`, e2e check (935), lib `page_publish small_app app_call use_app` 290, then `in_line::presses` 21 after one more test and a small change, S7 6 of 6 (the two new ones now active); two guards removed once and a test failed for each. Not run: the rest of the orchestrator's tests, other crates' tests (unchanged), a microVM, macOS, arm64; fix cycles 0 on the code (one stand-in mended in a new test) |
| 2026-12-29 | FA3 W8 | FA-3.19 to 3.21: one test (a template with a change file, copied and published with a second one), the text of `page_publish` and `AGENTS.md` name `changes/`, spec 3's `Proves` and `Status` and the dated rows in specs 1, 2 and data-sets; FA-R36 marked gone. FA-R77 and FA-R62 met. Ran: fmt, clippy 1.97.0 for `vam-orchestrator` and `vam-runtime`, e2e check (935), `page_publish::tests::small` 19, vam-runtime `tool_words skills` 52; scenarios: none run here; not run: the rest of the tests, a microVM, macOS, arm64; fix cycles 0 |
| 2026-12-30 | FA3 review, part 2 | A press whose second answer also asks for changes takes its save permit back. A trial's folder that can't be made is a fault of the machine ("Anything else" of FA-R73), and only a full disk says there is no room. A template copy of an app with a change file takes a second one, never pressed and pressed once, seen with a temporary scenario (not kept, no fault). Two clarifications of FA-R76 and three follow-ups. Ran: fmt, check of the workspace, clippy 1.97.0 for orchestrator and runtime, e2e check, vam-orchestrator `page_publish small_app app_call use_app` 292, vam-runtime `core_run app_ask landlock` 39, ten scenarios of 10. Not run: the rest of the orchestrator's tests, a full disk for real, a microVM, macOS and arm64; fix cycles 0 |
| 2026-12-30 | FA3 | Verified: FA-R60 to R77 met, FA-R72's real locks wait for the microVM scenario in the release pull request. Merged with #625 and #626 |
| 2026-12-30 | FA4 | Verified: FA-R90 to R107 met, except that FA-R97 (locks) waits for the microVM scenario in the release pull request. One pull request, #627, not two. Reviews: spec and security, no serious finding, all fixed. 14 of 14 scenarios |
| 2026-12-30 | FA6 | Wave plan written and approved by the coordinator with six defaults, two of them as dated rows in spec 6. Building |
| 2026-12-30 | FA6 W1 | FA-6.1 to 6.5: a hold for one alone, the app's machine is put away for a file, a version, a background job and queued work. The review asked that a writer also waits for a run that is starting: done, with tests. FA-R164 met |
| 2026-12-30 | FA5 W1 | FA-5.1 to 5.3: three test agents and rules on three old ones, three scenarios (pending), `vam policy explain` prints the line about apps |
| 2026-12-30 | FA5 W2 | FA-5.4 to 5.7: `every_agent.rs` (the judge, the mark's rule, the sentences), `tested_app` in `vam-spec`, the row's `for_app_calls`, the offer, `explain`. The check of a call does not read the mark yet (W3). Two tests of old behaviour changed for FA-R120 (`write_file` offered under default deny; `page_publish` no longer lost by a default). T2: orchestrator 288 (2 changed, then green), spec 23, security 1, runtime 76; check of tests, fmt and clippy clean. Scenarios: none turn green before W3; fix cycles 0 |
| 2026-12-30 | FA5 W3 | FA-5.8 to 5.12: the check of a call reads the mark, a saved "Always deny" holds for app calls, old-format policies, the record and the refusal, the folder of a published old app. The security review's points and the pull request's spec review are mended: path rules and searches read one cleaned path, the record names what asked or refused, `explain` leaves its line out where the tool is refused outright. Lib tests `security:: every_agent permissions_view use_app` 256, fmt and clippy clean. The three scenarios of W1 are still pending |
| 2026-12-30 | FA5 W4 | FA-5.13 to 5.15: the file tools follow no link in `apps/`, a file with two names gets its own copy before a write, the core has its own list of refused calls, which covers other processes and keys too. Shown by unit tests; no microVM |
| 2026-12-30 | FA6 W3 to W5 | Opens in the line and the clock for stays; the route `POST /v1/pages/{id}/open` with the open itself; the contract, types and papers. FA-R150 to R163 and R165 to R169 met; FA-R152 and R156 are not shown on a microVM before the release PR. The ten new process scenarios passed and are active |
| 2026-12-30 | FA6 | Verified: FA-R150 to R169 met. FA-R152 and R156 on a real machine wait for the microVM scenario in the release pull request. Merged with #628 and #629 |
| 2026-12-30 | FA5 W5 | FA-5.16 to 5.20: `try_app` needs `run` only for an app with `page.json`; the run input `app_tools_only`, the sentences on the tools, the "Make" line and the file advice; two scenarios in place of one; papers. FA-R120 to R134 met. The eight tools measure 6,642 bytes. Not run: the rest of the orchestrator's tests, the other process scenarios, a microVM |
| 2026-12-30 | FA5 | Verified: FA-R120 to R134 met; all 910 process scenarios passed. Links, files with two names and the core's list of calls are shown by unit tests until the microVM scenario of the release pull request. Merged with #631 and #633 |
| 2026-12-30 | FA9 W3 | FA-9.10: the papers for the company rules. `runtime/tools.md` and `runtime/workflow.md` (the kept-machine case, closed by 984407a4). Rows of spec 9 copied into app-look/7 (with the two Squrell-App rows), page-protocol/2, full-apps/4, harness-pages/1 and artifacts-dashboard/1; "(changed by FA-R2xx)" on six older requirements. Docs only; spec 9 stays approved, not verified. Ran: `cargo run -p vam-e2e -- check` (958 scenarios, ok); fix cycles 0 |
| 2026-12-30 | FA9 | Verified. `vam-orchestrator` 4,979 unit tests and 194 process scenarios passed, clippy, fmt and `check:gen` clean; Squrell App 3,184 unit and 170 browser tests. A security review of W2 and a spec review of each part: all 17 requirements met. Mended: older rules could stay in a workspace after a run woke on its own parked machine. No CI, not on `main` |

- FA15 (2026-12-31): built against a made-up node and merged (VAM #638, Squrell-App #182). Run by hand once FA10 is on the lane: `e2e/full-apps-screens.live.spec.ts` in Squrell-App, and recheck the field names (`at`, `version`, `gone`, `field`, `appAccents`). A widget move answers "This isn't possible here."
| 2026-12-30 | FA13 | Wave plan approved by the coordinator with five defaults. W1a merged (#640). W0: five scenarios, all pending; `cargo run -p vam-e2e -- check` only, none run |
| 2026-12-30 | FA10 W6 | Publish, open with `at` and the guest (10.21 to 10.24). The guest writes the first screen as the picture; a place is checked before a machine starts and again in the open's turn; a machine's place is believed only for the one asked for. Its 12 scenarios are active; 16 of 16 green with the four older ones of W6's line, none run on a microVM. A press with `at` or `version` is W7 |
| 2026-12-31 | FA10 W8 | `openapi.yaml` and the SDK types, `AGENTS.md`, `page_publish`'s text, `screens.md`, the spec verified (FA-R240 to R266 met) and the dated rows (10.29, 10.30). Not run: clippy 1.97, a microVM, the smoke set, macOS, arm64 |
| 2026-12-31 | FA14 W0 | Six scenarios, all pending; `vam-e2e check` green, each run once and red at `then.0`. 0 green, 6 red; fix cycles 0 |
| 2026-12-31 | FA14 W1 | `look.json`, `appAccents` and `accent` in a drawn page. FA-R346 to R348 met; `an-app-has-its-own-colour-until-an-admin-says-no` active and green. Open, press and read share one drawing, tested there and not per caller; fix cycles 0 |
| 2026-12-31 | FA14 W5 | A design stands in the drawn page after VAM's CSS and before the print style, the question has its own fixed look, and motion follows the device and the company (`:opening`, `calm`, `none`, the ready effects too). A page with a design may hold 192 KB of CSS. An `Html` block has no pop-ups of its own. Publish and open do not pass a design yet (W6). Ran: fmt, check of the workspace, clippy 1.97.0 for `vam-page` and `vam-spec`, `vam-page` 155, `vam-spec` `design house blocks small_app` 456, orchestrator `page_publish app_open app_call_page` 219, a browser script in Chromium (outside the repo), 3 of 4 scenarios. `an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix` fails at `when.6`: it still expects `screens/` to be refused, which FA10 ended. Not run: Safari, Firefox, the other tests and scenarios, a microVM |
| 2026-12-31 | FA13 W7, W8 | Publish, open and `try_app` take apps with own blocks and HTML parts (#655); the five scenarios are active. W8: `screens.md`, `AGENTS.md`, the texts of `page_publish` and of the sentence on limits, the app guide no longer calls `parts/` unavailable, follow-ups |
| 2026-12-31 | FA13 | Verified, after a review's findings: a misspelled hole on a record screen is a fault at publish, and a part's SVG takes the text colour. Ran: fmt, `vam-spec` lib 1,124, `vam-app`, `vam-doc`, clippy 1.97.0 for `vam-spec` and `vam-app`, a musl debug build of `vam-doc`, the five scenarios (5 of 5 pass), a Chromium script for the question of an `:ask` action (Enter and a second submit button). Not run: WebKit, a microVM, the rest of the orchestrator's tests |
| 2026-12-31 | FA14 W6 | Publish, `try_app` and every drawing check `design/` with the one checker and draw it; `design/print.css` is pinned as `printCss` and drawn as checked; a stored design that no longer passes is left out with a log line; with a design an `Html` block defines no `@counter-style`. The five pending FA14 scenarios active and green. Ran: fmt, check of the workspace, clippy for the touched crates (only lints of code not touched), the unit tests of the wave and 17 scenarios. Not run: the rest of the tests, a microVM, a browser; fix cycles 0 |
| 2026-12-31 | FA14 W7 | `AGENTS.md`, `page_publish`'s text, `screens.md`; FA-R335 and R336 met. Browser tests of R334, R337, R338, R340 to R344 are not in the repo, so those stay pending; fix cycles 0 |
| 2026-12-31 | FA14, design check: rules that reach up from a question | A design's `display` that may take a box away, and an `animation` that names a motion with such a `display`, are written so that they leave alone what holds an open question; the second gate asks for it (FA-R334). Ran: fmt, clippy for `vam-page` (one lint of code not touched allowed), `vam-page`, `vam-spec`, orchestrator `pages_skill`, one look in Chromium (outside the repo) |
| 2026-12-31 | FA14, design check: `display` changes at once | A `transition` names properties, `all` or `none` and no other word; `display` in the `style` of a part is a plain word; the fixed look says that what holds an open question changes its box at once (FA-R334, FA-R339). Ran: fmt, clippy for `vam-page` and `vam-spec` (one lint of code not touched allowed), `vam-page` 169, `vam-spec` lib 1,148, a sweep of about 150 designs over seven places of a question in Chromium, in four looks and sizes (outside the repo). Not run: WebKit, orchestrator tests |
| 2026-12-31 | FA14, the question of a form | The page script draws it outside the page's `<main>`; a form that asks names its action in `data-vam-asks` (FA-R320, FA-R334, FA-R344). Squrell App is released first. Ran: `vam-page`, `vam-spec` lib `blocks`, `small_app` and `app_files`, orchestrator `pages_skill`, fmt, clippy for `vam-page` and `vam-spec` (one lint of code not touched allowed); in Squrell App the unit tests of `pageframe` and the browser tests of the desktop layout that draw pages, in Chromium. Not run: the scenarios on a node, WebKit, the desktop app |
| 2026-12-31 | FA14, the question of a form: check | About 40 apps that the checks accept, each with every button and field pressed by mouse and keys in Chromium, in three sizes (outside the repo). Mended: a field that must be filled in is checked before the question; a long label stays in its own button and Cancel keeps its size; a long text is read from its start with the buttons in view; words and a label that can't be seen get VAM's (FA-R320, FA-R334). Ran: `vam-spec` lib `blocks`, `small_app`, `app_files`, fmt, clippy for `vam-spec`; in Squrell App the unit tests of `pageframe` and the browser tests that draw such pages. Not run: the scenarios on a node, WebKit, the desktop app |
| 2026-12-31 | FA16 W7 | `design.md` in the guide, the CRM has `look.json` and `design/app.css`, `AGENTS.md`, `tools.md`; FA-R399 met. Open: FA-R405 and FA-R406, until the vam-marketplace pull request is merged (after nodes run this VAM). Ran: lib `pages_skill` 24, `vam-app` `starter` 5, `vam-spec` all features (only `examples_json`, an untracked `node_modules`, fails), e2e check, the CRM scenario |
| 2026-12-31 | FA8 W0 | Plan approved. Image and cache fixes cherry-picked from the rc.12 release branch. `an-app-made-of-files-works-on-a-microvm` grown; `a-kept-machine-gets-the-new-rules` and `a-waiting-run-gets-the-new-rules` new. Scoreboard: 3 written, `vam-e2e check` green; 0 run on a microVM. With process guests (without the suspend steps) all 3 passed; fix cycles 0 |
| 2026-12-31 | FA8 W2 | The task `fa8-crm-from-one-message` (set 0.9.0), its scenario and `crm-judge.mjs`; `--stop-run-usd`, `--reserve-usd` and both as inputs of `bench.yml`; Claude Sonnet 5.6 priced and let through the runner as a gateway id (not in the node's catalog: 128k window). Free run with process guests: 9 of 9, no model call. The stop tested with made-up events only. Finding for FA-R431, mended after by 0e85fdf3: a chart over an SQL aggregate (`sum(value) as total`) was refused at publish with "field 'total' is , expected a number". Not run: microVM, GitHub, a real model; fix cycles 0 |
| 2026-12-31 | FA8 W2 review | Money: the task carries its guards (`model.money`); `VAMD_MAX_OUTPUT_TOKENS` bounds each call; a run stops while two calls still fit under 1 USD; a cut-off run counts one more; the 3 USD are carried by hand as `--spent-usd`; a failing free run exits 1 and `bench.yml` runs it before a paid run. Judge: a refusal is the winning press answered by the app with the deal still a Lead; an app with no delete fails "asks first". Speed: awake rows hold no cold start. No paid or Token Pass call; not run on GitHub or a microVM |
| 2026-12-31 | FA8 W3, W3b | Static `vam-app` for x86_64 and aarch64. Squrell App unit tests 3288 passed (one golden test fixed after); live specs counter 1 of 1, screens 10 passed, 1 skipped; 17 browser tests fail on `main` too. FA-R334 and FA-R344 met. After the change to the confirm question 103 of 104 question and app-page specs on desktop Chromium, the other 4 of 4 when run again |
| 2026-12-31 | FA8 W4 | GitHub runs 52951310081 and 52964269159: the FA9 and grown microVM scenarios, the guest lock tests (as root on the runner) and the free CRM run passed; speed in `e2e/results/full-apps/`, one slow end missed. `a-killed-microvm-keeps-every-press-that-said-saved` failed in both, no saved press lost; mended in a717cda0, not run on a microVM since |
| 2026-12-31 | FA8 W5 | Results, follow-ups and release note text; statuses set from what ran. No paid or Token Pass run. Rows above that say "not run on a microVM" are from before W4. Docs only |
| 2026-12-31 | FA8, last check | A press that was saved and got no answer is not run again, for both kinds of app: two tests, seen to fail when a request is sent twice. FA-R423 back to pending. Ran: fmt, `vam-orchestrator` lib `app_call::tests`, `in_line::presses`, `run_checkpoint` (80 passed). Not run: a microVM, the rest of the tests |
