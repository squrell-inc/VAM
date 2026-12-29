# Workstream: Full-blown apps

```yaml
status: active
slug: full-apps
current_phase: FA1
design_docs:
  - design/full-apps-small-app.md
specs: spec/features/full-apps/
branch: feat/full-apps   # VAM and Squrell-App
```

## Goal

An agent writes an app as a folder of short files, and the guest program `vam-app` runs it. This part covers apps with
one screen: they open at once, wake in the background, and keep their data when the tables change.

## Out of scope

- Many screens, own blocks, logic and design files (later parts of the lane). Sharing with colleagues (team apps).

## Locked decisions

Do not re-litigate without editing this list. All are from the design, approved 2026-12-29.

1. The app folder is the only app format in the end. Old apps keep working on the lane until its last part.
2. The published version is what runs. The machine sends back data only; VAM draws the page.
3. VAM never opens an app's database. The core has no network and reaches only the app's data folder.
4. The core is started for each request. It is kept running only if FA8 misses a speed goal.
5. One new route, `POST /v1/pages/{id}/open`. No new agent tool.
6. Every agent can make and use apps without a setting. A rule that names the tool as denied still wins.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

| | Phase | Needs | Spec |
|---|---|---|---|
| [x] | FA1 The core | | `1-the-core.md`, approved 2026-12-29 |
| [ ] | FA2 Publish and press | FA1 | `2-publish-and-press.md`, approved 2026-12-29 |
| [ ] | FA3 Tables that change | FA2 | `3-tables-that-change.md`, approved 2026-12-29 |
| [ ] | FA4 Agents test and use it | FA2; its part on changed tables FA3 | `4-agents-test-and-use.md`, approved 2026-12-29 |
| [ ] | FA5 Every agent | FA4 | `5-every-agent.md`, approved 2026-12-29 |
| [ ] | FA6 Open and wake | FA2; FA3 for changed tables | `6-open-and-wake.md`, approved 2026-12-29 |
| [~] | FA7 In Squrell App | FA6; FA5 for the permissions screen | `7-in-squrell-app.md` in Squrell-App and `7-typed-text.md` here (the page script), approved 2026-12-29 |
| [ ] | FA8 The speed goals | FA7 | |
| [ ] | FA9 Company rules | FA4 | `9-company-rules.md` here and in Squrell-App (the Look screen), approved 2026-12-29 |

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

## FA7 breakdown

Written 2026-12-29 against Squrell-App `ed557cf` and VAM `aa3ec499`. The contract is Squrell-App
`spec/features/full-apps/7-in-squrell-app.md`, with `7-typed-text.md` here for the page script; nothing here adds to it.
FA2 to FA6 are not built, so all of it is checked against a made-up node. Paths are in Squrell-App's `src/`. **Benchmark delta:** none.

### Scenario delta

The 13 scenarios of the spec, all new, in `e2e/full-apps.spec.ts` with `e2e/fixtures/fullAppsMock.ts`. W0 writes them as `test.fixme`,
runs each once without it and notes why it is red. The wave that turns one green takes the `fixme` off and never edits what it expects.

### Items

- [ ] `FA-7.0` **Scenarios and made-up node.** The mock wraps `pageAppsMock.ts` and doesn't change what that answers. It has a count that is newer
  than its saved picture, an open that can be held back, one failure per call, rows with buttons, and a log of opens and stays with their bodies.
  The spec file goes into `E2E_SPECS` of `pr-tests.yml`. First run the unit tests and the four page suites once, as the base line.
- [ ] `FA-7.1` **Typed text stays** (FA-R186). `pageframe/spec/runtime.js` and VAM `spec/page/runtime.js`, byte for byte the same; `specDigest.ts:13`;
  the hash in `nginx.conf` (3 places) and `tauri.conf.json`; dated rows for PL-R9 and PL-R11 in VAM `page-live-update/1`. Tests in `runtime.test.ts`: the spec's list.
  The trial is `full-app/fa7/tests` in the project files; run it again on the real file, with choices in a new order added.
