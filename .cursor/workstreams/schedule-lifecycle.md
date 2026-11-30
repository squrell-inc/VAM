# Workstream: Schedule lifecycle

```yaml
status: active
slug: schedule-lifecycle
current_phase: 0   # W0 to W6 done on the lane (W4 removed by W6); release PR to main only on the owner's word
base_branch: feat/scheduler-lifecycle
wave_branches: feat/scheduler-lifecycle-wN-<slug>   # cut from the base; PRs target the base
design_docs:
  - design/schedule-lifecycle.md
  - docs/src/content/docs/hosted/schedule.md
  - docs/src/content/docs/hosted/triggered-runs.md
```

## Goal

A schedule's broker row, its grant and the app's view agree through create, run, revoke and delete.
Ids and versions are explicit; nothing is inferred from labels; old rows are never rewritten. Four
issues (A to D in `design/schedule-lifecycle.md`): a revoked grant leaves the broker row active (A),
the app's schedule dialog is a stub (B), no version is recorded for a scheduled run (C), the same
request in two workspaces collides (D).

## Out of scope

- Any backfill or rewrite of existing schedule rows (legacy rows keep legacy matching).
- Binding an agent version in the grant.
- Pushing revocations from `vamd` to brokers (the rejected alternative to the pull-based sweep).
- Squrell-App work (its own repo; AW1 and AW2 are listed in the design doc for ordering only).

## Locked decisions

Do not re-litigate without editing this list.

1. **Creation stays in chat.** Only the agent creates a schedule: `schedule_create` with `run`,
   approved on the in-chat tool-approval card. `work-outside-chat` decision 5 is unchanged. No
   user-direct broker route, no `user_tools` (brokers have no users and no API).
2. **Pull, not push.** `vamd` answers `HostedTriggerGateway.CheckRunGrants`; the broker sweeps every
   60 s and reconciles on list and get. An older `vamd` answering `UNIMPLEMENTED` turns the sweep off.
3. **Execution was never at risk.** The gateway already denies a revoked grant; the fix is state
   truth (revoked, disabled, no next fire, history kept).
4. **No version in the grant.** A fire records the resolved agent version and thread in new nullable
   fire columns; an upgrade or rollback moves the schedule at its next fire. A yanked pin makes the
   row `needs_attention`.
5. **Scope is the workspace.** Dedupe scope is the Space id, or `new`; the same scope and digest is
   `existing:true`; the same scope with another digest is `ALREADY_EXISTS` naming the first schedule;
   another scope is an independent schedule.
6. **Additive only.** Proto changes are additive (update the proto baseline); migrations are
   additive; a broker downgrade after them is refused (`StoreTooNew`) and the release notes say so.
7. **No legacy backfill.** Old rows are never rewritten.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|

### Phase 0 — Schedule lifecycle fixes

**Goal:** Fixes A to D land as waves on `feat/scheduler-lifecycle`, each turning its named scenarios green.  
**Depends on:** none  
**Plan:** approved (owner plan, 2026-11-30)  
**Exit:** the four scenarios `active` and green in process mode; existing schedule and trigger scenarios green unchanged; proto baseline updated; `scripts/ci/local.sh --fast --base origin/feat/scheduler-lifecycle`; one release PR to `main` only on the owner's word.

- [x] W0 spec: tracker, design doc, decision amendment, pending scenarios
- [x] W1 fix A
- [x] W2 fix D
- [x] W3 fix C
- [x] W4 fix B (removed by W6)
- [x] W5 docs, `main` merged once, release readiness
- [x] W6 remove the user-direct route (W4) and restore decision 5
- [x] W7 review fixes on the release PR

**Scenario delta**

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `revoked-grant-shows-the-schedule-revoked` | new | process | `schedule-broker` | A: revoked, disabled, no next fire |
| `revoked-schedule-keeps-its-history` | new | process | `schedule-broker` | A: fires kept, no later run |
| `scheduled-run-records-the-agent-version` | new | process | `schedule-broker` | C: version and thread per fire |
| `same-request-in-two-workspaces-makes-two-schedules` | new | process | `schedule-broker` | D: scope is the workspace |

**Waves** (model: Sonnet low by default)

