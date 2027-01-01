---
title: Permissions
description: How tool and internet rules are stored, resolved and enforced, and where untrusted vendor text is fenced.
status: shipped
proves:
  - a-colleague-changes-a-shared-app-from-their-own-chat
  - a-free-button-of-a-shared-app-stays-free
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
  - allow-for-this-run-holds-until-the-run-ends
  - a-this-run-choice-pauses-after-the-run-reads-flagged-text
  - a-this-run-choice-does-not-reach-a-background-job
  - allow-for-this-run-works-on-your-own-draft
  - an-ask-every-time-tool-asks-for-each-call
  - a-risky-step-gets-the-agents-own-card
  - a-scheduled-run-skips-the-risky-step-and-says-so
  - the-agent-knows-what-was-always-allowed
  - a-paused-chat-lists-no-saved-choices
  - an-agent-with-no-tool-rules-makes-tests-and-uses-an-app
  - an-agent-with-no-tool-rules-reaches-nothing-beyond-apps
  - a-rule-that-blocks-an-app-tool-still-wins
  - an-agent-that-asks-by-default-makes-an-app-without-a-card
  - an-agent-that-may-not-run-commands-tests-only-apps-made-of-files
  - crates/vam-orchestrator/src/every_agent/tests.rs::a_run_is_told_which_tools_are_only_for_apps
  - crates/vam-orchestrator/tests/permissions_view_tests.rs
  - crates/vam-orchestrator/tests/permissions_api_tests.rs
  - crates/vam-orchestrator/tests/member_draft_agents_tests.rs
  - crates/vam-orchestrator/tests/legacy_permissions_tests.rs
  - crates/vam-security/tests/pdp_tests.rs
  - crates/vam-security/src/permissions.rs::j1_defaults_allow_read_only_ask_mutable_external_and_open_internet
  - crates/vam-security/src/permissions.rs::default_deny_internet_allows_only_listed_hosts
  - crates/vam-security/src/permissions.rs::host_specificity_table
  - crates/vam-security/src/vendor_text.rs::closing_marker_cannot_escape
  - crates/vam-security/src/vendor_text.rs::fenced_body_reads_back_a_fence_without_the_nonce
  - a-denied-share-saves-nothing
  - always-allow-does-not-skip-the-share-card
  - one-card-covers-the-retry-after-a-similar-fact
---

Permissions are data on the agent. The host reads them, resolves them to one decision per tool call
and per outbound host, and enforces that decision. The guest cannot change them.

## Where each part lives

| Part | What it does | Where in code |
|---|---|---|
| Permissions data | Tool rules and internet rules on the agent spec (`AgentPermissions`). | `crates/vam-security/src/permissions.rs` |
| Resolver | The most specific matching rule inside a scope decides. Across scopes the strictest wins; source and org rules can only tighten. | `permissions.rs:1-10` |
| Tool decision | `resolve_tool`, `explain_tool`. A decision is allow, ask (human approval) or deny. A tool rule can also say `askEveryTime`. | `permissions.rs:195`, `:237` |
| Internet decision | `resolve_internet` compiles host rules to Cedar; `explain_host` says which rule decided. | `permissions.rs:274`, `:342` |
| Policy decision point | The `PolicyDecisionPoint` trait, with a Cedar engine behind it. | `crates/vam-security/src/pdp.rs:289`, `engine.rs:15` |
| Enforcement point | The orchestrator evaluates each tool intent and, on a suspend, parks the run for approval. | `crates/vam-orchestrator/src/security.rs` |
| Egress enforcement | The session's egress authorizer is built from the agent's internet rules. | [Network](/network/overview/) |

## Defaults

* Read-only tools are allowed. Mutable-external tools, including MCP tools with no stored class, ask
  (`permissions.rs:1-13`; test `j1_defaults_allow_read_only_ask_mutable_external_and_open_internet`).
