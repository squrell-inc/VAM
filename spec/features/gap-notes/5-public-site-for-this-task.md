---
feature: gap-notes
code: GN
lane: feat/gap-notes (VAM; no Squrell-App change expected, see question 8)
phase: GN5
title: Any public site, for this task only (harness H7)
status: shipped
shipped: 2026-12-11
approved_by: Roshan (decision cards, 2026-12-11 09:04Z; taskHosts approved on its own card)
approved_at: 2026-12-11
design: design/gap-notes.md (section 3 `session_egress_allows`, 4 "Fix card for any public site, for this task (GN5, H7)", 5 GN5 bullet, 6 row "GN5 session ends before the admin answers", 7 row "Self-aware: ALLOW_HOST only for declared hosts", 8 row GN5, 9 question 7)
tracker: .cursor/workstreams/gap-notes.md
new_routes: []
changed_routes:
  - GET /v1/runs/{id}/receipt  # new key `taskHosts` in the signed receipt (question 5, approved by Roshan 2026-12-11)
  - POST /v1/approvals/{id}/decide  # refuses every caller for a task-only park (question 6, behaviour only, no new field)
locked_decisions_relied_on:
  - Harness decision 6, never loosen security beyond what a person approves: an org admin approves each host, for one task; an explicit agent rule, an App limit and the platform IP floor still win.
  - H7 (approved by Roshan in the harness plan) and design question 7: org admins only approve, per task.
  - Self-aware S3 (`change_proposal.rs`): the host checks every proposal again and writes every card line except the agent's labelled `reason`; declared hosts keep today's lasting path, unchanged.
  - Typed denials and the egress gate (`brokers.rs` `SessionEgressAuthorizer`, `vam-network` `BrokerGate`): DNS and the IP floor run before the authorizer, and the dial goes to the pinned address.
  - Change-request queue (`api/change_requests.rs`, `denial_fix.rs`): one queue, decided through `POST /v1/change-requests/{id}/decide`; `may_decide` lets only `users:admin` see and decide rows routed `org_admin`; `HOST_REQUESTS_PER_DAY` caps host asks per requester and agent.
  - GN1: a refused host still writes its `EGRESS_RULE` gap note; GN5 changes no gap-note row.
---

# GN5: Any public site, for this task only

Notes: line numbers are VAM `feat/gap-notes` at `53a56b96`.

## Intent

Today `propose_change {change: ALLOW_HOST}` accepts only hosts the agent's skills declare
(`change_proposal.rs` `check_declared`, line 134), so an agent that needs a public site its skills
never named has no way to ask. After GN5 the agent may propose any public host name. vamd checks
the name on the host, refuses private and internal names with `invalid_target`, and sends a
**this task only** card to the org admins (never the member). The run waits. When an org admin
approves in Change requests, vamd adds the host to `session_egress_allows` for this run's session,
the egress gate lets the session reach that one host, and the allow is dropped when the run or
its session ends. Nothing is written to the agent's permissions.

## How it is wired (copy of existing patterns)

