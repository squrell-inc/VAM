---
feature: private-marketplaces
code: PM (PM1 uses PM-R1 to PM-R99; PM2 starts at PM-R100)
lane: feat/private-marketplaces
phase: PM1 (size M)
title: VAM reads private repos
status: approved
approved_by: the coordinator, under Roshan's instruction of 2026-12-26 19:16Z and 19:20Z, with all three recommendations (R8, R16, R22)
approved_at: 2026-12-26T22:10:04Z
owner_page: https://claude.ai/artifact/X4K84naN2qJDnYsXhthfhx
design: design/private-marketplaces.md (approved by Roshan, 2026-12-26); https://claude.ai/artifact/Nb8ha2HfT8ZfbbCQAmgGJv
tracker: .cursor/workstreams/private-marketplaces.md (made at /build)
repos:
  - VAM           # vam-orchestrator, vam-cli, vam-e2e, e2e/, docs/, sdk/typescript (generated types)
new_routes: []
changed_routes:   # the fields the design names in section 4, nothing else
  - GET /v1/marketplaces
  - POST /v1/marketplaces
  - PUT /v1/marketplaces/{id}
  - POST /v1/marketplaces/{id}/refresh   # the answer only
locked_decisions_relied_on:
  - D23 as amended on 2026-12-26 - a marketplace is public, or a private github.com repo when the node allows it (design/connectors.md).
  - "Private" means that VAM holds a key. There is no second switch (design section 2).
  - Only fine-grained GitHub keys, `github_pat_...` (design section 9, decision 1).
  - Adding, replacing and removing a key are audit events, never with the key (decision 2).
  - Setting off - installed agents keep working; adding, refreshing, installing and updating stop (design section 6).
---

# PM1: VAM reads private repos

Read against VAM `67944f7d` (rc.10, main `efda8648`, merged into the lane). The Git messages in PM-R12 were tried with Git 2.43 and a stand-in server. Nothing else was run.

| Word | Meaning |
|---|---|
| Key | The access key an admin pastes, sent as `accessKey` |
| Setting | `VAMD_PRIVATE_MARKETPLACES` |
| Private marketplace | A marketplace with a row in `node_marketplace_keys` |
| Paused | A private marketplace while the setting is off |
| Full read | What Refresh does today (`refresh_blocking`): index, tags, listings |

Paths without a crate are in `crates/vam-orchestrator/src/marketplace/`.

## Intent

An org admin adds a private github.com repo with a read-only key and installs from it. The node's operator turns this on with one setting.
Public marketplaces work as they do today.

## Out of scope

- The app's screens (PM2).
- GitHub sign-in, a Squrell GitHub app, SSH keys, classic keys, and hosts other than github.com.
- Telling whether a key is read-only or limited to one repo. VAM can't see it. The guide says what to tick.
- Encrypting the repo files that VAM has read. They stay in its data folder as today.
- Uninstalling. A marketplace with an installed listing still can't be removed.
- Any new check of who paid. The setting is the only switch.

## The fields (settled; PM2 builds on them)

**Requests**

| Route | Field | Rule |
|---|---|---|
| `POST /v1/marketplaces` | `accessKey`, string, optional | Left out or `null`: a public marketplace, as today. An empty string: 400 |
| `PUT /v1/marketplaces/{id}` | `accessKey`, string, optional | Left out or `null`: the key stays. A key: replaces the old one or makes a public marketplace private. An empty string: removes the key |
| `PUT /v1/marketplaces/{id}` | `enabled`, boolean, now optional | At least one of the two must be there, else 400. Both may be there |

A key: outer spaces and line breaks are removed; then `github_pat_` and 1 to 244 letters, digits or `_`. Only spaces is a wrong key, not an empty one.

**Answers**

| Where | Field | Value |
|---|---|---|
| `GET /v1/marketplaces`, beside `marketplaces` and `gitAvailable` | `privateAllowed` | Boolean, always there. True when the setting is on |
| Every marketplace object: in the list, and in the answers of POST, PUT and refresh | `private` | Boolean, always there. True when a key is saved |
| The same objects | `accessKeyAddedAt` | Whole number, Unix seconds, like `lastCheckedAt`. When the present key was saved. Absent when `private` is false |

