---
title: Host daemon
description: What vamd does at start, which settings change it, and what it does on a restart.
status: shipped
proves:
  - vamd-refuses-plain-http-by-default
  - generated-id-and-email-login-survive-a-restart
  - crates/vam-orchestrator/tests/vamd_username_clash.rs
  - plain-chat-gets-a-reply
  - vamd-prints-its-version-without-starting
  - follow-up-continues-after-vamd-restart
  - work-survives-vamd-restart-mid-task
  - crates/vam-orchestrator/tests/tls_refusals.rs
  - crates/vam-orchestrator/src/ttl.rs::bare_session_is_idle_only_after_the_ttl
  - crates/vam-orchestrator/src/ttl.rs::sweep_ends_idle_sessions_once_and_survives_a_restart
  - crates/vam-orchestrator/src/daemon.rs::vm_node_names_every_missing_variable
  - crates/vam-orchestrator/src/daemon.rs::session_idle_ttl_default_off_and_invalid
  - crates/vam-orchestrator/src/member_draft.rs::cap_parses_a_positive_number_else_the_default
---

`vamd` is the one host process of a node. It serves the HTTP API, keeps the durable state in
SQLite, starts and ends the sessions, and signs the receipts. The code is in
`crates/vam-orchestrator`; the binary is `src/bin/vamd.rs`.

## Start order

| Step | What happens | Code |
|---|---|---|
| 1 | The API transport is chosen. TLS is the default. A bad or half-set certificate pair stops `vamd`; it never falls back to plain HTTP. | `bin/vamd.rs:192-215`, `tls.rs` |
| 2 | The node's signing keys are loaded or created. A key file that is loose or unreadable stops `vamd`. | `bin/vamd.rs:219-238` |
| 3 | Startup reconciliation runs against the state database. | `bin/vamd.rs:620`, `reconcile.rs:107` |
| 4 | Receipts missing for finished runs are issued. | `bin/vamd.rs:624-625` |
| 5 | The session manager loop, the HTTP server, the telemetry gRPC server and the sweepers start. | `bin/vamd.rs:740-968` |

## Which version runs

`vamd --version` prints one line, `vamd <version> (<commit>)`, and exits. It starts nothing and reads no config, so it works even beside a `.env` that would stop a start. A release build prints its exact version; any other build prints the nearest tag plus `+dev`. Proved by `vamd-prints-its-version-without-starting`.

## State and listen address

The state database is set by `VAMD_DB_PATH` (`daemon.rs:416`) and the listen address by `VAMD_LISTEN`.
A node that starts cleanly answers a plain chat (`plain-chat-gets-a-reply`).

## TLS

The API is served over TLS. With no certificate given, `vamd` mints a self-signed one on first
start and keeps it under the state directory (`tls.rs:6`). `VAMD_TLS_CERT` and `VAMD_TLS_KEY` give
your own pair; `VAMD_TLS_SANS` adds names to the self-signed one (`daemon.rs:124`). Plain HTTP
needs `--insecure-dev` or `VAMD_INSECURE_DEV=1` (`daemon.rs:164-169`). Proved by
`vamd-refuses-plain-http-by-default` and `tls_refusals.rs`.

## VM nodes need three paths

A VM node refuses to start unless `VAMD_FIRECRACKER_BIN` and `VAM_ROOTFS_PATH` are set, and
`VAMD_JAILER_BIN` while the jailer is on (`daemon.rs:252-264`). The error names every missing
variable (test `vm_node_names_every_missing_variable`). A process-mode node does not need them.

## Readiness and draining

`GET /v1/health` reports `SERVING` or `NOT_SERVING` (`api/mod.rs:382-393`); `GET /v1/node` reports
capacity and `draining` (`api/mod.rs:523-548`). On SIGTERM or Ctrl-C
`vamd` sets `draining`, after which mutating requests are refused and readiness is false
(`bin/vamd.rs:991-1015`, `api/mod.rs:340,383`).

