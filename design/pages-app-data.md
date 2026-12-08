# Lane 5: Data and secrets (design)

Branch `feat/app-data` (VAM only). The leak fix ships first on its own branch `fix/egress-url-secret-leak`.

## 1. What it solves

An app's data (a SQLite file or any files) must survive a stop, a crash or a node restart, where today the whole workspace rolls back to the last turn. And a secret placed in a URL must never come back in an error or a log.
Scope: https://claude.ai/artifact/NGws2vnUuezgMffGpqVtyP

## 2. How it works

How rollback works on main today (re-checked):

- A workspace is a Merkle manifest plus chunks on the host; HEAD names the current manifest. A session gets an ext4 image built **without a journal** (`mke2fs -O ^has_journal`) and the guest mounts it at `/mnt/drive9`.
- After a round that ran a file-writing tool, the guest does `syncfs` + `FIFREEZE` and sends `CommitTurn`; the host takes a private copy of the image while the guest waits, then the guest thaws. The copy is read into a manifest only when an end needs it.
- A normal end (run done, idle, park) commits the live tree. A **stop**, a **guest crash** and a **vamd restart with a running run** all end as `Disposition::Stopped`: HEAD becomes the last complete turn commit's files plus the host `.vam/`. A dead tree with no running run is committed live (an unfrozen image).
- The code already says why a killed image is not trusted: "a copy of a filesystem nobody froze is not a commit" (`freeze.rs`).

So the design keeps the same rule for app data: only a **frozen** copy is trusted. After each app call the guest freezes and the host reads just the data folder into chunks (a "data checkpoint"). On a stop or crash, HEAD is the turn commit as today, with each data folder replaced by its newest frozen copy.

```mermaid
flowchart TB
  M["app.json in HEAD declares data.dir"] --> S["Session start: vamd lists data folders"]
  S --> L["sessions/ID/app-data.json (host only)"]
  C["App call (lane 4) or turn"] --> H["Handler writes data folder"]
  H --> F["Guest: syncfs + FIFREEZE, CommitTurn app_data=true"]
  F --> R["Host reads only the data folders into chunks"]
  R --> P["Pointer updated: checkpoint hash and time"]
  P --> T["Guest thaws, call reply durable=true"]
  R -->|"too big or slow"| D["Thaw, durable=false, event"]
  E{"How does the session end?"}
  E -->|"clean end"| LV["Commit live tree, data included"]
  E -->|"stop, crash, restart"| ST["Base = last turn commit"]
  ST --> O["Replace data folders by newest of checkpoint or base"]
  O --> HD["HEAD = base + data folders + host .vam/"]
  LV --> HD2["HEAD moves"]
  HD --> SN["Snapshot check: page snapshot fields updated"]
  HD2 --> SN
  TC["Template copy (lane 4)"] --> EM["Data folder copied empty"]
```

```mermaid
sequenceDiagram
  participant A as Squrell-App
  participant V as vamd
  participant G as Guest runtime
  participant W as Drive9 storage
  A->>V: call action (lane 4 route)
  V->>G: AppCall (lane 4)
  G->>G: run handler, writes data folder
  G->>G: syncfs, FIFREEZE
  G->>V: CommitTurn app_data=true
  V->>W: read data folders from live image, store chunks
  W-->>V: subtree manifest hash
  V->>V: write app-data.json pointer
  V-->>G: CommitTurnResponse accepted
  G->>G: FITHAW
  G-->>V: AppCall result
  V-->>A: result, durable=true
  Note over V,W: Later a stop or crash ends the session
  V->>W: plan_end Stopped: base turn commit
  V->>W: compose base + data subtree + host .vam/
  W-->>V: new HEAD
  V->>V: refresh page snapshot fields
```

```mermaid
stateDiagram-v2
  [*] --> Live: session start
  Live --> Freezing: app call done
  Freezing --> Checkpointed: subtree read ok
  Freezing --> Live: refused, durable=false
  Checkpointed --> Live: thaw, more writes
  Live --> CommittedLive: clean end
  Live --> Restored: stop or crash
  Checkpointed --> Restored: stop or crash
  Restored --> [*]: HEAD has newest checkpoint
  CommittedLive --> [*]: HEAD has live data
```

