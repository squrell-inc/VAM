---
feature: chores
code: KT (KT1 uses KT-R100 to KT-R199)
lane: feat/chores
phase: KT1 (size M)
title: Simple key types
status: approved
approved_by: the coordinator, under Roshan's instruction of 2026-12-26 19:16Z and 19:20Z, with KT-R118 also for older secrets, "By its name (older way)" as the last key type, and `Authorization` allowed in the Header type
approved_at: 2026-12-26T19:25:37Z
owner_page: https://claude.ai/artifact/MkPaxRpAMAJo5cJoqjBpCk
design: design/chores.md (approved by Roshan, 2026-12-26), "Key types" and sections 3 to 6; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
tracker: .cursor/workstreams/chores.md (made at /build)
repos:
  - VAM           # vam-spec, vam-network, vam-orchestrator, e2e/, docs/
  - Squrell-App   # the two forms for secrets
new_routes: []
changed_routes:   # one optional field, `auth`, approved by name (design section 9, question 6)
  - PUT /v1/secrets, PUT /v1/org/secrets, PUT /v1/apps/{id}/secrets/{name}
  - GET /v1/secrets, /v1/secrets/{id}, /v1/org/secrets, /v1/apps/{id}/secrets, /v1/apps/{id}/secrets/{name}
    # and wherever these routes already answer with a secret's metadata (PUT, DELETE)
locked_decisions_relied_on:
  - The key type is chosen, not guessed from the name. No type means today's rule (design sections 3 and 7).
  - Each type has exactly one secret part. The settings beside it are not secret (design section 3).
  - Without `auth`, a saved secret keeps its type (design section 4).
  - The agent sends only a stand-in text. The value goes only to the secret's websites, over https (design sections 2 and 5).
---

# KT1: Simple key types

Read against VAM `f32fd008` (code of rc.10, `ff093615`) and Squrell-App `claude/project-thread-ch5lrh` (rc.10). Nothing was run.

| Word | Meaning |
|---|---|
| Network secret | A secret of kind `egress`, which VAM puts into an agent's web requests |
| Stand-in | The text an agent writes in place of the secret: `vamsec_` and the secret's name, with `/` and `-` as `_` (`convention_placeholder`, `secrets.rs:1051`). `jira/base-url` and `jira/auth-header` keep their fixed ones |
| Typed secret | A network secret with a saved key type |
| Older way | No key type: the secret's name decides the place (`convention_inject_site`, `secrets.rs:1055`) |

`secrets.rs` is `crates/vam-orchestrator/src/secrets.rs` unless marked `vam-network`.

## Intent

You say how a service wants its key: as a bearer token, in a header you name, or as a user name and password. VAM then sends it that way
on every call, whatever the secret is called. Secrets saved before this go on as they are.

## Out of scope

- Client id and secret, Google (KT2), AWS (KT3), connectors and MCP servers (KT4), chores and their card (CH1, CH2).
- A changed list of websites, or a new secret, reaching a chat that is already open (CH1). Today both are read when a session starts (`brokers.rs:1309`).
- The secret form on the fix card in the chat, and the agent wizard: they send no type and work as today (KT-R139).
- A key type in `vam secrets set`, and a form for a shared app's secrets, which Squrell App doesn't have today. Tracked as follow-ups.
- One website for each secret and no `*` pattern: a rule of the chores card (CH1). The forms go on taking several websites and patterns.
- Services that take the key as the *user name*: a user name isn't hidden (KT-R134). Their encoded value works as a Header secret named `Authorization` with the text `Basic `.
- `curl -u name:<stand-in>`: curl encodes the stand-in, so VAM doesn't see it. The service refuses the call and nothing leaks.
- Brokers and Slack notifications, which get a secret's plain value and place it themselves. They ignore the type.

## The field (settled; KT2, KT3, CH1 and CH2 build on it)

```json
{ "type": "bearer" }
{ "type": "header", "headerName": "X-Api-Token", "prefix": "Token " }
{ "type": "basic", "username": "ada@example.com" }
```

