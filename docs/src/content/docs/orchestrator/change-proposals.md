---
title: Agent-proposed changes
status: shipped
proves:
  - proposal-for-a-released-agent-says-when-it-takes-effect
  - proposal-for-an-undeclared-host-is-refused
  - proposal-for-an-undeclared-connector-is-refused
  - proposal-cannot-be-approved-from-a-notification
  - proposal-the-member-cannot-apply-goes-to-the-admin
  - only-the-chosen-assistant-with-the-rule-offers-chores
  - a-chore-that-is-not-allowed-gets-its-reason
  - a-secret-added-from-the-chat-works-in-that-chat
  - a-secret-card-waits-for-the-right-secret
  - a-company-secret-goes-to-an-admin-who-saves-it-first
  - an-assistant-gets-any-account-connected-in-the-same-chat
  - a-website-allowed-for-an-agent-works-after-its-release
  - a-tool-allowed-for-an-agent-is-saved-in-its-draft
  - an-assistant-changes-only-the-persons-own-agents
  - a-rule-the-person-wrote-is-not-undone-from-the-chat
  - only-the-chosen-assistant-with-the-rule-may-pin
  - the-assistant-pins-an-app-without-asking
  - the-assistant-moves-and-unpins-an-app
  - an-app-of-another-workspace-is-pinned-by-its-title
  - an-unclear-pin-changes-nothing
description: How an agent proposes one change from a closed list, what the host checks, who decides it, and how it is applied.
---

An agent that needs a host, a tool, a secret or a connector can only fail unless it can say so. `propose_change` lets it ask for one change from a closed list. A person decides. Nothing changes without a person, and the agent never writes the card.

## Turning it on

