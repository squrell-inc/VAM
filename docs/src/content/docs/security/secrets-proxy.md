---
title: "Secrets: vault and injection"
description: How the vault stores a secret, how the host proxy swaps a placeholder for it, and what is scrubbed from the way back.
status: shipped
proves:
  - vault-secret-is-not-in-the-guest
  - secret-never-reaches-guest-encoded
  - crates/vam-orchestrator/tests/api_tests.rs
  - crates/vam-network/src/proxy/mitm_tests.rs::connect_then_tls_get_returns_the_upstream_body
  - crates/vam-network/src/proxy/mitm_tests.rs::prepare_substitutes_authorization_and_finish_scrubs_the_echo
  - oversize-response-with-a-secret-never-reaches-the-guest
  - crates/vam-network/src/proxy/mitm_tests.rs::oversize_from_a_secret_bound_host_is_refused_by_content_length
  - crates/vam-network/src/proxy/mitm_tests.rs::oversize_without_a_placeholder_is_refused_when_the_host_holds_a_secret
  - crates/vam-network/src/proxy/mitm_tests.rs::oversize_from_a_host_without_a_binding_still_streams
  - crates/vam-network/src/broker.rs::secret_bound_is_per_destination_not_per_request
  - crates/vam-orchestrator/src/secrets.rs::import_env_secrets_are_org_scope_and_ignore_user_rows
  - a-secret-is-sent-the-way-its-key-type-says
  - a-stand-in-in-the-wrong-place-is-refused-with-the-right-one
  - a-replaced-key-keeps-its-key-type
  - a-wrong-key-type-setting-is-refused-by-name
  - a-shared-app-uses-its-own-typed-secret
  - an-aws-key-signs-the-request-and-is-never-sent
  - a-company-key-is-entered-once-and-never-read-back
  - everyone-with-the-agent-works-through-the-company-key
  - a-draft-agent-does-not-get-the-company-key
  - a-google-and-an-aws-connector-use-the-company-key
  - a-refused-company-key-sends-people-to-the-admin
  - a-changed-aws-key-signs-the-next-request
  - an-aws-error-reaches-the-agent-without-the-signature
  - an-aws-stand-in-in-the-wrong-place-is-refused
  - a-wrong-aws-setting-is-refused-by-name
  - crates/vam-network/src/typed_secrets.rs::a_typed_stand_in_in_the_wrong_place_reads_no_secret
  - crates/vam-orchestrator/src/secrets/key_type_tests.rs::a_value_goes_only_to_the_websites_of_its_own_row
---

A secret a session needs lives in the node's vault. The guest never holds it. It holds a
placeholder, and the host proxy swaps the placeholder for the real value on the way out.

Scenarios named here run on the microVM lane (`scripts/e2e/run.sh --firecracker`). Both
`vault-secret-is-not-in-the-guest` and `secret-never-reaches-guest-encoded` are `active`; the first
passed on that lane on 2026-10-29. `oversize-response-with-a-secret-never-reaches-the-guest` is
`active` and runs on the process lane (`scripts/e2e/run.sh --scenarios
oversize-response-with-a-secret-never-reaches-the-guest`).

## The vault

| Part | What it does | Where in code |
|---|---|---|
| Storage | Each value is encrypted with AES-256-GCM under a 32-byte master key. | `crates/vam-orchestrator/src/secrets.rs:1223` |
| Kinds | `inference` (model provider keys) and `egress` (keys swapped into outbound requests). | `secrets.rs:110-113` |
| Scopes | Org scope and user scope. Environment import writes org scope only. | `secrets.rs:489-494` |
| Master key | `VAMD_SECRETS_MASTER_KEY` (64 hex characters) if set. Otherwise a `secrets.key` file (0600) beside the state database, created on first start. | `secrets.rs:17`, `:1474-1522` |
| Import | With `VAMD_IMPORT_ENV_SECRETS=1`, well-known provider variables become org-scope secrets at start. A binding that already exists is skipped. | `secrets.rs:492-520` |

In production, set `VAMD_SECRETS_MASTER_KEY` from your secret manager. The fallback key file sits
beside the state database, so anyone who can copy the database can usually copy the key too; it is
meant for development nodes. The key encrypts stored secrets only: app data folders (an app's
`dataFolder`, kept across a stop) are workspace files and are not encrypted by it.

The key file is the only copy of the key when the variable is unset. A lost key file means the
stored values cannot be read. `crates/vam-orchestrator/tests/api_tests.rs` covers set, list, get and
delete through the API. No test reads the master key variable or the key file, so that path is not
proved.

