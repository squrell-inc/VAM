---
feature: chores
code: KT (KT2 uses KT-R200 to KT-R299)
lane: feat/chores
phase: KT2 (size M)
title: Short-lived tokens
status: approved
approved_by: the coordinator, under Roshan's instruction of 2026-12-26 19:16Z and 19:20Z, with the client secret in the header first and then once in the form, the pauses of 60 and 10 seconds, the simple rule for "another domain", KT-R224 in this phase, and `audience` left out
approved_at: 2026-12-26T19:36:50Z
owner_page: https://claude.ai/artifact/PaXQmmX4pvpkpNds3us6xZ
design: design/chores.md (approved by Roshan, 2026-12-26), "Key types" and sections 3 to 8; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
builds_on: spec/features/chores/1-simple-key-types.md (KT1, approved)
tracker: .cursor/workstreams/chores.md (made at /build)
repos:
  - VAM           # vam-spec, vam-network, vam-orchestrator, vam-e2e, e2e/, docs/
  - Squrell-App   # the shared key type form of KT1
new_routes: []
changed_routes:   # two more values of KT1's field `auth`; the routes are KT1's
  - PUT and GET /v1/secrets, /v1/org/secrets, /v1/apps/{id}/secrets
locked_decisions_relied_on:
  - Each type has exactly one secret part. Short-lived tokens are kept only in memory (design section 3).
  - For Google the token address is always Google's own, whatever the key file says (design section 5).
  - The agent gets no token. VAM removes the secret, its encoded form and any token from answers (design section 5).
  - A changed or deleted secret drops its token at once. VAM doesn't keep trying after a refusal (design section 6).
---

# KT2: Short-lived tokens

Read against VAM `14382239` (code of rc.10) and Squrell-App `fc6ac17` (rc.10). It builds on KT1 as specified. Nothing was run.
KT1's words are used here ("typed secret", "stand-in", "older way"). New words:

| Word | Meaning |
|---|---|
| Token type | One of the two new key types, `client_credentials` and `google_service_account` |
| Token address | Where VAM gets the token: `tokenUrl`, or for Google always `https://oauth2.googleapis.com/token` |
| Token request | The one call from VAM to the token address. The agent never sees it |

`secrets.rs` and `mcp_oauth_refresh.rs` are in `crates/vam-orchestrator/src/`.

## Intent

You give VAM a client id and secret, or a Google key file. At each call VAM uses them to get a short-lived token, and sends only that token
to the service. The agent writes the same stand-in as for a bearer token.

## Out of scope

- AWS (KT3), connectors (KT4), chores and their card (CH1, CH2), and a Test button.
- More settings for a token request: `audience`, `resource`, extra fields, a choice of header or body. Some services need `audience`.
- Tokens that go in another header than `Authorization`, or without the word `Bearer`.
- Google: acting as a user of the company (`sub`), ID tokens and IAP, other Google clouds with their own token address, other key file types.
- Signed client logins (RFC 7523 for the client, mTLS), refresh tokens, a token address inside the company's network.
- Getting a token before a call needs one, tokens that outlive a restart, and checking the scopes at the save.

## The field (KT1's `auth`, two more types)

```json
{ "type": "client_credentials", "clientId": "vam-prod", "tokenUrl": "https://auth.bank.com/oauth/token", "scopes": ["read"] }
{ "type": "google_service_account", "scopes": ["https://www.googleapis.com/auth/devstorage.read_only"] }
```

