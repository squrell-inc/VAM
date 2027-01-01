---
title: Host API
description: The HTTP API of vamd, its auth, rate limits, paging, errors and the OpenAPI file.
status: shipped
proves:
  - an-admin-writes-the-companys-rules-for-apps
  - deleting-a-workspace-with-app-data-needs-a-choice
  - email-username-signs-in-in-any-letter-case
  - new-user-gets-a-generated-id-it-cannot-choose
  - username-differing-only-in-letter-case-is-refused
  - user-path-resolves-by-id-then-by-login-name
  - generated-id-and-email-login-survive-a-restart
  - vamd-refuses-plain-http-by-default
  - api-rate-limits-a-flood
  - an-admin-turns-voice-on-and-a-member-is-heard
  - an-eleventh-recording-in-a-minute-is-told-to-wait
  - an-app-key-cannot-use-voice
  - a-person-sees-words-while-speaking
  - live-refusals-say-why
  - a-browser-signs-in-to-live-and-nothing-repeats-the-token
  - heard-words-are-fixed-from-the-thread
  - an-answer-in-place-of-a-fix-is-not-used
  - a-failing-fixing-model-keeps-your-words
  - a-fix-needs-a-thread-you-can-read
  - an-eleventh-fix-in-a-minute-is-told-to-wait
  - a-chat-model-that-hears-gives-both-texts
  - member-asks-an-org-admin-from-the-fix-card
  - an-owner-lists-the-versions-of-an-apps-data
  - an-owner-looks-at-older-app-data-and-nothing-changes
  - an-owner-goes-back-to-older-app-data
  - missing-secret-refusal-names-the-secret-to-set
  - node-reports-the-isolation-it-runs
  - node-status-shows-the-node-and-cli-versions
  - oversize-response-with-a-secret-never-reaches-the-guest
  - member-changes-own-password-and-signs-in-with-the-new-one
  - password-change-signs-out-every-session-and-keeps-api-keys
  - wrong-current-password-is-refused-and-attempts-are-limited
  - api-key-cannot-change-a-password
  - new-password-equal-to-current-is-refused
  - password-change-needs-an-idempotency-key
  - a-developer-creates-a-shared-app-pinned-to-a-released-version
  - an-app-cannot-be-created-for-an-agent-the-owner-may-not-use
  - a-first-run-makes-a-personal-app-and-nothing-else-changes
  - an-app-key-cannot-reach-the-owners-other-agents-or-keys
  - a-revoked-app-key-starts-nothing
  - an-org-admin-reassigns-an-app-and-the-new-owner-gets-its-runs
  - crates/vam-orchestrator/tests/apps_api.rs
  - crates/vam-orchestrator/tests/rate_limit_api_tests.rs
  - crates/vam-orchestrator/src/paging_store_tests.rs::sessions_page_newest_first_and_a_new_session_does_not_shift_the_next_page
  - crates/vam-orchestrator/src/paging_store_tests.rs::runs_page_newest_first_by_rowid_cursor
  - crates/vam-orchestrator/src/paging_store_tests.rs::skills_page_newest_first_and_a_new_release_does_not_shift_the_next_page
  - crates/vam-orchestrator/tests/api_tests.rs
  - crates/vam-orchestrator/tests/mcp_credentials_stay_host_side.rs::the_secrets_api_cannot_write_the_connection_kind
  - crates/vam-orchestrator/tests/mcp_credentials_stay_host_side.rs::connection_credential_cannot_be_rewritten_as_egress
  - crates/vam-network/src/broker.rs::a_connection_bound_destination_is_secret_bound_with_or_without_a_placeholder
  - member-enters-an-api-key-and-a-listing-skill-uses-it-without-holding-it
  - crates/vam-orchestrator/src/api/connectors.rs::every_api_key_refusal_is_a_fixed_text_that_never_quotes_the_key
  - crates/vam-orchestrator/src/api/connectors.rs::an_api_key_is_stored_pinned_to_the_filled_hosts_and_shown_nowhere
  - memory-routes-refuse-what-they-do-not-take
  - a-person-sees-what-every-agent-keeps
  - a-person-corrects-a-memory
  - a-person-deletes-a-memory-and-its-message
---

`vamd` serves a JSON API under `/v1`, over TLS by default (see [Host daemon](/orchestrator/overview/)).
The routes are in `crates/vam-orchestrator/src/api/mod.rs:115-247`. The complete list, with
request and response shapes, is the OpenAPI file the node serves.

## OpenAPI and `/docs`

`GET /openapi.yaml` returns the file built into the binary (`api/mod.rs:87,119`; source
`docs/api/openapi.yaml`). `GET /docs` serves a page that renders it with a pinned Scalar script,
`@scalar/api-reference@1.74.0` from jsDelivr (`api/mod.rs:120,328`). `/openapi.yaml` needs no key
(`api/auth.rs:131`).

## Route groups

