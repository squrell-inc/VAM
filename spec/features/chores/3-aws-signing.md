---
feature: chores
code: KT (KT3 uses KT-R300 to KT-R399)
lane: feat/chores
phase: KT3 (size S to M)
title: AWS keys
status: approved
approved_by: the coordinator, under Roshan's instruction of 2026-12-26 19:16Z and 19:20Z, with AWS's command line and libraries left for later, one secret for each region and service, key rules that also fit other storages that sign like AWS, and no release before KT-R224
approved_at: 2026-12-26T19:44:44Z
owner_page: https://claude.ai/artifact/LTvtRbZHUCdsBsitD9g6zL
design: design/chores.md (approved by Roshan, 2026-12-26), "Key types" and sections 3 to 8; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
builds_on: spec/features/chores/1-simple-key-types.md (KT1, approved). Can be built beside KT2 (2-short-lived-tokens.md)
tracker: .cursor/workstreams/chores.md (made at /build)
repos:
  - VAM           # vam-spec, vam-network, vam-orchestrator, vam-e2e, e2e/, docs/
  - Squrell-App   # the shared key type form of KT1
new_routes: []
changed_routes:   # one more value of KT1's field `auth`; the routes are KT1's
  - PUT and GET /v1/secrets, /v1/org/secrets, /v1/apps/{id}/secrets
locked_decisions_relied_on:
  - Each type has exactly one secret part. The settings beside it are not secret (design section 3).
  - VAM signs the finished request. The key itself is never sent (design section 2).
  - The agent gets no signature. VAM removes it from answers (design section 5).
  - AWS is the first use of "Sign", the third way to use a key (design section 7).
---

# KT3: AWS keys

Read against VAM `47ecc667` (code of rc.10) and Squrell-App rc.10. It builds on KT1 as specified. No VAM code was run.
The signing rules below (KT-R311 to R314) were tried in a small script against `botocore` 1.45.8, Amazon's own Python library: 3,965 random requests, the same signature each time. No real AWS account was used.
KT1's words are used here ("typed secret", "stand-in"). New words:

| Word | Meaning |
|---|---|
| Signature | What VAM works out from the key and one finished request (AWS Signature Version 4). It is good for that request only, for a few minutes |
| Signed headers | `host`, `content-type` if the request has one, and every header that starts with `x-amz-` |

## Intent

You give VAM an AWS access key once. The agent writes a plain web request with the stand-in, and VAM signs it just before it leaves.
Neither the key nor the signature reaches the agent's machine.

## Out of scope

- **The AWS command line and AWS libraries (`aws`, `boto3`) as they are.** They need a direct https connection, which the machine's proxy refuses today (`CONNECT` gets 501, `vam-runtime/src/egress.rs:312`). The agent sends plain requests, as for every other secret. Follow-up: once machines have such connections, also take a stand-in used as the access key id.
- **Large files.** A request or an answer of more than about 64 KiB doesn't pass the machine's proxy today, for any website (`MAX_PAYLOAD_SIZE`, `vam-vsock/src/frame.rs:6`).
- Temporary keys (`ASIA...`, a session token) and taking on a role. The design left them for later.
- One secret for several regions or services: save one secret for each, with the same key.
- Signed web addresses (`X-Amz-Signature` in the address), uploads signed piece by piece, signatures for several regions (SigV4A), live event streams, and the older signature version 2.
- Filling in region and service from the website, a Test button, connectors (KT4), and chores and their card (CH1, CH2).

## The field (KT1's `auth`, one more type)

```json
{ "type": "aws", "accessKeyId": "AKIAIOSFODNN7EXAMPLE", "region": "eu-west-1", "service": "s3" }
```

| Setting | Rule. All three are only for `aws`, and required |
|---|---|
| `accessKeyId` | 1 to 256 letters, digits or `-_.+=:@`, as for copies of app data (`node_copies.rs:243`). Not a temporary key: `ASIA` and 16 capital letters or digits |
| `region` | 1 to 64 letters, digits, `-` or `_` (`node_copies.rs:217`) |
| `service` | 1 to 64 small letters, digits or `-`. AWS's name for signing, such as `s3`, `dynamodb` or `execute-api` |

The secret value is the secret access key: 1 to 256 printable ASCII characters without spaces. A value that looks like an access key id (`AKIA` or `ASIA` and 16 capital letters or digits) is refused, because then the two were swapped.