| Piece | Pattern copied | Where |
|---|---|---|
| Public-name check | `check_public_dns_host` and `INTERNAL_SUFFIXES` (connector listings) | `vam-spec/src/connector_listing.rs` lines 100, 168 |
| Branch for undeclared hosts | `check_declared` "ALLOW_HOST" arm, then `plan` | `change_proposal.rs` lines 134, 927 |
| Park the call, store the row | `gate_propose_change` (`register_hitl_suspend_custom`, `insert_change_proposal`) | `security.rs` line 2909; `change_proposal.rs` line 462 |
| Card text, host-written | `template` / `card_for` | `change_proposal.rs` lines 890, 921 |
| Route to org admins and notify | `routed_to = 'org_admin'`, `raise_change_requested`, `fix_recipients(OrgAdmin)` | `notifications.rs` line 1054; `denials.rs` line 1260 |
| Decide | `decide_queued_change` (claim `deciding`, settle, `raise_change_decided`) | `change_proposal.rs` line 735; `api/change_requests.rs` line 161 |
| Answer the parked agent | `replace_stored_answer` and the resume after a decided approval | `change_proposal.rs` line 495; `api/decide.rs` |
| Egress check | `SessionEgressAuthorizer::authorize` (Cedar, then App limit) | `brokers.rs` line 1685; used by the guest proxy (`broker.rs` line 613) and `web_admission.rs` line 324 |
| Rate limit | `HOST_REQUESTS_PER_DAY`, `sent_host_fixes`; `check_proposal_limits` | `denial_fix.rs` lines 40, 246; `change_proposal.rs` line 387 |
| Run end, in the terminal transaction | `update_run_state` terminal branch (`resolve_for_run`, `hook_context::delete_row`) | `catalog.rs` about line 2274 |
| Session end | `handle_terminate_session` (sets `TERMINATED`, `clear_session_ca`) | `manager.rs` line 2256 |
| Restart sweep | `run_startup_reconciliation` (`host_session::purge_leftovers`) | `reconcile.rs` line 107 |
| Receipt key, left out when empty | `put(...)` of an optional section | `receipt.rs` `build`, line 990 |

## Security model

- **Who approves.** Only a caller with `users:admin` (org admins and the operator). The row is
  routed `org_admin`, so `may_decide` hides it from everyone else and the decide route answers 404.
  The member who ran the task never gets an Approve button: the parked approval is decided only
  from the queue.
- **What is allowed.** One exact host name, lower case, no trailing dot. No wildcard, no
  subdomains, no port, no path, no IP literal. `a.example.com` does not allow `b.a.example.com`.
- **For how long.** Keyed to the run's session. Dropped when the run that asked reaches a terminal
  state, when the session ends, and, for a session that is dead when vamd starts, at start.
- **What still wins.** The gate checks the allow only where the agent's own rules refuse by
  default (Cedar decided with no rule, or with `internet:*`). An explicit agent rule that names
  the host (`*.pastebin.com` deny), an App limit or App switch forbid, an app session's
  deny-all, and a legacy (non-permissions) session are never widened. DNS, the platform IP floor
  (`is_ip_denied`) and the pinned dial run before the authorizer, as today, so a name that resolves
  to a private or metadata address, or rebinds to one, is still refused.
- **Secrets.** A task allow never lets a secret reach a host outside that secret's own
  `allowedDestinations` (secret injection is a separate check, unchanged).
- **The card names the risk.** Title, effect and risk are host text. The agent's `reason` stays
  labelled as its words, plain text, no links, as today.

## Out of scope

- The typed denial's fix card (`vam.fix`, `denial_fix.rs`): a refused host still offers the
  agent owner's lasting `ALLOW_HOST`. GN5 changes only `propose_change`.
- Any new route, proto message, `PROPOSE_CHANGES` value or `propose_change` argument. The host
  decides "this task only" itself: an undeclared public host is always task-only.
- Wildcards, ports, or more than one host per proposal.
- Turning `human.proposeChange` on for any profile or App.
- A task-only allow that outlives its run (a later run in the same thread asks again).

## Allowed routes

`POST /v1/change-requests/{id}/decide` and `GET /v1/change-requests` (existing, unchanged
shapes). `GET /v1/runs/{id}/receipt` gains one optional key (question 5).
`POST /v1/approvals/{id}/decide` refuses task-only parks (question 6).

## Requirements

