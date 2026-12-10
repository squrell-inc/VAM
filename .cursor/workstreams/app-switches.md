# Workstream: App switches

```yaml
status: active
slug: app-switches
current_phase: AS3 build
branch: feat/app-switches
design_docs:
  - design/app-switches.md            # approved 2026-12-10 (coordinator, harness delegation)
specs:
  - spec/features/app-switches/1-switches-record.md   # AS1, approved 2026-12-10 (AS-R1 to AS-R15)
  - spec/features/app-switches/2-switches-on-runs.md  # AS2, approved 2026-12-10 (AS-R16 to AS-R33)
  - spec/features/app-switches/3-sdk-0-2-0.md         # AS3, approved 2026-12-10 (AS-R34 to AS-R38)
```

## Goal

A shared App's owner picks what the agent may do (switches, presets fill them), runs narrow it
with `inputs.surface`, vamd enforces it as forbids in the App gate, and SDK 0.2.0 exposes it.
Done means AS1 to AS3 are released to `main` with their scenarios active and green.

## Out of scope

- Later-list switches (`web`, `schedules`, `fix_cards`, `background`), show `streaming`, `files`,
  `progress`; page reads for App keys; a history route;
  a Squrell App switch screen; an owner-side SDK helper.

## Locked decisions

Do not re-litigate without editing this list.

1. Switches only remove power; presets only fill switches; Cedar is never loosened.
2. Routes `GET` / `PUT /v1/apps/{id}/surface` (A1); App key reads only and narrows only (A6).
3. Default for a shared App with nothing set, existing Apps included: the answer preset (A3).
4. `approvals: owner | deny` (A4); prod App switches change only through an org admin (A5).
5. App keys may not send raw `inputs.harness` (A2); switches ship without a benchmark row (A6).
6. Memory switch `off | read | read_write` (read_write added on Roshan's pick, 2026-12-10), enforced in the memory offer plus a `remember` forbid for `off` and `read` (N1).

## Phases

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| AS1 | Switches record, presets, GET/PUT, App key read, CLI | S–M | nothing | verified, merged into lane (PR 395) |
| AS2 | Switches enforced on runs, note, receipt, raw harness refused | M | AS1 | verified, merged into lane (PR 399); memory read_write + tools tightening approved by Roshan |
| AS3 | SDK 0.2.0 | S | AS2 | built, PR open |

### Phase AS1 — Switches record and routes

**Spec:** `spec/features/app-switches/1-switches-record.md` (AS-R1 to AS-R15).
**Exit:** the six scenarios `active` and green; the four unit tests green; every AS-R1..R15 `Status: met`.

#### Code map (VAM `main` 0ae71a9)

- Store: `crates/vam-orchestrator/src/apps.rs` — schema `initialize_schema:56` (add `app_surfaces`
  next to `app_limits:75`), stage column `:92`, `set_app_limit:413` (owner/admin/prod/deactivated
  pattern to copy), `latest_limit_in`, `get_app_in:179`.
- Routes: `crates/vam-orchestrator/src/api/apps.rs` router `:28-55`, limit handlers `:239-314`
  (`ensure_ready`, `pdp.authorize(.., SCOPE)`, `json_ok`, `bad`).
- App key allowlist: `crates/vam-orchestrator/src/api/auth.rs:156` (`[Row; 11]` → 12, add
  `GET /v1/apps/{own}/surface`).
- Audit: `workflow.rs` `record_audit_event` (as the limit change does).
- Pinned agent's tools for `unknownTools`: the agent version spec the App pins (`app.agent_urn`,
  `agent_version`) via the catalog store; names compared to its declared tools.
- New module `crates/vam-orchestrator/src/app_surface.rs`: switch types, presets, parse/validate,
  canonical JSON + digest (no run effects; AS2 reuses it).
- CLI: `crates/vam-cli/src/cmd/apps.rs` (`Limit` subcommand `:39`, `LimitCmd:148`) → add `Surface`.
- openapi: `docs/api/openapi.yaml` next to `/v1/apps/{id}/limit:4967` (`AppSurface`,
  `PutAppSurfaceRequest`, `PutAppSurfaceResponse`).

#### Scenario delta

All new, `needs: process`, mock model.

| Scenario | Requirements |
|---|---|
| `an-owner-sets-app-switches-and-the-app-key-reads-them` | AS-R3, R6, R12 |
| `a-shared-app-with-nothing-set-reads-as-answer-only` | AS-R4 |
| `app-switches-are-refused-for-personal-apps-and-other-owners` | AS-R5, R11 |
| `bad-app-switches-are-refused-and-nothing-is-saved` | AS-R7, R8, R9 |
| `only-an-admin-changes-a-prod-apps-switches-and-an-app-key-never-can` | AS-R10 |
| `an-owner-sets-app-switches-from-the-cli` | AS-R15 |

#### Waves (one PR, to save CI runs, as MR2 did)

| Wave | Builds | Requirements | Model | CI line |
|---|---|---|---|---|
| W0 (first commit) | Six scenarios as `pending`, `expectFail` product | — | Opus (this thread) | in the W1 PR |
| W1 (same PR) | `app_surface.rs`, table, store fns, GET/PUT, allowlist row, audit, CLI `vam apps surface`, openapi; scenarios flipped `active`; spec `Status: met` | AS-R1..R15 | Opus (this thread) | `CI: scenarios=<the six> tests=workspace` |

Review: read-only spec reviewer on Sonnet high (auth: App key allowlist, admin/prod rule).
Budget: one PR, at most two fix cycles.

#### Spec changes (class A, in the AS1 PR)

- AS-R5: another App's key gets the allowlist's 403, not 404 (every App route answers so).
- AS-R11: a deactivated App is 409, as the App limit (approved default 1).
- AS-R13: the audit event is proven by review (the ledger is not in memory in unit tests); the
  App limit itself writes no audit event, so the "as the limit does" wording is dropped.
- AS-R15: the CLI is `vam apps surface`, the existing `vam apps` command.

#### Open questions (defaults)

1. PUT on a deactivated App: **409 as the limit does** (class A addition to AS-R11, noted in the PR).
2. `unknownTools` when the pinned agent declares no tools list: **every listed name is unknown**.

## Progress log

| Date | What | Scoreboard |
|---|---|---|
| 2026-12-10 | Design, AS1-AS3 specs approved and committed | — |
| 2026-12-10 | AS1 built in one PR (W0 scenarios, then code) | 6/6 scenarios green locally, 41 unit tests, 0 fix cycles; one W0 scenario corrected before merge (the plain agent offers no `kb.search`) |
| 2026-12-10 | AS2 built in one PR | 8/8 new scenarios green; 3 old approval scenarios get a setup step (agent preset); 2 old memory scenarios wait on the read_write choice |
| 2026-12-10 | AS2 merged (PR 399, one CI run plus a fmt fix); AS3 built in one PR | SDK 21 unit tests, 2 SDK scenarios green locally |
