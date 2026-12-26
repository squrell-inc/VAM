# Workstream: Chores and key types

```yaml
status: active
slug: chores
current_phase: KT1
design: design/chores.md
spec: spec/features/chores/
```

## Goal

An assistant prepares a setting (a secret, an account, a website or tool), and the person confirms it on a card.
Before that, a secret says how its service wants the key. Lane `feat/chores` in VAM and Squrell-App.

## Out of scope

As in the design and each spec.

## Locked decisions

- `auth` is one optional field on the secrets routes. A secret without it is sent the older way, by its name.
- A save without `auth` keeps the type. `auth.type` is checked before every other setting, so a type from a later
  phase is always refused at `auth.type:`.
- A refusal begins with the field's path and never repeats what was sent.
- A value goes only to the websites of the row it comes from, also for older secrets (KT-R118).

## Shared by the key type phases

| What | Agreed |
|---|---|
| Field numbers in `SecretAuth` (`proto/vam/v1/orchestrator.proto`) | KT1 has 1 to 4, KT2 takes 5 to 9, KT3 takes 10 to 14 |
| The check | `SecretAuth::from_body` in `vam-spec/src/secret_auth.rs`; a phase takes its type out of `LATER_TYPES` |
| The place in a request | `vam-network/src/typed_secrets.rs` |
| The form | `SecretKeyFields.tsx` and `services/secretAuth.ts` in Squrell-App; CH2 uses them too |

## Phases

| Phase | What | Depends on | Status |
|---|---|---|---|
| KT1 | Bearer, Header, and User name and password | | verified 2026-12-26 |
| CH1 | An assistant proposes a secret or an account | KT1 | spec approved |
| KT2 | Short-lived tokens | KT1 | verified 2026-12-26 |
| KT3 | AWS signing | KT1 | verified 2026-12-26 |
| CH2 | The card in Squrell App | CH1 | spec approved |
| CH5 | Pin and unpin an app from the chat, with Undo. `feat/app-home` is merged in before its build | CH1, AH4 of App home | spec approved |
| CH4 | A website or a tool for the person's own agents. Released together with CH2 | CH2 | spec approved |
| KT4, CH3 | See `design/chores.md`, section 8 | | |

### Phase KT1: Simple key types

**Plan:** inside the approved spec `1-simple-key-types.md`; the coordinator approves wave plans under Roshan's
instruction of 2026-12-26
**Exit:** KT-R100 to KT-R140 `met`, the five scenarios active and green.

**Scenario delta** (all new, process lane)

| Scenario | Why |
|---|---|
| `a-secret-is-sent-the-way-its-key-type-says` | KT-R100, R110, R115 |
| `a-stand-in-in-the-wrong-place-is-refused-with-the-right-one` | KT-R111 |
| `a-replaced-key-keeps-its-key-type` | KT-R103, R105, R114 |
| `a-wrong-key-type-setting-is-refused-by-name` | KT-R101, R102, R104 |
| `a-shared-app-uses-its-own-typed-secret` | KT-R100, R105 |

**Items**

- [x] `KT-1.1` save the type with the value, and check it (KT-R100 to R106)
- [x] `KT-1.2` send each type in its header, refuse other places, remove the encoded pair from answers (KT-R110 to R116)
- [x] `KT-1.3` check the websites of the row in use (KT-R118)
- [x] `KT-1.4` `openapi.yaml` and the secrets proxy page (KT-R117)
- [x] `KT-1.5` the shared form part, both forms and Rotate (KT-R130 to R140)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | KT-1.1 to KT-1.4 and the scenarios | VAM | [x] | #563 |
| 2 | KT-1.5 | Squrell-App | [x] | Squrell-App #150 |

CI: none on lanes; each wave runs its tests in the thread.

Verified 2026-12-26: the unit tests of `vam-spec`, `vam-security`, `vam-network`, `vam-cli`, `vam-e2e` and
`vam-orchestrator`, 31 process scenarios, and in Squrell-App vitest and `e2e/secret-key-types.spec.ts` pass. The review
marks every requirement met. Not run: the microVM lane, a real node with a real service, the desktop app.

### Phase KT2: short-lived tokens

**Plan:** inside the approved spec `2-short-lived-tokens.md`; the coordinator approves wave plans under Roshan's
instruction of 2026-12-26
**Exit:** KT-R200 to KT-R236 `met`, the seven scenarios active and green.

**Scenario delta** (all new, process lane)

| Scenario | Why |
|---|---|
| `a-client-id-and-secret-becomes-a-short-lived-token` | KT-R210, R211, R216, R223 |
| `a-google-key-file-becomes-a-short-lived-token` | KT-R212 |
| `a-changed-secret-gets-a-new-token` | KT-R216, R218 |
| `a-refused-client-secret-says-why-and-is-not-tried-again` | KT-R211, R220, R221 |
| `two-tasks-share-one-token-request` | KT-R217 |
| `a-refused-call-asks-for-no-token` | KT-R210 |
| `a-wrong-token-setting-or-key-file-is-refused-by-name` | KT-R200, R201 |