**GN-R55.** WHEN `propose_change` names `ALLOW_HOST` with a target that is not a host the agent's skills declare, THE SYSTEM SHALL check the normalized target (trimmed, lower case, trailing dot removed) with `vam_spec::connector_listing::check_public_dns_host`: at least two labels of letters, digits and `-`, at most 253 bytes, a last label that is not all digits, no `*`, `:`, `/`, `[` or `@`, not `localhost`, and no suffix in `INTERNAL_SUFFIXES` (`.localhost`, `.local`, `.localdomain`, `.internal`, `.intranet`, `.corp`, `.home`, `.lan`, `.private`, `.svc`, `.home.arpa`); a name that fails SHALL get the tool error "propose_change: invalid_target: '<target>' is not a public site name, so it cannot be proposed." and no card, row, approval or notification is made.
Proves: a-task-only-site-must-be-a-public-name (new); unit test `task_host_must_be_a_public_name` in `change_proposal.rs` (`localhost`, `10.0.0.5`, `0x7f.1`, `[::1]`, `printer.local`, `db.internal`, `*.example.com`, `example.com:8443`, `a/b`, a 254-byte name; `portal.vendor.com` and `xn--bcher-kva.example` pass).
Status: met

**GN-R56.** WHEN the target is a host the agent's skills declare, THE SYSTEM SHALL keep today's path unchanged (a card to the member, a lasting draft rule on approval); WHEN it is an undeclared public name, THE SYSTEM SHALL treat the proposal as **this task only**, and only for a permissions-mode session that is not an app session (`session_origin` `app`); any other session SHALL get "propose_change: a site for this task can only be asked in an agent's own chat." and no card.
Proves: proposal-for-a-released-agent-says-when-it-takes-effect (existing, still passes); a-task-only-site-is-allowed-by-an-org-admin-for-this-task (new); unit test `declared_hosts_keep_the_lasting_path`; unit test `a_task_only_ask_is_refused_for_app_legacy_and_permissionless_sessions` in `outbox/tests.rs` (App, legacy and no-permissions sessions get the text and no row).
Status: met

**GN-R57.** WHEN a task-only proposal names a host the session can already reach (`SessionEgressAuthorizer::authorize` answers Allow) THE SYSTEM SHALL answer "propose_change: this agent can already reach '<host>'; nothing to ask." with no card; and WHEN the refusal comes from an explicit rule that names the host, an App limit or App switch, THE SYSTEM SHALL answer "propose_change: a rule refuses '<host>' for this agent, and a task-only allow cannot override it." with no card.
Proves: a-task-only-ask-for-a-reachable-site-makes-no-card (new, `agent-with-shell`, whose internet default allows `example.com`); an-explicit-deny-beats-a-task-only-allow (new); unit test `a_task_only_ask_for_a_host_an_app_limit_forbids_says_a_rule_refuses` in `outbox/tests.rs` (an App limit on the host: the text and no row).
Status: met

**GN-R58.** WHEN a task-only proposal passes its checks, THE SYSTEM SHALL store one `change_proposals` row with `routed_to` `org_admin`, `source` `proposal`, `session_id` the run's session, and a new internal column `scope` `task` (default `lasting` for every other row, not served by any route), notify only the org admins (`fix_recipients(OrgAdmin)`, never the requester), and build the card from host text: title "Allow this agent to reach <host> for this task only", effect "This agent will reach this site until the task ends. Nothing is saved to its permissions.", risk `high`.
Proves: a-task-only-site-is-allowed-by-an-org-admin-for-this-task (admin's `GET /v1/change-requests` row has `routedTo` `org_admin` and `card.title` containing "for this task only"; the member's list, also with `scope=mine`, lacks it); unit test `task_card_names_the_risk`.
Status: met

**GN-R59.** WHEN a task-only proposal is stored, THE SYSTEM SHALL park the call as today (approval of kind `change_proposal`, the HITL timeout) so the run waits, and SHALL make that approval decidable only through the change-requests queue: no member's approvals list offers it, and `POST /v1/approvals/{id}/decide` SHALL answer 403 "An org admin decides this in Change requests." for every caller.
Proves: a-task-only-site-is-allowed-by-an-org-admin-for-this-task (member's approvals list lacks it; member's change-requests decide gets 404); unit test `a_task_only_park_is_not_listed_and_cannot_be_decided_from_approvals` (not listed; decide answers 403 for a member and for an admin).
Status: met

