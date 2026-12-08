---
feature: file-update
code: FU
lane: fix/file-update
phase: F1
title: Edit files in place
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_at: 2026-12-07  # W0 VAM #322, W1 VAM #326; microVM lane green on 7b1a9d4; phase review passed
approved_by: Roshan (coordinator on fast-track)
approved_at: 2026-12-07  # owner page questions 1 and 2 taken as recommended
design: design/file-update.md (sections 1, 2, 4, 5, 6, 8 row F1, 9)
tracker: .cursor/workstreams/file-update.md (made at /build)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - No new route, route field, table, column, proto message or protocol (design sections 3 and 4).
  - /mnt/drive9/skills stays root-owned and read-only to the guest (pid1.rs today).
  - Builtin protected paths unchanged: .vam/workspace.json, .vam/SYSTEM.md, .vam/threads/ (primitives.rs).
  - Builtin tool digests stay sha256("vam-builtin-v1:<name>"), so pinned agents keep working.
  - Approved 2026-12-07 (design section 9): builtins hand their writes to 1000:100; content_base64 capped at 10 MiB decoded; read_file on a binary file returns type and size only.
---

# F1: Edit files in place

Notes: line numbers are VAM `main` at `4c354c1`. The agent user is uid 1000, gid 100.

## Intent

An agent can change any file that already sits in its workspace, of any type, at the same path:
with a script it runs, or with the builtin file tools. Guest boot hands the workspace tree to the
agent user, `write_file` takes binary content, and `read_file` no longer fails on binary files.

## Out of scope

- Any host change to how the workspace disk is built (`vam-storage/src/disk.rs`).
- Base64 output from `read_file`, and binary `edit_file` (deferred follow-ups).
- Any change to Landlock, the workspace jail, protected paths or the skills mount.
- New routes, fields, tables, proto messages, receipt fields or app screens.
- The guest image rollout itself (release and deploy note).

## Requirements

**FU-R1** WHEN the guest mounts the Drive9 data drive at boot (`pid1.rs:161-192`, only in the
non-golden-bake branch, as the chown block is today) THE SYSTEM SHALL
set owner 1000:100 with `lchown`, never following a link, on every entry under
`/mnt/drive9/workspace`, `/mnt/drive9/tools` and `/mnt/drive9/checkpoints` that is not already
1000:100, except a top-level `/mnt/drive9/workspace/.vam` and everything under it.
Proves: a-script-updates-existing-workspace-files-in-place; Unproven (unit test: vam-runtime guest_init hand-over on a temp tree with a link to a root-owned file outside it, a dangling link, a nested `.vam`, and entries under tools and checkpoints: the outside file and the top-level `.vam` keep their owner, the link itself and the rest become 1000:100)
Status: met