**Items**

- [x] `KT-2.0` clean every line of a repeated answer header (KT-R224)
- [x] `KT-2.1` save the types, check a key file, and never give the value out as a plain value (KT-R200 to R203)
- [x] `KT-2.2` get, keep, renew and drop tokens; the pauses and the reasons (KT-R210 to R223)
- [x] `KT-2.3` a token in the host HTTP tool (KT-R225)
- [x] `KT-2.4` `openapi.yaml` and the secrets proxy page (KT-R226)
- [x] `KT-2.5` the form (KT-R230 to R236)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 0 | KT-2.0 | VAM | [x] | #564 |
| 1 | KT-2.1 to KT-2.4 and the scenarios | VAM | [x] | #571 |
| 2 | KT-2.5 | Squrell-App | [x] | Squrell-App #155 |

CI: none on lanes; each wave runs its tests in the thread.

Verified 2026-12-26: the unit tests of `vam-spec`, `vam-security`, `vam-network`, `vam-cli`, `vam-e2e` and
`vam-orchestrator`, clippy in both builds, the seven new scenarios and 60 older ones around secrets, connections and
voice pass, and in Squrell-App vitest and `e2e/secret-key-types.spec.ts`. Two reviews of VAM and one of the app; what
they found is fixed. Not run: a real Google account or token service, the microVM lane, a real node with the app, the
desktop app, most integration tests of `vam-orchestrator`.

### Phase KT3: AWS keys

**Plan:** inside the approved spec `3-aws-signing.md`; the coordinator approves wave plans under Roshan's instruction
of 2026-12-26
**Exit:** KT-R300 to KT-R335 `met`, the five scenarios active and green. Not released without KT-R224 (KT2).

**Scenario delta** (all new, process lane)

| Scenario | Why |
|---|---|
| `an-aws-key-signs-the-request-and-is-never-sent` | KT-R310, R311, R317, R318 |
| `a-changed-aws-key-signs-the-next-request` | KT-R310 |
| `an-aws-error-reaches-the-agent-without-the-signature` | KT-R316, R317 |
| `an-aws-stand-in-in-the-wrong-place-is-refused` | KT-R315 |
| `a-wrong-aws-setting-is-refused-by-name` | KT-R300, R301 |

`a-wrong-key-type-setting-is-refused-by-name` (KT1) has a new answer for `aws` without settings, as KT-R300 says.

**Items**

- [x] `KT-3.1` save the type, check it, and never give the key out as a plain value (KT-R300 to R302)
- [x] `KT-3.2` sign on both ways out, and remove the signatures from answers (KT-R310 to R318)
- [x] `KT-3.3` sign in the host HTTP tool (KT-R319)
- [x] `KT-3.4` `openapi.yaml` and the secrets proxy page (KT-R320)
- [x] `KT-3.5` the form (KT-R330 to R335)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | KT-3.1 to KT-3.4 and the scenarios | VAM | [x] | #565 |
| 2 | KT-3.5 | Squrell-App | [x] | Squrell-App #152 |

CI: none on lanes; each wave runs its tests in the thread.

Verified 2026-12-26: the unit tests of `vam-spec`, `vam-security`, `vam-network`, `vam-cli`, `vam-e2e` and
`vam-orchestrator`, the five new scenarios and 161 older ones around secrets and connections, and in Squrell-App vitest
and `e2e/secret-key-types.spec.ts` pass. The review marks every requirement met. Not run: a real AWS account, the
microVM lane, a real node with the app, the desktop app, most integration tests of `vam-orchestrator`.

## Follow-ups

- A key type in `vam secrets set`.
- A form for a shared app's secrets, which Squrell App doesn't have.
- "Verify Binding" on Marketplace, Secrets checks nothing.
- From the review of KT1, all older than it: a key that is replaced between a request and its answer isn't removed from
  that answer; the host HTTP tool sends a `Host` header that the agent wrote; the guest's own proxy joins two lines of
  one header, so the second counts and the request isn't refused as KT-R111 says.
- Adding a secret "By its name" over a typed one of the same name keeps the type, and the form doesn't say so.
- From the review of KT3, older than it and for every secret: an answer that is compressed (`Accept-Encoding` is passed
  on) or cut with `Range` can carry a key or a signature that the cleaning doesn't see.
- From KT2, older than it: after a secret is deleted, a new session sends its stand-in to the service as plain text. No
  secret leaves, but the agent isn't told that the secret is gone, as it is in an open session.
- `audience` as a setting of "Client id and secret", which some services need.
- A secret with a key type of a newer version, after going back to an older one: a broker still gets its plain value, as
  for every type.