| Setting | Rule |
|---|---|
| `type` | `bearer`, `header` or `basic` |
| `headerName` | Only for `header`, and required. The rules of `check_header_name` (`vam-spec/src/connector.rs:571`), except that `Authorization` is allowed |
| `prefix` | Only for `header`, optional. 1 to 32 printable ASCII characters, kept exactly, also a space at the end |
| `username` | Only for `basic`, and required. 1 to 256 characters, no `:` and no control characters |

| Type | Header sent |
|---|---|
| `bearer` | `Authorization: Bearer <value>` |
| `header` | `<headerName>: <prefix><value>` |
| `basic` | `Authorization: Basic <base64 of username:value, as UTF-8>` |

For a secret of the older way, `auth` in an answer is absent or null. A setting that isn't used is absent or an empty string.

## Requirements

Planned unit tests are in `vam-orchestrator` unless marked **net** (`vam-network`) or **app** (Squrell-App, vitest).

### Saving (VAM)

**KT-R100** WHEN a network secret is saved with a valid `auth` on any of the three PUT routes THE SYSTEM SHALL store the type and settings beside the encrypted value, in a new column `auth` of `host_secrets` that may be empty, and in the same write. A repeated `Idempotency-Key` answers with the saved row and writes nothing, as today.
Proves: `a-secret-is-sent-the-way-its-key-type-says`; `a-shared-app-uses-its-own-typed-secret`; unit `an_older_database_gets_the_column_and_keeps_its_rows`
Contract: `PutHostSecretRequest.auth`; the App route's body. Status: pending

**KT-R101** WHEN `auth` has an unknown type, an unknown setting, a missing or invalid setting, or a setting of another type THE SYSTEM SHALL answer 400 with a message that begins with the field's path, such as `auth.headerName:`, and save nothing. One check, before the body is decoded, SHALL do this for all three routes, and no message SHALL repeat what was sent. For `client_credentials`, `google_service_account` and `aws` the message SHALL say that this version doesn't have them yet.
Proves: `a-wrong-key-type-setting-is-refused-by-name`; unit `auth_rules` (one case for each rule in "The field")
Contract: 400 on the three PUT routes. Status: pending

**KT-R102** WHEN `auth` comes with a secret that isn't of kind `egress`, or whose name starts with `copies/`, THE SYSTEM SHALL answer 400 with a message that begins with `auth:` and save nothing. Checks that refuse such a name today, with 400 or 403, come first.
Proves: `a-wrong-key-type-setting-is-refused-by-name`; unit `only_network_secrets_take_a_type`
Contract: as KT-R101. Status: pending

**KT-R103** WHEN a typed secret is saved without `auth` THE SYSTEM SHALL replace the value and the websites as today and keep the type and its settings. On the App route, a save that names no `kind` SHALL leave a typed secret's kind as it is (today it becomes `inference`, `api/apps.rs:147`). If a save names another kind, the type SHALL be removed.
Proves: `a-replaced-key-keeps-its-key-type`; unit `a_save_without_auth_keeps_the_type`, also with only a value on the App route
Contract: the three PUT routes, `auth` left out. Status: pending

**KT-R104** WHEN a value is saved for a typed secret, also one that keeps its type, THE SYSTEM SHALL refuse a value that can't be sent, with 400 and a message that begins with `value:` and never repeats the value: for `bearer` anything but printable ASCII without spaces, and a value that starts with the word `Bearer` and a space; for `header` anything but printable ASCII, or a space at either end; for `basic` a control character.
Proves: `a-wrong-key-type-setting-is-refused-by-name`; unit `a_value_that_cannot_be_sent_is_refused_without_repeating_it`
Contract: 400 on the three PUT routes. Status: pending

