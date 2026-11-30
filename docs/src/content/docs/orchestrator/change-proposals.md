---
title: Agent-proposed changes
status: shipped
proves:
  - proposal-for-a-released-agent-says-when-it-takes-effect
  - proposal-for-an-undeclared-host-is-refused
  - proposal-for-an-undeclared-connector-is-refused
  - proposal-cannot-be-approved-from-a-notification
  - proposal-the-member-cannot-apply-goes-to-the-admin
description: How an agent proposes one change from a closed list, what the host checks, who decides it, and how it is applied.
---

An agent that needs a host, a tool, a secret or a connector can only fail unless it can say so. `propose_change` lets it ask for one change from a closed list. A person decides. Nothing changes without a person, and the agent never writes the card.

## Turning it on

The tool is off. An owner turns it on for a run with the harness switch `human.proposeChange` (`harness: { human: { proposeChange: true } }`). With the switch off the tool is not in the model's catalog, and a call is refused.

## The call

`propose_change { change, target, reason }`:

| Field | Rule |
|---|---|
| `change` | One of `CONNECT_CONNECTOR`, `SET_SECRET`, `ALLOW_TOOL`, `ALLOW_HOST`, `ENABLE_CONNECTOR`. Anything else is refused with the list. |
| `target` | A short plain name, at most 300 bytes. |
| `reason` | The agent's words: plain text, at most 280 characters, no links. |

The host checks that the target is something the agent and the node declare:

| Change | The host accepts |
|---|---|
| `ALLOW_HOST` | A host in the egress of a skill of the agent, or an `egress:` capability. |
| `ALLOW_TOOL` | A tool in the session's catalog that is not one of the outbox tools. |
| `SET_SECRET` | A secret binding a skill of the agent declares. |
| `CONNECT_CONNECTOR` | A connector a skill requires and the node has enabled. |
| `ENABLE_CONNECTOR` | A connector a skill requires and the node has installed but not enabled. |

A refused call returns a typed message ("cannot be proposed: ...") and stores nothing.

### Limits

At most 3 proposals a run. While the same target waits for a decision it cannot be proposed again. After a person refuses a target, the same change and target in the same thread are refused for 24 hours.

## The card

A valid call parks the run on an approval of kind `APPROVAL_KIND_CHANGE_PROPOSAL` with the `vam.change_proposal` card. The title, effect and risk come from templates the host owns. Only `reason` is the agent's, and the card labels it as the agent's. The person answers with `HITL_DECISION_SUBMITTED` and `{ "decision": "approve" | "deny" }` (the app and `vam approve decide` both do).

A proposal cannot be decided from a notification surface (Slack and the like): the decide route refuses it, so the card has to be read in the app or the CLI.

## What approving does

The host applies the change with the approver's own rights and tells the agent what it did (`applied`, `approved`, `refused`, `sent` or `failed`).

| Change | Approving |
|---|---|
| `ALLOW_TOOL`, `ALLOW_HOST` | Writes an allow rule into the approver's draft of the agent. It takes effect on the next release of the agent, not in the running one, and the card and the tool result say so. An approver who does not own the draft cannot write it: see below. |
| `CONNECT_CONNECTOR`, `SET_SECRET` | A guided change: the decision is recorded and the person finishes it in the app (sign in, or enter the value). The host never writes another person's secret or grant. |
| `ENABLE_CONNECTOR` | An org admin approves and then enables the connector on the connectors page. A non-admin's approval is sent to an org admin. |

Cedar still gates the next call; a change that was applied is a normal write.

## When the approver cannot apply it

The host sends the proposal to the people who can (the agent's owner, or org admins), and the run resumes at once with the result `sent`: "Nothing has changed yet; carry on without it or tell the user." They see it in `GET /v1/change-requests` and get a `change.requested` notification. The requester gets `change.decided` when it is decided.

## Routes and commands

| Route | Use |
|---|---|
| `GET /v1/change-requests?state=pending\|approved\|refused\|failed\|all` | Proposals waiting for the caller. An org admin sees the ones for org admins and every agent's; an agent owner or admin sees their agents'. |
| `GET /v1/change-requests?scope=mine` | The caller's own proposals, every state. |
| `POST /v1/change-requests/{id}/decide` `{ "decision": "approve" \| "refuse", "reason"?: "..." }` | Decide a queued proposal with the caller's rights. An unknown id or one the caller cannot see is 404; one already decided is 409; an approver who cannot write the draft gets 403 and the row stays open. |

`vam change-requests ls [--mine] [--state S] [--all]`, `vam change-requests approve <id>` and `vam change-requests refuse <id>` call these. `vam approve ls` prints the decide command under a parked `propose_change`. The CLI cleans the agent's reason and prints it under "the agent says".

Squrell shows the card in the chat, and the Org Settings section "Change requests" lists the queue.
