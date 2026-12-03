---
feature: Primary agent
code: PA
lane: primary-agent (branch feat/primary-agent)
phase: PA1
status: shipped
shipped_at: 2026-12-03  # release PR feat/primary-agent into main
verified_at: 2026-12-02  # waves #267, #269, #273, #275; listing vam-marketplace #25 (held)
approved_by: Roshan (owner), 2026-12-02, PR #263
design: design/primary-agent.md (§3 Data, §4 Routes and Marketplace, §5 Setting the primary, §6 last two rows, §8 PA1, §9 decisions 4 and 5)
tracker: .cursor/workstreams/primary-agent.md (to be created at breakdown)
new_routes:
  - GET /v1/me (additive field `primaryAgent`)
  - PUT /v1/me/primary-agent
  - GET /v1/node/primary-agent
  - PUT /v1/node/primary-agent
locked_decisions_relied_on:
  - design/primary-agent.md §9 decision 4 (no node default set, the app shows today's agent list)
  - design/primary-agent.md §9 decision 5 ("you're on the default" is a flag on /v1/me, not a notification)
  - Agent access rule Hidden / Visible / Usable; Hidden answers like a missing URN (design/agent-access.md §2.3)
  - Agent access A8, 403 shape `PermissionDenied` with message prefix `agent_access_required:` (design/agent-access.md:128)
  - Default Space per agent, today's `default_space` rows (design/vam-apps-spaces.md:853, "Personal Apps" row of the locked summary)
---

# PA1: Primary agent setting

Notes: the design (§5) sets the node default "with the operator scope used for allowed models";
today that write scope is `brokers:admin` (api/allowed_models.rs:55). Refusal codes are message
prefixes in the existing error envelope, grants style (grants.rs:132). The owner's answers to the
open questions are recorded under "Owner decisions" below.

## Intent

Each person can pick one agent as their assistant, and the operator can set a node default
for everyone who has not picked. `GET /v1/me` tells the app which assistant to open, and says
when it fell back to the default. The Squrell PA listing gives nodes a ready default; an organisation
can publish its own PA listing and set that as the node default instead.

## Out of scope

- `delegate_run`, child runs, reports, receipts and the `vam.delegation` card (PA3).
- Thread fields `origin`, `children`, `author` and `task_start.source` (PA2).
- Any Squrell App screen: settings, home, badge, stale banner (PA4).
- Notifications of any kind (decision 5).
- Part 2 (ask a colleague, people search) and background agents.
- Changing agent access, Spaces or the allowed-models routes.

## Requirements

### Data

**PA-R1.** WHEN vamd starts on an existing database, THE SYSTEM SHALL add `users.primary_agent_urn`, `users.primary_space_id` and `node_operator_settings.default_primary_agent_urn` as nullable columns, so every existing user and the node read as NULL.
Unproven: schema detail; unit test `primary_agent_columns_are_added_and_read_null` (new) in `users.rs` and `allowed_models.rs`.
Status: met

### Reading `GET /v1/me`

**PA-R2.** WHEN a caller with no pick reads `GET /v1/me` and the node has no default, THE SYSTEM SHALL leave `primaryAgent` out.
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

**PA-R3.** WHEN a caller with no pick reads `GET /v1/me` and the node default is usable by them, THE SYSTEM SHALL return it with `agentUrn`, `label`, `source: node`, `stale: false`, and `spaceId` set to the agent's default Space for the caller, left out while that Space does not exist yet.
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`PrimaryAgent` schema, `spaceId` optional)
Status: met

**PA-R4.** WHEN the node default is not usable by the caller, THE SYSTEM SHALL treat it as no node default for that caller.
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

**PA-R5.** WHEN a caller whose stored pick is usable reads `GET /v1/me`, THE SYSTEM SHALL return it with `source: user`, `stale: false`, and `spaceId` set to the stored Space, else the agent's default Space, left out while that Space does not exist yet.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `GET /v1/me` (`PrimaryAgent` schema, `spaceId` optional)
Status: met

**PA-R6.** WHEN a caller's stored pick is not usable by them (hidden, or access removed) and a usable node default exists, THE SYSTEM SHALL return the node default with `stale: true` and keep the stored pick unchanged.
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