## Placeholder substitution

1. Each network secret (kind `egress`) has a placeholder, its **stand-in**: `vamsec_` and the
   secret's name, with `/` and `-` written as `_`. The secret `bank/api-token` has the stand-in
   `vamsec_bank_api_token`. Two names keep an older one: `jira/base-url` has `vamsec_jira_base_url`
   and `jira/auth-header` has `vamsec_jira_auth_token`. (`convention_placeholder` in
   `crates/vam-orchestrator/src/secrets.rs`)
2. The guest writes the stand-in in its request.
3. The request goes out through the host proxy. A secret with a key type is placed first
   (`crates/vam-network/src/typed_secrets.rs`), as the next section says. For the others, phase 1
   substitutes stand-ins in the URL and phase 2 those in headers and the body
   (`crates/vam-network/src/secrets.rs`).
4. The host of the request must be one of the websites of the very secret whose value is about to be
   sent. This is checked at each request, also when a secret was saved or replaced while the chat
   was open. Your own secret comes before the organization's of the same name, and it goes only to
   its own websites.
5. A request that would carry a real value over plain HTTP is refused
   (`refuse_placeholders_over_plain_http`, test
   `placeholder_over_plain_http_is_refused_before_injection`).

Because the host makes the connection, the value never enters the guest's environment, boot
arguments or workspace. Proved by `vault-secret-is-not-in-the-guest`.

## Key types: how a service wants its key

A network secret can be saved with a key type, `auth` in the API. It says the one header the value
goes in. No setting beside the value is secret.

