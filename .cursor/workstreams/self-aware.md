# Workstream: Self-aware (denials that carry their fix, one-click agent upgrade)

```yaml
status: active          # active | paused | done
slug: self-aware
current_phase: S1
base_branches:
  S1: fix/typed-denials
  S2: fix/space-upgrade
  S3: later (after agent access is in main)
  S4: later (inside or after Apps P2, on feat/apps-spaces)
design_docs:
  - design/self-aware.md
  - design/vam-apps-spaces.md   # Amendment 2026-11-28 §5 (the shared seam), P2/P4
```

## Goal

Every refusal VAM gives says, in host-written words, what would fix it and who
can do it, with a button that applies the fix or sends a request to that
person; the model gets one "Suggested fix" line it can repeat to the user. A
Space's owner sees when a newer release of its agent exists and moves the Space
to it, or back, with one click. Later, an agent can propose a change from a
closed list that a person approves, and a shared App can follow the latest
release with canary and rollback.

## Out of scope

- Guest-side settings writes of any kind (the guest only proposes, S3).
- Applying any change without a human.
- Fix text written by the model or by tools.
- New `VamErrorCode`s (agent-access A8).
- Hot reload of policy into a running session.
- Per-message agent version switch.
- Automatic upgrade of personal Spaces.
- Carrying conversation into a thread that starts fresh after an upgrade (S2).

## Locked decisions

Do not re-litigate without editing this list. All entries are **proposed, owner
to confirm** (2026-11-28); none is approved yet.

1. A refusal carries a `vam.v1.Denial {reason, subject, fix, text}` in
   `ErrorStatus.details` and as `denial` in HTTP error bodies; the message text
   is unchanged. `DenialReason`: policy_rule, egress_rule, secret_missing,
   connector_not_connected, connector_disabled, agent_not_granted,
   version_stale, quota; `space_busy` is reserved for S2.
2. `SuggestedFix {change, target, who: self|agent_owner|org_admin, route,
   caller_can_apply}`; `change` is a closed enum. Clients act on `change` and
   `target`, never on an arbitrary path from the body.
3. Fix text comes from host templates and host identifiers only. The guest
   builds the model's line from typed fields and its own template table; the
   line never tells the model to retry, escalate or look for another way.
4. A fix the caller cannot apply becomes a request: agent access requests for
   `agent_not_granted`, `POST /v1/fix-requests` (the denial carries a
   reference to its stored decision row; the host resolves it, checks the
   requester's entitlement, and derives the fix and recipients from it) and a
   `fix.requested` notification for the rest. No queue in S1.
5. The Space row is the authority for a Space's version pin (`agent_version`,
   `previous_agent_version`), backfilled lazily from `workspace.json`; the file
   becomes "last version run here" and is rewritten from the row at the next
   session start. Apps P4 (AS-2.6) calls the same seam to route App Spaces to
   the App pin.
6. **Change to isolation-verify-closeout decision 5 (proposed):** the pin is set
   at the first run and may be changed later only by the Space owner through
   `set_space_agent_version(owner, space_id, version)`. Its "Explicitly later:
   workspace migrates from one agent version to another in place" moves here
   (S2). Decision 6 (who may pin draft) applies to the re-pin target unchanged.
7. A personal re-pin is refused while anything is live, queued or parked on the
   Space; an App pin move (S4) is not, and live runs finish on their spec.
8. A thread whose log called a tool the new version lacks, or whose schema
   changed, continues in a new thread linked by `parent_thread`; logs are
   never rewritten.
9. Q10: personal Spaces stay pinned with an "Agent updated, use vX?" prompt;
   shared App Spaces follow the App pin.
10. Q11: a yanked version refuses new runs, its Spaces get a forced upgrade
    prompt, running sessions finish (settles DX-94).
11. Q15: agent-proposed changes after agent access is in `main`; human approves;
    host applies with the approver's rights; closed list; not decidable from
    notification surfaces.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|

### Phase S1 — Typed denials