**PA-R7.** WHEN a stale pick becomes usable again, THE SYSTEM SHALL return it from `GET /v1/me` with `source: user` and `stale: false`.
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

**PA-R8.** WHEN a caller's stored Space no longer exists and a usable node default exists, THE SYSTEM SHALL return the node default with `stale: true` and keep the stored pick unchanged.
Unproven: no route deletes a personal Space today (only App retention and grant rollback, app_retention.rs:348, grants.rs:706); unit test `me_primary_falls_back_when_the_space_is_gone` (new).
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

**PA-R9.** WHEN a caller's pick is stale and there is no usable node default, THE SYSTEM SHALL leave `primaryAgent` out and keep the stored pick unchanged.
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

### Setting `PUT /v1/me/primary-agent`

**PA-R10.** WHEN a caller sends an `agentUrn` they may use and no `spaceId`, THE SYSTEM SHALL store the agent with no Space and answer 200 with the new `primaryAgent` (`source: user`).
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R11.** WHEN the body also names a `spaceId` the caller owns that is bound to that agent, THE SYSTEM SHALL store both and answer 200 with that Space as `spaceId`.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R12.** WHEN a caller sends an empty `agentUrn`, THE SYSTEM SHALL clear both stored values and answer 200 with the node default, or with no `primaryAgent` when there is none.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new; sets, then clears)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R13.** WHEN the named agent is hidden from the caller or does not exist, THE SYSTEM SHALL answer 404 with the same message as for a URN that does not exist, and store nothing.
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R14.** WHEN the named agent is listed to the caller but not usable by them, THE SYSTEM SHALL answer 403 with message prefix `agent_access_required:` and store nothing.
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R15.** WHEN the named `spaceId` does not exist or is not the caller's own Space, THE SYSTEM SHALL answer 404 and store nothing.
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

**PA-R16.** WHEN the named Space is the caller's but bound to another agent, THE SYSTEM SHALL answer 409 with message prefix `space_agent_mismatch:` and store nothing.
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: met

### Node default `GET/PUT /v1/node/primary-agent`

**PA-R17.** WHEN a caller with `brokers:admin` reads `GET /v1/node/primary-agent`, THE SYSTEM SHALL return `{agentUrn, label}` for the set default, or `{agentUrn: null}` when none is set.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `GET /v1/node/primary-agent`
Status: met

**PA-R18.** WHEN a caller without `brokers:admin` reads `GET /v1/node/primary-agent`, THE SYSTEM SHALL answer 403.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `GET /v1/node/primary-agent`
Status: met

**PA-R19.** WHEN a caller with `brokers:admin` sends `PUT /v1/node/primary-agent` naming a released agent, THE SYSTEM SHALL store it as the node default and answer 200.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: met

**PA-R20.** WHEN a caller with `brokers:admin` sends an empty `agentUrn`, THE SYSTEM SHALL clear the node default and answer 200.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: met

**PA-R21.** WHEN a caller without `brokers:admin`, an org admin included, sends `PUT /v1/node/primary-agent`, THE SYSTEM SHALL answer 403 and change nothing.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: met

**PA-R22.** WHEN the operator names an agent that does not exist, THE SYSTEM SHALL answer 404 and leave the node default as it was.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: met

**PA-R23.** WHEN the operator names an agent with no released version, THE SYSTEM SHALL answer 422 with message prefix `not_released:` and leave the node default as it was.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: met

**PA-R24.** WHEN `PUT /v1/me/primary-agent` or `PUT /v1/node/primary-agent` comes without an `Idempotency-Key` header, THE SYSTEM SHALL answer 400 and change nothing.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new), `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/me/primary-agent`, `PUT /v1/node/primary-agent`
Status: met

### CLI

**PA-R25.** WHEN a member runs `vam pa`, THE SYSTEM SHALL print their assistant's agent, label, Space, source and stale flag, or say none is set.
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: met

**PA-R26.** WHEN a member runs `vam pa set <agent> [--space <sp_id>]`, THE SYSTEM SHALL set their assistant through `PUT /v1/me/primary-agent` and print the result (`<agent>` a URN or short name).
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: met

