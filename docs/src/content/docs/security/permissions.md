---
title: Permissions
description: How tool and internet rules are stored, resolved and enforced, and where untrusted vendor text is fenced.
status: shipped
proves:
  - always-allow-and-always-deny-are-remembered
  - always-allow-on-a-released-agent-stops-the-asking
  - always-deny-on-a-released-agent-blocks-later-calls
  - a-saved-choice-is-listed-and-can-be-reset
  - a-saved-choice-is-only-the-owners
  - a-new-version-that-denies-the-tool-wins-over-a-saved-choice
  - a-saved-choice-pauses-after-the-chat-reads-flagged-text
  - an-outside-trigger-asks-despite-a-saved-choice
  - a-colleagues-request-asks-despite-a-saved-choice
  - a-shared-app-run-never-offers-always
  - a-schedule-uses-the-choices-of-its-workspace
  - a-background-job-uses-and-saves-the-main-workspaces-choices
  - crates/vam-orchestrator/src/api/decide/press_tests.rs::an_always_press_with_amended_arguments_saves_nothing
  - injected-text-cannot-start-a-playbook
  - an-agent-that-may-not-read-threads-is-not-offered-the-tool
  - crates/vam-orchestrator/tests/permissions_api_tests.rs
  - crates/vam-orchestrator/tests/member_draft_agents_tests.rs
  - crates/vam-orchestrator/tests/legacy_permissions_tests.rs
  - crates/vam-security/tests/pdp_tests.rs
  - crates/vam-security/src/permissions.rs::j1_defaults_allow_read_only_ask_mutable_external_and_open_internet
  - crates/vam-security/src/permissions.rs::default_deny_internet_allows_only_listed_hosts
  - crates/vam-security/src/permissions.rs::host_specificity_table
  - crates/vam-security/src/vendor_text.rs::closing_marker_cannot_escape
  - crates/vam-security/src/vendor_text.rs::fenced_body_reads_back_a_fence_without_the_nonce
---

Permissions are data on the agent. The host reads them, resolves them to one decision per tool call
and per outbound host, and enforces that decision. The guest cannot change them.

## Where each part lives

| Part | What it does | Where in code |
|---|---|---|
| Permissions data | Tool rules and internet rules on the agent spec (`AgentPermissions`). | `crates/vam-security/src/permissions.rs` |
| Resolver | The most specific matching rule inside a scope decides. Across scopes the strictest wins; source and org rules can only tighten. | `permissions.rs:1-10` |
| Tool decision | `resolve_tool`, `explain_tool`. A decision is allow, ask (human approval) or deny. | `permissions.rs:195`, `:237` |
| Internet decision | `resolve_internet` compiles host rules to Cedar; `explain_host` says which rule decided. | `permissions.rs:274`, `:342` |
| Policy decision point | The `PolicyDecisionPoint` trait, with a Cedar engine behind it. | `crates/vam-security/src/pdp.rs:289`, `engine.rs:15` |
| Enforcement point | The orchestrator evaluates each tool intent and, on a suspend, parks the run for approval. | `crates/vam-orchestrator/src/security.rs` |
| Egress enforcement | The session's egress authorizer is built from the agent's internet rules. | [Network](/network/overview/) |

## Defaults

* Read-only tools are allowed. Mutable-external tools, including MCP tools with no stored class, ask
  (`permissions.rs:1-13`; test `j1_defaults_allow_read_only_ask_mutable_external_and_open_internet`).
