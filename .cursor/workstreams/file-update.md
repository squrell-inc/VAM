# Workstream: File updates

```yaml
status: active
slug: file-update
current_phase: F1
branch: fix/file-update
design_docs:
  - design/file-update.md            # approved 2026-12-07
specs:
  - spec/features/file-update/1-edit-files-in-place.md   # F1, approved 2026-12-07 (FU-R1 to FU-R12)
```

## Goal

An agent can change any file already in its workspace, of any type, at the same path, with a
script or with the builtin file tools. Done means F1 is released to `main` with its two scenarios
active and green, and nodes run the rebuilt guest image (shared with Ask a colleague AC1 W2).

## Out of scope

- Host changes to how the workspace disk is built (`vam-storage/src/disk.rs`).
- Base64 output from `read_file`; binary `edit_file` (deferred follow-ups).
- Landlock, jail, protected paths, skills mount; new routes, fields, tables, protos, app screens.

## Locked decisions

Do not re-litigate without editing this list.

1. Guest boot hands `workspace`, `tools`, `checkpoints` trees to 1000:100 with `lchown`, never
   following links; a top-level workspace `.vam/` and `/mnt/drive9/skills` stay root (design §5).
2. Builtin `write_file` / `edit_file` writes are handed to 1000:100 (design Q2).
3. `content_base64` capped at 10 MiB decoded, checked before decoding (design Q3, FU-R6).
4. `read_file` on a binary file returns one line with type and size only; type table built in, no
   new crate (FU-R8).
5. Real-VM proof: the firecracker scenario lands first as `pending` and fails on the lane (design Q1).
6. Release with the AC1 W2 guest image rollout (design Q4).

## Phases

### Phase list (design §8)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| F1 | Edit files in place | S | nothing | verified 2026-12-07 (VAM #322, #326) |

### Phase F1 — Edit files in place

**Spec:** `spec/features/file-update/1-edit-files-in-place.md` (FU-R1 to FU-R12).
**Exit:** both scenarios `active` and green (S1 on the firecracker lane); spec unit tests green;
every FU-R `Status: met`.

#### Code map (VAM `main` 4c354c1)

- Lane finding (PR 322, 2026-12-07): script-made files keep uid 1000 across runs; uploaded (host-written) and builtin-written files are root, so those are what S1 proves.
- Boot mount + top-only chown: `crates/vam-runtime/src/bin/guest_init/pid1.rs:161-192` (inside
  `!golden_bake`); snapshot re-mount `remount_drive9_after_snapshot` `pid1.rs:444-466`.
- Reference recursive walk (process backend): `crates/vam-core/src/process_vmm.rs:40` `chown_tree`
  (no `.vam` skip, no already-owned check).
- Builtins: `crates/vam-runtime/src/primitives.rs` `read_file:286`, `write_file:334`,
  `edit_file:349`, protected paths `:139`, `MAX_READ_BYTES:19`, `builtin_tool_specs:633`, digest
  test `test_builtin_digest_constant`. Builtins run in the root runtime; scripts drop to 1000 at
  `exec.rs:750-757`.
- Session save: content-addressed (`vam-storage/src/cas.rs`, `workspace.rs:691`); safe image reader
  drops owners (`vam-storage/src/image_read/tests.rs:172-176`). Disk build `disk.rs:250`.
- e2e: `needs: firecracker` scenarios run on the advisory `firecracker` job with snapshot restore
  on (`e2e/README.md:20-40`); a PR runs it only with `CI: lane=yes`. Pending scenarios need
  `expectFail { step, class: product }`. Process mode already chowns recursively, so S1 must be
  `needs: firecracker` to show the bug.

#### Scenario delta