**PA-R27.** WHEN a member runs `vam pa clear`, THE SYSTEM SHALL clear their pick and print what they now get.
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: met

**PA-R28.** WHEN the operator runs `vam node pa`, THE SYSTEM SHALL print the node default or say none is set.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: met

**PA-R29.** WHEN the operator runs `vam node pa set <agent>`, THE SYSTEM SHALL set the node default through `PUT /v1/node/primary-agent` and print it.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: met

**PA-R30.** WHEN the operator runs `vam node pa clear`, THE SYSTEM SHALL clear the node default.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: met

### Marketplace

**PA-R31.** WHEN the Squrell PA listing (id `squrell-pa`, display name "Squrell PA") is published in the vam-marketplace repo (its own PR into its own branch there), THE SYSTEM SHALL ship one released agent with `access.default` `(org, everyone)` and the rule `builtin:delegate_run: ask`, and pass `vam catalog validate . --strict`.
Unproven in VAM e2e: the real repo is not installed by scenarios; proven by the vam-marketplace CI (`.github/workflows/validate.yml`).
Status: met in vam-marketplace #25 (`validate` green); merge held until every node runs the agent access release

**PA-R32.** WHEN an operator installs that listing and sets its agent as the node default, THE SYSTEM SHALL return it from `GET /v1/me` to a member with no pick, `source: node`.
Scenario: `an-installed-assistant-listing-becomes-every-members-default` (new, with a fixture listing in the e2e marketplace world); builds on `a-marketplace-listing-sets-the-access-of-the-agents-it-installs`.
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-02 | all | draft | — | #263 | First draft from the approved design, revised after review. |
| 2026-12-02 | PA-R25..R30, PA-R31 | B | Roshan | #263 | Open questions answered; CLI renamed to `vam pa` / `vam node pa`; listing renamed Squrell PA (`squrell-pa`). Status approved. |
| 2026-12-02 | PA-R13, PA-R22, PA-R23 | A | Roshan (breakdown, open question 5) | #267 | Scenario lines point to S4 and S5; no wording change. |

## Owner decisions (2026-12-02)

Roshan approved every recommendation below and changed the CLI names in Q9 and the listing
name in Q11.

1. 403 for "listed but not usable" (PA-R14) uses locked A8's prefix `agent_access_required:`, not
   the design's `agent_not_usable` (design/agent-access.md:128, vam-cli http_error.rs:407).
2. Both node routes need `brokers:admin`; org admins get 403; members learn the default from
   `/v1/me` (PA-R17, PA-R18, PA-R21).
3. `/v1/me` stays read-only: `spaceId` is left out until the default Space exists; the openapi
   `PrimaryAgent` schema marks `spaceId` optional (PA-R3, PA-R5).
4. A node default the caller cannot use counts as no default; a stale pick with no usable default
   leaves `primaryAgent` out; the stored pick is always kept (PA-R4, PA-R9).
5. Stale means the pick is not Usable (hidden or access removed); it comes back once Usable
   (PA-R6, PA-R7; agent_access.rs:199-208).
6. A missing Space, another user's Space and a shared App's Space all answer 404 with one
   message (PA-R15; spaces.rs:347-349, :784-789). A Space the caller owns but bound to another
   agent answers 409 `space_agent_mismatch:` (PA-R16).
7. `label` is the latest released version's display name, else the caller's own draft's.
8. Both PUTs require `Idempotency-Key` (PA-R24).
9. CLI: `vam pa [set <agent> [--space <sp_id>] | clear]` and `vam node pa [set <agent> | clear]`
   (owner change from `vam assistant` / `vam node primary-agent`); `<agent>` as in `vam agent add`.
10. The listing ships `builtin:delegate_run: ask` in PA1; it is inert until PA3, and the agent's
    instructions do not promise delegation yet (vam-spec permissions.rs:208).
11. Listing named "Squrell PA" (owner change; the product name may differ per organisation, and
    the marketplace may hold several PA listings, including an organisation's own): id
    `squrell-pa`, agent `urn:vam:agent:hub.squrell.cloud/squrell/pa`, tag `squrell-pa-v1.0.0`,
    no connector. Its PR merges only after every node runs the agent access release
    (vam-marketplace README.md:63-64).