- **Paused** is `private: true` with `privateAllowed: false`. It has no field of its own.
- **An older node** sends none of the three fields, so they are optional in `openapi.yaml` and in the SDK's types ("always" is about nodes with PM1). Absent means that the node can't do private repos, and the app shows nothing about them.
- **A PUT with a key can take as long as an add** (at most about 5 minutes). If the app stops waiting, it asks for the list again and compares `accessKeyAddedAt`; it doesn't report a failure.
- The guide's address: `https://github.com/squrell-inc/VAM/blob/main/docs/src/content/docs/integrations/private-marketplaces.md`

**Errors.** On POST and PUT, a 400 that is about the key begins with `accessKey: `, so the app can show it at the key field. Every other failed read there (no network, 429, 5xx, time-out, Git too old) is a 400 with `could not read the marketplace: ` and today's text. Install and update put that same beginning before every read failure, a refused key too. `lastError` has neither beginning.

| Status | When | Message |
|---|---|---|
| 409 | The setting is off | `Private marketplaces are off on this node.` |
| 409 | A key for the preconfigured Squrell marketplace | `The Squrell marketplace can't have an access key.` |
| 400 | An empty key on POST | `accessKey: must not be empty` |
| 400 | The host isn't github.com | `accessKey: only a repo on github.com can be private` |
| 400 | Not a fine-grained key | `accessKey: must be a fine-grained GitHub key, which starts with github_pat_` |
| 400 | GitHub refuses the key, on POST or PUT | `accessKey: GitHub refused the access key. It may be wrong, expired, or not allowed to read this repo.` |
| 400 | The repo is read without a key, and GitHub hides it | `This repo doesn't exist, or it is private.` (POST puts `could not read the marketplace: ` in front, as today) |
| 400 | PUT with neither field | `body must be { enabled, accessKey } with at least one of them` |

Order of checks:

- **POST:** admin (403), body and empty key (400), today's address rules, setting (409), host, kind of key, today's domain and duplicate rules, then GitHub.
- **PUT:** admin (403), body (400), marketplace exists (404), Squrell's own (409, also for an empty key), setting (409), host, kind of key, then GitHub. An empty key skips everything from the setting on.

## Requirements

Unit tests are in `vam-orchestrator` unless marked **cli** or **e2e**.

### The setting

**PM-R1** WHEN vamd starts THE SYSTEM SHALL read `VAMD_PRIVATE_MARKETPLACES`: `on` allows private marketplaces; `off`, not set or empty doesn't. With any other value vamd SHALL not start, and SHALL name the setting and the two values.
Proves: `private-marketplaces-are-off-unless-the-node-allows-them`; unit `the_setting_is_on_or_off_and_nothing_else`. Status: pending

**PM-R2** WHILE the setting is off THE SYSTEM SHALL answer 409 to a new key on POST and PUT, and to refresh, install and update of a private marketplace, also for a listing that is already installed. It SHALL not start Git and SHALL save nothing.
Proves: `private-marketplaces-are-off-unless-the-node-allows-them`; `turning-the-setting-off-pauses-private-marketplaces`
Contract: 409 on POST, PUT, refresh, install, update. Status: pending

**PM-R3** WHILE the setting is off THE SYSTEM SHALL skip private marketplaces in the timed check and leave their last check, last error and listings as they are. They SHALL stay in the list, show their listings, and can be enabled, disabled and removed under today's rules. WHEN the setting is on again THE SYSTEM SHALL read them with the saved key, with nothing typed again.
Proves: `turning-the-setting-off-pauses-private-marketplaces`; unit `the_timer_skips_a_paused_marketplace`. Status: pending

**PM-R4** WHEN an agent was installed from a private marketplace THE SYSTEM SHALL keep it usable, and start new chats with it, while the marketplace is paused, its key is refused, or its key is removed.
Proves: `turning-the-setting-off-pauses-private-marketplaces`; `an-expired-key-keeps-the-listings-until-a-new-one-works`; `a-removed-key-makes-the-marketplace-public-again`. Status: pending

### Adding

**PM-R5** WHEN an admin adds a marketplace with a valid key THE SYSTEM SHALL run every check of today's add, read the repo with the key, and save the marketplace, its pins and the locked key in one transaction. If any check or the read fails, nothing SHALL be saved and the cache SHALL be removed.
Proves: `a-private-repo-is-added-with-a-key-and-its-agent-installs`; `a-refused-key-changes-nothing`; unit `a_marketplace_and_its_key_are_saved_together`
Contract: `AddMarketplaceRequest.accessKey`. Status: pending