**KT-R105** WHEN a secret's metadata is read or returned THE SYSTEM SHALL give its `auth` with all settings, to the same people who see the metadata today, and never the value or its encoded form.
Proves: `a-replaced-key-keeps-its-key-type`; `a-shared-app-uses-its-own-typed-secret`; unit `metadata_carries_the_type_and_no_value`
Contract: `HostSecretMetadata.auth`; the App routes' answers. Status: pending

**KT-R106** WHEN a secret has no saved type THE SYSTEM SHALL store, list and send it exactly as before this phase, except for KT-R118.
Proves: existing tests of `convention_inject_site`, `phase1_substitute_url_secrets` and `phase2_inject_secrets`, unchanged; `oversize-response-with-a-secret-never-reaches-the-guest` (existing). Status: pending

### Sending (VAM)

**KT-R110** WHEN a request to one of a typed secret's websites carries its stand-in in the type's header, alone or after the type's own word or text (`Bearer`, `Basic`, or the `prefix`), THE SYSTEM SHALL send that header with the value from the table above, exactly once, in place of every header of that name in any letter case. Upper and lower case don't matter for the header's name and for `Bearer` and `Basic`. The type decides the place whatever the secret is called (also `.../api-url` and the two Jira names), and websites are never worked out from a typed secret's value.
Proves: `a-secret-is-sent-the-way-its-key-type-says`; unit (net) `each_type_writes_its_own_header`; unit `the_type_wins_over_the_name`; unit (net, proxy) `a_repeated_header_leaves_once`. The proxy shows its check only the first line of a repeated header and forwards the others (`proxy/mitm.rs`, `first_header_values`, `merge_request_headers`), so this and KT-R111 must cover every line. Status: pending

**KT-R111** WHEN the stand-in of a typed secret is anywhere else in the request (another header, a second line of the same header, the address, the body), or its header holds other text beside it, THE SYSTEM SHALL refuse the request without reading the secret, and tell the agent the stand-in and the header it belongs in. The answer SHALL not have the user name or the value.
Proves: `a-stand-in-in-the-wrong-place-is-refused-with-the-right-one`; unit (net) `a_typed_stand_in_in_the_wrong_place_reads_no_secret`. Status: pending

**KT-R112** WHEN a request with a typed secret's stand-in goes to a host that isn't one of its websites, or over plain http, THE SYSTEM SHALL refuse it as today, without reading the secret.
Proves: unit (net) `a_typed_secret_stays_with_its_websites_and_https`. Status: pending

**KT-R113** WHEN one secret's stand-in is the beginning of another's (`bank` and `bank/api`) THE SYSTEM SHALL use a typed secret only for its whole stand-in, not followed by a letter, a digit or `_`, and SHALL place typed secrets before those of the older way, so neither breaks a typed one. WHEN two secrets of different names have the same stand-in (`a/b` and `a-b`) and one of them is typed, THE SYSTEM SHALL refuse the request, name both secrets, and read neither.
Proves: unit (net) `a_longer_stand_in_is_not_the_shorter_one`; unit `two_secrets_with_one_stand_in_are_refused`. Status: pending