Header sent: `Authorization: AWS4-HMAC-SHA256 Credential=<accessKeyId>/<day>/<region>/<service>/aws4_request, SignedHeaders=<names>, Signature=<64 hex digits>`

## Requirements

Planned unit tests are in `vam-orchestrator` unless marked **net** (`vam-network`) or **app** (Squrell-App, vitest).

### Saving (VAM)

**KT-R300** WHEN a secret is saved with the type `aws` THE SYSTEM SHALL check, store, keep and return it by KT-R100 to KT-R105, with the settings above and without asking AWS. The message "this version doesn't have them yet" of KT-R101 goes away for `aws`.
Proves: `a-wrong-aws-setting-is-refused-by-name`; unit `auth_rules_of_the_aws_type` (one case for each rule)
Contract: `auth` on the three PUT routes and in the answers. Status: met

**KT-R301** WHEN the value breaks its rule THE SYSTEM SHALL answer 400 with a message that begins with `value:`, save nothing and never repeat what was sent. For a swapped or temporary key the message SHALL say so.
Proves: `a-wrong-aws-setting-is-refused-by-name`; unit `a_swapped_or_temporary_key_is_named_without_repeating_it`
Contract: 400 on the three PUT routes. Status: met

**KT-R302** WHEN a broker, a Slack notification, a model or a voice call asks for the plain value of a secret of type `aws` THE SYSTEM SHALL refuse before the value is read, as KT-R202 does for its types. If KT3 is built first, it makes that check and KT2 adds its types.
Proves: unit `an_aws_key_is_never_given_out_as_a_plain_value`; unit `voice_never_gets_an_aws_key`. Status: met

### Signing (VAM)

**KT-R310** WHEN a request to one of the secret's websites has the header `Authorization` with only the stand-in THE SYSTEM SHALL send it with the header from "The field" in place of every `Authorization` header, once, and with no user name or password from the address. KT1's checks (KT-R110 to KT-R114, KT-R118) hold, and the key is read only after all of them.
Proves: `an-aws-key-signs-the-request-and-is-never-sent`; `a-changed-aws-key-signs-the-next-request`; unit (net) `the_signature_replaces_every_authorization_header`. Status: met

**KT-R311** WHEN VAM signs THE SYSTEM SHALL do so after every other change to the request (other secrets, tokens of KT2, dropped headers), and the method, signed headers and body that leave SHALL be exactly the signed ones, and the address the one that KT-R312 signs, on both ways out of a machine (`broker.rs` `handle_egress`, `proxy/mitm.rs` `handle_request`). It SHALL follow AWS Signature Version 4 with the hash code that is there already (`hmac_sha256` in `vam-network/src/secrets.rs`), and with no new library.
Proves: `an-aws-key-signs-the-request-and-is-never-sent`; unit (net) `known_requests_give_the_known_signatures` (at least two for `s3`, and one each for `dynamodb`, `lambda` with an encoded path, and `execute-api`, made with `botocore` and stored with its version); unit (net) `what_leaves_is_what_was_signed`, for both ways out. Status: met

**KT-R312** WHEN VAM signs an address THE SYSTEM SHALL take the parsed address (so `.` and `..` are resolved as in any web client) and send path and query in AWS's own encoding: every byte except letters, digits and `-_.~` as `%XX`, with the `/` between parts kept, `%2F` kept as `%2F`, and a `+` in the query read as a space. In the signature the query is sorted by name and then by value, and a name without `=` gets one. For the services `s3`, `s3-outposts` and `s3-object-lambda` the path is signed as it is sent. For all others, repeated `/` count as one and the path is encoded once more.
Proves: unit (net) `paths_and_queries_are_signed_as_aws_reads_them` (spaces, `+`, `%2F`, `:`, letters outside ASCII, an empty value, no value, a repeated name, `//`; `s3` and another service). Status: met

**KT-R313** WHEN VAM signs THE SYSTEM SHALL set `Host` from the address, and `x-amz-date` from its own clock, and drop those of the agent and any `x-amz-security-token`. If a signed header comes twice, in any letter case, or has anything but printable ASCII, it SHALL refuse the request and name the header. This covers every line the agent sent. Today `proxy/mitm.rs` shows its check only the first line and forwards the others (KT-R110). On the other way out the machine's own proxy keeps only the last line of one spelling, so there it is about names in different letter case.
Proves: unit (net) `the_agents_date_host_and_session_token_are_not_used`; unit (net) `a_repeated_signed_header_is_refused`, for both ways out. Status: met