**PM-R6** WHEN a key is empty on POST, of the wrong kind, sent for another host than exactly `github.com`, or sent for the Squrell marketplace THE SYSTEM SHALL answer as in the table of errors, without calling GitHub and without repeating what was sent.
Proves: `a-refused-key-changes-nothing`; unit `key_rules` (one case for each rule, `www.github.com`, a classic `ghp_` key and the Squrell marketplace among them)
Contract: 400 and 409 on POST and PUT. Status: pending

**PM-R7** WHEN a marketplace is added without a key THE SYSTEM SHALL do exactly what it does today, whatever the setting is, except for the message of PM-R12.
Proves: `listing-from-an-added-marketplace-installs-as-unverified-within-its-limits` (existing); `private-marketplaces-are-off-unless-the-node-allows-them`. Status: pending

### Replacing and removing

**PM-R8** WHEN an admin sends a new key for a marketplace THE SYSTEM SHALL first list the repo's tags with the new key. If that fails for any reason it SHALL answer 400 and change nothing: the old key stays, and so does `enabled`. If it works it SHALL save the key, with `enabled` when sent, in one write.
Proves: `a-refused-key-changes-nothing`; `an-expired-key-keeps-the-listings-until-a-new-one-works`; unit `a_new_key_is_tried_before_the_old_one_goes`
Contract: `PUT /v1/marketplaces/{id}`. Status: pending

**PM-R9** WHEN a key was saved or removed by PUT and the marketplace is enabled THE SYSTEM SHALL do a full read before it answers. It SHALL answer 200 with the marketplace, and any problem of that read in `lastError` (also a moved tag or a changed domain, which are a 409 on refresh), because the key change itself has worked. A disabled marketplace isn't read; its old `lastError` is cleared, because it was about the old key.
Proves: `an-expired-key-keeps-the-listings-until-a-new-one-works`; `a-removed-key-makes-the-marketplace-public-again`; unit `a_problem_after_the_key_change_is_a_last_error`
Contract: 200 of `PUT /v1/marketplaces/{id}`. Status: pending

**PM-R10** WHEN an admin sends an empty key on PUT THE SYSTEM SHALL delete the key, also while the setting is off. From then on VAM reads the repo without a login. If there was no key it SHALL answer 200 and write no audit event.
Proves: `a-removed-key-makes-the-marketplace-public-again`; `turning-the-setting-off-pauses-private-marketplaces`
Contract: `accessKey: ""`. Status: pending

**PM-R11** WHEN a marketplace is removed THE SYSTEM SHALL delete its key in the same transaction. This SHALL also hold when an older VAM on the same database removes it.
Proves: unit `the_key_goes_with_its_marketplace`, with the older version's delete statement. Status: pending

### Reading