**Goal:** every refusal site returns a typed denial with a host-written fix;
CLI and Squrell draw a fix card; "ask your admin" becomes a request.  
**Depends on:** none (`agent_not_granted` is reserved until agent access is in
`main`, then wired).  
**Base branch:** `fix/typed-denials`  
**Plan:** breakdown below, approved by the owner 2026-11-28 with the recommended answers; summary page private to the owner  
**Exit:** the Cedar, permissions-row, catalog, egress, missing-secret,
connector-disabled, connector-park, version-mismatch and quota refusals carry a
`Denial`; the denied observation carries the fix line; `vam` prints `Fix:` or
`Ask:` from `denial`; Squrell draws the card from error bodies and run events;
a member's request reaches the right admin as `fix.requested`. Design:
`design/self-aware.md` §S1.

- [x] `Denial`, `DenialReason`, `SuggestedFix` in proto; descriptor baseline
- [x] Denials at every `PERMISSION_DENIED` site in `security.rs`, with `who` from the deciding scope
- [x] `denial` on `ApiError` bodies (412 secret, 409 version mismatch, 429 inbox full, connector refusals)
- [x] Egress denial on `egress.decided` and in the proxy refusal body
- [x] Guest fix line in `denied_observation`, from typed fields only
- [x] `POST /v1/fix-requests` and the `fix.requested` notification kind
- [x] CLI reads `denial` (fallback to message matching); version-mismatch hint
- [x] Squrell fix card (error bodies and run events), in Squrell-App
- [x] Docs: `orchestrator/denials.md`, error body in `orchestrator/api.md`

Wave PRs: VAM #163 (W0), #166 (W1), #167 (W2), #168 (W3), Squrell-App #24 (W4); W5 is the docs PR. The Opus close review is pending, so the phase is not done.

#### Build decisions

- M6: an explicit agent deny and an explicit host deny are text only; only a default deny gets `ALLOW_TOOL` or `ALLOW_HOST`.
- An org-scope deny is text only (it names the org admins); no org rule write route exists.
- A connector the server does not know has no fix.
- The `VERSION_STALE` fix has no change until S2.
- The `denials` array is always present on a body that has a denial.
- Egress denial rows are capped at 64 hosts per session.
- A `decisionRef` older than 30 days answers the same 404.
- `ALLOW_HOST` requests are capped at 10 new per agent per requester per 24 hours (429).
- `fix.requested` is a non-decision kind: the admin closes it with `acted`.

#### Issues found (checked in code against `main` @ f1c1431)