**KT-R314** WHEN VAM signs THE SYSTEM SHALL set `x-amz-content-sha256` to the hash of the body that leaves, for every service. If the agent's own value begins with `STREAMING-`, it SHALL refuse the request, because the body then holds pieces and not the plain file.
Proves: unit (net) `the_body_is_always_hashed_and_pieces_are_refused`. Status: met

**KT-R315** WHEN the stand-in is anywhere else (an AWS library's own header with `Credential=<stand-in>`, a signed web address, another header, the body) THE SYSTEM SHALL refuse as KT-R111 says. The answer says to send a plain request with `Authorization: <stand-in>`, which VAM signs.
Proves: `an-aws-stand-in-in-the-wrong-place-is-refused`. Status: met

**KT-R316** WHEN AWS answers with an error THE SYSTEM SHALL pass on its status and text (such as a wrong region, service or clock), cleaned by KT-R317, and SHALL not send the request again.
Proves: `an-aws-error-reaches-the-agent-without-the-signature`. Status: met

**KT-R317** WHEN an answer comes from a website of the secret THE SYSTEM SHALL remove the secret key as today, and also the last 32 signatures made for that secret in the session, in every form that `scrub_secret` knows. AWS repeats a signature in some errors. The access key id isn't hidden: it is a setting, as the user name in KT-R134.
Proves: `an-aws-error-reaches-the-agent-without-the-signature`; `an-aws-key-signs-the-request-and-is-never-sent`; unit (net) `earlier_signatures_are_removed_too`; unit (net) `an_answer_on_its_way_loses_its_signature_whatever_is_signed_meanwhile`. Status: met

**KT-R318** WHILE VAM signs THE SYSTEM SHALL keep the secret key, the keys worked out from it and the signatures only in memory, wipe the two kinds of keys after use, and write none of them, nor the text that is signed, to a log, an event, a receipt or an error.
Proves: `an-aws-key-signs-the-request-and-is-never-sent` (`secret-absent`); unit (net) `signing_prints_nothing`; Unproven for wiping the keys (read in the spec review). Status: met

**KT-R319** WHEN a skill's host HTTP tool sends a secret of type `aws` whose name ends in `auth-header` THE SYSTEM SHALL follow KT-R116 and sign by KT-R311 to R314, last, over the exact body bytes and headers that leave (a JSON body is written out, and its `content-type` set, before signing), and remove what KT-R317 names from the tool's result and errors. A refusal before the send counts as "nothing was sent". A secret of type `aws` whose name ends in `base-url` SHALL be refused before it is read (`host_tools_http.rs`, `invoke_with_thread_boundary`).
Proves: unit `the_host_http_tool_signs_for_aws` (a text and a JSON body, an answer that repeats the signature, a `base-url` name). Status: met

**KT-R320** WHEN KT3 merges into the lane THE SYSTEM SHALL describe the type, how the agent writes the request, and the limits in "Out of scope" in `docs/api/openapi.yaml` and `docs/src/content/docs/security/secrets-proxy.md`.
Proves: Unproven (documentation, as KT-R117). Status: met

### The form (Squrell App)

The shared form of KT-R130, so both screens and Rotate get it. Tests go in KT1's `e2e/secret-key-types.spec.ts`.

**KT-R330** WHEN the kind Egress is chosen THE SYSTEM SHALL also offer "AWS key" (access key id, secret access key, region, service), after the other types and before "By its name (older way)". Save stays off until all four and one website (KT-R133) are filled.
Proves: app `an-aws-key-is-saved-from-both-forms`. Status: pending

**KT-R331** WHILE "AWS key" is chosen THE SYSTEM SHALL give examples for region (`eu-west-1`) and service (`s3`, `dynamodb`, `execute-api`), and say that the access key id isn't hidden, that one secret is for one region and one service, and that AWS's command line doesn't work with it yet. If the two key fields look swapped, it SHALL say so before the save.
Proves: app `an-aws-key-is-saved-from-both-forms`; app unit `swapped keys are noticed`. Status: pending

**KT-R332** WHILE the type and a name are filled in THE SYSTEM SHALL show the example of KT-R132: the agent writes `Authorization: <stand-in>`, and VAM sends the header from "The field" with dots for the signature. No part of the secret access key SHALL be in it.
Proves: app unit `the aws example hides the signature and the key`. Status: pending

**KT-R333** WHEN VAM refuses `accessKeyId`, `region`, `service` or the value THE SYSTEM SHALL follow KT-R136. WHEN the node has no AWS type yet (a 400 that begins with `auth.type:` for this type; KT1's build was asked to check the type before the other settings) it SHALL show the message of KT-R137 and save nothing.
Proves: app `a-node-without-aws-keys-says-it-needs-an-update`; app unit `a refused aws setting is shown at its field`. Status: pending

**KT-R334** WHEN a secret of type `aws` is shown or rotated THE SYSTEM SHALL follow KT-R138, and ask for the secret access key again at every Rotate, because a new access key id comes with a new secret.
Proves: app `rotating-an-aws-key-asks-for-the-secret-again`. Status: pending

**KT-R335** WHILE the form is used with a keyboard, a screen reader or a phone THE SYSTEM SHALL meet KT-R140 for the new fields.
Proves: app `the-aws-form-works-on-a-phone-and-with-the-keyboard`. Status: pending

## New scenarios

VAM, process lane, `e2e/scenarios/`. They use KT1's mock service and skill script. New: a mock AWS that works out the signature itself from the
request it got and its own copy of the key, and answers 403 with an AWS-style error that repeats the signature if they differ. It logs "right" or "wrong", never a value.
The mock is mapped with `rest:<origin>`, so it is reached at a local address. It checks the signature against the website's name, and the `Host` line is proven by the unit tests of KT-R311 and KT-R313. The mock's signer is its own code in `vam-e2e`, checked by the same known signatures, so one mistake can't hide in both.

| Id | What happens |
|---|---|
| `an-aws-key-signs-the-request-and-is-never-sent` | A GET with a query and a POST with a body. Both signatures are right. The mock repeats the headers it got, and no form of the key or signature reaches the chat, events, receipt or workspace |
| `a-changed-aws-key-signs-the-next-request` | The value is saved again without `auth` between two calls in one chat. The second is signed with the new key, for the same region and service |
| `an-aws-error-reaches-the-agent-without-the-signature` | The saved key is wrong. The agent sees 403 and `SignatureDoesNotMatch` with the stand-in in place of the signature, and the mock saw one request |
| `an-aws-stand-in-in-the-wrong-place-is-refused` | The stand-in as an AWS library writes it, in a signed web address, and to another website. All are refused, the first two say how to write it, and the mock saw nothing |
| `a-wrong-aws-setting-is-refused-by-name` | Wrong settings, a swapped and a temporary key on the three routes: 400 with the field's path or `value:`, and the saved secret is unchanged |

## Built at the same time

The table of the same name in KT2 holds. In short: KT1 merges first; each phase adds its own type, tests and file of form fields; signing is the last step, after KT2's token step. KT3 adds no waiting before a request.
If KT-R224 (every line of a repeated answer header is cleaned) isn't on the lane when KT3 is built, KT3's signatures have the same gap until it is. So KT3 isn't released without it.

## Beyond the design

Needed to make the approved design work. None adds a route, a field, a type or an outside library.

| What | Requirement |
|---|---|
| The limits of the settings. Swapped and temporary keys are refused | The field, R301 |
| Brokers, Slack, models and voice are refused this type | R302 |
| The address is sent in AWS's own encoding, and a `+` in the query means a space | R312 |
| VAM sets the date, `Host` and body hash. Repeated signed headers and uploads in pieces are refused | R313, R314 |
| The last 32 signatures are removed from answers | R317 |
| The host HTTP tool signs too, and refuses this type as a base address | R319 |

## Order of release

After KT1, together with KT-R224. Nodes first, then the app. A node without this type shows KT-R333. Going back to such a node on the same database needs these secrets deleted first, because it doesn't know the type.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-26 | KT-R317 | A | the build, stricter only | #565 | A signature whose answer is still on its way is also remembered beyond the last 32, so an agent can't push it out with other requests |
| 2026-12-26 | KT-R302 | A | the build, tests only | #565 | Voice has its own reader, so its own test |