| Group | Routes |
|---|---|
| Identity | `/v1/login`, `/v1/login/refresh`, `/v1/logout`, `/v1/me`, `/v1/keys`, `/v1/users` |
| Catalog | `/v1/agents`, `/v1/skills`, `/v1/playbooks`, `/v1/policies`, `/v1/agent-checks`. `PUT /v1/agents` takes `catalog:write` or `agents:draft`; the rest of the writes take `catalog:write` (see [Member agents](/orchestrator/member-agents/)) |
| Sessions | `/v1/sessions`, and `pause`, `resume`, `terminate`, `snapshots` under `/v1/sessions/{id}` |
| Runs | `/v1/runs` (an agent or playbook by reference only: `inlineAgent` and `inlinePlaybook` are refused with 400, so save with `PUT /v1/agents` or `PUT /v1/playbooks` first), and `messages`, `stop`, `cancel`, `events`, `status` under `/v1/runs/{id}` |
| Stream | `GET /v1/stream`: one resumable server-sent event stream of the caller's own runs (see [Live event stream](/orchestrator/stream/)) |
| Apps | `/v1/apps`, `/v1/apps/{id}`, `/v1/apps/{id}/deactivate` (see [Apps](#apps)) |
| Memories | `GET` and `DELETE /v1/me/memories`, `PATCH` and `DELETE /v1/me/memories/{id}`: the caller's own memories, scope `runs:write`, never an App key (see [Your memories](/hosted/memory/#your-memories)) |
| Approvals | `/v1/approvals`, `/v1/approvals/{id}/decide`. A background job's review gate takes APPROVED (Apply), REJECTED (Discard) or SUBMITTED with `response` `{choice: "changes", message}` (Ask for changes; message up to 8 KiB, response up to 16 KiB); see [Workflow](/runtime/workflow/) |
| Secrets | `/v1/secrets`, `/v1/org/secrets` |
| Node | `/v1/health`, `/v1/node` |
| Voice | `/v1/node/voice`, `/v1/voice/transcribe`, `/v1/voice/live`, `/v1/voice/fix` (see [Voice](#voice)) |

The run routes sit behind one wildcard, `/v1/runs/*rest` (`api/mod.rs:221-224`), and are told apart
by their last segment (`api/mod.rs:1396-1416`).

`GET /v1/keys` lists the caller's `http` keys (`keys:admin` lists every `http` key). `?holder=broker`
lists the grants issued to brokers and `?holder=all` both; a grant is listed to its owner only, for
every role, and any other `holder` is a 400 (`list_keys`, `api/mod.rs:460-490`).

## Health and node status

`GET /v1/node` reports the node's capacity, draining flag and the isolation it runs under
(`api/mod.rs:523-570`). `GET /v1/health` returns only a serving status, `NOT_SERVING` while the
node is not ready or is draining (`api/mod.rs:382-393`). Proved by `node-reports-the-isolation-it-runs`.

`status.build` names the build the node runs: `version` (`0.1.0` on a release build, `0.1.0+dev.14` on any other), `commit` (short sha, `+dirty` when the tree had changes, or `unknown`), `commitDate` (`YYYY-MM-DD`, empty when unknown) and `channel` (`release` or `dev`). An older node has no `build`. `vam node status` prints it; see [CLI](/getting-started/cli/). Proved by `node-status-shows-the-node-and-cli-versions`.

## Auth

Calls carry a bearer: an API key or a session token from `/v1/login`. Calls that create or change
something need an `Idempotency-Key` header (`require_idempotency_key`, `api/auth.rs`). A
cross-user read is a 404, the same as a missing row. See
[Users, keys and ownership](/orchestrator/user-isolation/).

The six writes of [Agent access](/orchestrator/agent-access/) replay: the same `Idempotency-Key` and the same request from the same user return the first answer byte for byte and change nothing again; the same key with another request is a 409. The key is 1 to 255 printable characters and is kept for 24 hours.

The three writes of `/v1/me/memories` replay too, in the memory service: the same key and the same request change nothing again and give the first result, a `PATCH` the fact it made as it is now (404 once that is gone), a `DELETE` the first count. The same key with another request is a new call, not a 409.

## Rate limits

Limits are on by default (`api/rate_limit.rs:60-72`):

| Limit | Per second | Burst |
|---|---|---|
| Any call, per key | 30 | 100 |
| Creating runs, per key | 2 | 20 |
| Auth attempts, per address | 5 | 20 |

A refused call is a 429 with a reason header (`rate_limit.rs:32,425`). `VAMD_RATE_LIMIT=off`
turns the limits off; the `VAMD_RATE_LIMIT_*` variables change a value, and zero or a non-number
keeps the default (`daemon.rs:274-308`). Proved by `api-rate-limits-a-flood` and
`rate_limit_api_tests.rs`.

## Paging

List calls take `pageSize` (default 50, at most 1000) and `pageToken` (`api/paging.rs:13-50`).
Sessions, runs, approvals and skills (`GET /v1/skills`) page newest first by a cursor, so a new
row does not shift the next page (tests
`sessions_page_newest_first_and_a_new_session_does_not_shift_the_next_page`,
`runs_page_newest_first_by_rowid_cursor` and
`skills_page_newest_first_and_a_new_release_does_not_shift_the_next_page`). A bad `pageSize`, or
a `pageToken` from another list, is a 400.

`GET /v1/me/memories` gives at most 100 rows a page (more counts as 100), has `nextPageToken` at the top level of the answer, and refuses a bad `pageSize` or `pageToken` with `memory_bad_request`.

## Errors

Each error type maps to one status in `api/error.rs:37-250`: 400 bad request, 401 and 403 auth,
404 missing or foreign row, 409 conflict (it also answers a member past the draft agent cap, see [Member agents](/orchestrator/member-agents/#error-messages)), 412 failed precondition, 502 upstream failure, 503
node cannot take the call, 504 a stop still settling.

A refusal that has a fix adds optional `denial` (the first) and `denials` (the list) to the error body. The message text is unchanged. Most errors have neither. See [Denials and fixes](/orchestrator/denials/).

A refusal's `decisionRef` is answered through `POST /v1/change-requests/{decisionRef}/decide` with `{"decision"}`: the host applies the fix with the caller's rights or sends it to the person who can, and answers 404 for any reference that is not the caller's. Scope `runs:write`. See [The fix card](/orchestrator/denials/#the-fix-card).

The [memory routes](/hosted/memory/#your-memories) refuse with `{code, message, retryable}`: 400 `memory_bad_request` or `memory_refused`, 404 `memory_not_found`, 409 `memory_full`, 503 `memory_unavailable`. `retryable` is true when the service did not answer, was too slow or answered wrongly. 401, 403, 429, a missing `Idempotency-Key`, a draining node and `vamd`'s own storage keep the usual bodies.

## Users, ids and login names

`POST /v1/users` creates a user. The node generates `userId`; a non-empty `userId` is a 400 (`userId is generated by the node; leave it empty`). `username` is ASCII `[A-Za-z0-9._+@-]`, at most one `@`, up to 254 characters, not starting `usr_`, not `bootstrap`, not another user's id (400). A name that equals another ignoring letter case is a 409. `POST /v1/login` matches `username` ignoring case. On `/v1/users/{userId}/keys` and `/v1/users/{userId}/keys/{key_id}` the path value is a user id or a login name in any case; an id wins. `GET /v1/me` returns `defaultNamespace`, the caller's own namespace: unique on the node, set once at create and kept across renames, made from the username (for an email name, the part before the `@` without a `+tag`, lowercased) with a short suffix only when that base was taken. `GET /v1/users` shows it as `namespace`. Proved by the scenarios named at the top of this page. The fields are in `docs/api/openapi.yaml`.

## Change your own password

`POST /v1/me/password` lets the signed-in user set a new password for themselves. Any role may
call it, the operator included. Who may change which password is in
[Users and roles](/getting-started/users-and-roles/#who-can-change-a-password); the CLI is
[`vam passwd`](/getting-started/cli/#change-your-password-vam-passwd).

- **Auth.** It needs a password session (`vam login`). An API key is a 403, even the user's own
  (proved by `api-key-cannot-change-a-password`). The call needs an `Idempotency-Key` header, like
  every write (`password-change-needs-an-idempotency-key`).
- **Request.** `{"currentPassword": "…", "newPassword": "…"}`. Both are write-only: the node
  stores the new one as argon2id and never logs or returns either.
- **Response.** `200` with `{"user": {…}, "reloginRequired": true, "passwordUpdatedAt": "…"}`.
  `passwordUpdatedAt` is Unix seconds written as a JSON string, as `createdAt` is. A real answer,
  secrets and ids shortened:

  ```json
  {"user":{"userId":"admin","username":"admin","role":"org_admin","hasPassword":true,"createdAt":"1794…"},"reloginRequired":true,"passwordUpdatedAt":"1794…"}
  ```

- **Sessions end, keys stay.** Every session of the user is revoked, the calling one too, so the
  token you called with answers 401 afterwards. API keys are not touched
  (`password-change-signs-out-every-session-and-keeps-api-keys`). Sign in again with the new
  password (`member-changes-own-password-and-signs-in-with-the-new-one`).
- **Audit.** A successful change is recorded in the audit ledger as `vam.v1.user.password_changed`, with no password in it (`crates/vam-orchestrator/tests/api_tests.rs::change_my_password_success_writes_one_identity_audit_record_without_secrets`). A refused change writes nothing (`crates/vam-orchestrator/tests/api_tests.rs::change_my_password_refusals_write_no_identity_audit_record`). An admin reset (`POST /v1/users/{id}/password`) and `vamd --reset-password` are not audited yet.
- **Five wrong tries.** A wrong current password counts against a limit of five per user. One try
  comes back every 60 seconds. The limit is on even with `VAMD_RATE_LIMIT=off`. A correct password
  and a refused new password do not count (`wrong-current-password-is-refused-and-attempts-are-limited`).
  The count lives in the node's memory, so a restart clears it (not proved by a test).

| Status | `code` in the body | `message` | Cause |
|---|---|---|---|
| 400 | `InvalidArgument` | `Idempotency-Key header is required for mutating requests` | No key sent |
| 400 | `InvalidArgument` | `currentPassword is required` | Empty current password |
| 400 | `InvalidArgument` | `new password must differ from the current password` | Same password again (`new-password-equal-to-current-is-refused`) |
| 400 | `InvalidArgument` | `password must be non-empty`, `password exceeds 1024 bytes` | New password breaks a rule |
| 401 | `Unauthenticated` | | No bearer, or a revoked or expired session |
| 403 | `PermissionDenied` | `changing a password needs a password session (vam login); API keys cannot change a password` | The caller used an API key |
| 403 | `PermissionDenied` | `current password is incorrect` | Wrong current password; counts as one of the five |
| 429 | `RESOURCE_EXHAUSTED` | `too many wrong password attempts; retry after Ns` | The five tries are used |

The 429 carries `Retry-After` (seconds) and `X-VAM-Rate-Limited-Reason: password-attempt-rate`.
Its `code` is spelled `RESOURCE_EXHAUSTED`, like every other 429; the other codes are the error
type's name.

## Secret kinds

`PUT /v1/secrets` and `PUT /v1/org/secrets` write two kinds: `1` inference and `2` egress. A list
may also show `3`, connection: the credential of an MCP connection, written only by
`/v1/mcp/connections` and by the connector routes (`/v1/connectors/{id}/connection`). The secrets
API refuses to write it, and a row of that kind cannot be rewritten as egress
(`SecretKind::from_proto`, `secrets.rs`). Proved by `the_secrets_api_cannot_write_the_connection_kind`
and `connection_credential_cannot_be_rewritten_as_egress`.

## An API key connection

A connector whose sign-in is an API key (`provider.kind: "api_key"`, one field) is connected by the member
with `PUT /v1/connectors/{id}/connection` and the body `{ "apiKey": "..." }` (`secrets:write`, an
`Idempotency-Key`, the member's own connection only). The key is 8 to 4096 bytes with no whitespace or control
character and is kept exactly as typed. A body that is not exactly `{ apiKey }` or a key outside the limits is a
400 with a fixed text that never quotes the key; a connector the admin has not enabled is a 403 ("ask your
admin"); one with a company address the node has not got is a 409. The node makes no request to the provider.
In one transaction it writes the member's connection row and the vault row `connector/<id>/api-key`
(`connection` kind, pinned to every host of the connector's bindings with the company address filled in), then
continues the runs this member has parked on the connector. No route returns the key: the answer is the
member's connector entry. `DELETE …/connection` removes both rows (the vault rows first: if one cannot be deleted the request fails, the
connection row stays and the member retries) and `POST …/connection/check` answers the
stored state, each with no provider call; the code exchange refuses an API key connector. Entering a key
again replaces it. The connection reads `connected` only while the key row is pinned to the connector's
current binding hosts and the address is the node's; a listing update that adds a host leaves the key where it
is and reads `needsReconnect` until the key is entered again, and nothing is sent to the new host first. The
OpenAPI file has the shapes. Proved by
`member-enters-an-api-key-and-a-listing-skill-uses-it-without-holding-it`; the refusals and the pin by unit tests in
`api/connectors.rs` and `connection_egress.rs`.

An API key connector with an `mcp` server takes the same route and the same refusals. The node writes the member's
static MCP row for the connector's id, with the header `Authorization: Bearer <key>` (the connector file cannot ask
for another form) sealed and pinned to the MCP host. The key is held in memory for the tool listing, only the
connector's vetted tools are kept and its risk classes and ask rules are applied; the header row and the MCP row
are then written in one transaction, after the row is checked to be the one read under the member's lock. A listing
that fails writes no key and leaves any earlier row and key alone. `PUT /v1/mcp/connections` and
`…/oauth/tokens` refuse an API key connector's id with a 400 that says to connect it with its API key. The entry
reads `connected` while the member's static row and its header row exist, and `needsReconnect` for an OAuth sign-in left at the connector's URL from before it moved to `api_key`: entering the key replaces that row, and its OAuth tokens are deleted in the same transaction (a failed listing keeps the sign-in as it was). A row on another server, or one this connector did not make, is a 409 that says to disconnect it first. `DELETE …/connection` removes both rows, header first, and
`POST …/connection/check` answers the stored state, each with no request to the server. Proved by
`mcp-connector-with-an-api-key-connects-through-the-node` and unit tests in `api/connectors.rs`.

## A response too big to scrub

A response from a host that holds a session secret is read through a scrub buffer (8 MiB by
default, `vam-network/src/proxy/mitm.rs:52`). A response over the buffer is refused with a 502
before any of its bytes reach the guest (`mitm.rs:13-17,380`). Proved by
`oversize-response-with-a-secret-never-reaches-the-guest`, which uses a 64 KiB buffer so the
bodies stay small. It proves the host proxy, not the guest's lack of a route.

A host that a connection binding is pinned to (a connector token the gate swaps in, for example
`graph.microsoft.com`) counts as holding a secret, with or without a placeholder in the request
(`BrokerGate::prepare_with_decision`). The unit test
`a_connection_bound_destination_is_secret_bound_with_or_without_a_placeholder` covers the flag; the
refusal itself is proved by the scenario above for a static binding; for a connection-bound host
only the flag is tested.

## Money limit per run

`GET /v1/node/allowed-models` (`node:read`) always returns `runCostLimitMicro`, the money limit a new session's
run gets, in micro-USD: `"5000000"` (5 USD) until one is set, `"0"` for no limit. `PUT` (`users:admin` or `brokers:admin`) takes
0 or 10,000 to 10,000,000,000 ($0.01 to $10,000) and saves it together with the rest of the request; left out, it
stays. Any other value is a 400 that names `runCostLimitMicro` and saves nothing. What the limit does, and how a
run's own `maxFinancialBudget` replaces it: [Money limit per run](/runtime/inference/#money-limit-per-run).

## Voice

`GET /v1/node/voice` (`node:read`) answers the voice setting: `enabled`, `hearModel`, `hearAs`, `fixModel`,
`recordModel`, `maxSeconds`, and for this caller `ready` and `problem`, a sentence that says why voice is not ready. A caller with
`users:admin` or `brokers:admin` also gets `last30Days` and may replace the setting with `PUT` and an
`Idempotency-Key`. The models are record ids. `fixModel` is the chat model that corrects words, empty for none; a
fixing model that stopped working shows only as a 412 on `POST /v1/voice/fix`.

| `hearAs` | The voice model |
|---|---|
| `recording` | Hears a whole recording |
| `live` | Hears while the person speaks |
| `chat` | A chat model that reads sound and text. It hears a whole recording and corrects the words in the same call, so sound and thread both go to it, and `fixModel` plays no part |

`live` works with Vercel models only, and voice can be on with it only when `recordModel` names a model for
recordings too: `POST /v1/voice/transcribe` uses that one while `hearAs` is `live`. Voice is
off until it is set. A change writes the audit event `vam.v1.voice.put`.

`POST /v1/voice/transcribe` (`runs:write`) takes a WAV file as its body (PCM, one channel, 16 kHz, 16 bit) and answers
`{"text", "seconds"}`. While `hearAs` is `chat` it takes `?spaceId=` and `&threadId=` as `fix` does below, and adds
`fixed` when the corrected words can be used; the ids can then give 400 `bad_thread` or 404 `thread_not_found`. An App key is refused with 403 on all of these routes, and a run grant is a 401.

| Limit | Value | Refusal |
|---|---|---|
| Length | 300 seconds of sound, 10,000,000 bytes of body | 413 `recording_too_long` |
| Per person, any 60 seconds | 10 recordings | 429 `voice_minute_limit` |
| Per person, UTC day | 60 minutes of sound | 429 `voice_day_limit` |

`VAMD_RATE_LIMIT=off` does not turn these off. Other refusals carry an `errorCode` too: 412 `voice_not_ready`, 400
`bad_recording` or `empty_recording`, 502 `voice_provider_failed`, 504 `voice_too_slow`. A recording is sent to the
provider once, and 502 and 504 say `retryable: false`: a client must not send it again by itself, because the first
may have been paid for. A failed call counts for the minute, and for the day unless the provider was not reached or
answered with an error. What a call costs: [Voice](/runtime/inference/#voice).

### Live

`GET /v1/voice/live` (`runs:write`) is a WebSocket for `hearAs` `live`: raw sound goes in, and `ready`, `text`, `done` or
`error` messages come out while the person speaks. All messages, codes and time limits are in the
[API reference](#openapi-and-docs). The limits per person are the same as above and counted together,
with one live connection per person and 20 per node. Refusals after the sign-in are `error` messages on
the open connection, because a browser can't read a refused WebSocket.

**Browser sign-in.** A browser can't send `Authorization` with a WebSocket, so on this path only the token may come as
a protocol: `Sec-WebSocket-Protocol: vam-voice.v1, vam-auth.<token>`. VAM takes it out before anything logs or counts
the request, and answers with `vam-voice.v1` only. The connection ends within 30 seconds after the sign-in was removed
or renewed.

**A proxy in front of VAM** must pass the WebSocket upgrade on this path (`Upgrade` and `Connection` headers, HTTP/1.1
to VAM), and must not log the `Sec-WebSocket-Protocol` header, because it holds the token. It should allow at least
60 seconds without traffic.

While `hearAs` is `live`, live calls and recordings count together. The day limit then leaves out what the person's open
live call holds, and once the seconds of the last one that was lost, so a dropped connection never blocks the recording
of the same words.

### Fixing words

`POST /v1/voice/fix` (`runs:write`) takes `{"text", "spaceId", "threadId"}` and asks the fixing model once to correct
misheard names. The two ids go together and may be left out. The answer is `{"text", "outcome", "reason"}`:

| `outcome` | `reason` | Meaning |
|---|---|---|
| `fixed` | | `text` is corrected |
| `same` | | There was nothing to correct |
| `kept` | `not_your_words` | The model answered or rewrote, so its text was dropped |
| `kept` | `too_slow` | 5 seconds were over |
| `kept` | `failed` | The model could not be reached, or gave an error or an unusable answer |
| `kept` | `secret` | The text holds a known secret of 8 characters or more, so no model was called |

With `same` and `kept`, `text` is the text as it was sent. A failed fix is never an error status, so a client goes on
with the words it has. Refusals are 412 `voice_not_ready`, 400 `bad_text` (over 8,000 characters, or no word in it) or
`bad_thread`, 404 `thread_not_found`, and 429 `fix_minute_limit` or `fix_day_limit`: a person has 10 fixes in 60 seconds
and 300 a UTC day, failed ones included, apart from the limits on recordings.

What leaves the server: the text, and from the thread the last 10 messages of the person and the agent, 6,000
characters at most, with the known secrets of the organization and the person masked. Tool calls, files and pictures
stay. A small wrong change, such as a lost "not", can pass the check: show the person what changed.

## Outcomes per agent version

`GET /v1/agents/{urn}/outcomes` lists the versions that have receipts; `?version=X.Y.Z|draft&k=N`
returns one aggregate: `runs` (succeeded, failed and timed out), `successes`, `failed`,
`timedOut`, the excluded `cancelled`, `expired` and `rejected`, `successRate`, `passK {k, value}`
(`C(successes, k) / C(runs, k)`, default k 5, `value` absent with a `note` when runs are fewer
than k), `tokensPerSuccess`, `turnsPerSuccess`, `approvalsPerRun`, the cost
(`costPerSuccessMicroUsd`, `priceSource` `model records`, `catalogVersion`, or `costMissing` naming
unpriced models; worked out on each read with the prices the model records hold then,
[Prices](/runtime/inference/#prices)) and `effects` summed over journaled receipts (the sums are absent, never 0,
when none is journaled). It reads the stored receipts as they are; nothing is rebuilt. Auth is the
`versions` route's: the draft is for its owner or a `users:admin` caller, a 404 for anyone else.
The answer holds no run or user id. The wire shape is in `proto/vam/v1/outcomes.proto`.

`GET /v1/agents/{urn}/outcomes/diff?version=V[&k=N]` compares V with the release before it and
returns `{base, candidate, changes}`. `candidate` is V's aggregate (`draft` is the runs at the
current draft digest, the content a release would freeze). `base` is the highest release below V
(for `draft`, the latest release) and is absent for a first release. `changes` holds
`{base, candidate, delta}` for `successRate`, `passK` (its value), `costPerSuccessMicroUsd`,
`tokensPerSuccess` and `approvalsPerRun`, each absent when either side lacks the value, plus
`duplicates` with whichever sides have it. Auth and visibility are the outcomes route's. The
release endpoint is unchanged.

## Apps

An App is the owner-side unit a Space belongs to. A personal App is made for you the first time
you use an agent (a first run or `POST /v1/spaces`); you never create one, and `GET /v1/apps`
lists it with `kind: personal`. A shared App is made on purpose and pins one released version of
an agent. The routes below take `sessions:write` unless they say otherwise.

- `POST /v1/apps {name, agentUrn, agentVersion?}` needs an `Idempotency-Key` header; a retry
  returns the first App. `agentVersion` is a released `X.Y.Z`, stored exact; left out, the latest
  released version is pinned. A draft or any prerelease (`1.0.1-draft`) is 400, and so is a `kind`
  field. Agent access is checked before anything is written: an agent hidden from you answers 404
  as a missing version does, and one you must ask for answers 403 `agent_access_required`.
- `GET /v1/apps?kind=&pageSize=&pageToken=` lists your Apps, oldest first. A `users:admin` caller
  may pass `ownerUserId=` for another user's.
- `GET /v1/apps/{id}` reads one. A foreign id is 404, as a missing one is; `users:admin` reads any.
- `POST /v1/apps/{id}/deactivate` stamps `deactivatedAt` and revokes the App's keys in the same
  transaction. It is idempotent, owner or `users:admin`, and a personal App is 400.
- `PUT /v1/apps/{id}/owner {userId, revokeKeys?}` needs `users:admin` and moves a shared App to an
  active user who may use its agent. The App, its Spaces and its App keys move in one transaction,
  or nothing does; `revokeKeys` revokes the live keys instead. The old owner's run grants on the
  App's Spaces end. The target who cannot see the agent is 404, one who must ask for it is 403
  `agent_access_required`; a deactivated user or the operator is 403; a personal App is 400. The
  same owner is a 200 no-op. **Reassign before deactivating the previous owner**: deactivating a
  user revokes every key they own, App keys included.

- `PUT /v1/apps/{id}/version {agentVersion}` (owner or `users:admin`, `sessions:write`) moves a
  shared App's pin to another released `X.Y.Z`. Access to that version is checked as the App's owner
  before anything is written: a missing version is 404, a draft or prerelease or a personal App is
  400, a deactivated App is 409. Every Space of the App follows at its next run; a run already
  started keeps its version.

- `PUT /v1/apps/{id}/limit {policy}`, `GET`, `DELETE /v1/apps/{id}/limit` and
  `GET /v1/apps/{id}/limit/history` (owner or `users:admin`, `sessions:write`) manage the App's
  **limit**: a forbid-only Cedar policy that takes tools, files or egress hosts away from the App's
  runs. Each policy must be a plain `forbid` scoped `principal in App::"<this app>"`; a `permit`,
  an `unless`, a template or another App's scope is 400 and nothing is stored. The owner may change
  the limit while the App is `staging`; after `PUT /v1/apps/{id}/stage {stage: "prod"}` (org admin
  only) only an org admin may. Every change is kept in the history with its digest. An App key
  cannot read or change the limit. An agent or org policy that names an `App` is refused at publish.

- `PUT /v1/apps/{id}/secrets/{name} {value, kind?, allowedDestinations?}`, `GET /v1/apps/{id}/secrets`,
  `GET` and `DELETE /v1/apps/{id}/secrets/{name}` (owner or `users:admin`, `sessions:write`) manage
  the App's **own secrets**. A run of a shared App reads its secrets, connected accounts and tool
  credentials from the App's own vault partition and never from its owner's, so nothing the owner
  stored or connected for themselves is reachable from it; org-level rows (the node's model keys,
  an admin's connector client) stay visible as for every run. Values are write-only: no route
  returns one. A personal App keeps using its owner's secrets (400 on these routes). Moving the
  App to another owner leaves its secrets in place. Once an App is `prod`, only an org admin can write or delete its secrets (403 for the owner), as for its limit.
- `PUT /v1/apps/{id}/retention {mode, idleTtlSeconds?}` and `GET` set and read how long a shared App's idle Spaces live: `keep`, or `idle_ttl` of 0 to 30 days (the default for a shared App is 30 days; a personal App keeps). The owner may change it while the App is staging, an org admin always. A Space read of an App now carries `keep`, `expiresAt` (the earliest time the reaper may delete it, null for `keep` or a kept Space) and `reapBlocked` (a run is live or parked on it). `PUT /v1/apps/{id}/spaces/{space} {keep}` (App key with `spaces:create`) keeps a Space; `DELETE` on the same path (App key with `spaces:create`, or the owner) erases the Space and its workspace at once, 409 while a run is live on it. A Space that has an app with data needs `?appData=keep` or `?appData=delete` (409 `app_data_choice_needed` without it): `keep` empties it, so that only its apps with data stay ([What "deleted" means](/storage/deleting-app-data/)). The node reaps every minute: a Space of a live shared App goes once idle past the App's TTL (not kept, no live, queued or parked run, workspace not locked), and every Space of a deactivated App goes 30 days after deactivation, kept or not; each deletion writes a `space.reaped` audit event with ids only. A Space that has an app with data is emptied instead, once until it is used again, with a `space.emptied` event. `POST /v1/admin/reap` (org admin) runs one pass at once and answers `{reaped, spaceIds, emptied, emptiedSpaceIds}`. Erasing a Space removes its threads, its create key, its workspace, the queued messages and notifications of its runs, and the prompts and results of those runs; the run rows stay with their state and metering so usage still adds up (the usage read marks such a Space `erased`). Erase answers 409 while a run is live on the Space or its workspace is still locked, and only works on a shared App's Spaces.
- `PUT /v1/apps/{id}/quota {maxConcurrentRuns?, spaceCreatesPerMinute?}` and `GET` set and read an App's caps (each 1 to 100000; defaults 10 and 30; owner while staging, org admin always). A new run of a shared App while it already has that many running or pending runs (a run parked on an approval does not count), or a new Space create over the per-minute cap, answers 429 `ResourceExhausted` whose message starts `app_run_quota:` or `app_space_rate:` and names the limit and a retry delay. A replay of a known ref and a steer never count. A queued message that hits the run cap stays queued and starts when a slot frees. The run cap is a soft limit: parallel starts can pass it by a few, and runs resumed from an approval are not re-counted. `GET /v1/apps/{id}/usage?spaceId=&since=&until=` (App key with `spaces:read`, or the owner) lists per Space `runs`, `promptTokens`, `completionTokens` and `spendMicro` from the run metering, zero for a quiet Space. VAM enforces no per-Space cap; the integrator caps its own customers from this read.

### App keys

An App key lets an App's backend read its own App. It is an `http` key bound to one shared App.
**Backend only: never put one in a browser or an app.**

- `POST /v1/apps/{id}/keys {name, expiresAt?, capabilities?}` (the App's owner only, not even
  `users:admin`) returns the key and its `secret` once; only a hash is stored. `capabilities` is a
  subset of `runs:start`, `spaces:create` and `spaces:read`; left out or empty, the key gets all
  three, and it can never get more. The key you mint with must hold the base scope of each
  capability it grants (`runs:write` for `runs:start`, `sessions:write` for the Space ones), else
  403; an unknown name is 400. A key has no expiry unless
  `expiresAt` (in the future) is given. An App holds at most 25 live keys (409 past that). A
  personal App has no keys (400); a deactivated App takes none (409). An `Idempotency-Key` header
  is accepted and ignored, so a retry mints a second key.
- `GET /v1/apps/{id}/keys` lists the App's keys, live and revoked, with no secret. Revoke one with
  `DELETE /v1/keys/{id}`.
- `POST /v1/apps/{id}/spaces {ref, label?}` returns the App's Space for a ref, making it on first
  use (201, then 200). The ref is your own id for a user, channel or ticket: 1 to 256 bytes of
  UTF-8, no NUL, compared by exact bytes. Only `app:{appId}:` plus the SHA-256 of the ref is
  stored; the ref is never stored, logged or returned, so keep your own record of what it means.
  Only the App's key calls it: with `spaces:create` an unknown ref is made, with `spaces:read`
  alone it is 404, and the owner's own key is 403. `label` defaults to `untitled` and an existing
  Space keeps its label. A deactivated App makes no new Space (409).
- `GET /v1/apps/{id}/spaces` (paged like other lists) and `GET /v1/apps/{id}/spaces/{space}` (with
  its threads) read them, for the App's key (`spaces:read`) and the App's owner. A Space of another
  App is 404. An App's Spaces are the App's, not the owner's workspaces: `GET /v1/spaces` does not
  list them and the personal Space, thread and file routes answer 404 for them. The owner reads
  them here and changes none. A caller's own `Idempotency-Key` may not start with `app:`.
- `POST /v1/runs` with an App key (`runs:start`) starts a run in one of the App's own Spaces.
  `spec.spaceId` is required (400 `an App run names no Space`); a Space of another App, or a
  personal one, is 404. The request may name only the App's agent and its pinned version (another
  agent 403, another version 409), and a missing agent and version are filled from the App. `spec.appId` is a
  request to check, never a fact: another App is 403. The run belongs to the App's owner, who
  reads and approves it as any run of theirs, and the owner's access to the agent is checked at
  each start. No other key starts a run in an App's Space: the owner's key, a run grant and a queued
  message all get 404. A run is stamped with its App and Space (`appId` and `spaceId` on the run,
  `GET /v1/runs?appId=&spaceId=`); the key lists only its own App's runs, and reads `GET
  /v1/runs/{urn}`, `/status` and `/events` for them (the urn percent-encoded) and no other run view
  (receipt, evidence, trajectory, cancel, stop, messages are 403).
- **What the key reaches.** `GET /v1/apps/{its own id}`, `GET` and `POST /v1/apps/{its own id}/spaces`,
  `GET /v1/apps/{its own id}/spaces/{sp_...}`, `POST /v1/runs`, `GET /v1/runs`, and `GET
  /v1/runs/{urn}`, `/status` and `/events` of its own App's runs. Every other method and path, the
  owner's agents, keys, other Spaces, other Apps, `/v1/me` and unknown paths included, answers 403
  `an App key reaches only its own App`, before the route's handler runs and after the key's own
  rate limit is charged. The check works on the raw path: an encoded, doubled-slash, trailing-slash,
  dot-segment, upper-case or `;`-suffixed variant is refused, and so is HEAD. The key's scopes are
  the three capabilities `runs:start`, `spaces:create` and `spaces:read`, never a role's scopes.
- **When it stops.** A revoked key is 403 `API key has been revoked`; one past its `expiresAt` is
  403 `API key has expired`; a key whose App is deactivated, deleted or owned by someone else, or
  whose owner is deactivated, is 403. A target kind vamd does not know is 401. Deactivating the App
  revokes its keys.

## Primary agent

`PUT /v1/me/primary-agent` (any signed-in user) sets or clears the caller's assistant and its Space; an empty `agentUrn` clears. The answer is the resolved `primaryAgent`, omitted when none applies. A Space bound to another agent is 409 `space_agent_mismatch:`.

`GET` and `PUT /v1/node/primary-agent` (`brokers:admin`) read and set the node default: `{agentUrn, label}`, or `agentUrn: null` when none. An agent with no released version is 422 `not_released:`. Both PUTs need an `Idempotency-Key` (presence only). The CLI is `vam pa` and `vam node pa`.

## App data

A page app with a data folder keeps numbered versions of its data ([Data checkpoints](/storage/turn-commits/#1b-data-checkpoints)). All routes have the scope `runs:write` and refuse an App key.

| Route | Who | What |
|---|---|---|
| `GET /v1/pages/{id}/data` | The owner | The state (`safe`, `not_saved`, `unreadable`), sizes and versions, newest first, with who made each and the button. |
| `GET /v1/pages/{id}?dataVersion=n` | The owner | The page drawn with version `n`. Nothing changes and no machine starts. |
| `POST /v1/pages/{id}/data/restore` | The owner | Body `{"version": n}`. Adds the files of `n` as the newest version. |
| `DELETE /v1/pages/{id}/data` | The owner, or `users:admin` | Every version, the picture and stored answers go. The app stays and starts empty. |

Anyone else reads a missing page (404 `page_not_found`), an admin too on the first three. A version that isn't kept is 404 `data_version_gone`. While an agent works in the workspace, or its run is paused, a restore and both deletes answer 409 `app_in_use` with `runId`; 409 `app_busy` is worth a retry after 10 seconds. `DELETE /v1/pages/{id}` deletes an app's data with the app and answers the same refusals. A press sent again after its stored answer was cleared this way is 409 `idempotency_conflict` and never runs twice.

## Theme and brand fonts

Six routes under `/v1/node/theme` carry the org theme the app draws pages with. Anyone with
`node:read` reads; `users:admin` writes. Every write needs an `Idempotency-Key` (presence only).

`GET /v1/node/theme` answers `{tokens, logo?, locked, locale, currency, look?, motion, appAccents, appRules, fonts, bundledFonts, updatedAt?}`:
the VAM default (no `updatedAt`) until an org admin stores one, and when the stored row cannot be read
(logged). `tokens` is a closed set of names (`brand`, `brandText`, `surface`, `surfaceAlt`, `text`,
`muted`, `border`, `success`, `warning`, `danger`, `info`, `fontBody`, `fontHeading`, `fontMono`,
`radius`, `spaceS`, `spaceM`, `spaceL`). `PUT` stores the whole theme and answers as GET. A theme that
breaks a rule is 400 `InvalidArgument` and nothing is stored: an unknown name, a colour that is not
`#RRGGBB`, text on surface or brandText on brand under 4.5:1 contrast, a font that is neither bundled
(`spec/page/fonts.json`) nor uploaded, a logo over 64 KiB or not a `data:` PNG, JPEG, WebP, GIF, AVIF
or SVG, `locked` naming anything but `logo` or `brand`, a `locale` that is not a language tag, a
`currency` that is not three capital letters, or a body over 96 KiB. Locale and currency default to
`en` and `EUR`.

`look` is `clean`, `paper`, `soft`, `slate` or `bold`: the look of the company's apps, whose colours the
app works out. Without it, apps have the saved colours. `motion` is `normal` (default), `calm` or `none`.
Any other value is 400. `appAccents` is the list of colours that apps may use, from `spec/page/accents.json`,
each once: left out means all eight, empty means none. An app's page carries its colour as `accent` only
while the list has that name. `PUT` replaces the whole theme, so a field that is left out is unset, except
`appRules`.

`appRules` is the company's rules for apps: one text that an admin writes, saved with the theme, all or
nothing. `GET` always has it, `""` when there are none. Everyone with `node:read` reads it, so it is no
place for secrets. Left out of a `PUT`, it stays; an empty text, or one of only spaces, removes it. Line
ends become `\n` and white space at both ends is dropped. Then a value that is no text (`null` too),
more than 4,096 bytes of UTF-8, or a control character other than a line end or a tab is 400, naming
`appRules`. It is no part of the theme that pages are drawn with.

Brand fonts are WOFF2 files, up to 24 at 2 MiB each. `GET /v1/node/theme/fonts` lists
`{name, family, weight, style, digest, bytes, createdAt}`. `PUT /v1/node/theme/fonts/{name}?family=&weight=&style=`
takes the raw file and replaces the font of that name; a repeat of the same upload stores and audits
nothing new. It is 400 for a file that does not start with `wOF2`, a bundled family, or a bad name
(`[a-z0-9-]{1,48}`), weight (100 to 900) or style (`normal`, `italic`); 413 over 2 MiB; 409 for a 25th
name. `GET .../{name}` returns the bytes with the sha256 digest as `ETag` (404 if unknown).
`DELETE .../{name}` is 204, 404 if unknown, or 409 while a theme font token names the font's family.
A theme or font change writes an audit record (actor, route, names of the changed tokens and fields, font digest), never the text of `appRules`.

## Not proved here

The status map in Errors is read from `api/error.rs`; `api_tests.rs` covers many codes but not
each one.
