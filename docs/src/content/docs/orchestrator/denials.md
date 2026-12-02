---
title: Denials and fixes
status: shipped
proves:
  - denied-tool-tells-the-model-who-can-allow-it
  - fix-line-ignores-text-the-tool-wrote
  - egress-refuses-an-ungranted-host
  - missing-secret-refusal-names-the-secret-to-set
  - member-asks-an-org-admin-from-the-fix-card
  - member-cannot-answer-another-members-fix-card
  - cli-prints-the-fix-from-the-error-body
description: How a refusal says what would fix it and who can do it, the Denial object, where it appears, the line the model reads, and how the fix card applies the fix or asks the person who can.
---

A refusal in VAM tells you two things: what would fix it, and who can do it. The host writes both. Nothing a tool or the model wrote is ever part of them.

The refusal's own message text does not change. The fix rides beside it as a typed `Denial`.

## What a denial is

A denial is a refusal that has a reason, a subject and, when someone can change something, a fix. These refusals carry one:

- a tool call refused by policy;
- an egress request to a host the agent may not reach;
- a run that needs a secret nobody has set;
- a tool that needs a connector that is off for the organization, or not connected;
- a run pinned to a version the Space is not bound to;
- a run whose inbox is full.

## The Denial JSON

```json
{
  "reason": "POLICY_RULE",
  "subject": "jira_create_issue",
  "fix": {
    "change": "ALLOW_TOOL",
    "target": "urn:vam:agent:hub.example.dev/acme/helper#jira_create_issue",
    "who": "AGENT_OWNER",
    "route": { "method": "PUT", "path": "/v1/agents/urn:vam:agent:hub.example.dev/acme/helper/permissions" },
    "callerCanApply": false
  },
  "text": "The agent's owner can allow jira_create_issue for this agent.",
  "decisionRef": "dnl_..."
}
```

| Field | Meaning |
|---|---|
| `reason` | Why: `POLICY_RULE`, `EGRESS_RULE`, `SECRET_MISSING`, `CONNECTOR_NOT_CONNECTED`, `CONNECTOR_DISABLED`, `VERSION_STALE`, `QUOTA`. `SPACE_BUSY` (a Space upgrade while a task holds the Space; fix `STOP_RUN`). `AGENT_NOT_GRANTED` is reserved. |
| `subject` | A host identifier: the tool, host, secret binding, connector or version. At most 253 bytes, no control characters. |
| `fix` | Absent when nobody can change anything. |
| `text` | One host sentence. Always present. |
| `decisionRef` | `dnl_` and 26 characters. Present only when the caller cannot apply the fix, so a request can be sent. |

### Changes

`fix.change` is one of `ALLOW_TOOL`, `ALLOW_HOST`, `ENABLE_CONNECTOR`, `CONNECT_CONNECTOR`, `SET_SECRET`. `SET_SPACE_VERSION`, `REQUEST_AGENT_ACCESS` and `STOP_RUN` are reserved.

### Who

`fix.who` is `SELF`, `AGENT_OWNER` or `ORG_ADMIN`.

`fix.route` is the existing write route that applies the change, for API callers. It is absent when there is no single route.

### `callerCanApply` is a hint

`callerCanApply` says whether the person who got the refusal can apply the fix. It is for drawing a button. It grants nothing. The route you call still checks your rights.

## Which refusal gives which fix

| Refusal | Reason | Fix | Who |
|---|---|---|---|
| Tool: no rule names it and the default is deny (own agent, caller owns it) | `POLICY_RULE` | `ALLOW_TOOL` | `SELF` |
| Tool: same, caller does not own the agent | `POLICY_RULE` | `ALLOW_TOOL` | `AGENT_OWNER` |
| Tool: the agent's owner denied it by name | `POLICY_RULE` | none, text only | |
| Tool: an org-scope rule denies it | `POLICY_RULE` | none, text only (names the org admins) | |
| Tool: an agent installed from a publisher | `POLICY_RULE` | none, text names the publisher | |
| Tool: a legacy policy, a built-in or skill rule, a path limit | `POLICY_RULE` | none, text only | |
| Tool: needs a connector the server does not have | `CONNECTOR_DISABLED` | none, text says to ask an org admin | |
| Tool: connector is off for the organization | `CONNECTOR_DISABLED` | `ENABLE_CONNECTOR` | `ORG_ADMIN` |
| Run parked on a connector connection | `CONNECTOR_NOT_CONNECTED` | `CONNECT_CONNECTOR` | `SELF` |
| Egress: host not granted by the agent's rules | `EGRESS_RULE` | `ALLOW_HOST` | `AGENT_OWNER` |
| Egress: an explicit host deny, an installed agent, the IP floor, the port list, a secret destination | `EGRESS_RULE` | none | |
| Secret missing, user scope | `SECRET_MISSING` | `SET_SECRET` | `SELF` |
| Secret missing, org scope | `SECRET_MISSING` | `SET_SECRET` | `ORG_ADMIN` |
| Version mismatch (409) | `VERSION_STALE` | none yet; the text says to run on the bound version | |
| Run inbox full (429) | `QUOTA` | none; the text names the org admin | |

