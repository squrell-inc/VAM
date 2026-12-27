---
feature: chores
code: KT (KT4 uses KT-R400 to KT-R499)
lane: feat/chores
phase: KT4 (size M)
title: Key types in connector files
status: verified
approved_by: Roshan, with a company key only in released agents and an org admin's own draft, the field `companyKey` and D33; also no company key in shared Apps or for MCP servers yet, one AWS region in each file, the key entered again after an update that moves it, and `Authorization` with the service's own word
approved_at: 2026-12-27T05:13:19Z
owner_page: https://claude.ai/artifact/6sq5noUniwBmS5toKUmjhn
design: design/chores.md (approved by Roshan, 2026-12-26), "Key types", "In the marketplace" and sections 3 to 8; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
amends: design/connectors.md, D26 amended and D33 added (a company can hold a connection), as approved in design/chores.md, choices 7 and 8
builds_on: 1-simple-key-types.md (KT1), 2-short-lived-tokens.md (KT2), 3-aws-signing.md (KT3)
tracker: .cursor/workstreams/chores.md
repos:
  - VAM           # vam-spec, vam-network, vam-orchestrator, vam-cli, vam-e2e, e2e/, docs/
  - Squrell-App   # the Connectors page of an admin, the tiles of Connections
new_routes: []
changed_routes:   # approved in design section 4
  - PUT /v1/connectors/{id}/connection   # also takes a user name and password
  - PUT /v1/connectors/{id}/node         # also takes a Google key file or an AWS key
  - GET /v1/connectors                   # the new parts of a connector file; the shape of an entry stays
locked_decisions_relied_on:
  - A person holds Bearer, Header, and User name and password. An admin enters Client id and secret, Google and AWS once, for the company (design "In the marketplace", choice 7).
  - Connectors of other marketplaces may use the new types, after the same admin approval (choice 8).
  - Who may use a company connector follows the agent's access rules (design section 5).
  - The admin sees key type, websites and token address before switching it on, and again if an update changes them (design section 5).
  - A key in a web address stays refused for connectors.
  - Connector credentials are vault rows of kind `connection`, never given to a machine (connectors tracker, locked 7).
---

# KT4: Key types in connector files

Read against VAM `e5de0784` (KT1 and KT3 built, KT2 a spec) and Squrell-App `4bf3cfb`. Nothing was run. KT2, CH1 and CH2 were built after that, and are on the lane when this spec is approved. Words of KT1 to KT3 are used here ("stand-in", "token address", "signature"). New words:

| Word | Meaning |
|---|---|
| Company key | The one key an admin enters for a connector: a client id and secret, a Google key file or an AWS key |
| Company connector | A connector whose file says `connection.holder: org` |

`connectors.rs`, `connector_client.rs`, `connection_egress.rs` and `connector_park.rs` are in `crates/vam-orchestrator/src/`; `connector.rs`, `connector_listing.rs` and `package.rs` in `crates/vam-spec/src/`.

## Intent

A connector's file says which key type its service wants, so most new services need no new VAM code. People type their own key. For the three company types an admin enters one key, and everyone who may use an agent with that connector works through it.

## Out of scope

- **Company keys for MCP servers.** The three company types work with REST `bindings` only. MCP servers get the person's own key (R406, R407).
- **A company key in a run of a shared App,** because an App's customers are outside the company's access rules (R421).
- An AWS region chosen by the admin: the file names one region, so another region is another connector. Filling in `{region}` can come later.
- Signing in with a company OAuth account, both holders in one connector, several company keys for one connector, a key for some groups only.
- New kinds in `vam connector init`, a CLI command to enter a company key, a Test button, and showing which account a saved key belongs to.
- A real listing with a new type. It waits until all nodes run KT4 ("Order of release").
- KT2's and KT3's own limits, such as `audience`, temporary AWS keys, AWS's libraries, and about 64 KiB for each request.

## The file

