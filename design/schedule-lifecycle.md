# Schedule lifecycle

Built on the lane (W0 to W5, 2026-11-30); ships on the release to `main`, then this doc is deleted. Tracker: `.cursor/workstreams/schedule-lifecycle.md`. What the node does
today is in `docs/src/content/docs/hosted/schedule.md` and `hosted/triggered-runs.md`.

## Problem

A schedule lives in three places: the broker's row, the run grant in `vamd`, and the app's view.
They drift apart after create, revoke and replay. Goal: they agree through create, run, revoke and
delete; ids and versions are explicit; nothing is inferred from labels; old rows are never rewritten.

## Issues

**A. Revoke leaves the broker row active.** `revoke_key` (`vam-orchestrator` `api/mod.rs`) only
discards queued fires. The broker row stays `active` until a fire is denied (`vam-schedule`
`fire.rs`). Execution is already blocked at the gateway (`gateway.rs`, the grant checks), so this
is state truth, not security.

**B. The app's schedule dialog is a stub.** `put_schedule` (`vamd.rs`) echoes its input;
`createSchedule` writes in-memory records; the modal gets display names with "main" and "default"
fallbacks; the list splits a label on " / " and matches by substring.

**C. No version binding.** Grants bind Space, thread and agent, never a version, and a run start
follows the Space pin. Nothing records which version a scheduled run used.

**D. Duplicate scope.** The only dedupe is `UNIQUE(owner, creator agent, client_request_id)`. A
replay returns the old row (`existing:true`) and revokes the new grant, even when the new request
names another workspace.

## Target flow

1. **Create.** The user (app) or the agent (tool) asks for a schedule with an explicit workspace
   (`sp_` id or NEW), thread (`th_` id or NEW) and agent urn. The grant is minted once, bound to
   that target. `target_json` gains `spaceId`, `threadId`, `agentUrn`, `spaceAgentVersion` on new
   rows only; `ApiKeyRecord` gains additive `target_thread_id` and `target_agent_urn`.
2. **Dedupe.** Scope is the Space id, or `new`. Same scope and digest: `existing:true`. Same scope,
   different digest: distinct `ALREADY_EXISTS` naming the first schedule. Different scope: an
   independent schedule. `GrantTarget.space_origin` (UNSPECIFIED, EXISTING, CREATED) carries the
   origin; additive migration with `scoped_request_id`, `target_scope` and a partial unique index;
   new rows leave `client_request_id` NULL. Legacy rows keep legacy matching only when the stored
   label equals the new target.
3. **Fire.** Each fire records the resolved agent version and thread in new nullable fire columns.
   An upgrade or rollback moves the schedule at its next fire, visible in the ledger. A yanked pin
   makes the row `needs_attention`. The pin is shown at creation as display only.
4. **Revoke or expire.** New RPC `HostedTriggerGateway.CheckRunGrants`. The broker runs
   `grant_sweep` every 60 s and reconciles on list and get. `Store::mark_grant_ended` sets state
   `revoked` or `expired`, `enabled=0`, `next_fire_at` NULL and keeps the fires. An older `vamd`
   answering `UNIMPLEMENTED` turns the sweep off.
5. **Delete.** Unchanged: delete revokes the grant.

### Alternatives

| Issue | Chosen | Rejected | Why |
|---|---|---|---|
| A | Pull (`CheckRunGrants`, sweep, reconcile on read) | `vamd` pushes `OnRunGrantRevoked` | Push is immediate but every broker must implement it and a down broker loses the push. |
| B | User-direct broker Invoke | The app asks the agent in chat to call `schedule_create` | Chat adds no surface but the result depends on the model. |
| C | Record the version per fire | Pin in the grant, deny on mismatch | Breaks every schedule on each upgrade. |
| D | Scope by workspace | Always refuse a different target | Fails the independence check. |

## User-direct Invoke and the amendment to locked decision 5

`work-outside-chat` locked decision 5 reads: grants are issued only on `Invoke` of a tool in the
approved `run_request_permission.grant_tools`, after the permission decision, and only when the
arguments carry `run`.

**Amendment (this design, tracker decision 1).** A tool that a broker manifest lists in a new
`user_tools` list may also be invoked directly by an authenticated user session:

- Route: `POST /v1/brokers/{id}/tools/{tool}:invoke`, `Idempotency-Key` required.
- Auth: an authenticated user session only. Never a `broker:` holder, never another holder's key.
  A tool not in `user_tools` is refused.
- Decision: the user's own request is the permission decision. `grants::check_call` and `mint` are
  reused with run-less facts (no run exists), so the same checks apply: `grant_tools` membership,
  `max_active_grants_per_user`, expiry cap and the Space, thread and agent resolution. The loop guard
  and the shared-App check read a run, so they are skipped for that reason alone.
- Arguments: workspace must be mode `ID` with an `sp_` id the caller owns (SAME has no calling place;
  NEW is not offered), thread a `th_` id of it or NEW, agent urn required and the Space's own.
- Unchanged: a grant is never minted outside an Invoke; a failed broker Invoke revokes the grant
  just minted; the agent path (permission card, then Invoke) is as before.

The text of decision 5 is amended in `.cursor/workstreams/work-outside-chat.md`, and the amendment
is locked decision 1 of the `schedule-lifecycle` tracker.

## Compatibility

- Proto changes are additive only; update the proto baseline.
- New broker with an old `vamd`: no sweep, legacy scope, no versions.
- A broker downgrade after the new migrations is refused (`StoreTooNew`); the release notes say so.
- No backfill: legacy rows are never rewritten.

## Scenarios

Written `pending` in wave 0, one per check; the build waves turn them green and never edit a `then`.

| Scenario | Wave | Acceptance check |
|---|---|---|
| `revoked-grant-shows-the-schedule-revoked` | 1 | `schedule_get` shows revoked, disabled, no next fire (at once on read, within 60 s without); no later run; queued fire discarded |
| `revoked-schedule-keeps-its-history` | 1 | the earlier fires stay listed after revoke |
| `same-request-in-two-workspaces-makes-two-schedules` | 2 | two schedules; revoking one leaves the other firing; a same-scope retry is `existing:true` |
| `scheduled-run-records-the-agent-version` | 3 | the ledger records the version and thread; the grant binds none |
| `schedule-made-by-the-user-runs-in-the-chosen-workspace` | 4 | the stored target and a test run resolve to the chosen workspace and version |

## Waves and ordering

W0 spec (this). W1 (A) and W2 (D) in parallel after W0. W3 (C) after W2 for migration order. W4 (B)
after W2 and W3 (new grant-minting surface, the largest and riskiest). W5 docs, merge `main` once,
CI full, release PR. App work follows VAM: AW1 (remove the in-memory create, pass real ids, filter by
exact id) can start now; AW2 (create command, confirmation, per-fire version) after W4. Release VAM first.