## Restart

State lives in SQLite, so a restart keeps sessions, runs, approvals and threads. Startup
reconciliation matches the stored sessions to the processes found on the host (`reconcile.rs`).
A follow-up on a thread continues after a restart, and a task that was running when `vamd`
restarted survives: scenarios `follow-up-continues-after-vamd-restart` and
`work-survives-vamd-restart-mid-task`.

## Offline user commands

Two flags change a user from the host. Run them with `vamd` stopped:

- `vamd --reset-password <username>` sets a password (the new one comes from `VAMD_RESET_PASSWORD`; it is never logged). It takes a user id or a login name in any case.
- `vamd --rename-user <user_id> <new_username>` renames a user, checks the new name by the login-name rules, prints the old and new name and exits. It is the fix when two usernames differ only in letter case: until then `vamd` refuses to serve or `--init`, lists the clashing users with their ids, and exits 1. It works on a database that has clashes. See [Users and roles](/getting-started/users-and-roles/).

## Idle sessions

A session with no live run, no undecided approval and no activity for
`VAMD_SESSION_IDLE_TTL_SECS` is ended through the normal terminate path. The default is 86400
(24 h); `off` turns the sweep off with a warning; `0` or a non-number falls back to 24 h with a
warning (`daemon.rs:220-247`, `ttl.rs:1-19`). The clock is read from stored times, so a restart
does not reset it (test `sweep_ends_idle_sessions_once_and_survives_a_restart`).

## Example seeds

`VAMD_EXAMPLES_DIR` (older name `VAM_EXAMPLES_DIR`) names the directory the node seeds example
agents from (`manager.rs:176-180`).

## Settings that matter