| # | Scenario | Change | Layer | Proves | Why |
|---|---|---|---|---|---|
| S1 | `a-script-updates-existing-workspace-files-in-place` | new | firecracker | FU-R1, R2, R3, R7 | Run 1 (chat) has `write_file` make `docs/new.txt` (no script). Host uploads follow with `vam workspace put` (`cli` steps, `as: org-admin`, `--space` from `identity-request` `remember` of `GET /v1/spaces`): `notes.txt`, `docs/report.docx` (a zip), `docs/logo.png` from `e2e/world/fixtures/file-update/`, so they arrive root-owned. A follow-up run on the same workspace (disk rebuilt on the host) runs one script that appends to the text files, rewrites a part inside the docx zip, rewrites the png, and appends to `docs/new.txt`, printing a token per success; lists `docs/` to show no copies; tries to write into `.vam/` and `/mnt/drive9/skills` and prints a denied token for each. Today fails at the follow-up's tool `then` (permission denied). |
| S2 | `an-agent-writes-a-binary-file-and-reads-its-type` | new | process | FU-R5, R6 (invalid base64), R8, R9 | `write_file` with `content_base64` (a 1x1 PNG) answers `Wrote 70 bytes`; `read_file` answers `[binary file: pic.png, image/png, 70 bytes]`; `edit_file` on it is refused with the text-only error; `write_file` with invalid base64 is refused. Today fails at the first `then` (content_base64 ignored, writes 0 bytes). |

Unit and integration tests the spec names: hand-over helper (links, dangling link, nested and
top-level `.vam`, tools/checkpoints, already-owned skip, failure logged and continues: FU-R1, R4);
write_file both/neither/invalid/over-cap (R6); schema lists `content_base64` and digests unchanged
(R10); vam-storage owner-only change commits no changed paths (R11). FU-R12 measured once on the
lane, numbers in the W1 PR body.

#### Waves

| Wave | Items | Turns green | Requirements | Model | Budget | Depends on | Lane | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| W0 | S1, S2 as `pending` with `expectFail` | none (red for the right reason) | all, as tests | Sonnet 5.5 low | 45 min | spec | yes | `CI: scenarios=a-script-updates-existing-workspace-files-in-place,an-agent-writes-a-binary-file-and-reads-its-type lane=yes` | [x] | #322 |
| W1 | F1.1 hand-over helper in guest init, both mount paths (R1, R2, R4); F1.2 builtins: owner after writes (R7), `content_base64` (R5, R6, R10), binary `read_file` (R8), binary `edit_file` error (R9); F1.3 vam-storage owner-only test (R11); F1.4 measure R12 on the lane; flip S1, S2 `active`, FU-R `met` | S1, S2 | FU-R1 to R12 | Sonnet 5.5 high | 90 min | W0 | yes | same as W0 | [x] | #326 |

Cost: two wave PRs, each the fast tier plus 2 scenarios and one microVM lane run (~10 min).

#### Open questions (defaults taken)

1. Hand-over helper lives in guest init (`pid1.rs` or a small module beside it), not shared with
   `process_vmm.rs`. Default: yes, leave the process backend as is.
2. A failing `lchown` inside a skipped `.vam` is never attempted. Default: yes.

## Release notes

- Commits 9f1d38a and f955eea on `fix/file-update` carry Co-Authored-By / Claude-Session trailers
  (AGENTS.md §7). No force-push (coordinator, 2026-12-07). At release, keep them out of `main`:
  squash the lane or rewrite the release commit message, and say so in the release PR.

## Progress log

| Date | Phase | Note |
|---|---|---|
| 2026-12-07 | F1 | Tracker opened; breakdown W0 + W1 approved by the coordinator (fast-track) |
| 2026-12-07 | F1 | W0 #322 merged (S1 red at then.1 on the microVM lane: real-VM reproduction). W1 #326 merged: both scenarios active and green, microVM lane green, FU-R1 to R12 met; spec verified. Release folded into the coordinator's combined release with AC1 W2's guest image. |

### Follow-ups

- `a-second-image-build-waits-for-the-first` and `image-listing-builds-on-the-node-and-an-agent-runs-on-it` depend on scenario timing (pdf-tools must still be `building`); they went red on #322 when a longer scenario ran before them, green again on #326.
- Deferred by design: base64 output from `read_file`; binary `edit_file`.

### Team checklist (deploy)

- Rebuild the guest image (vam-runtime changed) and roll out vamd, together with Ask a colleague AC1 W2.
- After rollout: upload a .docx to a workspace, ask an agent to edit it with a script, check the same path changed and no copy appeared.