| # | Existing problem | Resolution |
|---|---|---|
| 1 | The design says a denial points at "the stored decision row". `run_decisions` is keyed `(run_id, seq)` with `seq` computed inside the INSERT and never returned (`run_facts.rs:418-447`); recording is evidence-only and may fail silently (`:452-468`); a session with no run records nothing (`security.rs:864-873`). Egress denials and pre-run 412s have no row at all. | New `denials` table (id `dnl_<ulid>`, run_id nullable, session, caller, agent URN and version, reason, subject, scope, target, created_at). Every denial with a fix the caller cannot apply writes one; `decisionRef` is its id. If the write fails the refusal still goes out, with no `decisionRef` (text only, no request button). `run_decisions` and receipts are unchanged. |
| 2 | The design maps only deciding scope `agent` and `host`. The code produces `org`, `source`, `agent`, `platform` (`session_targets.rs:396-420`), `session`, `host`, `playbook`, `path`, `policy` (`security.rs:784-826`). | One mapping table (below, SA-1.3), unit-tested per scope. `agent` and `platform` (no rule matched, default deny) → agent owner, `ALLOW_TOOL`; `org` → org admin; `source`, `session`, `host`, `path`, `playbook` → no fix; legacy `policy`/`none` → agent owner, text only ("migrate to permissions first"). |
| 3 | The connector gate is a sixth `PERMISSION_DENIED` site the design does not list (`connector_park.rs:290-302`), and its refusals record no decision. The "server does not know this connector" case (`:113`) is also a dead end. | SA-1.3 covers `gate_connector`: `CONNECTOR_DISABLED` (enable, org admin) for both texts, with a `denials` row so the member can send the request. The park keeps working as today and gains `CONNECTOR_NOT_CONNECTED` (self). |
| 4 | Marketplace-installed agents are read-only on the node, so their "owner" cannot change a rule here; "agent admins" exist only on `feat/agent-access`. | On `main`, `AGENT_OWNER` resolves to the catalog owner (`owner.rs:237`). An installed agent's policy deny has no fix and the text says its publisher sets the rule. One function `fix_recipients()` holds this, so agent access swaps it to agent admins later. (Q3) |
| 5 | There is no one-call route to add one permission rule. The owner changes their draft with `PUT /v1/agents/{urn}/permissions` (replace) and then releases. | `ALLOW_TOOL`/`ALLOW_HOST` fixes name that route; Squrell opens the draft permissions editor prefilled with the rule; the CLI prints the `vam agent permissions` command and says a release follows. No new write route. (Q4) |
| 6 | The design's CLI hint `vam space upgrade` does not exist until S2, and the version mismatch is raised in `catalog_resolve.rs`/`run_start.rs`, which S1 must not touch. | S1 builds the `VERSION_STALE` denial only in the `From<OrchestratorError>` mapping in `api/error.rs` (the error already carries workspace, bound and requested version). Fix in S1: run again on the Space's bound version (self). `SET_SPACE_VERSION` is reserved in the enum for S2. |
| 7 | `MissingRequiredSecrets(String)` is one pre-formatted string that can list several secrets (`secret_requirements.rs:226-252`); a denial has one subject. | The error variant carries a list of `(binding, scope)`; the message text stays byte-identical. The body gets `denials` (one per secret) and `denial` = the first. The 412 row is written in `admit_run_secret_requirements` (`api/mod.rs:2322`), which has the caller and agent. (Q2) |
| 8 | Squrell desktop drops error bodies: `handle_http_error` keeps only `message` (`src-tauri/src/vamd.rs:121-208`), and 412 falls through to `Unreachable("HTTP 412: ...")`. Web keeps the body (`apiClient.ts` `ApiError.body`). | `ConnectError` variants gain an optional `denial`; 412 gets its own mapping. You run `cargo test` for `src-tauri` locally, as in agent access Phase 4. |
| 9 | Egress: the decision callback passes only `(domain, port, disposition, policy_id)` (`broker.rs:181`); the proxy's 403 body is one line capped at 200 chars (`proxy/mod.rs:814`); `vam-network` already has an internal struct named `Denial`. | The orchestrator's egress callback builds the typed denial from the rule label it already makes (`brokers.rs:1300-1311`: `agent rule ...` → agent owner `ALLOW_HOST`; IP floor, port list, secret destination → no fix). `EgressAuthorization::Deny` gains `owner_can_allow: bool`, so the proxy appends one fixed phrase inside the cap. The proto type is always written `vam_spec::v1::Denial`. |
| 10 | Notification rows have no typed payload (`notifications.rs:209-236`), so `fix.requested` cannot carry the fix for the admin's button, and there is no 24-hour dedupe. | New `fix_requests` table (id, requester, change, target, who, denial id, created_at, unique per requester+change+target per 24 h). The notification's `subject_key` is the request id; its JSON gains `fixRequest`. A repeat within 24 h answers 200 with the existing request. |
| 11 | Files S1 changes are also changed on `feat/agent-access`, not yet in `main`: `notifications.rs` (Kind enum), `api/error.rs`, `error.rs`, `vam-cli/src/http_error.rs`, `openapi.yaml`; in Squrell-App `vamd.rs`, `apiClient.ts`, `types/vam.ts`. | All S1 edits are additive. The S1 PR into `main` goes after agent access is released, rebased on it; `AGENT_NOT_GRANTED` is wired in that same PR if agent access is in `main` by then, otherwise it stays reserved. (Q6) |
| 12 | Tracker locked decision 1 lists 8 reasons; the design's table has 9 (`SPACE_BUSY`, raised by S2). | The proto reserves `SPACE_BUSY` and `SET_SPACE_VERSION` now so S2 adds no enum churn; the tracker line is corrected. |

#### Deciding scope → who (SA-1.3)