**GN-R60.** WHEN a caller with `users:admin` approves a pending task-only row through `POST /v1/change-requests/{id}/decide` while its run's approval is still open, THE SYSTEM SHALL, after claiming the row: insert (`session_id`, `host`, `decided_by`, `created_at`) into `session_egress_allows` (`UNIQUE(session_id, host)`), set the row `approved`, write no agent permission or draft, settle the parked approval with the host answer `{"outcome": "allowed_for_task", "change": "ALLOW_HOST", "target": "<host>", "note": "An org admin allowed this site until the task ends. Try it again now."}` and resume the run; a caller without `users:admin` SHALL get 404, as today.
Proves: a-task-only-site-is-allowed-by-an-org-admin-for-this-task (tool result contains `allowed_for_task`; then `egress.decided` ALLOW for the host); unit test `approving_a_task_row_writes_no_draft`.
Status: met

**GN-R61.** WHEN an org admin refuses a task-only row, THE SYSTEM SHALL set it `refused`, write no allow, settle the parked approval with today's refused answer and resume the run; the 24-hour cooldown for the same host in the thread (`PROPOSAL_COOLDOWN_SECS`) SHALL apply as today.
Proves: unit test `refusing_a_task_row_allows_nothing_and_starts_the_cooldown`.
Status: met

**GN-R62.** WHEN the egress gate asks `SessionEgressAuthorizer::authorize` about a host (guest proxy on ports 54 and 55, and host-side `web_fetch` admission), THE SYSTEM SHALL answer Allow with rule `task-only allow (org admin)` only when Cedar denied by default (deciding rule empty or `internet:*`), the session is a permissions-mode, non-app session, no App limit or switch forbids the host, and `session_egress_allows` holds that exact host for the session; the allow SHALL take effect on the next connection without restarting the session, and in every other case the answer SHALL be what it is today (an explicit deny rule, App limit, deny-all or legacy policy wins).
Proves: a-task-only-site-is-allowed-by-an-org-admin-for-this-task (`egress.decided` for `oversize.e2e.test`: DENY before, ALLOW after with `policyId` containing "task-only allow"); an-explicit-deny-beats-a-task-only-allow (new); unit test `explicit_deny_and_app_limit_beat_a_task_allow` and `a_task_allow_is_one_exact_host` in `brokers.rs`.
Status: met

**GN-R63.** WHEN a task-only allow exists, THE SYSTEM SHALL still run DNS, the platform IP floor and the pinned dial before the authorizer, so a host that resolves (or rebinds) to a protected address is refused with rule `platform ip floor`, and SHALL never let a session secret reach a host outside that secret's `allowedDestinations`.
Proves: unit test `platform_ip_floor_runs_before_and_without_the_authorizer` (existing, `broker.rs` line 2555, still passes); unit test `a_task_allow_does_not_widen_secret_destinations` (new).
Status: met

**GN-R64.** WHEN the run that asked reaches a terminal state, THE SYSTEM SHALL, in the same transaction as the terminal state, delete that run's task-only allows from `session_egress_allows` and close its pending task-only rows as `failed` with `decidedBy` empty and `decisionReason` "The task ended before an org admin answered, so nothing was allowed."; WHEN the session ends (`handle_terminate_session` reaches `TERMINATED`, or the session is `FAILED`), THE SYSTEM SHALL delete every allow of that session.
Proves: a-task-only-ask-closes-when-the-task-ends (new); a-task-only-site-is-allowed-by-an-org-admin-for-this-task (a second run of the same agent gets DENY for the host); unit test `run_end_drops_task_allows_and_closes_pending_rows`.
Status: met

**GN-R65.** WHEN vamd starts, THE SYSTEM SHALL delete the allows whose session is `TERMINATED`, `FAILED` or missing, and close any pending task-only row whose run is terminal or whose session is gone, as in GN-R64, before any session is served.
Proves: unit test `startup_drops_allows_of_dead_sessions` in `reconcile.rs`; a-task-only-ask-closes-when-the-task-ends (`restart-vamd` step, the closed row stays closed).
Status: met