| Wave | Items | Turns green | Repo | Model | Size, risk | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| 0 | tracker, design, decision 1, scenarios | none (pending, red for the right reason) | vam | Sonnet low | S, low | none | [x] | |
| 1 | fix A: `CheckRunGrants`, `grant_sweep`, `mark_grant_ended` | `revoked-grant-shows-the-schedule-revoked`, `revoked-schedule-keeps-its-history` | vam | Sonnet | M, low-med | 0 | [x] | |
| 2 | fix D: `GrantTarget.space_origin`, scoped dedupe migration | `same-request-in-two-workspaces-makes-two-schedules` | vam | Sonnet | M, medium | 0 | [x] | |
| 3 | fix C: per-fire version and thread columns | `scheduled-run-records-the-agent-version`, `revoked-schedule-keeps-its-history` | vam | Sonnet | S, low | 2 (migration order) | [x] | |
| 4 | fix B: user-direct Invoke (removed by W6) | none | vam | Sonnet medium | L, medium-high | 2, 3 | [x] | |
| 5 | docs, merge `main` once, CI full, release PR | all four | vam | Sonnet low | S | 1 to 4 | [x] | |
| 6 | remove W4: revert its merge, restore `work-outside-chat` decision 5, drop its scenario | none (main's chat-path schedule scenarios unchanged) | vam | Opus | S, low | 5 | [x] | 247 |

W1 and W2 run in parallel after W0. App waves (Squrell-App): AW1 can start now; AW2 after W4;
release VAM first.

**Open questions** (each with a default)

- Push instead of pull for A? Default: pull (decision 2).

**Phase close:** unit suites on the merged base; release PR on the owner's word.

## Explicitly later

- Immediate push of revocations (`OnRunGrantRevoked`) if a 60 s lag proves too slow.

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-11-30 | 0 | Tracker opened; wave 0 spec: design doc, decision 5 amendment, five scenarios pending. |
| 2026-11-30 | 0 | W1 (fix A): `CheckRunGrants` on the trigger gateway, broker `grant_sweep` and reconcile on list and get, `Store::mark_grant_ended`; `revoked-grant-shows-the-schedule-revoked` active and green. `revoked-schedule-keeps-its-history` stays pending: a completed one-off has already withdrawn its grant and records `accepted`, so its `when.6` and `then.1` need an owner decision (see the W1 PR). |
| 2026-11-30 | 0 | W2 (fix D) landed: `GrantTarget.space_origin` (field 9, the next free number), migration 3 (`scoped_request_id`, `target_scope`, `request_digest`, partial unique index), scoped replay in `schedule_create` (broker-side request digest; the grant's digest names a fresh thread id on every `thread: NEW`), the extra grant of a replay withdrawn at once; scenario `same-request-in-two-workspaces-makes-two-schedules` active and green; e2e `grant count` counts live grants, `revoke-grant` acts as the run's identity. |
| 2026-11-30 | 0 | W3 (fix C) landed: `GrantTarget.agent_version` (field 10, display only, not in the digest) and `RequestRunTriggerResponse.agent_version` (field 9); migration 4 adds nullable `fires.agent_version` and `fires.thread_id` (no backfill); `schedule_get` fires show `agentVersion` and `threadId`, `target.spaceAgentVersion` on new rows; a yanked pin is `DENIED AGENT_UNAVAILABLE`, so the row is `needs_attention` and the pin is not moved. `scheduled-run-records-the-agent-version` active and green (its schedule now runs in a NEW workspace: a run-now into the busy calling Space is QUEUED and a queued fire has no version yet). `revoked-schedule-keeps-its-history` active and green (monthly cron plus a run-now fire; `then.1` reads `accepted`, the recorded word, not `started`). |
| 2026-11-30 | 0 | W4 (fix B) landed: `RunRequestPermission.user_tools` (field 7, subset gate: never added by a presented manifest); `POST /v1/brokers/{id}/tools/{tool}:invoke` for a user session only (key, App key and `broker:` holder refused), `Idempotency-Key` required and replayed (24 h, per user, broker and tool), `grants::check_call` and `mint` with run-less `CallFacts` (workspace mode ID with an `sp_` id, thread ID or NEW, agent required and the Space's own); answer `{tool, brokerId, item, resolved}`; `target.spaceId` and `target.threadId` on new schedule rows; `ApiKeyRecord.target_thread_id` (17) and `target_agent_urn` (18). `schedule-made-by-the-user-runs-in-the-chosen-workspace` active and green: request shape `workspace: { mode: ID, id }`, the missing write_file mock rules added, `{{var}}` placeholders expanded in `grant` and `receipt` fields, `target` built from the grant row's id fields and `receipt.run` read beside the receipt (spaceId, threadId from the run's status, agentVersion from the receipt's pin) by the runner; no `then` edited. |
| 2026-11-30 | 0 | W5 (release readiness): `origin/main` merged into the lane once (merge commit, no conflicts in text); no proto field or broker migration number collided (ours stay `space_origin` 9, `agent_version` 10 and 9, `user_tools` 7, `target_thread_id` 17, `target_agent_urn` 18; migrations 3 and 4); `proto/vam/v1/baseline/vam_descriptor.bin` regenerated on the merged tree; docs checked against the final behaviour. Release notes are in the W5 PR. W0 to W5 done; the release PR to `main` waits for the owner. |
| 2026-11-30 | 0 | W6: W4 removed. It added a user-direct broker route and amended `work-outside-chat` decision 5, against the HSP design (brokers have no users and no API; users reach brokers only through approved agent tool calls). Merge reverted, decision 5 restored to `main`'s text, its scenario deleted, proto baseline regenerated. Creation stays in chat. |
| 2026-11-30 | 0 | W7 (release review): the sweep walks the table with a cursor, 500 rows per pass; a create replay revokes only its own extra grant; a grant end settles a waiting BUSY retry `denied`; `enabledOnly` applies to the read check; the request digest hashes the trimmed title; docs on the shared NEW scope and on `UNSPECIFIED`; two scenario checks tightened (no empty `agentVersion`; the grant-version check `/v1/keys` cannot see removed) and one window widened to 30 s. Run-now ledger rows keyed by second (pre-existing key) left for later. The sweep now runs in its own task, one at a time. |