The tool is off. An owner turns it on for a run with the harness switch `human.proposeChange` (`harness: { human: { proposeChange: true } }`). With the switch off, and without the rule for [chores](#chores-a-persons-own-assistant), the tool is not in the model's catalog, and a call is refused.

This part of the page is about a run with the switch. A person's own assistant asks for secrets, accounts, and websites or tools of the person's other agents in another way, described under [Chores](#chores-a-persons-own-assistant).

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

## Chores: a person's own assistant

You ask your assistant to add a secret or to connect an account. It fills in the form, VAM checks it and writes the card, and you type the value or sign in outside the agent. The same chat then goes on with it. The agent never sees the value.

You can also ask it to let another of your agents reach a website or use a tool. You approve the card, and VAM writes one rule in that agent's draft. It works after that agent is released.

### Who may ask

The tool opens for chores, also with the switch off, when all of these hold. VAM checks them when the run starts and again at each call.

- The released version of the agent has an `allow` rule for exactly `builtin:propose_change`. A default, a pattern like `builtin:*`, an `ask` rule or a draft doesn't open it.
- The person started the run themselves: not a schedule, a trigger, another agent, an App or an App's key.
- The agent is the person's chosen assistant: their own pick, or else the company's default.

The rule alone opens `SET_SECRET`, `CONNECT_CONNECTOR` and `ALLOW_HOST`, and also `ALLOW_TOOL` with the input `agent`. `ALLOW_HOST` without `agent` is for this task only, and an org admin decides. `ENABLE_CONNECTOR` still needs the switch.

### Asking for a secret

`SET_SECRET` takes three more inputs. No other change takes them, and neither does a run that may not do chores.

```json
{ "change": "SET_SECRET", "target": "bank/api", "reason": "To read your balance",
  "website": "api.bank.com", "forWhom": "me", "auth": { "type": "header", "headerName": "X-Api-Token" } }
```

| Input | Rule |
|---|---|
| `target` | The name: 1 to 64 lower-case letters, digits, `-`, `_` and `/`. It starts with a letter and ends with a letter or digit. |
| `website` | Exactly one public name, with no scheme, path, port, IP address or `*`. |
| `forWhom` | `me` or `everyone`. Left out, it is `me`. |
| `auth` | The key type `bearer`, `header` or `basic`, as in `PUT /v1/secrets`. It never has a value. Left out, the person chooses, also from the other types. |

### Asking for an account

`CONNECT_CONNECTOR` takes any connector that is switched on for the company and that the person isn't connected to, or must sign in to again. No skill needs to declare it.

### Asking for a website or a tool for another agent

`ALLOW_HOST` and `ALLOW_TOOL` take one more input, `agent`: the id of one of the person's own agents, or its name. An own agent is one whose draft belongs to the person. An agent from the marketplace is not.

```json
{ "change": "ALLOW_HOST", "agent": "Invoices", "target": "api.bank.com", "reason": "It reads your statements there" }
```

| Change | Target |
|---|---|
| `ALLOW_HOST` | Exactly one public website. No skill needs to declare it. |
| `ALLOW_TOOL` | One tool that the agent's page lists, by its short or full name (`create_issue`, `mcp:mcp.linear.app/create_issue`). Not a pattern, and not a tool of VAM that a rule switches on. |

VAM compares what the draft decides now with what it would decide with the new rule. The change must allow more than now, and only the general rule may give way: the agent's default, `tools:*` or `internet:*`. A narrower rule that someone wrote, such as `*.bank.com` or `skill:invoices/*`, is never undone from the chat. Neither is the person's own "Always deny" for that tool. For an agent with a hand-written policy (`permissions.advanced`) no tool can be asked for, because the policy may still refuse it.

### What is refused

Nothing is stored for a refused call, and no card is made. Each text begins with `propose_change:`.

| Case | Text |
|---|---|
| No person started the run | "A person must be in the chat." With `agent`: "Only the person's own assistant can ask for this." |
| A new input in a run that may not do chores, or an agent with the rule that isn't the person's assistant, with the switch off | "Only the person's own assistant can ask for this." |
| An input of a secret with another change | "website, forWhom, auth are only for SET_SECRET." |
| `agent` with another change | "agent is only for ALLOW_HOST and ALLOW_TOOL." |
| `ALLOW_TOOL` without `agent`, with the switch off | "Say which of the person's agents, in `agent`." |
| `ENABLE_CONNECTOR` with the switch off | "this run may ask only for SET_SECRET, CONNECT_CONNECTOR, ALLOW_HOST, ALLOW_TOOL." |
| No such agent, or one that the person can't see. A name counts only for the person's own agents | "Agent not found." |
| The id of an agent that isn't the person's own | "The person can't change this agent. Ask its owner, or look at its page." |
| A name that more than one own agent has | "More than one agent has this name. Give the id:", and at most five ids |
| The assistant itself | "You can't change your own rules. For a website, ask without `agent`: it is then for this task only." |
| An agent with the older kind of rules | "This agent has the older kind of rules. The person must convert them on its page first." |
| A tool that the agent doesn't have | "This agent has no such tool.", and at most ten names that share a word with it |
| The draft allows it already | "Nothing to ask. The agent's draft allows this already. If it doesn't work yet, the agent must be released." |
| A narrower rule decides, or the change would have no effect | "Another rule decides this. The person can look at it on the agent's page." |
| No website, or not one exact public name | "Give one website, like api.bank.com." |
| The person or the company has a secret with this name, or with its stand-in | "Choose another name. Changing a secret is done in Settings." |
| The person has a card or a request open for the name | "This name is already waiting for a person." |
| A name that VAM keeps for itself, such as a model's key | "This name is kept for VAM. Choose another name." |
| A wrong name, `forWhom` or `auth` | The rule, after the name of the field |
| Something that looks like a key | "Never put a key here. The person types it on the card." |
| No connector has the id | "There is no connector with this id." |
| The account is connected already | "Nothing to ask." |
| The connector is off, or waits for an admin's consent | "An admin must switch it on first, on this page: #/org-settings/connectors" |

The [limits](#limits) are the same. For another agent, the 24 hours after a refusal count for that agent and target.

### The card's extra fields

| Field | Value |
|---|---|
| `form` | `secret`, `connect`, or `none`. For a secret `none` means that an admin must finish it. For a website or a tool of an agent there is nothing to fill in: the person approves or refuses |
| `website`, `forWhom`, `auth` | For a secret, from the checked call |
| `agentName` | The name of the agent that asks |
| `wordsNote` | VAM's line when the words in the chat may not be the person's |

A card made the older way has none of them.

For another agent, `title` names it, `target` is the website or the tool's full name, and `effect` says what the draft decides now and after the change. The risk is `high` for a website and `medium` for a tool.

### Confirming

First save the secret (`PUT /v1/secrets`) or connect the account, then approve the card. VAM looks whether it is really there. If it isn't, `POST /v1/approvals/{id}/decide` answers 409, nothing is recorded, and the card stays open:

| What is wrong | Text of the 409 |
|---|---|
| No secret has this name where the card wants it: only for the person, or for everyone | "Save the value first, for you only." or "Save the value first, for everyone." |
| It is saved for another website, or for more than one | "Save it again with only this website: api.bank.com" |
| It is another kind of secret, or has no key type | "Save it again with a key type." |
| The account isn't connected | "Connect the account first." |
| The agent isn't the person's assistant any more | The reason. A saved secret stays. |
| The agent to change isn't the person's own any more | "You can't change this agent any more. Nothing was changed." |
| The person's sign-in may not write drafts | "This sign-in may not change agents. Nothing was changed." |
| Its draft changed, so that the card isn't true any more | "This agent has changed. Refuse this card and ask again." |

The key type that was saved counts, also when it is another one than on the card. A chore can't be decided from a notification, nor with "Always allow" or "Allow for this run".

The agent then gets `outcome`, `website`, `standIn` (`vamsec_bank_api`) and `header`, the line to write (`X-Api-Token: vamsec_bank_api`). It never gets the user name or the text before the key. The secret works from the next request, in every open chat it belongs to. It opens no website: `note` says when the agent can't reach this one yet, and how to ask for it. After an account with an MCP server, the run goes on in a fresh machine, because tools are listed only when a machine starts.

### After a yes for another agent

VAM writes one `allow` rule for exactly this website or tool in the agent's draft, with the person's rights. No other rule, no released version and no open chat changes. The draft is checked once more in one step with the write, so a rule that was saved in between stays; the outcome is then `failed`. If the draft allows it by then, nothing is written. The request never goes to an admin or another owner.

The assistant is told that the rule is in the draft, or that the draft allows it already, that nothing works before a release, and that only a person can release. A workspace of that agent keeps the version it began with, so after the release it works in a new workspace, or once the old one is [moved to the new version](/orchestrator/space-upgrade/). A website's rule also lets the agent use keys that are saved for that website.

### A secret for everyone

An org admin saves it and finishes on their own card. When anyone else approves, the request goes to the admins, and the run goes on at once with `sent`. The admin saves the value for everyone, then approves the change request. Before that, `POST /v1/change-requests/{id}/decide` answers 409 with the same texts, and the request stays open.

The run's [receipt](/security/run-receipt/) lists each chore that was answered, under `changes`.

## Pinning apps

Your assistant can pin, move and unpin your apps when you ask. It does so at once, with no card, and the chat shows a line for each change, with Undo. The tool is `pin_app`. A run has it only when the released version of the agent has an `allow` rule for exactly `builtin:pin_app` and the rest of [Who may ask](#who-may-ask) holds. VAM checks this again at each call. A company's rule for the tool still counts.

```json
{ "app": "Sales", "action": "pin", "place": "sidebar" }
```

| Field | Rule |
|---|---|
| `app` | The page id or the whole title of an app of yours, in any of your workspaces. Capital letters don't matter. |
| `action` | `pin` or `unpin` |
| `place` | `sidebar`, or a dashboard's name. The first dashboard is `Main`. |

Only the named place changes. An app is on one dashboard at most, so pinning it to another dashboard moves it. Without `place`, `pin` means the sidebar and `unpin` means every place. An app that leaves its last place is unpinned.

The answer says where the app was and is. `outcome` is `unchanged` when there was nothing to do, and `before` and `after` are `null` when the app isn't pinned.

```json
{ "outcome": "changed", "app": "Sales",
  "before": { "dashboard": "Main", "sidebar": false }, "after": { "dashboard": "Main", "sidebar": true } }
```

A refused call changes nothing. Each text begins with `pin_app:`.

| Case | Text |
|---|---|
| No person started the run, or it is an App's | "A person must be in the chat." |
| The agent isn't the person's assistant, or its rules don't name the tool | "Only the person's own assistant can pin apps." |
| No app of the person has this title or id | "The person has no app with this name." |
| It is a card, a document or a deck | "Only apps can be pinned from the chat. The person can use Pin on it." |
| Several apps have this title | "More than one app has this name. Use the id:", and up to 10 of them |
| No dashboard has this name | "There is no dashboard with this name. There are:", and the names |
| The run made 10 changes already | "10 pin changes are the most for one task. The person can use Pin in the app." |
| VAM can't read or save | "VAM could not save this. Nothing was changed." |

Each change is saved together with an `outbox.card` event whose `source` is `pin` ([event catalog](/telemetry/event-catalog/)). The [receipt](/security/run-receipt/) lists it under `changes` as `PIN_APP` or `UNPIN_APP`, with the app's page id and no dashboard, because dashboards are private.

## When the approver cannot apply it

The host sends the proposal to the people who can (the agent's owner, or org admins), and the run resumes at once with the result `sent`: "Nothing has changed yet; carry on without it or tell the user." They see it in `GET /v1/change-requests` and get a `change.requested` notification. The requester gets `change.decided` when it is decided.

## Routes and commands

Each row of a list has `website`, `forWhom` and `proposedBy` (the agent that asked). They are empty for a proposal that isn't a chore, and for another agent only `proposedBy` is set: `agentUrn` is then the agent that changes. Only the person sees that row, with `scope=mine`.

| Route | Use |
|---|---|
| `GET /v1/change-requests?state=pending\|approved\|refused\|failed\|all` | Proposals waiting for the caller. An org admin sees the ones for org admins; an agent's owner sees that agent's. |
| `GET /v1/change-requests?scope=mine` | The caller's own proposals. `state` works here too. |
| `POST /v1/change-requests/{id}/decide` `{ "decision": "approve" \| "refuse", "reason"?: "..." }` | Decide a queued proposal with the caller's rights. An unknown id or one the caller cannot see is 404; one already decided is 409; an approver who cannot write the draft gets 403 and the row stays open. A chore answers 409 until its secret is saved. |

`vam change-requests ls [--mine] [--state S] [--all]`, `vam change-requests approve <id>` and `vam change-requests refuse <id>` call these. `vam approve ls` prints the decide command under a parked `propose_change`. Both lists print the website of a chore's secret and who it is for. The CLI cleans the agent's reason and prints it under "the agent says".

Squrell shows the card in the chat, and the Org Settings section "Change requests" lists the queue.