**KT-R114** WHEN a request is sent THE SYSTEM SHALL read the value and its type together from one stored row, the row that is used today (your own before the company's). So a value or type changed while a chat is open is used from the next request, and a new value is never sent with an old type. To choose the place it SHALL look up the type without the value; if the type changed before the value is read, the request is refused and can be sent again.
Proves: `a-replaced-key-keeps-its-key-type` (the second call is in the same chat); unit `value_and_type_come_from_one_row`. Status: pending

**KT-R118** WHEN a network secret, typed or not, is about to be sent THE SYSTEM SHALL also check the host against the websites of the very row its value comes from. Today the websites are fixed when the chat's machine starts, but the row is chosen at each request. So a personal secret saved during a chat, with the same name as a company secret, would go to the company secret's websites.
Proves: unit `a_value_goes_only_to_the_websites_of_its_own_row`. Status: pending

**KT-R115** WHEN a service's answer holds a typed secret THE SYSTEM SHALL replace what `scrub_response` replaces today, and for `basic` also the whole base64 text of `username:value`, however short the password is. The user name alone isn't replaced.
Proves: `a-secret-is-sent-the-way-its-key-type-says` (the service repeats what it got); unit (net) `a_short_password_is_removed_in_its_encoded_form`. Status: pending

**KT-R116** WHEN a skill's host HTTP tool sends a typed secret whose name ends in `auth-header` THE SYSTEM SHALL put it in the type's header in the type's form, in place of any header of that name from the agent. Its websites are checked as today, a typed secret over plain http is refused, the encoded pair of KT-R115 is removed from the tool's result and its errors, and a secret of the older way goes in `Authorization` as it is stored, as today (`host_tools_http.rs`, `invoke_with_thread_boundary`).
Proves: unit `the_host_http_tool_uses_the_type` (each type, plain http, a short password in the answer); `skill-cannot-send-a-secret-to-an-unpinned-host` (existing). Status: pending

**KT-R117** WHEN KT1 merges into the lane THE SYSTEM SHALL describe the field, the three types and the refusals in `docs/api/openapi.yaml` and in `docs/src/content/docs/security/secrets-proxy.md`, which today says that every stand-in is `vamsec_` and 64 hex characters.
Proves: Unproven (documentation; `vam-e2e check` and the API file's checks run, the text is read in the spec review). Status: pending

### The forms (Squrell App)

The two forms are Organization settings, Secrets (`AddSecretDialog.tsx`) and Marketplace, Secrets (`MarketplaceSecretsList.tsx`, and Rotate in
`MarketplaceSecretDetailView.tsx`), where a person keeps their own. New e2e file `e2e/secret-key-types.spec.ts`, with a mocked VAM. **Add it to `E2E_SPECS` in
`.github/workflows/pr-tests.yml`, or CI doesn't run it.**

**KT-R130** WHEN the kind Egress is chosen in either form THE SYSTEM SHALL ask first for the "Key type": "Bearer token", "Header", "User name and password", and last "By its name (older way)". Both forms SHALL use one shared component, which CH2 can use too.
Proves: app `each-key-type-is-saved-from-both-forms`; app unit of the component. That it is one component is read in the review. Status: pending

**KT-R131** WHEN a type is chosen THE SYSTEM SHALL show only its fields (Bearer: token; Header: header name, optional text before the key, key; User name and password: both), and keep Save off until the required ones are filled. A new secret has no type chosen beforehand. A secret that a skill asks for starts at "By its name (older way)", which sends no `auth`, because the skill was written for that place.
Proves: app `each-key-type-is-saved-from-both-forms`; app unit `a missing secret starts the older way`. Status: pending

**KT-R132** WHILE a type and a name are filled in THE SYSTEM SHALL show an example below the form: what the agent writes (the stand-in in the right header) and what VAM sends, with dots for the key and for the encoded pair. The typed key SHALL never be in the example.
Proves: app `the-example-shows-the-call-and-hides-the-key`; app unit `the stand-in follows VAM's rule`, with the two Jira names. Status: pending

**KT-R133** WHEN one of the three types is saved THE SYSTEM SHALL ask for at least one website, because VAM never sends a secret that has none. A pasted address such as `https://api.bank.com/v1` SHALL become `api.bank.com`. The same holds for Rotate.
Proves: app unit `a typed secret needs a website, and an address becomes its host`, for add and rotate. Status: pending

**KT-R134** WHILE "User name and password" is chosen THE SYSTEM SHALL say under the user name that it isn't hidden, and that a key which a service wants as the user name must not go there.
Proves: app `each-key-type-is-saved-from-both-forms`. Status: pending

**KT-R135** WHEN a password is saved or rotated THE SYSTEM SHALL send it exactly as typed, also with spaces at its ends. A token or key loses its outer spaces, as today.
Proves: app unit `a password keeps its spaces`, for add and rotate. Status: pending

**KT-R136** WHEN VAM refuses a save THE SYSTEM SHALL keep the form open with everything typed, and show the reason at the field that the message names, or below the form. The value SHALL not be in the message or the browser's log.
Proves: app `a-refused-setting-is-shown-at-its-field`. Status: pending

**KT-R137** WHEN the node is older than KT1 and refuses the field `auth`, or answers without it, THE SYSTEM SHALL say "This VAM needs an update before it can use key types" and not report the secret as saved with a type. The older way SHALL go on working there.
Proves: app `an-older-node-says-it-needs-an-update`. Status: pending

**KT-R138** WHEN a saved secret is shown or rotated THE SYSTEM SHALL show its type and settings, or "By its name (older way)". Rotate SHALL start with them, let the person change them, and send them with the new value. With "By its name (older way)" chosen it sends no `auth`, and for a typed secret that choice isn't offered: delete the secret and add it again.
Proves: app `rotating-starts-with-the-saved-type`. Status: pending

**KT-R139** WHEN another screen saves a secret (the fix card, the agent wizard, the Copies card) THE SYSTEM SHALL send the same request as before this phase.
Proves: app unit `other screens send no key type`, with the exact request of both `saveSecret` functions (`services/agents.ts:449`, `services/secrets.ts:60`) and of `nodeCopies`. Status: pending

**KT-R140** WHILE the form is used with a keyboard, a screen reader or a phone THE SYSTEM SHALL let the person choose a type and save: each field has a label, the choice of types works with the arrow keys, and at 390 pixels the page doesn't scroll sideways, in light and dark.
Proves: app `the-form-works-on-a-phone-and-with-the-keyboard`. Status: pending

## New scenarios

VAM, process lane, `e2e/scenarios/`. They need: a mock service that logs only which form of the key it saw, never a value; a skill script that
sends a given stand-in through the session's own proxy, as the Notesdesk skill does; secret pieces with `auth`; and `secret-absent` also looking for the
encoded pair. Without a real machine this proves the host's side, which is where all of KT1 is.

| Id | What happens |
|---|---|
| `a-secret-is-sent-the-way-its-key-type-says` | One secret of each type. The agent's skill sends each stand-in, and the service sees each key in the right form. It repeats what it got, and no form of a key reaches the chat, events, receipt or workspace |
| `a-stand-in-in-the-wrong-place-is-refused-with-the-right-one` | The agent puts a Header secret's stand-in in `Authorization`. The call is refused, the refusal names the right header, and the service saw nothing |
| `a-replaced-key-keeps-its-key-type` | A save without `auth` between two calls in one chat, on the same session. The type is still listed, and the second call carries the new key in the same form |
| `a-wrong-key-type-setting-is-refused-by-name` | Wrong settings on each of the three routes: 400 with the field's path, and the saved secret is unchanged |
| `a-shared-app-uses-its-own-typed-secret` | A typed secret saved for a shared app is listed with its type, and the app's run sends it in that form |

## Beyond the design

Needed to make the approved design work. None adds a route, a field or a type.

| What | Requirement |
|---|---|
| The limits of the settings, `Authorization` as a header name, and refusing values that can't be sent | The field, R104 |
| Refused: a type on other kinds and on `copies/` names. Three later types get their own message | R101, R102 |
| Naming another kind removes the type; to go back to the older way, delete and add | R103, R138 |
| Refusals tell the agent the right header. Whole stand-ins only, and no two secrets behind one | R111, R113 |
| The host is checked against the websites of the row in use, **also for older secrets** | R118 |
| The host HTTP tool follows the type, over https only | R116 |
| "By its name (older way)" in the form, at least one website for a typed secret, an address becomes its host | R130, R131, R133 |
| The message for an older node | R137 |

## Order of release

Nodes first, then the app. With an older app a node works as before. With an older node the app shows KT-R137.
An older VAM on the same database ignores the column and sends typed secrets the older way, so going back needs those secrets checked by hand.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