`provider.kind` has four new values. `bindings` and `mcp` stay as they are, except where said.

```json
"provider": { "kind": "basic", "fields": [ { "name": "username", "label": "Email" }, { "name": "password", "label": "API token" } ] }
"provider": { "kind": "client_credentials", "tokenUrl": "https://{subdomain}.bank.com/oauth/token", "scopes": ["read"] }
"provider": { "kind": "google_service_account", "scopes": ["https://www.googleapis.com/auth/devstorage.read_only"] }
"provider": { "kind": "aws", "region": "eu-west-1", "service": "dynamodb" }
```

| Part | Rule |
|---|---|
| `connection.holder` | `org` for the last three, `user` for all others. Anything else is refused, naming both words |
| `fields` of `basic` | Exactly these two names in this order, with labels as for an API key (`check_api_key_provider`, `connector.rs`) |
| `tokenUrl` | Required. The rules of `endpoints.token`: `https`, port 443, no `?` or `#`, a public host name or `{subdomain}.<suffix>` of the file's `tenant` |
| `scopes` | KT2's rules: optional for `client_credentials`, at least one for Google |
| `region`, `service` | Required for `aws`. KT3's rules |
| A binding of a new kind | `name`, `placeholder` and `hosts` only. `value`, `inject`, `headerName` and `prefix` are refused, because the kind decides the place |
| `mcp.auth` | Optional, only with `api_key`: `{ "headerName": "X-Api-Key", "prefix": "Token " }`, `prefix` optional |
| `headerName` | As today, and now also `Authorization`, here and in a binding with `inject: header`, as KT1's Header type allows |

A file never holds a key, a client id, a client email or an access key id. The existing limits for marketplaces stay (`check_marketplace_bindings`: placeholders, at most 8 bindings and 4 hosts each, public names).

## What is stored