**GN-R66.** WHEN an org admin decides a task-only row that is no longer `pending`, or whose parked approval is closed (timed out, stopped, run ended), THE SYSTEM SHALL answer 409 "change request '<id>' is already decided" and write no allow.
Proves: a-task-only-ask-closes-when-the-task-ends (admin decide after the stop gets 409); unit test `approving_a_task_row_that_cannot_settle_answers_conflict_and_writes_no_allow` in `decide.rs` (the approval settles, the row cannot: Conflict, no allow).
Status: met

**GN-R67.** WHEN a task-only proposal is checked, THE SYSTEM SHALL apply today's limits: at most `MAX_PROPOSALS_PER_RUN` (3) proposals per run, none while the same host waits in the run or thread, none in the cooldown after a refusal, and at most `HOST_REQUESTS_PER_DAY` (10) `ALLOW_HOST` rows sent to someone per requester and agent in 24 hours, counting task-only proposals and denial-card asks together; past a limit the tool error SHALL start "propose_change: rate limited" and nothing is stored.
Proves: proposals-stop-at-the-run-limit (existing, still passes); unit test `task_host_asks_share_the_daily_host_cap`.
Status: met

**GN-R68.** WHEN a run's receipt is issued and the run had approved task-only rows, THE SYSTEM SHALL list them in the signed host tier as `taskHosts: [{"host": "<host>", "decidedBy": "<user id>"}]`, sorted by host, read from the approved `change_proposals` rows (so a dropped allow is still listed); a run with none SHALL have no `taskHosts` key, so older receipts and their digests do not change.
Proves: a-task-only-site-is-allowed-by-an-org-admin-for-this-task (`expect: receipt` has `taskHosts.0.host` `oversize.e2e.test`); unit test `receipt_lists_task_hosts_only_when_present`.
Status: met

## Scenarios (`e2e/scenarios/`, all `needs: process`, `status: pending`)

The fixture host `oversize.e2e.test` (process node only) is pinned to a loopback origin, skips DNS
and the IP floor, and the authorizer still decides it, so it shows DENY then ALLOW without a real
site. `.test` is not an internal suffix, so it passes GN-R55. Gotcha: `agent-with-shell` has
internet allowed by default, so a task-only ask needs `agent-with-shell-and-no-internet`
(internet default deny); the shared-App piece `shared-app-shell-no-internet` exists for an App
run and must get the GN-R56 refusal. The shell asks the proxy with `nc` as
`egress-refuses-an-ungranted-host` does; the scenarios judge `egress.decided`, not the body.

| Scenario | Shape |
|---|---|
| `a-task-only-site-is-allowed-by-an-org-admin-for-this-task` (new) | Member chats with `agent-with-shell-and-no-internet`, `harness.human.proposeChange` on. Mock: shell asks `oversize.e2e.test` (DENY), then `propose_change {ALLOW_HOST, oversize.e2e.test}`. Approval pending; member's approvals decide 403; member's change-requests list lacks it and decide 404; admin's list has `routedTo: org_admin`, title "for this task only"; admin approves (200, `approved`). Tool result has `allowed_for_task`; shell asks again: `egress.decided` ALLOW, `policyId` contains "task-only allow". Run succeeds; receipt `taskHosts.0.host` is the host. A second chat run: DENY again. |
| `a-task-only-site-must-be-a-public-name` (new) | Same agent; `propose_change {ALLOW_HOST, metadata.google.internal}`: tool result contains `invalid_target`; admin's `GET /v1/change-requests?state=all` lacks it; no approval. |
| `a-task-only-ask-for-a-reachable-site-makes-no-card` (new) | `agent-with-shell` (internet allowed): `propose_change {ALLOW_HOST, example.com}` answers "can already reach"; no approval, no row. |
| `an-explicit-deny-beats-a-task-only-allow` (new) | New world piece `agent-with-shell-denying-the-fixture-host` (internet default deny, rule `oversize.e2e.test` deny): the proposal answers "a rule refuses"; no row; the shell's ask is DENY with the rule named. |
| `a-task-only-ask-closes-when-the-task-ends` (new) | Task-only proposal parked; `stop: { of: 0 }`; admin `?state=all` row is `failed` with the "task ended" reason; admin decide 409; `restart-vamd`; row still `failed`. |
| `proposal-for-an-undeclared-host-is-refused` (changed) | Its target `evil.example` is now a valid task-only ask, so the target becomes `printer.local` and it expects `invalid_target` (spec change below). |