| Setting | Effect | Code |
|---|---|---|
| `VAMD_SECRETS_MASTER_KEY` | Master key for stored secrets. | `secrets.rs:17` |
| `VAMD_RATE_LIMIT` and `VAMD_RATE_LIMIT_*` | API rate limits, on by default. See [Host API](/orchestrator/api/). | `daemon.rs:274-308` |
| `VAMD_SESSION_IDLE_TTL_SECS` | Idle session limit. | `daemon.rs:220-247` |
| `VAMD_SUSPEND`, `VAMD_SUSPEND_BETWEEN_RUNS`, `VAMD_SUSPEND_TTL_SECS`, `VAMD_SUSPEND_MAX_BYTES` | Suspend at park: `1` keeps a parked run's machine as an encrypted snapshot and resumes it on the decision (off by default); `VAMD_SUSPEND_BETWEEN_RUNS=1` also keeps a cleanly ended run's machine for the thread's next run (off by default until the memory erase hook); how long a snapshot is kept (default 86400 s); the node cap on all snapshots (default 20 GiB). See [Playbooks, gates and approvals](/runtime/workflow/). | `suspend.rs`, `bin/vamd.rs` |
| `VAMD_WARM_POOL` | The number of paused VMs of the default golden snapshot the node keeps ready for new runs. Default `0` (off); a value that is not a whole number is off. A pooled VM holds RAM and a slot and has no workspace or identity until a run takes it; sessions take its slot when the node is full. See [Cold start and the golden snapshot](/architecture/cold-start/#the-warm-pool). | `warm_pool.rs`, `bin/vamd.rs` |
| `VAMD_APP_DATA_MAX_BYTES`, `VAMD_APP_DATA_MAX_ENTRIES` | Limits for saving app data after one button press: default 268435456 bytes (256 MiB) and 10,000 entries across the session's data folders. Past either, or past 5 s of reading, the press is not durable and the last version stays. They don't bind the save at the end of a session. | `daemon.rs:113-130`, `app_data.rs` |
| `VAMD_APP_DATA_HISTORY_MAX_BYTES` | How large the history of one app's data may get before its oldest versions go. Default 2147483648 (2 GiB). The newest two versions always stay. See [What "deleted" means](/storage/deleting-app-data/). | `cleanup.rs` |
| `VAMD_MEMBER_DRAFT_AGENTS_MAX` | Most draft agents one member may own. Default 50. A value that is not a positive whole number keeps 50. A new draft past it is a 409; see [Member agents](/orchestrator/member-agents/). | `bin/vamd.rs:284-289`, `member_draft.rs:29-35` |
| `VAMD_MARKETPLACE_DOMAIN` / `--marketplace-domain` | The Squrell marketplace domain. Default `hub.squrell.cloud`; set it only on a staging node. Callers cannot create, publish, release or delete artifacts under it; only the catalog import writes it, from the preconfigured Squrell marketplace. Always returned as `marketplaceDomain` on `GET /v1/me`. | `daemon.rs:106-108`, `daemon.rs:310-322` |
| `VAMD_WEB_OAUTH_ORIGIN` | The one origin the web build signs in from (`https://app.example.com`, no path; `http` only on `localhost` or `127.0.0.1`). The member routes `POST /v1/mcp/oauth/register` and the code exchange accept the web callback `<origin>/oauth/callback` and no other web URL. Unset: the web callback is refused and only the desktop app's redirect URLs work. | `connector_client.rs` (`web_oauth_redirect_allowed`) |
| `VAMD_GIT_BIN` | Absolute path of the `git` binary vamd uses to read Git marketplaces (default: the first `git` on `PATH`). `git` is needed by marketplaces only: without it `GET /v1/marketplaces` reports `gitAvailable: false`, every read fails with a clear `lastError`, and nothing else is affected. vamd runs it with a cleared environment and an empty `HOME`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_TERMINAL_PROMPT=0`, hooks disabled, https only through a loopback guard proxy that dials public addresses on port 443 only, redirects off, no submodules, and it never checks anything out. The cache lives under `<state dir>/marketplaces/`. | `marketplace/mod.rs:67`, `marketplace/mod.rs:111` |
| `VAMD_MARKETPLACE_REFRESH_SECS` | How often each enabled marketplace is read on its own. Default 21600 (six hours); at least 300; `0` or `off` for on-demand only. Each marketplace keeps its own last-checked time and error. A read only reads: it never installs. | `marketplace/mod.rs:68`, `marketplace/mod.rs:82` |
| `VAMD_PRIVATE_MARKETPLACES` | `on` lets org admins add a private github.com repo as a marketplace, with an access key. Default `off`; any other value stops `vamd` at start. Needs Git 2.31 or newer. Turned off later, private marketplaces are paused: listed but not read, and installed agents go on working. Shown as `privateAllowed` on `GET /v1/marketplaces`. See [Use a private GitHub repo as a marketplace](/integrations/private-marketplaces/). | `marketplace/private.rs` |
| `VAMD_SQURELL_MARKETPLACE_INDEX_REF` | Staging nodes only. A branch name (`A-Za-z0-9._/-`, no `..`); the preconfigured Squrell marketplace then reads `marketplace.json` from that branch's head instead of the default branch. Artifacts are still installed only at the tags the index names, pinned and never followed. Unset reads the default branch. A bad name stops `vamd` at start; the value is logged at start and shown as `indexRef` on `GET /v1/marketplaces`. Added marketplaces cannot use it. | `marketplace/mod.rs`, `marketplace/fetch.rs` |

Process-guest builds (test only) add `VAMD_PROCESS_*` seams: `VAMD_PROCESS_CONNECTOR_ENDPOINTS` maps
connector endpoints to local mocks, and `VAMD_PROCESS_MARKETPLACE_URLS` maps a marketplace's https URL to a
local `file://` or loopback `http` repository (`process_mode.rs`). A default `vamd` refuses every `VAMD_PROCESS_*`
variable and has neither transport; the release gate checks both.

## Not proved here

Draining, and the refusal of mutating requests while draining, are read from the code; no
scenario or test drives them.