**FU-R2** WHEN the guest re-mounts the Drive9 data drive after a snapshot restore
(`remount_drive9_after_snapshot`, `pid1.rs:444-466`) THE SYSTEM SHALL apply the same hand-over as
FU-R1.
Proves: a-script-updates-existing-workspace-files-in-place (firecracker scenarios run with snapshot restore on, `e2e/README.md:26`, so the session's VM takes the re-mount path)
Status: met

**FU-R3** WHEN a script run as the agent user writes under the workspace's top-level `.vam/` or
under `/mnt/drive9/skills` THE SYSTEM SHALL refuse it as today (permission denied), because those
trees stay root-owned.
Proves: a-script-updates-existing-workspace-files-in-place
Status: met

**FU-R4** WHEN the hand-over cannot change one entry THE SYSTEM SHALL write one line naming it to
the guest log and continue booting.
Proves: Unproven (unit test: vam-runtime guest_init hand-over continues past an entry it cannot change and reports it)
Status: met

**FU-R5** WHEN `write_file` is called with `content_base64` and no `content` on a path it may write
today THE SYSTEM SHALL write
exactly the decoded bytes to the path, creating parent folders as today, and answer
"Wrote N bytes to <path>" with N the decoded length.
Proves: an-agent-writes-a-binary-file-and-reads-its-type
Status: met

**FU-R6** WHEN `write_file` is called with both `content` and `content_base64`, with neither, with
`content_base64` that is not valid standard base64, or with `content_base64` that decodes to more
than 10 MiB (checked from the encoded length before decoding, so memory stays bounded) THE
SYSTEM SHALL refuse it with a tool error naming the problem and leave the file unchanged. A
protected or outside path is refused as today.
Proves: an-agent-writes-a-binary-file-and-reads-its-type (invalid base64 case); Unproven (unit tests: vam-runtime::primitives write_file refuses both, neither, invalid and over-cap)
Status: met

**FU-R7** WHEN `write_file` or `edit_file` writes a workspace file while the runtime is root (as it
is in the guest) THE SYSTEM SHALL leave that file, and any parent folder it created, owned by
1000:100. Runtime-internal writers under `.vam/` (such as `.vam/agent/todos.json`) keep root.
Proves: a-script-updates-existing-workspace-files-in-place
Status: met

**FU-R8** WHEN `read_file` is called on a workspace or skills file whose bytes are not valid UTF-8
THE SYSTEM SHALL answer with the single line `[binary file: <path>, <mime type>, <N> bytes]`, the
type taken from a small built-in table, no new crate: magic bytes for PNG, JPEG, GIF, WebP, PDF
and ZIP, then the extension (docx, xlsx, pptx, zip, png, jpg, jpeg, gif, webp, pdf), else
`application/octet-stream`; instead of an error.
Proves: an-agent-writes-a-binary-file-and-reads-its-type
Status: met

**FU-R9** WHEN `edit_file` is called on a file whose bytes are not valid UTF-8 THE SYSTEM SHALL
refuse it with "edit_file only edits text; use write_file with content_base64 or a script" and
leave the file unchanged.
Proves: an-agent-writes-a-binary-file-and-reads-its-type
Status: met

**FU-R10** WHEN the builtin tool list is built (`builtin_tool_specs`, `primitives.rs:633`) THE
SYSTEM SHALL describe `write_file` with `path` required and `content` and `content_base64` as
optional strings, and keep every builtin digest unchanged.
Proves: Unproven (unit tests: vam-runtime::primitives write_file schema lists content_base64; test_builtin_digest_constant stays green)
Status: met

**FU-R11** WHEN a session ends after the boot hand-over changed only owners, not bytes THE SYSTEM
SHALL record no file as changed in the workspace commit.
Proves: Unproven (integration test in vam-storage: an image whose owners alone differ commits with no changed paths. The commit is content-addressed (`vam-storage/src/cas.rs`, `workspace.rs:691`) and the safe image reader does not carry owners over (`image_read/tests.rs:172-176`), so a scenario cannot see the difference; design section 3 said "checked by a scenario", changed to a test here)
Status: met

**FU-R12** WHEN a VM boots with a workspace of 10,000 files that are not yet 1000:100 THE SYSTEM
SHALL finish the hand-over in under 2 seconds, and on a later boot or snapshot re-mount where all
are already 1000:100 in under 0.5 seconds. (These numbers make the design's "within the current
boot budget" testable.)
Proves: Unproven (measured once on the KVM CI job in the wave PR, numbers in the PR body; a scenario would make every run slow)
Status: met

## Scenarios this phase adds

- `a-script-updates-existing-workspace-files-in-place` (`needs: firecracker`): run 1 makes
  `notes.txt`, `docs/report.docx` and `docs/logo.png` and also writes `docs/new.txt` with
  `write_file`; a follow-up run on the same workspace (disk rebuilt on the host) has a script
  append to the text file, change a part inside the .docx zip and rewrite the .png, each at the
  same path, then change `docs/new.txt`; it lists the folder to show no copies were made, and
  checks that writing into `.vam/` and `/mnt/drive9/skills` is still denied. Written and run red
  on KVM CI before any fix code (design decision 1).
- `an-agent-writes-a-binary-file-and-reads-its-type` (process is enough): `write_file` with
  `content_base64` saves a PNG; `read_file` returns its binary line; `edit_file` on it is refused;
  invalid base64 is refused.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | FU-R5 | A | coordinator | VAM #326 | Build note: the host policy size estimate (`vam-orchestrator/src/security.rs` `write_file_size_bytes`) also sizes `content_base64` from its encoded length; without it every base64 write was refused by the WriteFile policy. No behaviour beyond FU-R5. |
| 2026-12-07 | FU-R7 | A | coordinator | VAM #326 | Build note: agent `write_file` calls under the top-level `.vam/` also keep root, consistent with FU-R3. |
| 2026-12-07 | FU-R12 | A | coordinator | phase close | Measured with the walk from #326 on 10,100 entries (container, not a microVM disk): cold 28 ms (10,101 lchown), warm 15 ms (0 lchown). Far under 2 s / 0.5 s. Real-VM scenario run: 9 s end to end, PASS. |
| 2026-12-07 | scenario S1 | A | coordinator | VAM #322 | Lane finding: script-made files keep uid 1000 across runs; S1 now uploads the files (host-written) and uses a `write_file` file, the two cases that were root. No `then` changed. |