Leak fix, in one line: check the URL with the placeholder still in it, then substitute, and never put the effective URL (or a host taken from it) into an error or a log. Full detail in section 4.4.

## 3. Data

No new table, no route, no connector type, no stored database password.

| Item | Where | Type | Written by |
|---|---|---|---|
| `data.dir` | app manifest `apps/<name>/app.json` (lane 4 owns the file) | string, relative to the app folder | agent |
| `app-data.json` | `drive9/sessions/<sid>/` (host only, atomic rename) | `{dirs: [string], checkpoint: {manifest_hash, taken_at_ms} or null}` | vamd at session start and after each checkpoint |
| `snapshot_manifest` | lane 2 page record (kind app) | TEXT, null until first refresh | vamd at session end |
| `snapshot_at` | lane 2 page record | INTEGER ms | vamd at session end |
| events | existing events table | `vam.v1.workspace.app_data_kept`, `vam.v1.workspace.app_data_checkpoint_failed`, `vam.v1.workspace.app_data_dir_refused` | vamd |

The data itself is ordinary workspace files: chunks and manifests as today, deleted with the Space.

## 4. Interfaces

### 4.1 Manifest data entry (lane 4's manifest, this lane's entry)

```json
{ "data": { "dir": "data" } }
```

- `dir`: relative to `apps/<name>/`. 1 to 4 path segments, each a valid workspace name. No `..`, no leading `/`, not `.vam`, no link. Resolves inside `apps/<name>/`.
- One data folder per app. No entry means nothing is exempt.
- vamd reads the entry **from HEAD at session start**. A manifest edited during a session takes effect next session.

### 4.2 Guest protocol (vsock)

- `CommitTurnRequest` gains `bool app_data = 5;`. With it set, the host reads only the session's data folders from the frozen image, stores them, and answers `manifest_hash` = the subtree manifest. No turn commit row is written; `round` is ignored.
- The guest runtime sends it after each AppCall (lane 4) that ran a handler. It reuses the existing freeze guard, so it never overlaps a turn commit.
- Process guests (directory backend): the host copies the folders from the session tree.

### 4.3 Other fields

- Lane 4 call response gains `durable` (bool): true when the checkpoint after this call succeeded.
- Storage: `WorkspaceManager::checkpoint_data(session, dirs) -> manifest hash` and `compose_with_subtrees(base, overlay, dirs)` beside `compose_with_host_dir`.
- No built-in tool, no bridge message, no API route.

### 4.4 Fix: URL secret leak (self-contained, ships first)

**Still on main (193165b).** `crates/vam-network/src/secrets.rs:294` writes the secret into `request.url` in phase 1. Then `crates/vam-network/src/broker.rs:675-682` builds `"Invalid effective URL after secret injection '{url}': …"` with the effective URL and prints it to stderr. That text reaches the guest as the port-54 error (`broker.rs:1053`) and as the proxy's 403 body (`proxy/mitm.rs:581`, cut to 200 bytes by `proxy/mod.rs:814-829`), and the security log (`broker.rs:1031-1037`). Two more leaks found: `broker.rs:433` prints the effective URL to stderr on **every** successful phase 1; and if the guest puts a placeholder in the host part, the policy denial `denied_by_rule_message` (`broker.rs:1283-1285`) and the DNS errors (`:485`, `:490`, `:564`) name a host that now holds the secret. The guest controls the URL around the placeholder, so it can force any of these.

