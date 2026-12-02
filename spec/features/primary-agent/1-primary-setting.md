---
feature: Primary agent
code: PA
lane: primary-agent (branch feat/primary-agent)
phase: PA1
status: draft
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
prefixes in the existing error envelope, grants style (grants.rs:132). Requirements marked
"(pending Q<n>)" rest on an open question and wait for the owner's answer before merge.

## Intent

Each person can pick one agent as their assistant, and the operator can set a node default
for everyone who has not picked. `GET /v1/me` tells the app which assistant to open, and says
when it fell back to the default. The Squrell assistant listing gives nodes a ready default.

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
Status: pending

### Reading `GET /v1/me`

**PA-R2.** WHEN a caller with no pick reads `GET /v1/me` and the node has no default, THE SYSTEM SHALL leave `primaryAgent` out.
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

**PA-R3.** WHEN a caller with no pick reads `GET /v1/me` and the node default is usable by them, THE SYSTEM SHALL return it with `agentUrn`, `label`, `source: node`, `stale: false`, and `spaceId` set to the agent's default Space for the caller, left out while that Space does not exist yet (pending Q3, Q7).
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`PrimaryAgent` schema, `spaceId` optional)
Status: pending

**PA-R4.** WHEN the node default is not usable by the caller, THE SYSTEM SHALL treat it as no node default for that caller (pending Q4).
Scenario: `the-node-default-assistant-applies-until-a-member-picks-their-own` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

**PA-R5.** WHEN a caller whose stored pick is usable reads `GET /v1/me`, THE SYSTEM SHALL return it with `source: user`, `stale: false`, and `spaceId` set to the stored Space, else the agent's default Space, left out while that Space does not exist yet (pending Q3, Q7).
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `GET /v1/me` (`PrimaryAgent` schema, `spaceId` optional)
Status: pending

**PA-R6.** WHEN a caller's stored pick is not usable by them (hidden, or access removed) and a usable node default exists, THE SYSTEM SHALL return the node default with `stale: true` and keep the stored pick unchanged (pending Q5).
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

**PA-R7.** WHEN a stale pick becomes usable again, THE SYSTEM SHALL return it from `GET /v1/me` with `source: user` and `stale: false` (pending Q5).
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

**PA-R8.** WHEN a caller's stored Space no longer exists and a usable node default exists, THE SYSTEM SHALL return the node default with `stale: true` and keep the stored pick unchanged.
Unproven: no route deletes a personal Space today (only App retention and grant rollback, app_retention.rs:348, grants.rs:706); unit test `me_primary_falls_back_when_the_space_is_gone` (new).
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