| Deciding scope (code) | Reason | Change | Who |
|---|---|---|---|
| `agent`, `platform` | POLICY_RULE | ALLOW_TOOL | AGENT_OWNER (SELF when the caller owns the agent's draft and runs it) |
| `org` | POLICY_RULE | ALLOW_TOOL | ORG_ADMIN |
| `policy`, `none` (legacy capability_policy) | POLICY_RULE | none, text "the agent owner must migrate it to permissions" | AGENT_OWNER |
| `source`, `session`, `host`, `path`, `playbook` | POLICY_RULE | none | none |
| connector unknown or not enabled | CONNECTOR_DISABLED | ENABLE_CONNECTOR | ORG_ADMIN |
| connector not connected (park) | CONNECTOR_NOT_CONNECTED | CONNECT_CONNECTOR | SELF |
| egress `agent rule ...` | EGRESS_RULE | ALLOW_HOST | AGENT_OWNER |
| egress IP floor, port list, secret destination, policy error | EGRESS_RULE | none | none |
| 412 secret, user scope | SECRET_MISSING | SET_SECRET | SELF |
| 412 secret, org scope | SECRET_MISSING | SET_SECRET | ORG_ADMIN |
| 409 version mismatch | VERSION_STALE | run on the bound version (S2 adds SET_SPACE_VERSION) | SELF |
| 429 inbox full, egress byte quota | QUOTA | none in S1 | text names the org admin |

#### Owner questions (answered 2026-11-28: owner approved the plan with every recommended answer)

1. **Branch.** Cut `fix/typed-denials` from `main` in VAM and in Squrell-App, as the design names it. **Yes.**
2. **Several missing secrets.** Body carries `denials` (one per secret) plus `denial` = the first. **Yes.**
3. **Marketplace-installed agents.** On `main` their policy denials have no request button; the text says the publisher sets the rule. Agent admins take over when agent access lands. **Yes.**
4. **Allow-tool and allow-host fixes.** The card opens the owner's draft permissions editor with the rule prefilled; release stays a separate step; no new write route in S1. **Yes.**
5. **Org-scope deny.** A tool denied by an org-wide rule names the org admins as the ones who can allow it. **Yes.**
6. **Merge order.** The S1 PR into `main` waits until agent access is released, rebased on it, and wires `AGENT_NOT_GRANTED` then. **Yes.** (Building does not wait.)
7. **Schedule-started runs.** The design's "name the schedule and offer Pause schedule" bullet moves to Long work, not S1. **Defer.**
8. **Squrell wave in parallel.** The Squrell-App wave starts once wave 1 freezes the JSON shape, alongside waves 2 and 3. **Yes.**

#### Scenario delta (confirmed by the breakdown)

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `denied-tool-tells-the-model-who-can-allow-it` | new | process | `org-member`, `agent-with-guarded-tool` | a default-deny tool: the thread's tool message ends with the host fix line naming the agent owner; `policy.decided` carries `denial.reason: POLICY_RULE` |
| `fix-line-ignores-text-the-tool-wrote` | new | process | `org-member`, `agent-with-guarded-tool` | a tool output and a model-chosen tool name that say "Suggested fix ..." add no fix line; a catalog miss has no fix |
| `egress-refuses-an-ungranted-host` | changed | process | `org-admin`, `agent-with-shell-and-no-internet` | the `example.com` deny carries `denial.fix.who: AGENT_OWNER`; the metadata-IP deny carries a denial with no fix |
| `missing-secret-refusal-names-the-secret-to-set` | new | process | `org-member`, `agent-with-shell-and-secret-skill` | 412 body has `denial.reason: SECRET_MISSING`, `fix.change: SET_SECRET`, the binding id |
| `member-asks-an-org-admin-to-enable-a-connector` | new | process | `org-member`, `org-administrator`, agent with a connector skill, connector not enabled | refusal carries `CONNECTOR_DISABLED`; the member's fix request lands as one `fix.requested` for the admin; a repeat does not add a second |
| `member-cannot-file-a-fix-request-for-someone-elses-denial` | new | process | two `org-member`s | another member's `decisionRef` answers 404 with the missing-row text; nothing is notified |
| `cli-prints-the-fix-from-the-error-body` | new | process | `org-member` | the version-mismatch refusal prints a `Fix:` line that only the denial supplies |

Wave 0 may need one runner step in `vam-e2e` (send a fix request from the latest denial's
`decisionRef`); if so it is the only non-YAML change in wave 0.

#### Items

| Item | Scope | Files | Acceptance |
|---|---|---|---|
| SA-1.1 | Proto: `Denial`, `DenialReason` (incl. reserved `SPACE_BUSY`), `SuggestedFix`, `FixChange` (incl. reserved `SET_SPACE_VERSION`, `REQUEST_AGENT_ACCESS`, `STOP_RUN`), `FixWho`; `denial` on `PolicyDecidedPayload` and `EgressDecidedPayload`; descriptor baseline | `proto/vam/v1/common.proto`, `events.proto`, baseline | `cargo run -p vam-spec --example generate_baseline`; proto checks green (+ baseline note below) |
| SA-1.2 | `denials` store and id; host text templates keyed `(reason, change, who)`; `fix_recipients()` | new `crates/vam-orchestrator/src/denials.rs`, schema init | unit tests per template; write failure leaves the refusal intact |
| SA-1.3 | Denials at every `PERMISSION_DENIED` site in `security.rs` (5) and `connector_park.rs` (1), with the mapping table above; `policy.decided` carries it | `security.rs`, `connector_park.rs`, `events.rs` | per-scope unit tests; scenario `denied-tool-...` |
| SA-1.4 | Guest fix line in `denied_observation` from `ErrorStatus.details` only, fixed template table in the guest | `crates/vam-runtime/src/agent.rs` (+ a small template module) | unit tests incl. injected text; scenario `fix-line-...` |
| SA-1.5 | `ApiError.denial`/`denials` and the JSON body; 412 (list of secrets, row written in `admit_run_secret_requirements`), 409 version, 429 inbox | `api/error.rs`, `error.rs`, `secret_requirements.rs`, `api/mod.rs`, `docs/api/openapi.yaml` | message text byte-identical (existing tests); scenario `missing-secret-...` |
| SA-1.6 | Egress denial on `egress.decided` and in the proxy body | `brokers.rs`, `events.rs`, `vam-network` `gate.rs`, `broker.rs`, `proxy/` | scenario `egress-refuses-...` (changed) |
| SA-1.7 | CLI reads `denial` first, falls back to matching; version-mismatch hint; `Ask:` line | `crates/vam-cli/src/http_error.rs` | unit tests; scenario `cli-prints-...` |
| SA-1.8 | `POST /v1/fix-requests`, `fix_requests` table, `fix.requested` kind, entitlement check, 24 h dedupe; `vam fix request <ref>` | new `api/fix_requests.rs`, `notifications.rs`, CLI | scenarios `member-asks-...`, `member-cannot-file-...` |
| SA-1.9 | Squrell: denial on web `ApiError` and desktop `ConnectError`; `FixCard` from error bodies and run events; `fix.requested` card; connector card on the same type | Squrell-App `src-tauri/src/{error,vamd}.rs`, `src/services/apiClient.ts`, `src/types/vam.ts`, `src/components/chat/` | vitest, `tsc`, Squrell e2e; you run `src-tauri` cargo tests |
| SA-1.10 | Docs: new `orchestrator/denials.md`, error body in `orchestrator/api.md`, `notifications.md` kind; tracker close | `docs/src/content/docs/orchestrator/` | docs workflow (`vam-e2e check`, `pnpm build`) |

#### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on |
|---|---|---|---|---|---|---|
| W0 scenarios | the 7 scenarios as `pending`, world pieces, runner step if needed | none (all red for the right reason) | VAM | Sonnet medium | 1.5 h | approval |
| W1 contract and tool denials (security) | SA-1.1 to SA-1.4 | `denied-tool-...`, `fix-line-...` | VAM | Sonnet high, Opus high plan review first | 3 h | W0 |
| W2 HTTP, egress and CLI | SA-1.5 to SA-1.7 | `missing-secret-...`, `egress-refuses-...`, `cli-prints-...` | VAM | Sonnet medium | 2.5 h | W1 |
| W3 fix requests (security) | SA-1.8 | `member-asks-...`, `member-cannot-file-...` | VAM | Sonnet high, Opus high plan review first | 2.5 h | W2 |
| W4 Squrell fix card | SA-1.9 | Squrell tests | Squrell-App | Sonnet medium | 3 h | W1 (JSON frozen); parallel with W2, W3 |
| W5 docs and close | SA-1.10; Opus high close review; fix wave if needed | all 7 active and green in CI | VAM | Sonnet low, Opus high review | 1.5 h | W3, W4 |

Build waves in the same repo never run in parallel. Each wave lands as one PR into
`fix/typed-denials`; the phase branch goes to `main` only on your word (Q6).

Proto coordination: S1 adds no fields to `orchestrator.proto` (Apps P0 claims `Space.app_id`=8, `RunSpec.app_id`=14, `RunStatus.app_id`=24, `CallerContext.app_id`=11 and a new `App` message there); S1's proto changes are only in `common.proto` and `events.proto`, and whichever lane merges second regenerates the descriptor baseline.

#### Out of scope (later)

S2 Space upgrade route and `SET_SPACE_VERSION` button; S3 agent-proposed changes; App quotas
(Apps P6); `AGENT_NOT_GRANTED` until agent access is in `main`; "Pause schedule" on schedule-started
runs (Long work); an org-wide cap on fix requests.

### Phase S2 — Space upgrade

**Goal:** a Space shows its pinned and latest version, and its owner re-pins
it (or rolls back) with one call; minimal yank.  
**Depends on:** agent access in `main` (touches `run_start.rs`,
`catalog_resolve.rs`; holds the hot-file lock while building, Q16); owner
answers on Q10, Q11 and on the change to isolation-verify-closeout decision 5
(locked decision 6 above; owner question).  
**Base branch:** `fix/space-upgrade`  
**Plan:** approved 2026-11-29 (Q1-Q10 as recommended); plan page in the project files  
**Exit:** GET Space shows `agentVersion`, `latestVersion`,
`previousAgentVersion`, `updateAvailable`, `pinnedVersionYanked`;
`POST /v1/spaces/{id}/agent-version` re-pins with the owner, target, access and
busy checks (busy check and pin write serialized with run admission), an audit record and `agent.updated`; the next run uses the new
pin; affected threads continue fresh; a yanked version refuses new runs and
prompts the upgrade; Squrell banner and `vam space upgrade`. Design:
`design/self-aware.md` §S2.

- [x] `spaces.agent_version`, `previous_agent_version`; lazy backfill; `apply_workspace_version_pin` reads the row
- [x] `repin_workspace_json` at session start
- [x] `set_space_agent_version` seam with every check
- [x] GET Space fields; `POST /v1/spaces/{id}/agent-version`; audit; `agent.updated`
- [x] Thread compatibility check and fresh-thread fallback
- [x] `vam space show`, `vam space upgrade`
- [x] Yank route; yanked refusal with `version_stale` denial; latest skips yanked
- [x] Squrell "Agent updated" banner and yanked prompt, in Squrell-App

**Scenario delta** (proposed in the design; the breakdown confirms it)

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `space-shows-a-newer-released-version` | new | process | `org-member`, `org-publisher` | read side |
| `owner-moves-a-space-to-the-latest-version-and-the-next-run-uses-it` | new | process | as above | exit |
| `space-upgrade-waits-for-the-live-task` | new | process | as above | busy |
| `space-upgrade-can-be-rolled-back` | new | process | as above | rollback |
| `member-cannot-move-another-members-space` | new | process | two members | owner |
| `thread-that-used-a-removed-tool-continues-in-a-new-thread` | new | process | agent dropping a tool | thread check |
| `yanked-version-refuses-new-runs-and-asks-to-upgrade` | new | process | one yanked release | Q11 |

### Phase S3 — Agent-proposed change card

**Goal:** an agent proposes a change from a closed list; a person approves; the
host applies it with the approver's rights or sends it to the admin queue.  
**Depends on:** agent access in `main` (admin queue); S1; owner answer on Q15.  
**Base branch:** `feat/agent-proposals` (cut from `feat/self-aware`; waves PR into it)  
**Plan:** approved 2026-11-29 (Q1-Q8 as recommended: separate `change_proposals` table and `/v1/change-requests` instead of extending access requests; routed proposals resume the run at once; harness switch `human.propose_change`, default off; per-tool thread check is W6, after Apps P2 W3); plan page in the project files (`self-aware/s3-plan.md`)  
**Exit:** `propose_change` with approval kind `change_proposal` and jig
`vam.change_proposal`; host validation per change kind (hosts only from declared
skill egress); per-run cap and per-target cooldown; not decidable from
notification surfaces; Cedar gates the next call. Design:
`design/self-aware.md` §S3.

- [x] Built-in tool, approval kind, built-in jig (W0-W1)
- [x] Host validation (W2: declared hosts, tools, secrets, connectors; table `change_proposals`; limits) and apply on approval (W3)
- [x] Admin queue routing (W4: separate `change_proposals` queue, `GET /v1/change-requests`, `POST /v1/change-requests/{id}/decide`; amends the design's 'access queue with a kind')
- [x] Limits (W2: 3 per run, same target waits, 24h cooldown after a refusal in the thread) and surface rule (W3)
- [~] CLI (W5 done: `vam change-requests ls|approve|refuse`, `vam approve ls` shows the decide command for a proposal); Squrell card and admin tab (W5, Squrell-App)

### Phase S4 — App version follow and bulk upgrade

**Goal:** a shared App pins exactly or follows the latest release, with canary
and rollback; one write upgrades every Space.  
**Depends on:** Apps P2 (lane 1, `feat/apps-spaces`; S4 is built inside or
after it, the App-pin routing lands with Apps P4); S2. Built inside the Apps
lane's hot-file lock.  
**Base branch:** not chosen  
**Plan:** not drafted  
**Exit:** `version_mode` exact or follow; canary Spaces move first; live runs
finish on the old version; rollback restores the previous pin; a yank moves
follow Apps back and blocks exact Apps with a prompt to the App owner;
turning on follow is the owner's revocable approval for later moves, each
notified. Design:
`design/self-aware.md` §S4.

- [ ] App row fields and the follow resolver
- [ ] Canary and rollback
- [ ] App owner prompt for a yanked exact pin

## Explicitly later

- Carrying a text-only digest into a fresh-start thread.
- `agent.update_available` notifications on release.
- An org-wide cap on fix-card asks.
- Agent-proposed Space upgrades (the proposing task is itself live).

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-11-28 | — | Tracker opened with `design/self-aware.md` |
| 2026-11-28 | S1 | Breakdown drafted (issues, scenario delta, items SA-1.1 to SA-1.10, waves W0 to W5); approved by the owner the same day |
| 2026-11-28 | S1 | S1 waves 0-3 and Squrell W4 built; 7 scenarios green, 0 red, 0 fix cycles; package-skill secret admission fixed |
| 2026-11-29 | S2 | W0-W7 built on `fix/space-upgrade-w1` (VAM) and `fix/space-upgrade-w6` (Squrell-App); 7 scenarios green, 0 red; thread check uses a skills/overlay digest proxy (over-marks vs the per-tool design); multi-node row lock (Q9) still a follow-up; backlog: per-tool thread check (guest reports tool list) |
| 2026-11-29 | S3 | W0 built on `feat/agent-proposals-w0`: `change_proposal.proto`, jig `vam.change_proposal`, spec constants (tool not wired yet), 7 pending scenarios; the notification-surface scenario waits for a `via: channel` step in W3. 0 green, 0 red (all pending) |
| 2026-11-29 | S3 | W1 built on `feat/agent-proposals-w1`: `propose_change` guest tool (offered only with harness switch `human.proposeChange`, default off), host gate that checks the call and parks an approval of kind `change_proposal` with a host-written `vam.change_proposal` card, answered like a question (SUBMITTED, checked against the jig). Legacy-policy agents cannot propose (no permissions overlay). Harness base digest moved with the new switch (as with the journal change). Applying the change is W3. Unit tests green, 0 scenarios flipped |
| 2026-11-29 | S3 | W2 built on `feat/agent-proposals-w2` (stacked on W1): a proposal must name something the agent and node declare (host from skill egress or `egress:` capability, tool from the session catalog and not an outbox tool, secret binding from skills, connector a skill requires: CONNECT needs it enabled, ENABLE needs it installed and not enabled); `change_proposals` rows written at park; run cap 3, same target waits, 24h refusal cooldown per (requester, thread, change, target). Unit tests green (2261 orchestrator lib), clippy clean |
| 2026-11-29 | S3 | W3 built on `feat/agent-proposals-w3` (stacked on W2): approving a proposal settles the `change_proposals` row; proposals are refused from notification surfaces (`proposal-cannot-be-approved-from-a-notification`); ALLOW_TOOL and ALLOW_HOST write the owner's draft permissions and the card says it takes effect at the next release; connect, secret and enable are guided changes, approved with no host write. Scenarios green, clippy clean |
| 2026-11-29 | S3 | W4 built on `feat/agent-proposals-w4` (stacked on W3): a proposal the approver cannot apply is routed (`agent_owner` or `org_admin`) and the run resumes at once with `sent`; `GET /v1/change-requests` lists what waits for the caller (`scope=mine` lists the caller's own), `POST .../decide {decision: approve\|refuse, reason?}` applies with the decider's rights; unknown or not-yours is 404, already decided 409; notifications `change.requested` (to the owners or org admins) and `change.decided` (to the requester). Scenario `proposal-the-member-cannot-apply-goes-to-the-admin` active and green; 2265 lib tests green |
| 2026-11-29 | S3 | W5 (VAM half) built on `feat/agent-proposals-w5` (stacked on W4): `vam change-requests ls [--mine] [--state] [--all]`, `approve <id>`, `refuse <id>`; agent text is cleaned and labelled "the agent says"; `vam approve ls` prints the decide command under a propose_change wait. vam-cli tests and clippy green |
| 2026-11-29 | S3 | W6 built on `feat/agent-proposals-w6` (stacked on W5): per-tool thread check. Deviation from the plan text: the host assembles skill tools itself (`permissions_migrate::skill_tool_digests`), so it needs no guest report; allowed calls are recorded per thread (`thread_tool_use`), and an upgrade that changes only skill refs marks the threads that called a skill tool the new version removed or changed, plus threads with no record of any call. An overlay change or an unreadable version still marks every thread. Scenario `thread-that-never-used-the-removed-tool-keeps-going` active and green; the S2 scenarios still pass |
| 2026-11-29 | S3 | W7 docs: page `orchestrator/change-proposals`, notifications table, space-upgrade thread section rewritten for the per-tool check, docs feature `agent-proposed-changes`; `vam-e2e check` ok. `proposal-for-an-undeclared-connector-is-refused` is now active. Still pending (W0 placeholders): `agent-proposes-connecting-and-the-member-approves` (needs a world skill that requires a connector) and `proposals-stop-at-the-run-limit` (needs a multi-step mock; the limits are covered by orchestrator unit tests). Descriptor baseline is regenerated at the lane's release |
| 2026-11-29 | S3 | close review (Opus, security) NO-GO on first pass, then fixed on `feat/agent-proposals-review-fixes`: (high) the thread check loaded skills at latest instead of the version each ref pins, and skipped a skill that failed to load, so a changed tool could go unmarked: now each ref loads at its pinned version and any failure marks every thread; (medium) threads older than the call record are treated as unrecorded; (medium) a queued proposal is claimed (pending to deciding) before it is applied, so two deciders cannot both act; (low) ALLOW_HOST targets are stored in one form so the cooldown cannot be dodged by case or a trailing dot, and a waiting proposal blocks the same target across the thread's runs; agent text rejects bidi, zero-width and line-separator characters and dotted-name links. Not fixed (low): an expired approval leaves its proposal row pending; no notification for the parked proposal itself; the RunSpec is decoded on each allowed call |
| 2026-11-29 | S3 | second close review NO-GO, fixed on the same branch: (high) legacy-mode sessions record bare tool names, so the changed-tool set now also carries bare names and a legacy thread that used a removed tool is marked; (medium) a proposal row whose approval expired or was cancelled no longer blocks a new proposal; (medium) the queue's decide route needs the draft-write scope, not only a read scope; (low) only the agent's owner may decide an owner-routed row; a failed final write releases the claim; agent text also rejects U+061C, tag characters, soft hyphen, U+180E and protocol-relative links. Not fixed (low): no notification for the parked proposal |
| 2026-11-29 | S3 | third close review GO; stack merged into `feat/agent-proposals`. Follow-up wave: denied and rejected calls are now recorded per thread (a denial leaves the call in the history, so the thread check sees the tool); approving an ALLOW_* proposal through the approvals route or a channel without the draft-write scope sends it to the owner's queue instead of writing the draft. Logged, not fixed (low): a cancelled run's proposal blocks re-proposing until its approval expires (about an hour); more invisible characters (U+034F, U+3164, U+FE00-FE0F, U+FFF9-FFFB) and bare domains or `mailto:` pass the `reason` filter; the limit check and the insert are not atomic; no notification for the parked proposal; if the final settle write fails after the permission was written, the reply says closed while the draft changed |
| 2026-12-01 | Fix on Jig | Built on `feat/fix-on-jig`: denials render as builtin jig `vam.fix`; a click answers `POST /v1/change-requests/{decisionRef}/decide` (applies with the clicker's rights, returns `next` connect/secret/enable and a host `note`, or queues a `source: denial` row to the owner or org admins); SELF fixes now store a denial row; `POST /v1/fix-requests`, `fix.requested`, the `fix_requests` table (migrated into the queue, last 14 days) and `vam fix request` removed. Scenarios `member-asks-an-org-admin-from-the-fix-card` and `member-cannot-answer-another-members-fix-card` replace the two fix-request scenarios (deleted); `change.requested` now carries the run. 8 scenarios green, 0 red, 1 fix cycle |