- [ ] `FA-7.2` **Calls** (FA-R197, R190 the answers). `services/pageApps.ts`: `openApp`, `stayAwake`, 90 s; `src-tauri/src/vamd.rs:3657` one more arm, `:3681` the limit.
- [ ] `FA-7.3` **Words** (FA-R188 the table, R191 the texts, R196). `utils/appOpenText.ts` new, `utils/appFix.ts`, `services/appDataText.ts:62`. Pure functions.
- [ ] `FA-7.4` **Permissions screen** (FA-R198). `AgentPermissionsCard.tsx`, both views of a row.
- [ ] `FA-7.5` **The frame** (FA-R184, R192 the frame's part). `pageframe/PageFrame.tsx`.
- [ ] `FA-7.6` **Which screen a read brings** (FA-R183). A pure function beside `usePageContent.ts`, each row of the table a test.
- [ ] `FA-7.7` **Opening** (FA-R180, R181, R182, R185, R187, R189, R190). `components/pages/useAppOpen.ts` new, `PageView.tsx`, `usePageActions.ts`, `PageSidePanel.tsx`, `ChatPage.tsx`, `AppPane.tsx`.
- [ ] `FA-7.8` **The line** (FA-R188). Beside `AppDataStatus.tsx`.
- [ ] `FA-7.9` **Fix this, and a press without a screen** (FA-R191, R192). `AppErrorLine.tsx`, `usePageActions.ts`.
- [ ] `FA-7.10` **Staying awake** (FA-R193, R194). In `useAppOpen.ts`.
- [ ] `FA-7.11` **Widgets** (FA-R195). `PinTile.tsx`.
- [ ] `FA-7.12` **Close.** `e2e/full-apps.live.spec.ts` (written, not run), all page suites, the specs' status and `Proves` lines, the rows in the changed specs.

### Waves

| Wave | Items | Model | Why | Needs | Checks | Status |
|---|---|---|---|---|---|---|
| W0 | 7.0 | Sonnet low | Scenarios are written out in the spec; copies an existing mock | none | T0 | [ ] |
| W1 | 7.1 | Sonnet medium | Both repos and a hash in four places; the script has been tried | none, beside W0 | T1 | [ ] |
| W2 | 7.2 to 7.4 | Sonnet medium | Several small parts, Rust and web, no shared state | W0 | T2 | [ ] |
| W3 | 7.5, 7.6 | Sonnet high | Order of late answers in the frame; a mistake shows old data or loses typed text | W1, W2 | T3 | [ ] |
| W4 | 7.7, 7.8 | Sonnet high | Presses, reads and opens cross each other | W3 | T4 | [ ] |
| W5 | 7.9 to 7.11 | Sonnet medium | Builds on W4's hook, clear rules | W4 | T5 | [ ] |
| W6 | 7.12 | Sonnet low | Runs suites and keeps the papers | W5 | T6 | [ ] |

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

## Follow-ups

- **FA2, which starts the core, from FA1's build:**
  - Pass the data folder's path without a link in it: a link anywhere in the path is refused.
  - The core ends itself 250 ms after its limit, so wait a little over 10.25 s for a press.
  - Code 2 also means that the core broke down with nothing saved. The error stream then says "vam-app could not finish the request".
  - **To decide in FA2:** a hard link to another `app.db` is read as this app's data. The core refuses only soft links.
- **FA1: an app with some 10,000 tables** passes a check, but a prepare may run out of its 5 s. Nothing is lost.
- **FA7: a check on a real node.** Once FA2 to FA6 are in the lane, run `e2e/full-apps.live.spec.ts` of Squrell-App, and look at the desktop app by hand.
- **Before any release: FA3.** Until then a publish with changed tables is refused while the app has data (FA2 question 2).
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
