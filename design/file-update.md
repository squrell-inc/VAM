# File updates

Status: **approved 2026-12-07** (coordinator on fast-track, on Roshan's word "I approve all your
recommendation once you are good lets go for design this fixes", 2026-12-07). Read against VAM
`main` at `4c354c1`. Lane branch: `fix/file-update`, cut from `main`. Part 1 of the model records
scope (owner page https://claude.ai/artifact/4wPSdvbFwZWaxFDHeGrC97); design page
https://claude.ai/artifact/W1kCs6RihhW6dV3w5VEDsJ.

## 1. What it solves

Agents can't change files that already sit in the workspace, whatever the type; they write a copy
instead. Cause, reproduced on 2026-12-07 with the same `mke2fs` flags:

- vamd builds the workspace disk on the host with `mke2fs -d` (`vam-storage/src/disk.rs:250`),
  which copies each host owner, so every file is root, mode 0644.
- Guest boot hands only the top folders to the agent user 1000:100
  (`vam-runtime/src/bin/guest_init/pid1.rs:183-191`, and after a snapshot restore `pid1.rs:459`).
- Scripts run as 1000 (`vam-runtime/src/exec.rs:755`), so they can create new top-level files but
  can't change an existing file or write into an existing subfolder.
- Builtin `read_file` / `edit_file` are UTF-8 only and `write_file` is text only
  (`vam-runtime/src/primitives.rs:286-390`). Builtins run as root, so files they create are root
  and a later script can't change them either.
- The dev process backend already hands over the whole tree (`vam-core/src/process_vmm.rs:40`),
  which is why tests pass and real VMs fail.

Reproduction (container, no KVM): top folder only -> append `notes.txt`, rewrite `docs/logo.png`,
save `docs/report.docx` all denied, new top-level file works; recursive owner -> all work. The
real-VM proof is the build's first scenario, which must fail on the KVM CI job before fix code.

## 2. How it works

```mermaid
flowchart TD
  A[VM boots or restores from snapshot] --> B[Mount workspace disk]
  B --> C[Walk the workspace without following links]
  C --> D{Top-level .vam?}
  D -- yes --> E[Skip it and its tree: stays root]
  D -- no --> F{Already 1000:100?}
  F -- yes --> C
  F -- no --> G[lchown 1000:100] --> C
  C --> H[Agent works]
  H --> I{How it changes a file}
  I -- script via run as 1000 --> J[Edits in place]
  I -- write_file text or content_base64 --> K[Builtin writes, then lchown 1000:100]
  I -- edit_file on text --> K
  I -- edit_file on binary --> X[Clear error]
  J --> L[Same path, saved at session end as today]
  K --> L
```

## 3. Data

No new tables, columns, files or wire fields. Only owners on the guest disk change. The session-end
save is by content, so an owner change alone must not make a file count as changed (checked by a
scenario).

## 4. Interfaces

No new routes, route fields or protocols. Builtin tools (tool digests depend only on the name):

| Tool | Change | Errors | Side effect |
|---|---|---|---|
| `write_file` | Optional `content_base64`; exactly one of `content` / `content_base64`. Written file owned by 1000:100. | both or neither given; invalid base64; decoded size over 10 MiB; protected path (as today) | mutable local |
| `read_file` | A non-UTF-8 file returns one line `[binary file: <path>, <mime>, <n> bytes]` (type from extension and magic bytes) instead of failing. | path errors as today | read-only |
| `edit_file` | Text only; edited file owned by 1000:100. | binary file: "edit_file only edits text; use write_file with content_base64 or a script" | mutable local |

## 5. Permissions and safety

- Only `workspace`, `tools`, `checkpoints` trees are handed over; `/mnt/drive9/skills` stays root
  and read-only.
- A top-level `.vam/` in the workspace stays root; builtins keep refusing `.vam/workspace.json`,
  `.vam/SYSTEM.md`, `.vam/threads/`.
- The walk uses `lchown` and never follows links. Landlock and the jail are unchanged. Nothing new on
  the receipt.

## 6. Failure paths

- An entry that can't be handed over is logged to the guest log; boot carries on.
- Entries already owned by 1000:100 are only checked; boot time on a 10,000-file workspace stays
  within the current boot budget.
- Crash or timeout mid-write: unchanged; session-end save decides.
- Old guest image with new vamd, or the reverse: unchanged behaviour, nothing new crosses host/guest.

## 7. What it changes

| Item | Kind | Note |
|---|---|---|
| Guest boot hand-over (`pid1.rs`) | extends | top folders -> whole tree minus `.vam`; matches process backend |
| Builtin file tools (`primitives.rs`) | extends | `content_base64`, binary-aware `read_file`, owner after writes |
| Workspace disk build (`disk.rs`) | used as is | no host change |
| Locked decisions | none changed | no new route, protocol or decision |

Deploy: guest runtime change, so nodes need a rebuilt guest image. Release this lane before the
Ask a colleague AC1 W2 rollout so the image is rebuilt once for both; AC1 W2 waits at most a day.

## 8. Phases

- **F1 Edit files in place** (S): a firecracker scenario first proves the bug (fails), then the
  boot hand-over, builtin owner fix, `content_base64` and binary-aware `read_file` make it pass; it
  updates a .txt, a .docx and a .png in place and finds `.vam` still refused. Depends on nothing.

Deferred follow-ups: base64 output from `read_file`; binary `edit_file`.

## 9. Decisions (approved 2026-12-07, all as recommended)

1. Real-VM proof = the build's first scenario failing on KVM CI before fix code.
2. Builtin-created and edited files are handed to 1000:100.
3. `content_base64` capped at 10 MiB decoded.
4. Release with the AC1 W2 guest image rollout.