**Change (vam-network only):**
1. In `phase1_substitute_url_secrets`, before any `replace`: parse `normalize_effective_url(raw)` with the placeholders still in. If it does not parse or has no host, refuse with the fixed text `"Invalid URL"`. Keep the raw host as `display_host`.
2. After substitution, if the parse fails or there is no host: fixed text `"Invalid URL after secret substitution"`. No URL, no parser message.
3. When `plan.url_substituted` is not empty, every message built from the host (policy denial, DNS failure, no IP) uses `display_host` (the placeholder form), never the substituted host. Pass it into `check_destination_inner` and the resolver errors.
4. Trace lines: `broker.rs:433` and `:683-690` print the raw URL (before substitution), never `req.url` after phase 1.
5. Do not add a placement rule for placeholders (Jira's base URL secret is the whole origin; it must still work).

**Tests:**
- `secrets.rs` tests: a placeholder inside `https://[vamsec_x]/` refuses with no secret in the error; a query-param secret whose value breaks parsing refuses with the fixed text.
- `broker.rs` tests: placeholder as a host label for a query-param binding, host denied by policy → the denial and the stderr capture hold the placeholder, not the secret; Jira base-URL placeholder to a denied tenant host → message shows `vamsec_jira_base_url`; happy paths for Jira prefix and a query-param key still pass.
- One table test that drives every refusal path in `prepare_with_decision` with a known secret and asserts `!err.to_string().contains(secret)`.
- `proxy/mitm.rs` test: the 403 body for a forced parse failure holds no secret.

Size S. No API, proto or data change.

## 5. Permissions and safety

- Only folders named in HEAD's manifests at session start are exempt. A guest cannot widen the set during a session. A `dir` that resolves outside `apps/<name>/` is ignored and recorded (`app_data_dir_refused`).
- Only a frozen image is read. A killed image is never the source of a data folder.
- vamd accepts an `app_data` commit only if an AppCall ran since the last checkpoint. Others are refused (`FailedPrecondition`), so a guest cannot spam freezes.
- Limits (node settings): data folder at most 256 MiB and 10,000 entries (`VAMD_APP_DATA_MAX_BYTES`, `VAMD_APP_DATA_MAX_ENTRIES`); host read at most 5 s while frozen. Over a limit: thaw at once, `durable=false`, event.
- Writes outside the data folder are allowed and follow normal rollback.
- Template copy ("Use this", lane 4): every file under `data.dir` is dropped, the folder is kept empty, the copy's snapshot fields start null. Data stays with its Space.
- The stop summary written into the conversation lists the kept data folders and the checkpoint time, and leaves them out of the rolled-back list.
- **Production note** (operator docs, `docs/.../security/secrets-proxy.md`): set `VAMD_SECRETS_MASTER_KEY` from the environment's secret manager. The fallback key file sits beside the state database (`secrets.rs:1474-1522`), so a copy of the state folder holds both the key and the ciphertext. App data is not encrypted by this key.

## 6. Failure paths

| Case | Result |
|---|---|
| Checkpoint fails (limit, read error) | Call result still returned with `durable=false`; previous checkpoint stays; a clean end still commits the live data |
| Host crash during a checkpoint | Pointer is renamed only after chunks are stored, so the previous one stays; guest thaws by its watchdog (125 s) |
| Stop or guest crash | Base = last turn commit; data folders = newest of checkpoint and base; event `app_data_kept` |
| vamd restart, dead tree | Same rule from `app-data.json`, for both a running run (Stopped) and no run (Live base) |
| Unreadable checkpoint subtree | Fall back to the base's data folder; event; never block the end |
| Commit of the end fails | As today: tree moves to `kept/`, nothing deleted |
| Data folder removed from manifest | Next session: no exemption; files stay as normal workspace files |
| Space deleted | Data deleted with the workspace |
| Snapshot file missing or over lane 4's cap at end | Snapshot fields keep the last good value |

## 7. What it changes in existing designs

| Item | Builds on / extends / deviates | Note |
|---|---|---|
| Decision 12: files and conversation roll back together | Deviates | Declared data folders keep their newest frozen copy. Approved 8 Dec; **Your choice (open)** until the spike passes |
| Turn commits and freeze (`turn_commit.rs`, `freeze.rs`) | Extends | Same freeze, new `app_data` flag; no turn row |
| Session end (`session_end.rs`, `workspace.rs` prepare/finish end) | Extends | One more compose step after a stop or crash |
| Egress secret substitution (`vam-network` phase 1) | Extends | Order of checks and error text fixed |
| Lane 4 manifest and call route | Extends | `data.dir` entry, `durable` field, checkpoint after each call |
| Lane 2 page record | Extends | `snapshot_manifest`, `snapshot_at` |
| Connectors D12, AES-256-GCM vault | No change | |

## 8. Phases

1. **5a Fix: URL secret leak.** No secret in any egress error or log. S. Depends on nothing. Own fix branch, ships first.
2. **5b Spike: data checkpoint.** Kill-test proof (below) and timings; go or no-go for 5c. S (2 days). Depends on nothing; runs beside lane 1.
3. **5c App data folder.** Manifest entry, checkpoint, compose on stop and crash, snapshot fields, empty copy, production note. M. Depends on 5b; lane 4 wires the checkpoint into its AppCall.

Split because the fix is independent and urgent, and the spike gates 5c.

**Spike pass criteria (5b):** (1) 200 random VM kills during a SQLite write loop (rollback journal and WAL modes): the composed HEAD always passes `PRAGMA integrity_check` and holds every write whose checkpoint was acknowledged; (2) freeze plus subtree read under 150 ms for a 10 MB folder and under 5 s at the 256 MiB cap; (3) reading the live image after a kill is measured too, to record why it is not used; (4) a manifest edited mid-session does not widen the exempt set; (5) directory backend gives the same result. Fallback if (2) fails: reflink copy of the image per call, read lazily at the end.

## 9. Questions

1. Exempt one declared data folder from rollback? **Your choice (open).** Recommended: yes, after the spike passes.
2. Start the leak fix now as its own thread? Recommended: yes; section 4.4 is written to be picked up as is.
3. Handler writes outside its data folder? Recommended: allowed, normal rollback.
4. First external database, later? Recommended: Postgres, in its own scope.
5. Checkpoint by a new `app_data` flag on `CommitTurnRequest`. **Your choice (open), found in design.** Recommended: yes; it reuses the freeze path instead of a new message.
6. `durable` field on lane 4's call response. **Your choice (open), found in design.** Recommended: yes, so the page can say "saved".
7. `snapshot_manifest` and `snapshot_at` on lane 2's page record, so a bad later snapshot never replaces a good one. **Your choice (open), found in design.** Recommended: yes.
8. Keep the snapshot file inside the data folder, so a template copy starts with no one else's data. **Your choice (open), found in design** (lane 4 to agree). Recommended: yes.
9. After a stop, data written by the agent's own tools in the rolled-back turn may stay if a checkpoint took it. Recommended: accept; the data folder belongs to the app, not the turn.

## 10. Please confirm

Please confirm question 1, the leak fix thread starting now, and the four found-in-design items (5 to 8).

## Appendix: Code re-checked on main (VAM 193165b)

| Cited | On main today | Note |
|---|---|---|
| `vam-network/src/secrets.rs:292-294` | `crates/vam-network/src/secrets.rs:292-294` (replace at `:294`) | Same lines, path now under `crates/` |
| `broker.rs:674-681` | `crates/vam-network/src/broker.rs:675-682` | Moved by one line; also `:433` and `:686-690` print the URL |
| `broker.rs:1047-1055` (guest envelope) | `broker.rs:1046-1058`, message at `:1053` | Same behaviour |
| `broker.rs:1031-1037` (security log) | `broker.rs:1031-1037` | Same |
| `proxy/mitm.rs:581`, `proxy/mod.rs:814-829` | Same lines | Same |
| not cited before | `broker.rs:1283-1285`, `:485`, `:490`, `:564` | New finding: host-based messages leak when the placeholder is in the host |
| Jira URL secret bindings `orch secrets.rs:30-34, 53-70` | `crates/vam-orchestrator/src/secrets.rs:30-33, 53-70` | Same |
| Master key `secrets.rs:17-18, 1474-1522` | Same lines | Operator docs cite stale `:1150-1182` |
| `orch/turn_commit.rs:1-20`, `session_end.rs:1-18` | Same | Stop rule unchanged |
| Session end compose | `crates/vam-storage/src/workspace.rs:1211` (`prepare_end`), `:1504` (`compose_head`) | |
| Dead trees | `crates/vam-orchestrator/src/session_end.rs:1106`, disposition at `:1164-1168` | No running run means live commit of an unfrozen image |
| Image without journal | `crates/vam-storage/src/disk.rs:250-255` | Key spike input |
| Freeze | `crates/vam-runtime/src/freeze.rs:1-20`, watchdog `:39` | |
| `CommitTurnRequest` | `proto/vam/v1/vsock_rpc.proto:317-322` | Fields 1 to 4 used |

## Later, tracked

- Placement rule for URL placeholders (query only, or whole origin for URL secrets).
- Startup warning when the master key comes from the key file.
- Commit after a write burst (a full workspace commit, not only the data folder).
- Fork rules for app data; encryption of app data at rest; schema change tools.
- External database connectors (Postgres first), org-held connections, vault rotation and row binding.