* **Apps made of files are part of VAM.** An agent with no rule that names one of `page_publish`, `try_app`,
  `use_app`, `load_skill`, `read_file`, `write_file`, `edit_file`, `delete_file` and `glob` is offered it, whatever its
  default says. Its default steps aside only for an app call: reading and searching `apps/` and the pages guide,
  writing an app's own files, publishing and testing an app made of files, using an app, and loading `vam-pages`
  (`crates/vam-orchestrator/src/every_agent.rs`). Any other call follows the agent's own rules and default, and a
  refusal says what the tool may do without them. A rule that names the tool wins, and so does a `forbid`, a
  playbook's guard, a path limit and a saved "Always deny". A shared App's run gets none of this. A test of an app
  with `page.json` runs its program, so it also needs `run`. A record of an allowed app call has scope `platform` and
  the rule "apps are part of VAM".
  No app call writes in the folder of a published app with `page.json`. `use_app` isn't offered in a background job,
  and `try_app` only with `page_publish`.
* **Links and second names in `apps/`**, for every agent: the file tools refuse a path in `apps/` that goes through a
  link, and `write_file` and `edit_file` give a file with two names its own copy before they write.
* **Path rules see one form of a path** (`crates/vam-spec/src/workspace_path.rs`, the rule the node and the
  machine both read a path with). For a file tool (`read_file`, `view_page`, `write_file`, `edit_file`,
  `delete_file`, `glob`, `grep`, `try_app`), `context.path` is the full address on both checks, the one on the tool
  and the one on the file: `apps/x`, `./apps//x` and `/mnt/drive9/workspace/apps/x` are all judged as
  `/mnt/drive9/workspace/apps/x`, so a rule on a file tool names the full address. The workspace and the skills
  folder themselves end in a slash. `page_publish` is judged by the short path it reads (`apps/x`), and another
  tool's `path` stays as sent. A slash given at the end is kept for `glob` and `grep` only. So a `forbid` on a
  folder's contents, such as `*/private/*`, also refuses `glob` and `grep` of that folder. On the check on the
  tool, a rule that names only short paths (`apps/*`, with or without `./` in front) is judged on the short form
  alone. One that names both forms is judged on both: a `forbid` refuses if either matches, a `permit` must hold on
  each. On the check on the file, a `forbid` with a short path refuses on either form.
* **A search keeps to the path rules.** `glob` and `grep` are refused when their folder can hold, at any depth,
  something that a rule keeps from being read: a `forbid` on `ReadFile`, a path `forbid` on `read_file` or on the
  search itself, or a `permit` on `ReadFile`, or one that names paths on `read_file` or the search, that leaves a
  part of the folder out. Every rule set of the run counts,
  a shared App's limit included, and a rule that can't be compared with a folder counts. The refusal does not name
  what is closed; search a smaller folder. The default rules forbid no reading.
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
offers it (`alwaysOffered` true), there are three more answers: "Allow for this run", "Always allow"
and "Always deny". They are offered together or not at all.

* On your own **draft**, "Always" is written into the draft as a tool rule
  (`always-allow-and-always-deny-are-remembered`). "Allow for this run" leaves the draft as it is.
  Someone else's draft run is once only.
* On a **released** run, "Always" is saved for that agent in that workspace until you reset it (next
  section). The release does not change.

## Saved choices on released agents

### Saving

A press is `POST /v1/approvals/{id}/decide` with `remember`, or
`vam approve decide <ID> --decision approved --always allow` (`rejected` with `deny`). The choice, the
decision and the button are stored in one step, so a press that fails saves nothing. The waiting call
runs or is refused at once (`always-allow-on-a-released-agent-stops-the-asking`,
`always-deny-on-a-released-agent-blocks-later-calls`). Only the owner of the workspace can press: not
an admin, an App key, a Slack button, a trigger or the agent itself (`a-saved-choice-is-only-the-owners`).

The card offers these answers only for a plain ask: one that comes from the agent's own tool rule or
default, while the words driving the run are the owner's. This is also true on your own draft. Rules
already in a draft keep working when the card is once only. A press on a card that does not offer it,
or on a card past its deadline, answers 409, saves nothing and leaves the card as it was. A press that
also sends `amendedArgs` answers 400: allow the edited call with `AMENDED` instead. A card that was
opened before this behaviour was installed stays once only.

### Allow for this run

Send `remember: REMEMBER_THIS_RUN` to `POST /v1/approvals/{id}/decide`. There is no `vam` flag, and
Slack cannot press it. Another decision, or `amendedArgs`, is a 400. Only the owner can press it.

