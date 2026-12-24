# Workstream: Data sets (safe data for apps)

```yaml
status: active
slug: data-sets
current_phase: DS2
design_docs:
  - design/data-sets.md
```

## Goal

An app's data has a history of its own: every press is safe on disk, the owner can go back, and what is
deleted is gone. Branch `feat/data-sets`; one release PR to `main` when DS1 to DS5 are done.

## Phases

| Phase | Name | Spec | State |
|---|---|---|---|
| DS1 | The history file | `spec/features/data-sets/1-history-file.md` | built |
| DS2 | Data moves in | `spec/features/data-sets/` | spec |
| DS3 | Routes and going back | - | after DS2 |
| DS4 | Clean-up | - | after DS2 |
| DS5 | Squrell App | - | after DS3's routes |

## DS1 breakdown

**Scenario delta:** none. Nothing in vamd calls the library, so its proofs are Rust tests; DS2 brings the scenarios.

| Wave | Items | Requirements |
|---|---|---|
| W1 | The library `crates/vam-storage/src/history_file.rs`, its unit tests, and the kill test `tests/history_file_kill.rs` | DS-R1 to DS-R29 |

## Notes for later phases

- Open a history file only through `HistoryStore`: any other open handle drops SQLite's locks when it closes.
- A block row's layout (`lead`, `pad`, 512-byte pages) is what makes thinning remove bytes for good. Code that
  writes `block` rows must go through `add_version`.
- DS4: thinning trusts the time it is given. A clock that jumps far ahead would remove all but the newest version.
- A rebuild that is killed leaves its folder `.rebuild-*` beside the target. The caller's clean-up owns it.
- Only Linux was built and run; the macOS branches (`renamex_np`, plain paths for folders) were not.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-24 | DS1 W1: history file built | 60 unit tests and the kill test (220 kills) green; no scenarios; no CI run |