* [`read_threads`](/runtime/tools/#earlier-threads), which reads the person's own earlier threads, is kept without a
  card under `default: deny`, `default: ask` and an old-format policy. To turn it off, add a rule
  `{ target: "builtin:read_threads", decision: deny }` to the agent (`ask` shows the approval card instead); an
  organisation or source block on it applies too. It takes effect from the next run.
* **An agent with no `internet` setting resolves to allow** (`permissions.rs:277-279`). Private,
  loopback and metadata addresses are still refused by the IP floor, whatever the rules say.
* Setting the internet default to deny allows only the listed hosts (test
  `default_deny_internet_allows_only_listed_hosts`). A more specific host rule beats a less specific
  one (`host_specificity_table`).

## Using them

* `vam agent permissions get <agent> [--effective]` prints the draft, or the decided table.
* `vam agent permissions set <agent> -f file.json` replaces the owner's draft. A member may set permissions on their own draft. Then every ref in `advanced` must be a release, and `capabilityPolicy` and `hitlPolicy` are refused with a 400. A member's draft gets the same defaults as any agent. See [Member agents](/orchestrator/member-agents/).
* `vam agent permissions web <agent> on|off` turns web search and fetch on or off (off by default).
* `vam agent permissions presets` lists starting rule sets, served by `GET /v1/permission-presets`.
* `vam agent migrate` moves a draft off the legacy fields; `vam policy explain` explains a tool or,
  with a host argument, an outbound host.

(`crates/vam-cli/src/cmd/permissions.rs:19-52`, `catalog.rs:78`, `:193`.) The API side is covered by
`crates/vam-orchestrator/tests/permissions_api_tests.rs`.

## Approvals

When a tool asks, the run waits for a person, who can allow the call once or deny it. Where the card
offers it, "Always allow" and "Always deny" are remembered:

* On a run of the owner's own **draft**, the choice is written into the draft as a tool rule
  (`always-allow-and-always-deny-are-remembered`). Someone else's draft run is once only.
* On a **released** run, the choice is saved for that agent in that workspace, until its owner
  resets it (next section). The release itself is not changed.

## Saved choices on released agents

### Saving

A press is `POST /v1/approvals/{id}/decide` with `remember`, or
`vam approve decide <ID> --decision approved --always allow` (`rejected` with `deny`). The choice, the
decision and the button are stored in one step, so a press that fails saves nothing. The waiting call
runs or is refused at once (`always-allow-on-a-released-agent-stops-the-asking`,
`always-deny-on-a-released-agent-blocks-later-calls`). Only the owner of the workspace can press: not
an admin, an App key, a Slack button, a trigger or the agent itself (`a-saved-choice-is-only-the-owners`).

The card offers "Always" (`alwaysOffered` true) only when the ask comes from the agent's own tool rule
or default, and the words driving the run are the owner's. A press on a card that does not offer it,
or on a card past its deadline, answers 409, saves nothing and leaves the card as it was. A press that
also sends `amendedArgs` answers 400: allow the edited call with `AMENDED` instead. A card that was
opened before this behaviour was installed stays once only.

### What a choice covers

One choice is for one workspace, one agent and one tool, such as `builtin:write_file`.

* A choice for a connected app's tool covers every connection to that server.
* It is used by the owner's chats in the workspace, by the owner's own schedules and by hand-offs from
  those runs. A hand-off uses the choices of the workspace the other agent works in. A background job
  reads and saves the choices of its main workspace (`a-schedule-uses-the-choices-of-its-workspace`,
  `a-background-job-uses-and-saves-the-main-workspaces-choices`). A pinned card that refreshes itself
  does not use them.
* "Always allow" answers only that ask. Every other check still applies, such as file path limits,
  playbook guards and the confirmation of a call that may already have taken effect.
* "Always deny" refuses the call with no card and tells the agent: "The person chose Always deny for
  this tool in this workspace. They can reset it in the agent's Permissions."
* If the agent version of the run allows or denies the tool by its own rule, that rule wins
  (`a-new-version-that-denies-the-tool-wins-over-a-saved-choice`).
* Pressing the other button later replaces the choice. Other cards already open stay open, and the
  answer on each decides its own waiting call and no other.

These asks are never answered by a choice: a demand from a skill, a connection (`ask_tools`), an
organization rule or an attached policy; an agent still on the old policy format; a question, a
proposed change, asking a colleague or answering one, and starting a background job; and page buttons.

### When choices pause

A saved choice counts only while the words driving the run are the owner's. While one of the causes
below holds, "allow" and "deny" both pause: the call gets a card with only Allow once and Deny, and
the choice stays saved. `lockedReason` says why.

| Cause | `lockedReason` |
|---|---|
| The run is in a shared App | `shared App: asks every time` |
| An outside trigger started the run (not the owner's own schedule) | `started by an outside trigger: asks every time` |
| A colleague's request or reply is in the chat | `a colleague's words are in this chat: asks every time` |
| The scan marked suspicious text | `suspicious text in this chat: asks every time, a new chat starts clean` |
| Whose words drive the run cannot be checked | `could not check whose words are in this chat: asks every time` |

The pause lasts for every later run in that chat, also after the chat is shortened or the node
restarts. It follows the run into hand-offs, background jobs, reports, and schedules or delayed
messages made in that chat. A new chat in the same workspace starts clean
(`a-saved-choice-pauses-after-the-chat-reads-flagged-text`,
`an-outside-trigger-asks-despite-a-saved-choice`, `a-colleagues-request-asks-despite-a-saved-choice`,
`a-shared-app-run-never-offers-always`).

Other once only cards say `an attached policy asks every time`, `a card refresh asks every time`,
`a page button asks every time`, `a question is asked each time`, `a change the agent proposes is
decided each time`, `a request to a colleague is approved each time`, `an answer to a colleague is
approved each time`, `a background job is approved each time`, `a memory change after flagged web or
tool text is confirmed each time`, `an identical call that may already have taken effect is confirmed
each time`, `legacy policy`, or the name of the skill or connection that asks. A card with nothing more
exact to say carries `released version: approvals are once only`. It is about that one card, not the
agent.

### List and reset

* `GET /v1/agents/{urn}/permissions/effective` lists the caller's own choices for the agent in
  `savedChoices`, each with its workspace's name. Nobody else's are listed.
* `DELETE /v1/agents/{urn}/permissions/choices/{choice_id}` resets one (needs `approvals:write`). It
  answers 204, or 404 for a choice that is unknown, already reset or not the caller's.
  A reset counts from the next tool call, also in runs that are going
  (`a-saved-choice-is-listed-and-can-be-reset`).

There is no `vam` command for the list or the reset. Erasing a workspace deletes its choices.

### The record

The run receipt shows the press as `approved-always` or `rejected-always`. A later call that a choice
decided is its own line with `decidedBy: saved_choice`, never shown as approved by the person. A reset
writes `vam.v1.permission.choice_reset` to the audit ledger ([Event catalog](/telemetry/event-catalog/)).

### Known limits

* A run that was already going when the node was updated to this version pauses choices in its chat for
  good. A new chat starts clean.
* If a tool's connection needs a sign-in, that card comes first, also when the tool has a saved "Always
  deny". The refusal follows after the sign-in.
* "Always allow" on `run` covers every command.
* On a playbook that itself asks before it starts, "Always allow" on the tool still leaves the
  playbook's own card.
* The suspicious text scan covers the web and connected apps through VAM's tools. It does not cover
  what a command prints or what is in a file.
* Words from a colleague, or suspicious text, that the agent saved to memory can come up later in a
  clean chat, and do not pause it.
* For chats that were already shortened before the node was updated, VAM knows only about the runs it
  can still see.
* While a chat is paused, a saved "Always deny" gives a card too, and not a silent refusal.
* After a plain "Allow once" with no saved choice, the exact same call can run again in that run.
* A saved "Always deny" answers only an ask. If a new version allows the tool, that rule wins.

## Cedar and the legacy path

An agent spec may still carry a `capabilityPolicy`, a Cedar policy. It is the legacy path: new work
uses permissions data, and `vam agent migrate` converts a draft. The Cedar engine, shadow mode and
the policy bundle digest are covered by `crates/vam-security/tests/pdp_tests.rs`; the legacy fields
by `crates/vam-orchestrator/tests/legacy_permissions_tests.rs`.

## Untrusted vendor text

Tool results, tool errors, tool descriptions and server instructions from MCP and hosted brokers are
wrapped in a marker fence carrying a random nonce (`crates/vam-security/src/vendor_text.rs:31-36`,
`:58-64`, `:127`), and scanned for injection patterns (`:263`). Text inside the fence cannot close it
(`closing_marker_cannot_escape`), and the body reads back without the fence
(`fenced_body_reads_back_a_fence_without_the_nonce`). Proved at the run level by
`injected-text-cannot-start-a-playbook`.

## Not proved

* Confinement of custom in-VM tools. No scenario shows it.
* Fencing makes injected text recognisable; it does not stop a model from following it.