| Key type | What you give | What VAM sends |
|---|---|---|
| `bearer` | the token | `Authorization: Bearer <value>` |
| `header` | a header name, the key, and optionally a text before it | `<headerName>: <prefix><value>` |
| `basic` | a user name and a password | `Authorization: Basic <base64 of username:value>` |
| `client_credentials` | a client id, a client secret, a token address, and optionally scopes | `Authorization: Bearer <short-lived token>` (see [Short-lived tokens](#short-lived-tokens)) |
| `google_service_account` | a Google service account's JSON key file, and scopes | the same, with a token from Google |
| `aws` | an access key id, a secret access key, a region and a service | a signature made with the secret key, never the key itself (see [AWS keys](#aws-keys)) |

The agent writes the stand-in in that header, alone or after the type's own word or text:
`Authorization: Bearer vamsec_bank_api_token`. VAM replaces the whole header and sends it once,
whatever the secret is called.

A secret without a key type goes where its name says, as before: a name that ends in `api-url`,
`base-url` or `/url` is an address, one with `api-key` goes in `x-api-key`, any other in
`Authorization`.

| What is refused | What you see |
|---|---|
| A wrong setting, or a value the type can't send (a token with a space, say) | `400`; the message begins with the field, such as `auth.headerName:` or `value:`, and doesn't repeat what you typed |
| The stand-in in another header, a second line of the header, the address or the body, or with other text beside it | The call isn't sent. The agent gets the right header and stand-in: ``secret_wrong_place: … `X-Token: Token vamsec_bank_api_token` `` |
| Two secrets with one stand-in (`a/b` and `a-b`), one of them with a key type | `secret_ambiguous`, with both names. Rename one |
| A website that isn't one of the secret's, or plain HTTP | The call isn't sent |
| The key type was changed while the request was on its way | `secret_changed`. Send the request again |

Saving a secret again without `auth` keeps its key type. Saving it as another kind removes the type.
To go back to the older way, delete the secret and add it again.

A user name isn't hidden. For a service that takes its key as the user name, use a `header` secret
named `Authorization` with the text `Basic ` before the encoded value. `curl -u name:<stand-in>`
doesn't work, because curl encodes the stand-in before VAM can see it.

A skill's own HTTP tool on the host follows the key type of a secret whose name ends in
`auth-header`, over https only. Brokers and Slack notifications get the plain value and ignore the
type. For the types whose value is never sent (`client_credentials`, `google_service_account`,
`aws`) they are refused, and so are models and voice.

An older VAM on the same database doesn't know the key type and sends such a secret by its name, so
check those secrets by hand before you go back to one.

### Short-lived tokens

VAM keeps the client secret or the key file, gets a token with it, and sends only the token to the
service (`crates/vam-orchestrator/src/secrets/tokens.rs`).

| Key type | The token request |
|---|---|
| `client_credentials` | `POST` to the secret's token address, with the client id and secret in the `Authorization` header. If that is refused, once more with both in the form. The way that worked comes first from then on |
| `google_service_account` | `POST` to `https://oauth2.googleapis.com/token` with a request signed by the key file's private key. The address in the key file (`token_uri`) isn't used. The key must be RSA with 2048, 3072 or 4096 bits |

A token request goes out only after every check of the agent's call has passed, over https, to a host
whose every address is public, and it follows no redirect. The token address needn't be one of the
secret's websites, and the agent can't reach it because of this.

A token is kept in memory only. It serves every call with the same saved secret until shortly before
it ends, and calls at the same time share one token request. Saving or deleting the secret, or a
restart, drops it. A `401` from the service drops a token that is at least 60 seconds old, so the next
call gets a new one; VAM doesn't send the refused call again.

When there is no token, the call isn't sent and the agent gets the reason, never a word of what the
token address wrote:

| What the agent sees | VAM asks again |
|---|---|
| `The service refused the client id and secret (invalid_client). Check them in Settings: …` | after 60 seconds |
| `Google refused the key file (invalid_grant). Check the key, its scopes and this node's clock: …` | after 60 seconds |
| `The token address refused the scopes (invalid_scope). …` or `The token address answered HTTP 404. Check the address …` | after 60 seconds |
| `The token address doesn't answer now. Try again later: …` | after 10 seconds, or 60 if it asked VAM to slow down (`429`) |
| `The token address isn't a public address: …` or `… gave no usable token: …` | after 10 seconds |
| `The secret was changed. Send the request again: …` | at once |

Saving the secret again ends the wait. VAM never tries by itself.

The last four tokens of a secret in the session, and the secret they were made with, are removed from
answers like any other secret. Of a key file only the private key is hidden, because the rest holds
common words such as `googleapis.com`.

### AWS keys

The agent writes a plain web request with the stand-in alone, and VAM signs it just before it leaves
(AWS Signature Version 4, `crates/vam-network/src/aws_signing.rs`):

```
PUT https://photos.s3.eu-west-1.amazonaws.com/cat.txt
Authorization: vamsec_photos_aws
Content-Type: text/plain
```

VAM sets `Host`, `x-amz-date` and `x-amz-content-sha256` itself, and signs them with `content-type`
and every header that begins with `x-amz-`. It works for any service that signs like AWS, also a
storage of another company.

| Limit | What to do |
|---|---|
| One secret is for one region and one service | Save one secret for each, with the same key |
| AWS's command line and libraries (`aws`, `boto3`) can't use the stand-in: they need a direct https connection, which an agent's machine doesn't have | Send plain requests |
| About 64 KiB is the most for one request or answer from an agent's machine, for any website | Read a larger file in parts, with the header `Range`. Saving a larger one doesn't work yet |
| Temporary keys (`ASIA…`), signed web addresses, uploads signed piece by piece, signatures for several regions (SigV4A) or of version 2, and live event streams aren't supported | Use a key that begins with `AKIA`, and send the plain file |
| A signed header that comes twice, or has other than printable ASCII | The call isn't sent: `secret_not_signed`, with the header's name |

An error from AWS reaches the agent with its status and text, such as a wrong region. AWS repeats the
signature in some of them, so VAM removes the last 32 signatures of the secret in the session as it
removes the key. The access key id isn't hidden.

## Keys of connectors

A connector's key is placed, exchanged, signed and hidden by the same rules
(`crates/vam-orchestrator/src/connection_egress.rs`). The connector's file names the key type.
`basic` and API keys belong to one person. `client_credentials`, `google_service_account` and `aws`
are a **company key**: an org admin enters it once in Connectors, and everyone who may use the agent
works through it.

| What VAM checks for a company key | Where |
|---|---|
| The connector is switched on, and the key was entered for the same websites, token address, scopes, region and service that the file names now. An update that changes one deletes the key | `marketplace/import.rs`, `connection_egress.rs` |
| The tool that runs now belongs to the connector, and the request fits its website, method and path | `connection_egress.rs` |
| The run is of a released agent and the tool is from a skill the agent was released with, or it is an org admin's own draft. Not a shared App. Checked before the tool starts and again at the request | `company_use.rs` |

No route gives the key back, and the secrets routes neither list nor change it. Each use is recorded
as `vam.v1.secret.accessed` in the run of the person who asked, while the service sees the company's
account. When the service refuses the key, the call fails with the reason and "Ask an admin to check
… in Connectors", and the run doesn't wait.

## HTTPS and the per-session CA

To see inside an HTTPS request the proxy terminates TLS with a CA made for that one session
(`crates/vam-network/src/tls_ca.rs:41`). One ECDSA P-256 key signs every leaf certificate, and the
private key is zeroed when the session ends (`tls_ca.rs:58-64`). The certificate, never the key, is
served at `GET /v1/sessions/:id/egress-ca` to the session owner or an operator
(`crates/vam-orchestrator/src/api/mod.rs:172`, `:893`). Hosts listed in
`VAMD_EGRESS_PASSTHROUGH_HOSTS` are tunnelled without termination, so no placeholder is swapped
there (see [Network](/network/overview/)).

Proved by the two `mitm_tests.rs` tests in the front matter.

## What is scrubbed on the way back

* **Compressed answers and answers in parts** (`crates/vam-network/src/answer_cleaning.rs`), from a
  host that holds a secret or a connection of the session. VAM asks only for packings it can read
  (`gzip`, `deflate`, or none), unpacks a copy and looks there. Without a secret the answer goes on as
  it came, with one the agent gets the cleaned plain text. An answer that unpacks to more than 64 MiB
  is refused with a `502`. For a part (`Range: bytes=…`, or Azure's `x-ms-range`) VAM asks for 8 KiB
  more on each side, looks at all of it, and gives the agent exactly the part it asked for, with stars
  over a secret. Several parts in one request bring the whole file. What a request writes is never
  changed.
  * Not covered: a packing that nobody asked for (a file stored as `br` or `zstd`), a file that is
    packed itself (`.zip`, `.tar.gz`), a middle part of a file that is stored packed, a service's own way to cut text (`?offset=5&limit=8`), and a
    secret whose written form is longer than 8 KiB, when it is read in parts.
* **Proxy responses.** `scrub_response` (`secrets.rs`) replaces the real value in a response's
  headers and body with the placeholder. For a `basic` secret it also replaces the base64 text of
  user name and password, however short the password is. Only a fully buffered response is scrubbed, so a
  response larger than 8 MiB (`DEFAULT_SCRUB_BUFFER`, `proxy/mitm.rs`) cannot be.
  * From a host that holds a secret binding in the session, such a response **fails closed**.
    The proxy answers `502` ("response too large to scrub") before any byte, status or header of
    the upstream response reaches the guest, closes the connection, and records a second
    `egress.decided` event for the host: disposition `DENY`, rule `oversize_with_secret`. The rule
    is per destination, not per request: it holds even when the request carried no placeholder,
    because an upstream can hand back a secret it was sent earlier. A body of exactly 8 MiB is
    still scrubbed. A response to a `HEAD` request is not refused, since it has no body.
  * From any other host, such a response streams to the guest as before, and the log line
    `egress.decision` records `scrubbed=false`, so large downloads from hosts without a secret
    still work. A download over 8 MiB from a host that has a secret fails, even when the request
    needs no secret.
  * Proved by `oversize-response-with-a-secret-never-reaches-the-guest`, by the tests
    `oversize_from_a_secret_bound_host_is_refused_by_content_length`,
    `oversize_chunked_from_a_secret_bound_host_is_refused_before_any_byte_is_sent`,
    `oversize_without_a_placeholder_is_refused_when_the_host_holds_a_secret`,
    `oversize_from_a_host_without_a_binding_still_streams` and
    `a_body_exactly_at_the_scrub_buffer_is_scrubbed_and_one_byte_over_is_refused` in
    `mitm_tests.rs`, and by `secret_bound_is_per_destination_not_per_request` in `broker.rs`. The
    scenario's origin is a test-node fixture with a 64 KiB buffer, not the 8 MiB default; the
    fixture is not compiled into a default `vamd`.
* **Tool output.** Host tools, MCP and hosted brokers pass their output through one redactor
  (`crates/vam-security/src/secret_forms.rs`, used at
  `crates/vam-orchestrator/src/host_tools.rs:185`). It removes the raw value, base64 (both
  alphabets, padded or not, and inside a larger blob), hex, percent-encoding, JSON escapes, forms
  split by whitespace, and any run of 12 or more bytes of the value. Proved by
  `secret-never-reaches-guest-encoded`.

## Not built yet

* Guest-output PII redaction. The redactor handles secrets only.
* A streaming scrubber, so large responses from a host that holds a secret are scrubbed rather than refused.
* A guest's own proxy (`HTTP_PROXY`) answers `CONNECT` with 501 and sends each request through the
  port-54 broker, which buffers and scrubs the whole body at any size. The streaming path above
  is the host's port-55 socket, which a guest reaches only by speaking `AF_VSOCK` itself.
* Reversed, XOR-ed or multiply-encoded forms are not covered (`secret_forms.rs` header).