The waiting call runs, and that tool stops asking until the run ends
(`allow-for-this-run-holds-until-the-run-ends`, `allow-for-this-run-works-on-your-own-draft`). It holds
through other cards, restarts and new messages in the same run. A hand-off, a background job or a
scheduled run asks on its own card (`a-this-run-choice-does-not-reach-a-background-job`). Every safety
check still applies.

It ends with the run. Resetting a saved choice for the same tool in the workspace ends it too. It is
not listed in `savedChoices`.

It pauses like a saved choice (`a-this-run-choice-pauses-after-the-run-reads-flagged-text`). If the
chat is paused between the card and the press, your draft runs the waiting call once, and a released
agent asks once more. A saved "Always deny" wins over it; only the waiting call follows the card you
press.

A draft run that cannot hold a choice (no chat of its own, or no agent in the workspace) gets a once
only card that says it could not check.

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
  this tool in this workspace. They can reset it in the agent's Permissions." (not for an
  `askEveryTime` tool, which shows a card)
* If the agent version of the run allows or denies the tool by its own rule, or says `askEveryTime`,
  that rule wins
  (`a-new-version-that-denies-the-tool-wins-over-a-saved-choice`).
* Pressing the other button later replaces the choice. Other cards already open stay open, and the
  answer on each decides its own waiting call and no other.

These asks are never answered by a choice: a demand from a skill, a connection (`ask_tools`), an
organization rule or an attached policy; an agent still on the old policy format; a question, a
proposed change, asking a colleague or answering one, and starting a background job; page buttons; and
a tool marked `askEveryTime`.

### When choices pause

A saved choice counts only while the words driving the run are the owner's. While one of the causes
below holds, "Allow for this run", "allow" and "deny" all pause: the call gets a card with only Allow once and Deny, and
the choice stays saved. `lockedReason` says why.