| Type | Vault row, kind `connection` | Its `auth` (KT1's column) |
|---|---|---|
| `basic` | The person's `connector/<id>/password` | `basic` with the user name |
| The company types | The company's `connector/<id>/company-key` | KT2's or KT3's type, with `clientId` or `accessKeyId` as entered, and all else from the file |

Each row is pinned to the connector's websites with the company address filled in. So KT1 to KT3 place, exchange, sign and hide it with the code they have. No new table.

## Requirements

Planned unit tests are in `vam-orchestrator` unless marked **spec** (`vam-spec`), **net** (`vam-network`), **cli** (`vam-cli`) or **app** (Squrell-App, vitest).

### The file and the admin's approval (VAM)

**KT-R400** WHEN a connector file is read, from VAM itself or a marketplace, THE SYSTEM SHALL accept the four kinds, `holder: org` and `mcp.auth` by the rules of "The file", and refuse all else with the name of the wrong part. `vam connector validate` SHALL use the same check. Every file accepted today SHALL stay accepted and read the same.
Proves: `a-connector-file-with-a-wrong-key-type-is-refused-by-name`; units (spec) `connector_key_type_rules` (one case for each rule), `existing_connector_files_read_the_same`. Status: met

**KT-R401** WHEN an admin looks at a listing or a connector THE SYSTEM SHALL show in `capabilities`: the kind, whether a person or the company holds the key, the websites, the token address (for Google always `https://oauth2.googleapis.com/token`), scopes, region and service, and the header of `mcp.auth`. These parts SHALL be in the approved summary (`summarize_connector`, `package.rs`), so an update that changes one switches the connector off until an admin enables it again, as today. A connector with none of the new parts SHALL keep its digest (`summary_digest`, `marketplace/import.rs`), or updating VAM would switch it off at its next listing update.
Proves: `an-update-that-moves-a-company-key-needs-the-admin-again`; units (spec) `the_summary_names_where_a_key_goes`, `older_connectors_keep_their_digest`
Contract: `capabilities` in `GET /v1/connectors` and the listings. Status: met

**KT-R402** WHEN `vam connector test` runs a listing with a new kind THE SYSTEM SHALL check each request by the same place rules as the node (KT-R420), offline and without a key.
Proves: unit (cli) `the_kit_tests_the_new_kinds`. Status: met

### A person's own key (VAM)

**KT-R403** WHEN a person sends `{ "username", "password" }` to `PUT /v1/connectors/{id}/connection` of a `basic` connector THE SYSTEM SHALL check the user name by KT1's rule and the password as 1 to 4,096 bytes without control characters, and save both in one row and one transaction, with every check of an API key today (enabled, company address, hosts, `commit_api_key_connection`). A wrong body or value SHALL get 400 with a fixed text that repeats nothing.
Proves: `a-connector-takes-a-user-name-and-password`; unit `a_wrong_pair_is_refused_without_repeating_it`
Contract: `PUT /v1/connectors/{id}/connection`. Status: met

**KT-R404** WHEN such a connection is shown THE SYSTEM SHALL give the user name as its account ("Connected as ada@example.com") to that person only, and never the password. Disconnecting, connecting again, a changed website or address, and a run that waits for the sign-in SHALL work as for an API key.
Proves: `a-connector-takes-a-user-name-and-password`; unit `a_pair_follows_the_api_key_states`
Contract: `label` in `GET /v1/connectors`. Status: met

**KT-R405** WHEN a request carries the stand-in of a `basic` binding THE SYSTEM SHALL send `Authorization` as KT1 writes it, and remove password and encoded pair from answers by KT-R115.
Proves: `a-connector-takes-a-user-name-and-password`; unit `a_pair_is_sent_and_hidden_like_a_typed_secret`. Status: met

**KT-R406** WHEN a `basic` connector has an MCP server THE SYSTEM SHALL send the pair as `Authorization` to that server only, through the way that an API key takes today (`connect_api_key_mcp`, `api/mcp_connections.rs`). The user name is then not shown.
Proves: `an-mcp-connector-sends-its-key-in-the-header-it-names` (a second connector); unit `an_mcp_server_gets_a_user_name_and_password`. Status: met

**KT-R407** WHEN an `api_key` connector has `mcp.auth` THE SYSTEM SHALL send `<headerName>: <prefix><key>` to its MCP server, and no other header with the key. Without it, `Authorization: Bearer <key>` stays. The connected state and disconnecting SHALL look at the header that the row uses (today only at `<id>/auth-header`). A row whose header isn't the file's SHALL read "needs reconnect", and its key SHALL not be sent.
Proves: `an-mcp-connector-sends-its-key-in-the-header-it-names`; units `a_moved_mcp_header_needs_the_key_again`, `disconnecting_removes_the_named_header`. Status: met

**KT-R408** WHEN a file names `Authorization` as `headerName` THE SYSTEM SHALL send `Authorization: <prefix><key>`, and take the stand-in only there, alone or after the prefix. `check_header_name` and `inject_header` refuse that name today, because only a bearer key could go there. All other refused names stay.
Proves: unit (spec) `a_key_in_authorization_with_its_own_word` (`Token `, no prefix, the stand-in in another header); unit (net) `authorization_carries_the_prefix_and_key`; unit `a_connector_key_goes_out_in_authorization`. Status: met

### The company's key (VAM)

**KT-R410** WHEN an admin saves a company connector with `PUT /v1/connectors/{id}/node` THE SYSTEM SHALL take the key that fits its kind, check it by KT2's or KT3's rules for settings and value, and refuse all others with 400:

| Kind | In the body |
|---|---|
| `client_credentials` | `client: { clientId, clientSecret }`, as today |
| `google_service_account` | `companyKey: { keyFile }`, the whole text of the file |
| `aws` | `companyKey: { accessKeyId, secretAccessKey }` |

For these kinds `client` goes into the one row `connector/<id>/company-key` only. The table and row of a sign-in client (`node_connector_clients`, `/oauth/client-secret`) stay for sign-ins, and nothing is looked up on the internet at the save. A refusal SHALL name the wrong part and never repeat a value or the parser's text. The key is not tried at the service.
Proves: `a-company-key-is-entered-once-and-never-read-back`; `a-google-and-an-aws-connector-use-the-company-key`; unit `each_kind_takes_only_its_own_key`
Contract: `PUT /v1/connectors/{id}/node`. Status: met

**KT-R411** WHEN the save is valid THE SYSTEM SHALL write switch, company address and key in one transaction, and only if connector, address and the company key's row are still the ones it read, as `put_node_with_client` does today for a sign-in client. Only an org admin (`users:admin`) may do it.
Proves: `a-company-key-is-entered-once-and-never-read-back`; unit `two_admins_saving_at_once_store_one_whole_state`. Status: met

**KT-R412** WHEN a save has no key THE SYSTEM SHALL keep the stored one. Enabling with none stored SHALL get 409 and name what is missing. A new client id or access key id needs its secret again. A new company address needs the whole key again (409), because it changes where the key goes. Switching off keeps the key, and `client: null` or `companyKey: null` with `enabled: false` deletes it.
Proves: `a-company-key-is-entered-once-and-never-read-back`; unit `when_a_company_key_is_asked_for_again`. Status: met

**KT-R413** WHEN an update changes kind, token address, scopes, websites, region or service, or the holder, THE SYSTEM SHALL delete the company key in the transaction that switches the connector off (`reset_connector`, `marketplace/import.rs`). A reset of all marketplace installs (`marketplace/installs.rs`) SHALL delete it too. An update that changes something else in the summary only switches off, and the key stays. A listing that no longer ships the connector leaves connector and key as they are, as today. As a second check, a key SHALL be used only if its row's settings and websites equal the file's with the address filled in.
Proves: `an-update-that-moves-a-company-key-needs-the-admin-again`; units `a_key_with_other_settings_than_the_file_is_not_used`, `a_connector_that_comes_back_changed_takes_no_old_key`. Status: met

**KT-R414** WHILE a company key is stored THE SYSTEM SHALL give it out on no route: `GET /v1/connectors` says only `node.configured`, which means "a key is stored" for a company connector, as it means "a client is stored" for an admin's sign-in client today (`annotate_client`). The secrets routes SHALL neither list, read, write nor delete the row, brokers SHALL not get it, and no machine SHALL see it. `is_connector_org_row` covers only `/oauth/` names today and must cover this one. Its value SHALL be hidden in texts by KT-R203.
Proves: `a-company-key-is-entered-once-and-never-read-back` (`secret-absent`); unit `no_secrets_route_touches_a_company_key`. Status: met

**KT-R415** WHEN a person reads `GET /v1/connectors` THE SYSTEM SHALL give a company connector the state `connected` if it is switched on and its key is usable by KT-R413, and else `askAdmin`. It never says `connect` or `needsReconnect`. `PUT` and the check of `/connection`, and the code exchange, SHALL get 400: "Your company's account is used here. There is nothing to connect". `DELETE` stays as today, so a person can remove a key of their own that is left from before an update changed the holder. Such a key SHALL never be used while the company holds the connection.
Proves: `everyone-with-the-agent-works-through-the-company-key`; unit `a_company_connector_has_two_states`
Contract: `state` in `GET /v1/connectors`; 400 on the two routes and the check. Status: met

### Using it (VAM)

**KT-R420** WHEN a request carries the stand-in of a new kind's binding THE SYSTEM SHALL let it through only as for connections today: the tool that runs now, its declared website, method and path, the connector switched on (`Envelope::screen`). For a company connector, the check before the tool (`connector_park.rs`) and the one at the request (`token_for`) SHALL look at the switch and the company key only, never at a connection of the person, which both need today. KT1's place rules SHALL hold over every line of a repeated header (KT-R110, KT-R111). The key SHALL be read only after all checks. After a wait for a token, the tool call and the connector's state SHALL be checked again.
Proves: `everyone-with-the-agent-works-through-the-company-key` (a path outside the shape); unit `a_company_key_needs_the_running_tool_and_its_shape`; unit (net) `a_repeated_stand_in_of_a_connector_is_refused`. Status: met

**KT-R421** WHEN a run wants to use a company key THE SYSTEM SHALL allow it only in these two cases, and refuse all else before the tool starts and again at the request, with the reason in the table:

- The version recorded in the run is a released one. Access was checked when that run started (`agent-access.md`).
- It is a draft that the person of the run owns, and that person is an org admin at the time of the call.

The run is the one that makes the call, not the latest of its session. Runs of other agents that it starts, and scheduled runs, are each judged by their own version. A run without an agent, a shared App, an App page's own call, and anything that can't be read or is missing SHALL be refused (`run_pins_a_draft` answers "no draft" for a missing run, so it is not enough). 

Why: today a member may put any released skill into their own draft agent. With their own account that is harmless. With a company key it would go around the access rules, and around the agent's "ask first".
Proves: `a-draft-agent-does-not-get-the-company-key`; unit `who_may_use_a_company_key` (released, member's draft, publisher's draft, admin's draft, an admin who no longer is one, a started agent, a scheduled run, no agent, a missing run, shared App, App page). Status: met

**KT-R427** WHEN a run of a released agent wants to use a company key THE SYSTEM SHALL allow it only for a tool of a skill that this version of the agent was released with: one it names itself (`skill_refs`, `overlay.skills.add`), or one that its own default or allowed playbooks require. What counts is the skill the tool really came with, by its full name and version: another skill with the same short name or a copy of the tool SHALL be refused. So that this holds for the files too, a skill's folder SHALL hold only its own files at the start of a session, and a machine kept between runs (SU-R21) SHALL be used only by a run whose skills bring the same tools. All else SHALL be refused as in KT-R421, with the reason in the table. An admin's own draft is not limited in this way.

Why: a person who starts a run may name a playbook, and its skills join the run. Without this rule they could bring a skill with a company key into any agent that takes other playbooks.
Proves: unit `a_company_key_works_only_through_the_agents_own_skills`, `a_look_alike_skill_does_not_get_the_company_key`, `a_kept_machine_with_other_skills_is_not_used`, `test_materialize_catalog_overlay_wins`. Status: met

**KT-R422** WHEN the request is let through THE SYSTEM SHALL use the company key as KT2 and KT3 use a company secret of that type: a token in `Authorization`, got and kept by KT-R210 to KT-R222, or a signature made by KT-R310 to KT-R318 as the last step, also after secrets that are placed after `attach` (`prepare_with_decision`, `vam-network/src/broker.rs`). One token serves everyone who works through that key.
Proves: `everyone-with-the-agent-works-through-the-company-key`; `a-google-and-an-aws-connector-use-the-company-key`; unit (net) `a_connection_is_signed_last`. Status: met

**KT-R423** WHEN an answer comes back THE SYSTEM SHALL remove what KT-R223 and KT-R317 name, for the session's connections too.
Proves: `everyone-with-the-agent-works-through-the-company-key` and `a-google-and-an-aws-connector-use-the-company-key` (the service repeats what it got). Status: met

**KT-R424** WHEN a company key can't be used THE SYSTEM SHALL refuse the call and not make the run wait, because the person can't fix it. KT2's reasons SHALL keep their first sentence and code, and end with "Ask an admin to check `<name>` in Connectors" in place of the hint about Settings. A person's connections SHALL not be marked, and nobody SHALL be asked to sign in.
Proves: `a-refused-company-key-sends-people-to-the-admin`; unit `each_company_failure_has_its_text`. Status: met

**KT-R425** WHEN a company key is used THE SYSTEM SHALL record `vam.v1.secret.accessed` in the run of the person, with the row's name and never its value, as for connections today. So VAM shows who it was, while the service sees the company.
Proves: `everyone-with-the-agent-works-through-the-company-key` (two people, one event in each run). Status: met

**KT-R426** WHEN KT4 merges into the lane THE SYSTEM SHALL describe the kinds, `mcp.auth`, the company key and who may use it in `docs/api/openapi.yaml`, `docs/src/content/docs/authoring/skill-manifest.md`, `security/secrets-proxy.md` and `orchestrator/agent-access.md`.
Proves: Unproven (documentation, as KT-R117). Status: met

**What people are told** (`<name>` is the connector's name)

| Case | Text |
|---|---|
| A draft, or a run without an agent | "`<name>` uses a company key, which works only in released agents" |
| A skill that the agent was not released with | "`<name>` uses a company key, which works only in agents that were released with it" |
| A shared App | "`<name>` uses a company key, which doesn't work in shared Apps yet" |
| Switched off, or no usable key | Today's words: "`<name>` is not enabled for this organization; ask your admin to enable `<name>`." |

### The app (Squrell App)

**KT-R430** WHEN an admin opens a connector or listing with a new kind THE SYSTEM SHALL show the key type in words, "Each person enters their own" or "One key for the whole company", all websites, and the token address as large as the websites, with the warning of KT-R232 if it is on another domain. For a company key it SHALL say before the switch: "Everyone who may use an agent with this connector works as this account. Anyone who can release agents can add it to theirs." An update SHALL list each of these that changes.
Proves: app `an-admin-sees-where-a-company-key-goes`; app unit `connector facts name the key type`. Status: met

**KT-R431** WHEN an admin enables a company connector, or replaces its key, THE SYSTEM SHALL ask for exactly what its kind needs (client id and secret; key file, picked or pasted by KT-R231; access key id and secret key, with the swap hint of KT-R331), and for the company address if the file has one. The secret SHALL be in one request only and cleared after it, as in `OrgConnectorClientPanel.tsx`. A refusal SHALL stand at its field and not repeat a value.
Proves: app `an-admin-enters-each-company-key`; app unit `the key leaves the form once`. Status: met

**KT-R432** WHEN a person looks at Connections THE SYSTEM SHALL show a company connector as "Works through your company's account", with no Connect or Disconnect, and else "Ask your admin".
Proves: app `a-company-connector-has-nothing-to-connect`; app unit `tile of a company connector`. Status: met

**KT-R433** WHEN a person connects a `basic` connector THE SYSTEM SHALL ask for both fields with the file's labels, the second one hidden, wherever an API key is asked for today: the tile, and CH2's card.
Proves: app `a-user-name-and-password-connects-from-the-tile`; app unit `the pair goes only to the connection route`. Status: met

**KT-R434** WHEN a file has a kind that the app doesn't know THE SYSTEM SHALL say "Update Squrell App to use this connector" and offer no form.
Proves: app unit `an unknown kind has no form`. Status: met

**KT-R435** WHILE these forms are used with a keyboard, a screen reader or a phone THE SYSTEM SHALL meet KT-R140.
Proves: app `the-connector-key-forms-work-on-a-phone-and-with-the-keyboard`. Status: met

## Limits that stay

- **Whoever may release an agent decides which agents have the connector,** and an agent without an access setting is open to everyone (`agent-access.md`). The skill in it decides which paths of the declared websites are used. The admin limits this with the agent's access and with the rights that the company key has at the service.
- Access is checked when a run starts, as for all agents today. A person who loses it keeps the key until that run ends. Switching the connector off stops all at once (R420).

## New scenarios

VAM, process lane, `e2e/scenarios/`. They add listings to `marketplace-community-connectors` and use the mock services of KT1 to KT3. App tests go in `e2e/connector-key-types.spec.ts`.

| Id | What happens |
|---|---|
| `a-connector-file-with-a-wrong-key-type-is-refused-by-name` | Listings with an unknown kind, `holder: org` on an API key, `holder: user` on AWS, a token address that isn't public, `inject` on a new kind and `mcp` on a company type. Each install is refused, naming the part, and nothing is installed |
| `a-connector-takes-a-user-name-and-password` | The admin enables it, a member enters the pair, and the tile shows the user name. The service sees the right header and repeats it. No form of the password is in chat, events, receipt, workspace or listings. After disconnecting, the next call waits, and goes on once the pair is entered again |
| `an-mcp-connector-sends-its-key-in-the-header-it-names` | The MCP server sees the key in `X-Api-Key` and no `Authorization`. After disconnecting it sees nothing more. A second connector with a user name and password sends `Authorization: Basic` |
| `a-company-key-is-entered-once-and-never-read-back` | Enabling without a key gets 409, a member gets 403, a wrong key 400. After the right one, no route shows it or deletes it. Off and on again needs no key. `client: null` with off removes it |
| `everyone-with-the-agent-works-through-the-company-key` | Two members run the released agent. The token server saw one request, the service one token twice, and each run has its own event. A path outside the tool's shape is refused. Connecting gets 400. After the admin switches it off, the next call is refused and doesn't wait |
| `a-draft-agent-does-not-get-the-company-key` | A member puts the released skill into their own draft agent. The call is refused with the reason, and token server and service saw nothing. The released agent works for the same member |
| `a-google-and-an-aws-connector-use-the-company-key` | The mock Google checks the signed request, the mock AWS the signature. Both repeat what they got, and no form of key, token or signature is anywhere |
| `a-refused-company-key-sends-people-to-the-admin` | The token server refuses the secret. The call fails with its code and "Ask an admin", the run doesn't wait, and after the admin saves the right secret the next call works |
| `an-update-that-moves-a-company-key-needs-the-admin-again` | A listing update moves the token address. The connector is off, enabling without a key gets 409, and the old and new addresses saw nothing. An older connector in the same marketplace, whose file didn't change, stays on |

## Beyond the design

Needed to make the approved design work. None adds a route, a table, an outside library or a change to a locked decision.

| What | Requirement |
|---|---|
| The parts `tokenUrl`, `scopes`, `region`, `service` and `fields` of the four kinds, with KT2's and KT3's names. A binding of a new kind has no `value` or `inject` | The file |
| Company types only with REST, not with MCP servers | The file |
| `companyKey` in the body of the admin's route, for the two keys the design adds there. `client` stays for a client id and secret | R410 |
| A company key works only in released agents and an admin's own draft, and not in shared Apps | R421 |
| A company connector has two states, nothing to connect (400), and `node.configured` says if its key is stored | R414, R415 |
| When a key must be entered again (409) | R412 |
| `Authorization` as a header name with its own word or none, in connector files too | R408 |
| Any change of where or how a key is used deletes the company key | R413 |
| A failure never asks a person to sign in, it names the admin | R424 |

## What it meets on the lane

| Place | Built by | Rule |
|---|---|---|
| Tokens, `KNOWN_OAUTH_ERRORS`, hiding of key files | KT2 | KT4 uses them as they are |
| `propose_change` for an account | CH1 | A company connector is "connected already" or "an admin must switch it on". It never makes a card |
| The key field on the card | CH2 | It gets both fields for a `basic` connector (R433) |

## Order of release

All nodes first, then the app, then a listing with a new kind. An older node refuses such a file, and an older app says that the connector "cannot be connected from the desktop app yet". A listing SHALL say `requiresNode` with the first release that has KT4. Before going back to an older node, delete each company key (`client` or `companyKey` as `null`, switched off) and disconnect the `basic` ones. The older node then leaves out the connectors that it can't read.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-27 | KT-R427, added | B | the coordinator, for Roshan (told in the final report) | #582 | Found while building R421: a run may bring skills of another playbook. It only makes R421 stricter |