**PA-R9.** WHEN a caller's pick is stale and there is no usable node default, THE SYSTEM SHALL leave `primaryAgent` out and keep the stored pick unchanged (pending Q4).
Scenario: `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (new)
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

### Setting `PUT /v1/me/primary-agent`

**PA-R10.** WHEN a caller sends an `agentUrn` they may use and no `spaceId`, THE SYSTEM SHALL store the agent with no Space and answer 200 with the new `primaryAgent` (`source: user`).
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R11.** WHEN the body also names a `spaceId` the caller owns that is bound to that agent, THE SYSTEM SHALL store both and answer 200 with that Space as `spaceId`.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R12.** WHEN a caller sends an empty `agentUrn`, THE SYSTEM SHALL clear both stored values and answer 200 with the node default, or with no `primaryAgent` when there is none.
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new; sets, then clears)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R13.** WHEN the named agent is hidden from the caller or does not exist, THE SYSTEM SHALL answer 404 with the same message as for a URN that does not exist, and store nothing.
Scenario: `an-assistant-pick-of-a-hidden-agent-answers-like-a-missing-one` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R14.** WHEN the named agent is listed to the caller but not usable by them, THE SYSTEM SHALL answer 403 with message prefix `agent_access_required:` and store nothing (pending Q1).
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R15.** WHEN the named `spaceId` does not exist or is not the caller's own Space, THE SYSTEM SHALL answer 404 and store nothing (pending Q6).
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

**PA-R16.** WHEN the named Space is the caller's but bound to another agent, THE SYSTEM SHALL answer 409 with message prefix `space_agent_mismatch:` and store nothing.
Scenario: `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` (new)
Contract: openapi `PUT /v1/me/primary-agent`
Status: pending

### Node default `GET/PUT /v1/node/primary-agent`

**PA-R17.** WHEN a caller with `brokers:admin` reads `GET /v1/node/primary-agent`, THE SYSTEM SHALL return `{agentUrn, label}` for the set default, or `{agentUrn: null}` when none is set.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `GET /v1/node/primary-agent`
Status: pending

**PA-R18.** WHEN a caller without `brokers:admin` reads `GET /v1/node/primary-agent`, THE SYSTEM SHALL answer 403 (pending Q2).
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `GET /v1/node/primary-agent`
Status: pending

**PA-R19.** WHEN a caller with `brokers:admin` sends `PUT /v1/node/primary-agent` naming a released agent, THE SYSTEM SHALL store it as the node default and answer 200.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: pending

**PA-R20.** WHEN a caller with `brokers:admin` sends an empty `agentUrn`, THE SYSTEM SHALL clear the node default and answer 200.
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: pending

**PA-R21.** WHEN a caller without `brokers:admin`, an org admin included, sends `PUT /v1/node/primary-agent`, THE SYSTEM SHALL answer 403 and change nothing (pending Q2).
Scenario: `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: pending

**PA-R22.** WHEN the operator names an agent that does not exist, THE SYSTEM SHALL answer 404 and leave the node default as it was.
Scenario: `the-node-default-assistant-must-be-a-released-agent` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: pending

**PA-R23.** WHEN the operator names an agent with no released version, THE SYSTEM SHALL answer 422 with message prefix `not_released:` and leave the node default as it was.
Scenario: `the-node-default-assistant-must-be-a-released-agent` (new)
Contract: openapi `PUT /v1/node/primary-agent`
Status: pending

**PA-R24.** WHEN `PUT /v1/me/primary-agent` or `PUT /v1/node/primary-agent` comes without an `Idempotency-Key` header, THE SYSTEM SHALL answer 400 and change nothing (pending Q8).
Scenario: `a-member-sets-their-assistant-and-sees-it-on-their-identity` (new), `the-operator-sets-the-node-default-assistant` (new)
Contract: openapi `PUT /v1/me/primary-agent`, `PUT /v1/node/primary-agent`
Status: pending

### CLI (pending Q9 for every name)

**PA-R25.** WHEN a member runs `vam assistant`, THE SYSTEM SHALL print their assistant's agent, label, Space, source and stale flag, or say none is set.
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: pending

**PA-R26.** WHEN a member runs `vam assistant set <agent> [--space <sp_id>]`, THE SYSTEM SHALL set their assistant through `PUT /v1/me/primary-agent` and print the result (`<agent>` a URN or short name).
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: pending

**PA-R27.** WHEN a member runs `vam assistant clear`, THE SYSTEM SHALL clear their pick and print what they now get.
Scenario: `a-member-picks-their-assistant-from-the-cli` (new)
Status: pending

**PA-R28.** WHEN the operator runs `vam node primary-agent`, THE SYSTEM SHALL print the node default or say none is set.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: pending

**PA-R29.** WHEN the operator runs `vam node primary-agent set <agent>`, THE SYSTEM SHALL set the node default through `PUT /v1/node/primary-agent` and print it.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: pending

**PA-R30.** WHEN the operator runs `vam node primary-agent clear`, THE SYSTEM SHALL clear the node default.
Scenario: `the-operator-sets-the-node-default-assistant-from-the-cli` (new)
Status: pending

### Marketplace

**PA-R31.** WHEN the Squrell assistant listing is published in the vam-marketplace repo (its own PR into its own branch there), THE SYSTEM SHALL ship one released agent with `access.default` `(org, everyone)` and the rule `builtin:delegate_run: ask`, and pass `vam catalog validate . --strict` (pending Q10, Q11).
Unproven in VAM e2e: the real repo is not installed by scenarios; proven by the vam-marketplace CI (`.github/workflows/validate.yml`).
Status: pending