| Cause | `lockedReason` |
|---|---|
| The run is in a shared App | `shared App: asks every time` |
| An outside trigger started the run (not the owner's own schedule) | `started by an outside trigger: asks every time` |
| A colleague's request or reply is in the chat | `a colleague's words are in this chat: asks every time` |
| The scan marked suspicious text | `suspicious text in this chat: asks every time, a new chat starts clean` |
| Whose words drive the run cannot be checked | `could not check whose words are in this chat: asks every time` |
| A tool that [brings other people's words](/authoring/skill-manifest/#3-security--safety-attributes) was allowed in the chat | `other people's words are in this chat: asks every time, a new chat starts clean` |
| The agent read, asked or pressed a [shared app](/runtime/tools/#shared-apps) | `this chat holds words from a shared app: asks every time, a new chat starts clean` |

The pause lasts for every later run in that chat, also after the chat is shortened or the node
restarts. It follows the run into hand-offs, background jobs, reports, and schedules or delayed
messages made in that chat, except that a report does not carry the pause for other people's words. A new chat in the same workspace starts clean
(`a-saved-choice-pauses-after-the-chat-reads-flagged-text`,
`an-outside-trigger-asks-despite-a-saved-choice`, `a-colleagues-request-asks-despite-a-saved-choice`,
`a-shared-app-run-never-offers-always`).

The pause for other people's words starts when a call of such a tool is allowed, so it counts from the
next decision. If it cannot be saved, the call is refused and the tool does not run. It is the weakest
cause: when another one holds too, the card gives that one. A report back from another agent does not
carry it to the chat that receives the report; hand-offs, background jobs, schedules and delayed messages
do.

Words from a shared app are weaker still: every other cause replaces this one, and words from two different apps count
as other people's words. It has one exception. A `:free` button of a shared app shows no card when the only cause is
words of that same app (or of a list of apps), and the agent's rule for `use_app` doesn't ask
(`a-free-button-of-a-shared-app-stays-free`).

A card for a change to settings says `Someone else's words are in this chat.`

Other once only cards say `an attached policy asks every time`, `a card refresh asks every time`,
`a page button asks every time`, `the agent's rule: asks every time`, `a question is asked each time`, `a change the agent proposes is
decided each time`, `a request to a colleague is approved each time`, `an answer to a colleague is
approved each time`, `a background job is approved each time`, `a memory change after flagged web or
tool text is confirmed each time`, `a fact for all your agents is confirmed
each time`, `an identical call that may already have taken effect is confirmed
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

The run receipt shows the press as `approved-for-run`, `approved-always` or `rejected-always`. A
later call that a choice decided is its own line with `decidedBy: saved_choice`, never shown as approved by the person. A reset
writes `vam.v1.permission.choice_reset` to the audit ledger ([Event catalog](/telemetry/event-catalog/)).

### Known limits

* A run that was already going when the node was updated to this version pauses choices in its chat for
  good. A new chat starts clean.
* If a tool's connection needs a sign-in, that card comes first, also when the tool has a saved "Always
  deny". The refusal follows after the sign-in.
* "Always allow" on `run` covers every command.
* "Allow for this run" on `run` covers every command until the run ends.
* On a playbook that itself asks before it starts, "Always allow" on the tool still leaves the
  playbook's own card.
* The suspicious text scan covers the web and connected apps through VAM's tools. It does not cover
  what a command prints or what is in a file.
* Words from a colleague, or suspicious text, that the agent saved to memory can come up later in a
  clean chat, and do not pause it.
* For chats that were already shortened before the node was updated, VAM knows only about the runs it
  can still see.
* While a chat is paused, a saved "Always deny" gives a card too, and not a silent refusal.
* On a tool that is only `ask`, after "Allow once" the exact same call can run again in that run. An
  `askEveryTime` tool asks again.
* If an approved call fails, trying it again may need a new answer.
* A saved "Always deny" answers only an ask. If a new version allows the tool, that rule wins.

## Sharing a fact with all your agents

When a person is in the chat, a `remember` save to [About you](/hosted/memory/#sharing-asks-first) has a card of its own, whatever the rules say short of a deny. It offers only Allow once and Deny. No saved choice (also "Always deny"), no "Allow for this run" and no other approval answers it (`always-allow-does-not-skip-the-share-card`). One Allow runs one call, and can cover one retry after `memory_similar:` (`one-card-covers-the-retry-after-a-similar-fact`). In a scheduled or triggered run and in a shared App no card is shown, and the memory service refuses the save.

## Ask every time

`{"target": "builtin:run", "decision": "askEveryTime"}` in `permissions.tools.rules` gives every new
call its own card, in drafts and releases, unless something denies it
(`an-ask-every-time-tool-asks-for-each-call`). It works for one tool, or all tools of a skill or
connection. It is refused (400) on `tools.default`, `tools:*` and any internet rule.

The card offers only Allow once and Deny. Saved choices (also "Always deny"), "Allow for this run" and
earlier answers do not answer it; saved choices stay listed. `lockedReason` is
`the agent's rule: asks every time`, unless another reason comes first: a page button or a card refresh,
whose words these are, someone else's draft, or a skill, connection or policy.

"Allow once" is used up by one call, with the arguments you approved or changed. It is kept through a
pause or restart until the call starts; a failed or interrupted call does not give it back. A call VAM
already recorded as sent is answered from the record, with no card.

A tool with its own card (asking a colleague, replying, a background job) keeps that card and asks once
per call. If `run_step` itself is marked, a step with filled-in arguments still shows two cards.

A fixed playbook step cannot run a tool that is marked: `run_step` ends with an error and no card. A tool
that is only `ask` has the same limit, unless that exact call was allowed once before in the session.

Effective permissions read `ask` with the reason, and the row stays editable. A release that changes a
tool to or from `askEveryTime` is a minor version; a change to deny is major.

Update every node before you publish an agent that uses it: an older node refuses every tool of that
agent, and an older `vam` command line gives an error on it.

## Risky steps

An agent that has `ask_user` is told to stop before a step clearly bigger than what you asked for or allowed,
also on a tool that runs without a card, and to ask on its own card. It is also told which tools VAM asks about
and what you always allowed ([Agent loop](/runtime/agent/#risky-steps)).

When nobody is there to answer (a schedule, background job, hand-off, report and other runs you did not type),
it is told to skip the step, do the rest and say what it skipped. A playbook that needed the step can end as not
finished. A question it opens anyway still waits.

This is judgement, not a lock. The agent can miss a risky step or ask when it needn't, and nothing it is told or
remembers changes a rule, a saved choice or a safety check. To lock a tool, give it a `deny` or `askEveryTime`
rule, or press "Always deny". Resetting an "Always allow" choice makes VAM ask again.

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