| Setting | Rule |
|---|---|
| `clientId` | Only for `client_credentials`, and required. 1 to 256 printable ASCII characters without spaces |
| `tokenUrl` | Only for `client_credentials`, and required. The rules of `check_endpoint` (`connector_discovery.rs:95`): `https`, a full host name and not an IP address, port 443, no user name, password or `#` part, at most 512 characters. A `?` part is kept |
| `scopes` | A list. Optional for `client_credentials`, at least one for `google_service_account`. At most 50, each 1 to 256 printable ASCII characters without a space, `"` or `\`. In an answer it is absent or an empty list if there are none |

| Type | Secret value | Rule for the value |
|---|---|---|
| `client_credentials` | The client secret | 1 to 4,096 printable ASCII characters. No space at either end |
| `google_service_account` | The whole key file | At most 16 KiB. A JSON object with `type` equal to `service_account`, `client_email` (1 to 256 printable ASCII characters without spaces) and `private_key` (PEM, PKCS#8, RSA of 2,048, 3,072 or 4,096 bits, the sizes that `ring` can sign with) |

Of a key file VAM uses `client_email`, `private_key` and, if it is there, `private_key_id`. All else is ignored, also `token_uri`.
Both types send `Authorization: Bearer <token>`.

## Requirements

Planned unit tests are in `vam-orchestrator` unless marked **net** (`vam-network`) or **app** (Squrell-App, vitest).

### Saving (VAM)

**KT-R200** WHEN a secret is saved with a token type THE SYSTEM SHALL check, store, keep and return it by KT-R100 to KT-R105, with the settings above, and without asking the token address. The message "this version doesn't have them yet" of KT-R101 stays only for `aws`.
Proves: `a-wrong-token-setting-or-key-file-is-refused-by-name`; unit `auth_rules_of_the_token_types` (one case for each rule)
Contract: `auth` on the three PUT routes and in the answers. Status: pending

**KT-R201** WHEN the value breaks its type's rule THE SYSTEM SHALL answer 400 with a message that begins with `value:`, save nothing, and name only the rule or the part of the key file (such as `private_key`), never what was sent or the parser's own text. The private key SHALL be loaded once at the save, so a key that can't sign is refused there.
Proves: `a-wrong-token-setting-or-key-file-is-refused-by-name`; unit `a_bad_key_file_is_refused_without_repeating_it` (not JSON, wrong `type`, a missing part, not RSA, a 1,024 bit key, too big)
Contract: 400 on the three PUT routes. Status: pending

**KT-R202** WHEN a broker, a Slack notification, a model or a voice call asks for the plain value of a secret with a token type THE SYSTEM SHALL refuse before the value is read, as it refuses a connection's credential today. So no key file is sent as if it were a token. Today these readers don't look at a key type (`secrets.rs:625`, `:681`, `:755`). For the simple types and the older way nothing changes.
Proves: unit `a_token_type_is_never_given_out_as_a_plain_value` (each reader). Status: pending

**KT-R203** WHEN VAM hides stored secrets in a text (answers of tools, live text, voice) THE SYSTEM SHALL look for the text of `private_key` between its first and last line, and not for the rest of a Google key file. This holds for every place that hides secrets, and for answers from every website, not only the secret's own. Today any 12 characters in a row of a value are hidden (`secret_forms.rs`), so a key file would also hide `googleapis.com` and the project's name.
Proves: unit `only_the_private_key_of_a_key_file_is_hidden` (host tools, `masking_values`, `known_values`, `scrub_response`; the key with real and with escaped line ends). Status: pending

### Getting a token (VAM)

**KT-R210** WHEN a request carries the stand-in of a secret with a token type THE SYSTEM SHALL treat it as KT1 treats `bearer`, with the token as the value. All checks for every secret in the request (KT-R110 to KT-R114, KT-R118, the agent's allowed websites, address and port) SHALL pass before the first token request. A refused request makes none.
Proves: `a-refused-call-asks-for-no-token`; `a-client-id-and-secret-becomes-a-short-lived-token`; unit `every_check_comes_before_the_token_request`. Status: pending

**KT-R211** WHEN a token is needed for `client_credentials` THE SYSTEM SHALL send one POST with the form `grant_type=client_credentials` and, if there are scopes, `scope` (joined with a space), and with the client id and secret, each form-encoded, as HTTP Basic (RFC 6749, 2.3.1; `with_basic_client_auth`, `mcp_oauth_refresh.rs:487`). If the answer is 400 or 401 and its code isn't `invalid_scope`, it SHALL try once more with `client_id` and `client_secret` in the form and no `Authorization` header. The way that worked is used first for that saved secret until VAM restarts or the secret changes.
Proves: `a-client-id-and-secret-becomes-a-short-lived-token`; unit `the_header_first_then_the_form_once`. Status: pending

**KT-R212** WHEN a token is needed for `google_service_account` THE SYSTEM SHALL send one POST with the form `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer` and `assertion`, a JWT signed with RS256 by the crate `ring`, which is there already. Its header has `alg`, `typ` and, if the file has it, `kid`. Its claims are `iss` (`client_email`), `scope` (joined with a space), `aud` (the token address), `iat` (VAM's clock less 10 seconds) and `exp` (`iat` plus 3,600).
Proves: `a-google-key-file-becomes-a-short-lived-token`; unit `the_signed_request_has_these_claims_and_verifies`. Status: pending

**KT-R213** WHEN VAM sends a token request THE SYSTEM SHALL use https, a host whose every address is public by the strict rule (`is_restricted_ip_strict`, `ssrf_guard.rs:88`), the checked address pinned, no proxy, no redirect, `Accept: application/json`, 5 seconds to connect and 10 seconds in all, and SHALL read at most 64 KiB (as `client_builder` and `read_bounded` do for connectors). The token address needn't be among the agent's allowed websites, and is not opened to the agent: the request is VAM's own, and its address comes from the saved secret, never from the agent.
Proves: unit `a_token_request_goes_only_to_a_public_https_address`; unit `a_redirect_or_a_large_answer_gives_no_token`. Status: pending

**KT-R214** WHEN the token address answers with a 2xx status THE SYSTEM SHALL accept only a JSON object whose `access_token` has 16 to 16,384 printable ASCII characters without spaces, and whose `token_type` is `Bearer` in any letter case or is missing. All else in the answer is ignored, also a `refresh_token`.
Proves: unit `only_a_usable_bearer_token_is_accepted`. Status: pending

**KT-R215** WHILE a token is valid THE SYSTEM SHALL use it again for the same saved secret. Its life is `expires_in` in seconds, counted from when the request was sent. More than 24 hours counts as 24 hours. If it is missing, or not a whole number above 0 (which may be in quotes), the life is 5 minutes. It gets a new one at the next call once less than 2 minutes, or less than a quarter of the life if that is shorter, are left.
Proves: `a-client-id-and-secret-becomes-a-short-lived-token` (two calls, one token request); unit `a_token_is_renewed_before_it_ends`. Status: pending

**KT-R216** WHEN a token is looked up THE SYSTEM SHALL first read the secret's row as KT-R114 says, and then find the token only by that row's vault, owner, name and `nonce`, which is new at every save (`encrypt_value`, `secrets.rs:1783`; `updated_at` counts whole seconds and can't tell two saves apart). So a changed value, type, setting or website never uses an old token, and a personal secret's token never serves another person. A company secret's token serves everyone who may use that secret.
Proves: `a-changed-secret-gets-a-new-token`; unit `a_token_belongs_to_one_save_of_one_row` (two saves in one second, two owners, own before company). Status: pending

**KT-R217** WHEN several calls need the same token at the same time THE SYSTEM SHALL make one token request, and give all of them its token or its reason. A caller that goes away SHALL not stop it for the others.
Proves: `two-tasks-share-one-token-request`; unit `a_cancelled_caller_does_not_stop_the_request`. Status: pending

**KT-R218** WHEN a secret is saved again or deleted THE SYSTEM SHALL drop its token at once. After every token request it SHALL read the row again, and if the row changed meanwhile, drop the new token and refuse the call, which can be sent again.
Proves: `a-changed-secret-gets-a-new-token`; unit `a_save_during_a_token_request_wins`. Status: pending

**KT-R219** WHILE VAM runs THE SYSTEM SHALL keep tokens and pauses (KT-R221) only in memory, at most 1,000, dropping the longest unused first. No token, client secret, private key, signed request or answer text SHALL be on disk, in a log, an event, a receipt or an error. A token request counts as a use of the secret: its "last used" time, and the event `vam.v1.secret.accessed` with the secret's name and the source `token_request`.
Proves: `a-client-id-and-secret-becomes-a-short-lived-token` (`secret-absent`); unit `the_token_store_is_bounded_and_prints_nothing`. Status: pending

### Failures and answers (VAM)

**KT-R220** WHEN no token can be had THE SYSTEM SHALL refuse the call as KT1 refuses a wrong place, send nothing to the service, and give the reason from the table "What the agent is told". Of the token address's answer it SHALL repeat only its status number or an error code from the fixed list `KNOWN_OAUTH_ERRORS` (`mcp_oauth_refresh.rs:30`). The reason comes before the secret's name, because the proxy cuts a refusal at 200 bytes (`proxy/mod.rs:814`).
Proves: `a-refused-client-secret-says-why-and-is-not-tried-again`; unit `each_token_failure_has_its_fixed_text`. Status: pending

**KT-R221** WHEN a token request fails THE SYSTEM SHALL give every call for that saved secret the same reason, without a new token request, for 60 seconds after a refusal (any status but 2xx, 408 and 5xx, so also 429) and for 10 seconds after any other failure. The next call after that tries again. Saving the secret again, or a restart, ends the pause at once. VAM never tries by itself.
Proves: `a-refused-client-secret-says-why-and-is-not-tried-again`; unit `a_pause_ends_by_time_or_by_a_save`. Status: pending

**KT-R222** WHEN the service itself answers 401 to a call with a token THE SYSTEM SHALL pass the answer on, not send the call again (it may have changed something), and drop that token if VAM has had it for 60 seconds or more. So the next call gets a new one, and a service that always says 401 doesn't cause a token request for each call.
Proves: unit `a_401_drops_an_older_token_and_never_repeats_the_call`. Status: pending

**KT-R223** WHEN an answer comes from a website of a secret with a token type THE SYSTEM SHALL remove what `scrub_response` removes today, for these values: the last four tokens sent for that secret in the session (as `SCRUB_KEEP` does for connections), and the client secret or private key they were made with, also when the token was dropped or the secret was changed or deleted meanwhile. An answer too large to check is refused, as today (`oversize_with_secret`).
Proves: `a-client-id-and-secret-becomes-a-short-lived-token` (the service repeats the token); unit (net) `an_earlier_token_and_the_secret_behind_it_are_removed_too`; `oversize-response-with-a-secret-never-reaches-the-guest` (existing). Status: pending

**KT-R224** WHEN a service repeats a header in its answer THE SYSTEM SHALL remove secrets and tokens from every line of it. Today only the first line is cleaned, and another line passes as it came (`reconcile_response_headers`, `proxy/mitm.rs:718`). This holds for all key types.
Proves: unit (net, proxy) `every_line_of_a_repeated_answer_header_is_cleaned`. Status: pending

**KT-R225** WHEN a skill's host HTTP tool sends a secret with a token type whose name ends in `auth-header` THE SYSTEM SHALL follow KT-R116 with the token as the value, get it after the website check, and remove what KT-R223 names from the tool's result and errors. A token failure counts as "nothing was sent". A secret with a token type whose name ends in `base-url` SHALL be refused before it is read, because its value is no address (`host_tools_http.rs`, `invoke_with_thread_boundary`).
Proves: unit `the_host_http_tool_sends_a_token` (both types, a refused token, an answer that repeats the token, a `base-url` name). Status: pending

**KT-R226** WHEN KT2 merges into the lane THE SYSTEM SHALL describe the two types, the token request, the pauses and the reasons in `docs/api/openapi.yaml` and `docs/src/content/docs/security/secrets-proxy.md`.
Proves: Unproven (documentation, as KT-R117). Status: pending

**What the agent is told** (`<name>` is the secret's name, `<code>` an error code of the list or `HTTP` and the status)

| Case | Text |
|---|---|
| `client_credentials`: 400 or 401 | "The service refused the client id and secret (`<code>`). Check them in Settings: `<name>`" |
| Google: 400 or 401 | "Google refused the key file (`<code>`). Check the key, its scopes and this node's clock: `<name>`" |
| The code is `invalid_scope` | "The token address refused the scopes (invalid_scope). Check them in Settings: `<name>`" |
| Any other status, such as 302, 403 or 404 | "The token address answered `<code>`. Check the address in Settings: `<name>`" |
| 408, 429, 5xx, no answer in time, or no address found | "The token address doesn't answer now. Try again later: `<name>`" |
| The address isn't public | "The token address isn't a public address: `<name>`" |
| A 2xx answer without a usable token | "The token address gave no usable token: `<name>`" |
| The secret changed meanwhile | "The secret was changed. Send the request again: `<name>`" |

If both ways of KT-R211 are refused, `<code>` is `invalid_client` if either answer said so, or else that of the second.

### The form (Squrell App)

The shared form of KT-R130, so both screens and Rotate get it. Tests go in KT1's `e2e/secret-key-types.spec.ts`.

**KT-R230** WHEN the kind Egress is chosen THE SYSTEM SHALL also offer "Client id and secret" (client id, client secret, token address, optional scopes) and "Google service account" (key file, scopes), before "By its name (older way)". Scopes are split at spaces, commas and lines. Save stays off until the required fields and one website (KT-R133) are filled.
Proves: app `each-token-type-is-saved-from-both-forms`; app unit `scopes are split`. Status: pending

**KT-R231** WHEN a key file is asked for THE SYSTEM SHALL take it from a file chooser or pasted into the hidden key field, and refuse a file over 16 KiB before reading it. It SHALL show the file's name and never its text unless the person presses Show, and keep the file nowhere else in the app.
Proves: app `a-key-file-is-picked-or-pasted`; app unit `a large key file is refused`. Status: pending

**KT-R232** WHILE a token type is chosen THE SYSTEM SHALL show the host of the token address as large as the website, with the words "Your client secret is sent here", and for Google "oauth2.googleapis.com, always Google's own address". If a typed token address is on another domain than every website of the secret, or a website is `*`, it SHALL warn, and the person can still save.
Proves: app `the-token-address-is-shown-large-and-warns-on-another-domain`; app unit `same domain` (the rule below). Status: pending

**KT-R233** WHILE a token type and a name are filled in THE SYSTEM SHALL show the example of KT-R132 as for a bearer token, with dots for the token and the line "VAM gets a short-lived token from `<host>`". No part of the client secret or key file SHALL be in it.
Proves: app unit `the example hides the token and the key`. Status: pending

**KT-R234** WHEN VAM refuses `clientId`, `tokenUrl`, `scopes` or the value THE SYSTEM SHALL follow KT-R136, and WHEN the node has only KT1 (a 400 that begins with `auth.type:` for one of these two types; its build was asked to check the type before the other settings) it SHALL show the message of KT-R137 and save nothing. The other types go on working there.
Proves: app `a-node-without-token-types-says-it-needs-an-update`; app unit `a refused token setting is shown at its field`. Status: pending

**KT-R235** WHEN a secret with a token type is shown or rotated THE SYSTEM SHALL follow KT-R138 and also show the token address as KT-R232 says. The client secret or key file is asked for again at every Rotate, so a saved secret is never sent to a new token address.
Proves: app `rotating-a-token-type-asks-for-the-secret-again`. Status: pending

**KT-R236** WHILE the form is used with a keyboard, a screen reader or a phone THE SYSTEM SHALL meet KT-R140 for the new fields, the file chooser and the warning, which is read out when it appears.
Proves: app `the-token-form-works-on-a-phone-and-with-the-keyboard`. Status: pending

**Same domain.** Neither repo has a list of public suffixes for use in the product, so the app uses a simple rule: two hosts are on the same domain if their last two parts are equal, or their last three if the last part has two letters and the one before it at most three (`co.uk`). A leading `*.` is left out. It can miss a warning on shared hosting (`a.github.io` and `b.github.io`), which is one reason why the address is always shown large.

## New scenarios

VAM, process lane, `e2e/scenarios/`. They use KT1's mock service and skill script. New: a mock token server that logs the grant, the way the
client signed in, the scopes and whether the secret or signature was right, never a value; it can hold an answer, refuse, and make tokens that the service checks.

**The fixed Google address** needs no new switch: a test node already maps an https origin to a local mock (`oauth:<origin>` in `VAMD_PROCESS_CONNECTOR_ENDPOINTS`, `process_mode.rs:35`; used by `mapped_loopback`, `mcp_oauth_refresh.rs:265`), and the token request uses the same function.
The runner maps every token address of a scenario, `https://oauth2.googleapis.com`, and the wrong `token_uri`, or "saw nothing" would prove nothing. The service itself is mapped with `rest:<origin>`. A mapped address isn't checked for being public, so only the unit tests prove that part of KT-R213.
A normal `vamd` doesn't contain that code (`scripts/e2e/check-vamd-build.sh` proves it) and refuses to start with the variable. The runner makes the RSA key at each run with `rcgen`, which the workspace uses already, so no private key is in the repo.