CI: scenarios=a-task-only-site-is-allowed-by-an-org-admin-for-this-task,a-task-only-site-must-be-a-public-name,a-task-only-ask-for-a-reachable-site-makes-no-card,an-explicit-deny-beats-a-task-only-allow,a-task-only-ask-closes-when-the-task-ends,proposal-for-an-undeclared-host-is-refused

## Questions

1. Park the call so the run waits for the admin, rather than answering "sent" at once? Recommended: **yes**. A session normally ends with its run (`session_end` finalizer), so an allow approved after the run ended would never be used. Waiting is today's `propose_change` behaviour, so the guest does not change. (Coordinator.)
2. Drop the allow when the asking run ends, as well as at session end? Recommended: **yes**. The design says "session"; a session can carry a later run (`find_run_id_for_session` reads the latest), and the admin approved "until the task ends". This narrows the design, never widens it. (Coordinator; class A change below.)
3. Keep "this task only" as an internal `scope` column that no route serves, with the card title and effect saying it? Recommended: **yes**. No new field on `GET /v1/change-requests` and no change to `change_proposal.proto`; the app already shows `card.title`, `card.effect` and `card.risk`. Serving a `scope` field would need Roshan. (Coordinator.)
4. Close an unanswered row at task end as `failed` with a host `decisionReason`, not a new `expired` state? Recommended: **yes, reuse `failed`**. A new state value would change the `state` enum of `GET /v1/change-requests` and the decide answer: Roshan approved as recommended (2026-12-11).
5. Add the receipt key `taskHosts: [{host, decidedBy}]` to `GET /v1/runs/{id}/receipt`, left out when empty? Recommended: **yes**. Design section 5 already says "the receipt lists each task-only host", but it is a new field on an existing route response and receipt field names have gone to Roshan before (PA-R228): approved by Roshan (2026-12-11).
6. Make `POST /v1/approvals/{id}/decide` answer 403 for a task-only park, for every caller, so only the queue decides it? Recommended: **yes**. Behaviour on an existing route, no new field; without it the member could approve their own site. (Coordinator.)
7. Use the existing `INTERNAL_SUFFIXES` list for "node-private suffix", with no new node config? Recommended: **yes**. vamd has no private-suffix setting today; the IP floor still catches any name that resolves inward. (Coordinator.)
8. No Squrell-App PR? Recommended: **yes, none**. `OrgSettingsChangeRequestsWorkspace` renders the host's `card.title`, `card.effect` and `card.risk`, which now say "for this task only" and name the risk. Wave 0 checks that the parked approval does not show the member a `vam.change_proposal` card with buttons (`services/approvals.ts` would render one); if it does, a small app PR shows it as "Waiting for an org admin" without buttons. (Coordinator.)

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-11 | GN-R64 | A | Roshan 2026-12-11 | spec | Design says the allow ends with the session; the spec also ends it when the asking run ends (question 2). Narrower than the design. |
| 2026-12-11 | GN-R59 | A | Roshan 2026-12-11 | spec | Design says the proposal "goes to org admins (not the member)"; the spec keeps today's park so the run waits, and makes that park decidable only from the queue (questions 1 and 6). |
| 2026-12-11 | scenario `proposal-for-an-undeclared-host-is-refused` | B | Roshan 2026-12-11 | spec | Its public target is now a valid task-only ask; the target becomes `printer.local` and the expected text `invalid_target`. |
| 2026-12-11 | GN-R59 | A | orchestrator | 457 | 403 proven by a unit test, since the park is hidden from every approvals list as the requirement says. |