**PM-R12** WHEN a read is refused by the host with 401, 403 or 404 THE SYSTEM SHALL give its own message: the refused-key message if a key was sent, else "This repo doesn't exist, or it is private." Any other failure (429, 5xx, no network, time-out) SHALL keep today's message. Git shows the first group as `could not read Username`, `returned error: 403` or `not found`. A 403 of VAM's own network guard (`from proxy after CONNECT`, `guard.rs`) isn't GitHub's and SHALL keep today's message.
Proves: `a-refused-key-changes-nothing`; `an-expired-key-keeps-the-listings-until-a-new-one-works`; unit `git_messages_become_ours` (one case for each status, and the guard's 403). Status: pending

**PM-R13** WHEN a saved key is refused during a refresh or the timed check THE SYSTEM SHALL set that message as `lastError` and keep the last good listings. Install and update SHALL answer 400 with it and change nothing.
Proves: `an-expired-key-keeps-the-listings-until-a-new-one-works`
Contract: `Marketplace.lastError`; 400 of install and update. Status: pending

**PM-R14** WHEN VAM reads a private marketplace, for any reason (add, key check, refresh, timer, install, update), THE SYSTEM SHALL open the key only for that read, after checking again that the setting is on and the host is exactly `github.com`. Every network call to Git SHALL go through one place that does this. Calls on the local cache SHALL never get the key.
Proves: unit `only_github_reads_get_the_key`; `a-private-repo-is-added-with-a-key-and-its-agent-installs`. Status: pending

**PM-R15** WHEN VAM gives Git the key THE SYSTEM SHALL do it only through that process's environment (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_0`, `GIT_CONFIG_VALUE_0`), as a login header for `https://github.com/` alone. Everything else about how Git runs, the network guard among it, stays as in `fetch.rs` today.
Proves: unit `git_sends_the_key_to_github_only`: real Git against a stand-in https server; the guard sees no key, and a redirect to another host gets none. Status: pending

**PM-R16** WHEN the node's Git is older than 2.31, which ignores those variables, THE SYSTEM SHALL not start a read with a key and SHALL say `Private marketplaces need Git 2.31 or newer on this node.` as a read failure (400, or `lastError`). Public marketplaces SHALL go on working there.
Proves: unit `an_old_git_is_named_as_the_reason`. Status: pending

**PM-R17** WHEN the saved key can't be opened (another master key) THE SYSTEM SHALL say `The saved access key can't be opened on this node. Add a new one.` as a read failure. If the key can't be looked up at all, the read SHALL fail too. In neither case SHALL it read without a login instead. A new key SHALL work.
Proves: unit `a_key_that_cannot_be_opened_asks_for_a_new_one`. Status: pending

### Keeping the key safe

**PM-R18** WHEN a key is saved THE SYSTEM SHALL lock it with the vault's master key and store it only in `node_marketplace_keys` (`marketplace_id`, `nonce`, `ciphertext`, `added_at`, `added_by`). No secrets route, tool, connector or stand-in SHALL find it.
Proves: unit `no_secret_lookup_finds_an_access_key`; `a-private-repo-is-added-with-a-key-and-its-agent-installs`. Status: pending

**PM-R19** WHEN anything is answered, logged, recorded in the audit log or written to disk THE SYSTEM SHALL not have the key in it, nor its encoded header form. Both SHALL be removed from whatever Git prints before that text is shortened, stored or shown. Where VAM stops collecting Git's output (16 KB, `fetch.rs`), a key cut in half at the end SHALL be removed too. The key SHALL not be in Git's arguments or in the cache folder.
Proves: `a-private-repo-is-added-with-a-key-and-its-agent-installs` and `a-refused-key-changes-nothing` (both search the answers, vamd's log, its database and the marketplace folder for both forms); unit `git_output_loses_both_forms_of_the_key`. Status: pending

**PM-R20** WHEN a key is saved or replaced THE SYSTEM SHALL record `vam.v1.marketplace.key.put`, and when one is removed by PUT or with its marketplace `vam.v1.marketplace.key.deleted`: who, when, the marketplace's id and address, and for `put` whether it replaced a key. A refused key records nothing.
Proves: unit `key_changes_are_in_the_audit_log`. Status: pending

**PM-R21** WHEN someone who isn't an org admin calls these routes THE SYSTEM SHALL answer 403 before it looks at the body, as today.
Proves: `a-refused-key-changes-nothing`
Contract: 403. Status: pending

**PM-R22** WHILE a key is being replaced or removed THE SYSTEM SHALL let no refresh, timed check, install or update of that marketplace run beside it, so no read mixes an old and a new key. This SHALL hold when the caller hangs up. Today the web handler holds the lock while the work goes on in another thread, so a caller who hangs up frees the lock too early (`api/marketplaces.rs`, read, not run). The lock has to go with the work, for refresh, install and update too.
Proves: unit `a_key_change_waits_for_a_running_read`; unit `the_lock_outlives_a_caller_who_hangs_up`. Status: pending

### Lists and commands

**PM-R23** WHEN marketplaces are listed or returned THE SYSTEM SHALL give `privateAllowed`, `private` and `accessKeyAddedAt` exactly as in "The fields", without opening any key.
Proves: `a-private-repo-is-added-with-a-key-and-its-agent-installs`; `a-removed-key-makes-the-marketplace-public-again`; `private-marketplaces-are-off-unless-the-node-allows-them`
Contract: `ListMarketplacesResponse`, `Marketplace`. Status: pending

**PM-R24** WHEN an admin runs `vam marketplace add <url> --publisher-domain <domain> --private`, or `vam marketplace key <id>`, THE SYSTEM SHALL ask for the key without showing it. With `--access-key-from-env <NAME>` it SHALL read it from that variable instead; on `add` that flag alone also means private. There is no flag that takes the key itself. Without a terminal and without the flag it SHALL stop and name the flag.
Proves: `an-admin-manages-a-key-from-the-command-line`; **cli** unit `the_key_is_typed_hidden_or_read_from_a_variable`. Status: pending

**PM-R25** WHEN an admin runs `vam marketplace key <id> --remove` THE SYSTEM SHALL remove the key. `--remove` together with `--access-key-from-env` is refused.
Proves: `an-admin-manages-a-key-from-the-command-line`. Status: pending

**PM-R26** WHEN the command line is about to ask for or send a key THE SYSTEM SHALL first read `GET /v1/marketplaces`. If `privateAllowed` is absent it SHALL say that the node needs an update, if false that private marketplaces are off there, and SHALL not send the key.
Proves: **cli** unit `a_node_that_cannot_take_a_key_is_never_sent_one`. Status: pending

**PM-R27** WHEN `vam marketplace ls` prints its lines THE SYSTEM SHALL mark a private marketplace `private`, and `private, paused` while the setting is off.
Proves: **cli** unit `the_list_marks_private_and_paused`. Status: pending

### The guide

**PM-R28** WHEN PM1 merges into the lane THE SYSTEM SHALL have: a guide at `docs/src/content/docs/integrations/private-marketplaces.md`, in the sidebar, that shows how to make a key (one repo, Contents: read-only, an end date), what to do when the company must approve it, that an outside collaborator can't make one, and how to replace one; the setting in `orchestrator/overview.md`; the commands in `getting-started/cli.md`; the fields and errors in `docs/api/openapi.yaml`; and the SDK's generated types renewed.
Proves: Unproven (documentation; `vam-e2e check`, the docs build and the SDK's `check:gen` run, the text is read in the spec review). Status: pending

## New scenarios

Process lane, `e2e/scenarios/`, tag `connectors`.

| Id | What happens |
|---|---|
| `a-private-repo-is-added-with-a-key-and-its-agent-installs` | The admin adds the repo with a key, sees it as private, installs its agent and chats with it. The key is found nowhere |
| `a-refused-key-changes-nothing` | A member, a wrong kind of key, another host and a key that GitHub refuses, on add and on replace. Nothing is added, and the old key still reads |
| `an-expired-key-keeps-the-listings-until-a-new-one-works` | The repo stops taking the key. Refresh shows the message, the listings stay, install is refused, the installed agent still chats. A new key clears it |
| `a-removed-key-makes-the-marketplace-public-again` | The key is removed. The list says public, the read says the repo doesn't exist or is private, and the installed agent still chats |
| `private-marketplaces-are-off-unless-the-node-allows-them` | A node without the setting: `privateAllowed` is false, a key gets 409, and a public marketplace is added as today |
| `turning-the-setting-off-pauses-private-marketplaces` | The node restarts with the setting off. Refresh, install and update get 409, the installed agent chats, the key can be removed. On again with a second one: it reads without a new key |
| `an-admin-manages-a-key-from-the-command-line` | Add, replace and remove with `vam marketplace`, the key in a variable |

**What the test runner needs.** Test builds only; a normal vamd has none of it.

- A `git-marketplace` piece that asks for a key: the runner serves its repo with Git's own `http-backend` on a loopback address, and a step changes which key it takes.
- `VAMD_PROCESS_MARKETPLACE_URLS` also takes a loopback `http` address, and the login header is then tied to that address. The github.com rule is still checked on the real address.
- `restart-vamd` with changed settings.
- A check that a piece's key, in both forms, is in no answer, log, database or marketplace folder.

**Not proven by these:** a real private GitHub repo. A cloud machine's network adds its own GitHub login. Before release: one test with Roshan's real repo and read-only key, which also tries an expired key and a repo the key may not read.

## Beyond the design

Needed to make the approved design work. None adds a route, a field or a setting.

| What | Requirement |
|---|---|
| Git 2.31 or newer for private repos, with a clear message | R16 |
| A new key is refused on any failed check, also when GitHub is only unreachable | R8 |
| After a key change the answer is 200, also when the full read then finds a problem | R9 |
| Removing a key also reads the repo at once, so the app shows the result | R9, R10 |
| Removing a marketplace records the key's removal too | R20 |
| Outer spaces around a pasted key are removed; an empty setting counts as not set | The fields, R1 |
| A key has at most 244 characters after `github_pat_`, only letters, digits and `_` | The fields |
| A disabled marketplace isn't read after a key change, and loses its old error | R9 |
| Removing a key that isn't there answers 200 and records nothing | R10 |
| The audit event also has the repo's address, and whether a key was replaced | R20 |
| The lock on a marketplace holds when the caller hangs up (a fault today) | R22 |
| `--access-key-from-env` alone means private, isn't allowed with `--remove`, and is asked for when there is no terminal | R24, R25 |
| The command line asks the node first, and marks private and paused in `ls` | R26, R27 |

## Order of release

Nodes first, then the app. An older app works with a PM1 node as before. An older VAM on the same database ignores the new table: private marketplaces fail to read there, installed agents keep working, and the keys are there again after the next update.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