| Id | What happens |
|---|---|
| `a-client-id-and-secret-becomes-a-short-lived-token` | Two calls in one chat. The token server saw one request, with the secret in the header and the scopes. The service saw the token twice and repeats it, and no form of the token or secret reaches the chat, events, receipt or workspace |
| `a-google-key-file-becomes-a-short-lived-token` | The mock Google checks the signature and claims and gives a token, which the service sees. The key file's `token_uri` names another mock, which saw nothing |
| `a-changed-secret-gets-a-new-token` | The secret is saved again between two calls in one chat: the second call has a new token, made with the new secret. After a delete the next call is refused, and the service saw nothing more |
| `a-refused-client-secret-says-why-and-is-not-tried-again` | A wrong client secret, called twice in a row. Both calls are refused with `invalid_client`, the token server saw the two ways of one attempt, and the service saw nothing |
| `two-tasks-share-one-token-request` | The token server is held and two tasks of one person call. After it answers, both succeed and it saw one request |
| `a-refused-call-asks-for-no-token` | The stand-in in a wrong header, and to a website that isn't the secret's. Both are refused, and the token server and the service saw nothing |
| `a-wrong-token-setting-or-key-file-is-refused-by-name` | Wrong settings and key files on the three routes: 400 with the field's path or `value:`, nothing of the file in the answer, and the saved secret is unchanged |