An explicit deny is a choice, so it gets text only. Only a default deny gets `ALLOW_TOOL` or `ALLOW_HOST`. A `VERSION_STALE` refusal for a withdrawn version carries `SET_SPACE_VERSION` with the Space route; see [Space upgrade](/orchestrator/space-upgrade/). The version-mismatch refusal still has no change.

## Where denials appear

- **Tool responses.** The denied tool message the model reads ends with the fix line (below).
- **`policy.decided`.** The event carries `denial`.
- **`egress.decided`.** A deny carries `denial`. The proxy's refusal body adds one fixed phrase when the owner can allow the host. Each session stores at most 64 host rows.
- **HTTP error bodies.** The body gains `denial` (the first) and `denials` (the list). Most errors have neither. The 412 for missing secrets has one denial per secret.
- **`connection.needs_reauth`.** The notification carries a `denial` with `CONNECT_CONNECTOR`. See [Notifications](/orchestrator/notifications/).

## The model's line

The denied tool message may end with one line:

```
Suggested fix (for the user, not for you): the agent's owner can allow jira_create_issue for this agent.
```

The guest builds it from a fixed table keyed by `(reason, change, who)`, and the host `subject`. Safety rules:

- It never reads `text`, `route`, `target` or `decisionRef`.
- Text a tool wrote, or a tool name the model made up, never reaches it.
- A subject that is not a plain identifier (`A-Za-z0-9._-`, up to 128 bytes) gives no line.
- No fix, an unknown value or a combination not in the table gives no line.
- It never names a route and never tells the model to retry, try another tool, or ask for wider rights.

## The fix card

The app shows a denial as the built-in Jig card `vam.fix`. Its data comes from the denial: `text`, `change`, `target`, and `offer` (you may apply it) or `ask` (someone else holds the right). Both buttons are a plain Jig `submit`. There is no fix route of its own: a click answers the denial's `decisionRef` through the change-requests route.

`POST /v1/change-requests/{decisionRef}/decide` with `{"decision": "approve" | "refuse"}`. It needs scope `runs:write` and an `Idempotency-Key`. The host reads the stored denial and works out the change, the target and who acts. Anything else in the body is ignored. Every click leaves one row in the queue with `source: "denial"`.

What an approve does depends on the change and on your rights:

| Change | You can apply it | Someone else holds it |
|---|---|---|
| `CONNECT_CONNECTOR` | Recorded. `next: {form: "connect", target}` opens the connect flow. | n/a |
| `SET_SECRET` | Recorded. `next: {form: "secret", scope, target}` opens the secret form. | Sent to the org admins. |
| `ENABLE_CONNECTOR` | Recorded (org admin). `next: {form: "enable", target}`. | Sent to the org admins. |
| `ALLOW_TOOL`, `ALLOW_HOST` | Added to the agent's draft permissions (agent owner). | Sent to the agent's owner. |
| `SET_SPACE_VERSION` | The Space moves to the new version. | n/a |

The answer is the queue row plus `note`, a sentence the card shows, `existing`, and `next` when a form should open. Each person who is sent the fix gets a `change.requested` notification and decides it in the change-requests queue. The requester gets `change.decided` when they do. See [Change proposals](/orchestrator/change-proposals/).

| Status | Meaning |
|---|---|
| 200 | Applied, recorded, sent or dismissed. Asking from another card for the same fix while an ask is waiting answers 200 with `existing: true`, and nobody is told again. |
| 404 | `denial not found`. One answer for every bad reference: unknown, someone else's, nothing to fix, or older than 30 days. |
| 409 | This card was already answered (a second click on the same card, whatever its `Idempotency-Key`), or nobody can be asked right now (installed agent, owner gone or deactivated). |
| 429 | More than 10 `ALLOW_HOST` asks for one agent from you in 24 hours. |

You can only answer your own denial. You are never a recipient, and a deactivated user is skipped. `RAISE_LIMIT`, `REQUEST_AGENT_ACCESS` and `STOP_RUN` show the card with no buttons.

Fix requests filed before this change move into the queue once, on upgrade (the last 14 days); `POST /v1/fix-requests` and the `fix.requested` kind are gone.

## In the CLI

When the error body has a denial, `vam` prints it before falling back to message matching:

```
Wrong: ...
Expected: An org admin can enable microsoft-365 for this organization.
Ask: an org admin to enable microsoft-365; vam change-requests approve dnl_...
```

- `Fix:` is a command you can run yourself.
- `Ask:` is a fix someone else applies. It ends with the `vam change-requests approve` command.

`vam change-requests approve <decisionRef>` answers the card from the terminal and prints the host's note.

See also [Host API](/orchestrator/api/#errors).