**PA-R32.** WHEN an operator installs that listing and sets its agent as the node default, THE SYSTEM SHALL return it from `GET /v1/me` to a member with no pick, `source: node`.
Scenario: `an-installed-assistant-listing-becomes-every-members-default` (new, with a fixture listing in the e2e marketplace world); builds on `a-marketplace-listing-sets-the-access-of-the-agents-it-installs`.
Contract: openapi `GET /v1/me` (`GetMeResponse.primaryAgent`)
Status: pending

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-02 | all | draft | — | — | First draft from the approved design, revised after review; open questions wait for the owner. |

## Open questions for the owner

1. **403 for "listed but not usable" (PA-R14).** The design says `agent_not_usable`; locked A8
   fixes `PermissionDenied` with prefix `agent_access_required:` (design/agent-access.md:128,
   error.rs:173, run_start.rs:350), and the CLI reads that prefix (vam-cli http_error.rs:407).
   **Recommend:** `agent_access_required:`.
2. **Scope on the node routes (PA-R18, PA-R21).** Allowed models write with `brokers:admin`
   (api/allowed_models.rs:55, keys.rs:10-14) but read with `node:read`, which members hold
   (api/allowed_models.rs:28, keys.rs:96). **Recommend:** `brokers:admin` on GET and PUT, as the
   design says; org admins get 403; members learn the default from `/v1/me`.
3. **`spaceId` before the default Space exists (PA-R3, PA-R5).** Default Spaces are made on first
   use (spaces.rs:376) and run start checks access first (run_start.rs:350-356). **Recommend:**
   `/v1/me` stays read-only and leaves `spaceId` out until the released-side default Space exists;
   the `PrimaryAgent` schema marks `spaceId` optional.
4. **Node default the caller cannot use, and stale pick with no usable default (PA-R4, PA-R9).**
   The design covers neither. **Recommend:** treat as no default and leave `primaryAgent` out
   (decision 4); keep the stored pick.
5. **Stale covers access removed, not only hidden (PA-R6, PA-R7).** §6 says "hidden".
   **Recommend:** stale whenever the pick is not Usable (agent_access.rs:199-208), and the pick
   comes back once it is Usable again.
6. **"Space not yours" (PA-R15).** **Recommend:** a missing Space, another user's Space and a
   shared App's Space all answer 404 with the same message, as personal routes do
   (spaces.rs:347-349, :784-789, grants.rs:298).
7. **`label` source (PA-R3, PA-R5, PA-R17).** **Recommend:** the display name of the latest
   released version (`store.get_agent`, catalog.rs:3251), else the caller's own draft's.
8. **Idempotency-Key on both PUTs (PA-R24).** **Recommend:** require it, as allowed models and
   node notify do (api/allowed_models.rs:56, api/node_notify.rs:62).
9. **CLI names (PA-R25 to PA-R30).** No `vam me` exists; node settings use `vam node <thing>`
   (cmd/node.rs:70-100). **Recommend:** `vam assistant [set <agent> [--space <sp_id>] | clear]`
   and `vam node primary-agent [set <agent> | clear]`; `<agent>` as in `vam agent add`
   (cmd/access.rs:28).
10. **`builtin:delegate_run: ask` before PA3 (PA-R31).** Any `builtin:` name parses (vam-spec
    permissions.rs:208) and nothing checks the tool exists, so the rule is inert until PA3.
    **Recommend:** ship it in PA1, with instructions that do not promise delegation yet.
11. **Listing release rule (PA-R31).** Older nodes stop reading the whole index on an unknown
    field such as `access` (vam-marketplace README.md:63-64; CI pin README.md:99).
    **Recommend:** confirm every node runs the agent access release before merging; listing id
    `squrell-assistant`, agent `urn:vam:agent:hub.squrell.cloud/squrell/assistant`, tag
    `squrell-assistant-v1.0.0`, no connector.