## Built at the same time

| Place | Who else | Rule |
|---|---|---|
| `auth`: the message in `vam-spec`, its check, the `openapi.yaml` schema | KT1, KT3 | KT1 merges first. KT2 and KT3 each add their own types and tests, and their own field numbers are agreed in the tracker |
| Where the proxy sends a typed secret (`broker.rs`, `prepare_with_decision`; `phase2_inject_secrets`) | KT1, KT3 | KT1's place check stays without waiting. KT2 adds one step after all checks that may wait; KT3 signs after it |
| `scrub_response` and the answer headers (KT-R224) | KT1, KT3 | KT-R224 is a small change of its own, merged first |
| `host_tools_http.rs`, and the shared form with `e2e/secret-key-types.spec.ts` | KT1, KT3, CH2 | Each type adds its own case and its own file of fields |
| The plain-value refusal (KT-R202) | KT3 | KT3 adds `aws` to the same list |

## Beyond the design

Needed to make the approved design work. None adds a route, a field, a type or an outside library.

| What | Requirement |
|---|---|
| The limits of the settings and values, and the check of a key file at the save | The field, R201 |
| Brokers, Slack, models and voice are refused the two types. Only the private key of a key file is hidden in texts | R202, R203 |
| The client secret goes in the header first, then once in the form | R211 |
| 5 minutes when `expires_in` is missing, the early renewal, and a new token after a 401 | R215, R222 |
| A pause of 60 or 10 seconds after a failure | R221 |
| Many calls share one token request. If the secret changes during it, the call is refused and can be sent again | R217, R218 |
| At most 1,000 tokens in memory, and a token request is recorded as a use of the secret | R219 |
| The host HTTP tool refuses a token type as a base address | R225 |
| Every line of a repeated answer header is cleaned, **for all key types** | R224 |
| A simple rule for "another domain" | R232 |

## Order of release

After KT1. Nodes first, then the app. A node with only KT1 shows KT-R234. Going back to such a node on the same database needs these
secrets deleted first, because it doesn't know the two types.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
