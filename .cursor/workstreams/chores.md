# Workstream: Chores and key types

```yaml
status: shipped   # 2026-12-29, v0.1.0-rc.11
slug: chores
current_phase: KT4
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
| CH1 | An assistant proposes a secret or an account | KT1 | verified 2026-12-26 |
| KT2 | Short-lived tokens | KT1 | verified 2026-12-26 |
| KT3 | AWS signing | KT1 | verified 2026-12-26 |
| KT3b | Keys in compressed and partial answers | KT2, KT3 | verified 2026-12-27 |
| CH2 | The card in Squrell App | CH1 | verified 2026-12-27 |
| CH5 | Pin and unpin an app from the chat, with Undo. `feat/app-home` is merged in before its build | CH1, AH4 of App home | verified 2026-12-27, but the listing (CH-R530), after CH3 |
| CH4 | A website or a tool for the person's own agents. Released together with CH2 | CH2 | verified 2026-12-27 |
| CH3 | Squrell PA does chores (vam-marketplace) | CH2, CH4 | verified 2026-12-27, listing 1.9.0 not tagged |
| KT4 | Key types in connector files, and a company key | KT2, KT3 | verified 2026-12-27 |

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

### Phase KT3b: Keys in compressed and partial answers

**Plan:** the approved spec `3b-compressed-and-partial-answers.md` (Roshan, 2026-12-27)
**Exit:** KT-R340 to KT-R347 `met`, `a-packed-or-partial-answer-has-no-key` active and green.

- [x] `KT-3.6` clean compressed and partial answers on both ways out and in the host HTTP tool (KT-R340 to R347)

### Phase KT4: Key types in connector files

**Plan:** inside the approved spec `4-key-types-in-connectors.md`; the coordinator approves wave plans under Roshan's
instruction of 2026-12-26
**Exit:** KT-R400 to KT-R435 `met`, the nine scenarios active and green.

**Scenario delta** (all new, process lane)

| Scenario | Why |
|---|---|
| `a-connector-file-with-a-wrong-key-type-is-refused-by-name` | KT-R400 |
| `a-connector-takes-a-user-name-and-password` | KT-R403, R404, R405 |
| `an-mcp-connector-sends-its-key-in-the-header-it-names` | KT-R406, R407 |
| `a-company-key-is-entered-once-and-never-read-back` | KT-R410, R411, R412, R414 |
| `everyone-with-the-agent-works-through-the-company-key` | KT-R415, R420, R422, R423, R425 |
| `a-draft-agent-does-not-get-the-company-key` | KT-R421 |
| `a-google-and-an-aws-connector-use-the-company-key` | KT-R410, R422, R423 |
| `a-refused-company-key-sends-people-to-the-admin` | KT-R424 |
| `an-update-that-moves-a-company-key-needs-the-admin-again` | KT-R401, R413 |

**Items**

- [x] `KT-4.1` read, check and summarise the new parts of a connector file, and test them in the kit (KT-R400 to R402, R408)
- [x] `KT-4.2` a person's user name and password, and the header of an MCP server (KT-R403 to R407)
- [x] `KT-4.3` save, keep, delete and hide the company key (KT-R410 to R415)
- [x] `KT-4.4` use the company key: who may, tokens, signatures, answers, texts, record (KT-R420 to R425, R427)
- [x] `KT-4.5` `openapi.yaml` and three docs pages (KT-R426)
- [x] `KT-4.6` the app (KT-R430 to R435)

**Waves**

| Wave | Items | Model | Depends on | Repo | Status | PR |
|---|---|---|---|---|---|---|
| 1 | KT-4.1 | Opus | | VAM | [x] | #582 |
| 2 | KT-4.2 | Opus | 1 | VAM | [x] | #582 |
| 3 | KT-4.3 to KT-4.5 | Opus | 1 | VAM | [x] | #582 |
| 4 | KT-4.6 | Opus | 3 | Squrell-App | [x] | Squrell-App #166 |

CI: none on lanes; each wave runs its tests in the thread. Waves 1 to 3 change the same files, so they share one pull
request. Open questions: none.

Verified 2026-12-27: the unit tests of all crates that changed or use one, the nine new scenarios and 143 older ones
around connectors and secrets, and in Squrell-App vitest and the browser tests of connectors, cards and the marketplace
pass. The review marks every requirement met; KT-R427 was added on the way. Not run: CI, the microVM lane, a real
Google or AWS account, a real node with the app, the desktop app.

### Phase CH1: Secrets and accounts in VAM

**Plan:** inside the approved spec `2-secrets-and-accounts.md`; the coordinator approves wave plans under Roshan's
instruction of 2026-12-26
**Exit:** CH-R100 to CH-R151 `met`, the six scenarios active and green.

**Scenario delta** (all new, process lane)

| Scenario | Why |
|---|---|
| `a-secret-added-from-the-chat-works-in-that-chat` | CH-R110, R123, R140, R150 |
| `a-secret-card-waits-for-the-right-secret` | CH-R120, R123 |
| `only-the-chosen-assistant-with-the-rule-offers-chores` | CH-R100, R121 |
| `a-chore-that-is-not-allowed-gets-its-reason` | CH-R103 to R106 |
| `a-company-secret-goes-to-an-admin-who-saves-it-first` | CH-R122, R130 to R132 |
| `an-assistant-gets-any-account-connected-in-the-same-chat` | CH-R107, R120, R142 |

**Items**

- [x] `CH-1.1` the network secrets of an open session are read live, one list for each request (CH-R140, R141)
- [x] `CH-1.2` the card's optional fields, the tool's inputs, and who gets them (CH-R100, R112)
- [x] `CH-1.3` `chores.rs`: who may ask, the checks and the card (CH-R101 to R111)
- [x] `CH-1.4` confirming, the admin's request and a fresh machine (CH-R120 to R132, R142)
- [x] `CH-1.5` the CLI, the receipt, `openapi.yaml` and the page on proposals (CH-R124, R150, R151)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | CH-1.1 to CH-1.5 and the scenarios | VAM | [x] | #569 |

CI: none on lanes; the thread runs the tests.

Verified 2026-12-26: every unit test of the repository, five groups of integration tests of `vam-orchestrator`, the six
new scenarios and about 270 older ones pass, and after KT3 came in the unit tests and scenarios around secrets again. The
review found no unmet requirement after its fixes. Not run: the rest of the smoke set and of the integration tests, the
microVM lane (so `CH-R142` with a saved snapshot too), a real node with a real service.

### Phase CH2: The card in Squrell App

**Plan:** inside the approved spec `3-the-chores-card.md` in Squrell-App; the coordinator approves wave plans under
Roshan's instruction of 2026-12-26
**Exit:** CH-R200 to CH-R270 `met`, the thirteen browser scenarios green.

**Items**

- [x] `CH-2.1` the card, with the key form, the sign-in and the plain answer (CH-R200 to R231)
- [x] `CH-2.2` the admin's row and the two change notifications (CH-R240 to R243)
- [x] `CH-2.3` links to Squrell screens, and the fix card (CH-R250 to R260)
- [x] `CH-2.4` phone, keyboard and screen reader (CH-R270)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | CH-2.1 to CH-2.4 and the scenarios | Squrell-App | [x] | Squrell-App #159 |

CI: none on lanes; the thread runs the tests.

Verified 2026-12-27, with App home merged in: the unit tests, the thirteen new browser scenarios and the older ones around
chats, secrets, connections and the dashboard pass, but one of App home's (see the follow-ups). On a real node of this
lane with a made-up service, a secret for oneself, a company secret through an admin and an account with a key work.
Not run: the Mac app, a real browser sign-in. An independent review read the code twice, and its findings are fixed.

### Phase CH5: Pin and unpin an app from the chat

**Plan:** inside the approved spec `5-pin-from-the-chat.md`; the coordinator approves wave plans under Roshan's
instruction of 2026-12-26
**Exit:** CH-R500 to CH-R508 and CH-R520 to CH-R525 `met`. CH-R530 (Squrell PA's listing) waits for CH3's listing.

**Scenario delta** (all new; process lane, the last four in Squrell-App `e2e/pin-from-chat.spec.ts`)

| Scenario | Why |
|---|---|
| `the-assistant-pins-an-app-without-asking` | CH-R503, R507 |
| `the-assistant-moves-and-unpins-an-app` | CH-R503, R504 |
| `an-app-of-another-workspace-is-pinned-by-its-title` | CH-R502 |
| `an-unclear-pin-changes-nothing` | CH-R502 |
| `only-the-chosen-assistant-with-the-rule-may-pin` | CH-R500 |
| `a-pin-from-the-chat-shows-a-line-with-undo` | CH-R520, R521, R523, R525 |
| `undo-is-only-offered-while-nothing-changed-since` | CH-R522 |
| `undoing-an-unpin-puts-the-app-back-where-it-was` | CH-R523, R524 |
| `undoing-a-move-puts-the-app-back-in-its-order` | CH-R523 |

**Items**

- [x] `CH-5.1` App home comes into the lane (VAM #575, Squrell-App #158)
- [x] `CH-5.2` `pin_app.rs`: who may call, the app, the place, one transaction with its event (CH-R500 to R506)
- [x] `CH-5.3` the receipt, `vam run`, the tool's words and the docs (CH-R507, R508)
- [x] `CH-5.4` the line in the chat and its Undo (CH-R520 to R525)
- [x] `CH-5.5` Squrell PA's rule and sentence, version 1.10.0, after CH3 (CH-R530)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | CH-5.2, CH-5.3 and the scenarios | VAM | [x] | #577 |
| 2 | CH-5.4 | Squrell-App | [x] | Squrell-App #162 |
| 3 | CH-5.5 | vam-marketplace | held | |

CI: none on lanes; the thread runs the tests.

Verified 2026-12-27, with CH2 merged in: all unit tests of the four changed crates and of Squrell-App, the five new
scenarios and 63 older ones around pins, chores and receipts, the five browser scenarios on web and phone width and 159
older ones pass. Two independent reviews; what they found is fixed or in the follow-ups. Not run: the rest of the smoke
set, the other integration tests, microVMs, a real node with a real model, the Mac app, a real phone.

**Open to change by Roshan:** pinning also when other people's words are in the chat (nothing in `chores::standing` or
`pin_app.rs` asks about it, so a check would go in `pin_app::answer`), and the event's `source` (`SOURCE` in
`pin_app.rs`, `utils/pinLine.ts` in the app).

### Phase CH4: A website or a tool for the person's own agents

**Plan:** inside the approved spec `5-a-website-or-tool-for-your-agents.md`; the coordinator approves wave plans under
Roshan's instruction of 2026-12-26
**Exit:** CH-R400 to CH-R450 `met`, the four scenarios here and the two browser scenarios in Squrell-App green.

| Scenario | Why |
|---|---|
| `a-website-allowed-for-an-agent-works-after-its-release` | CH-R420, R431, R433 |
| `a-tool-allowed-for-an-agent-is-saved-in-its-draft` | CH-R431, R432 |
| `an-assistant-changes-only-the-persons-own-agents` | CH-R400, R401, R402, R411 |
| `a-rule-the-person-wrote-is-not-undone-from-the-chat` | CH-R412, R430 |

**Items**

- [x] `CH-4.1` who may ask, and for which agent (CH-R400 to R402)
- [x] `CH-4.2` the checks, the card and the row (CH-R410 to R421)
- [x] `CH-4.3` confirming, one rule in one step, and the receipt (CH-R430 to R433)
- [x] `CH-4.4` the pages on proposals and receipts, and the API file (CH-R450)
- [x] `CH-4.5` the card, its result and the agent's address (CH-R440 to R443)
- [x] `CH-4.6` the banner that moves a workspace to the new version (CH-R444, added 2026-12-27)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | CH-4.1 to CH-4.4 and the scenarios | VAM | [x] | #576 |
| 2 | CH-4.5 | Squrell-App | [x] | #163 |
| 3 | CH-4.6 | Squrell-App | [x] | #164 |

CI: none on lanes; the thread runs the tests.

### Phase CH3: Squrell PA does chores

**Plan:** inside the approved spec `4-squrell-pa-does-chores.md` in vam-marketplace; the coordinator approves wave plans
under Roshan's instruction of 2026-12-26
**Exit:** CH-R300 to CH-R321 `met`. The three release conditions of CH-R320 are checked at the release.

**Items**

- [x] `CH-3.1` Today comes into the lane (`feat/today`, since it isn't on `main`), so Chores can't be released before Today
- [x] `CH-3.2` the tests, then the rule, the paragraph, the skill `squrell-chores` 1.0.0 and version 1.9.0 (CH-R300 to R320)
- [x] `CH-3.3` the try on a local node and each link in the app (CH-R317, R321)

**Waves**

| Wave | Items | Repo | Status | PR |
|---|---|---|---|---|
| 1 | CH-3.1 to CH-3.3 | vam-marketplace | [x] | vam-marketplace #48 |

CI: none on lanes; the thread runs the tests.

Verified 2026-12-27: all 143 tests of vam-marketplace pass, and `vam catalog validate . --strict` has no finding that
wasn't there before. The real listing, installed on a local node of this lane with the mock model, loaded the skill, and its
card was answered and the run went on; a scheduled run and a chat with the Executive assistant didn't have the tool. Each
of the eleven links opened its screen in Squrell App with a made-up VAM. An independent review; its findings are fixed.
Not run: a real model (the paid check is Roshan's to allow), a microVM, the Mac app.

## Follow-ups

- From CH3. The skill `squrell-pages` says to ask before any action that changes something, and the new paragraph says that
  for a chore the card is the question. The paragraph names the tool, so it should win; the paid check shows if it does.
- From CH4. A workspace keeps the version of the agent it began with, so a rule works there only after the release **and**
  after the workspace is moved to the new version. The card says only "after the agent is released" (approved text). The chat
  offers the move with one button (CH-R444).
- From the review of CH-R444. (1) The banner's button knows only the tasks in the app's list, so a task started elsewhere
  shows VAM's "busy" refusal, and one finished elsewhere can keep the button off for a while. (2) A withdrawn version without
  a newer one the person may run shows no banner.
- From the review of CH4. (1) An `allow` for a tool that asked before also ends other people's "Always deny" in their own
  workspaces, because a saved choice counts only while the agent's rule asks. The agent's settings page has always done
  this; the chat refuses it only for the person's own choice. (2) `PUT /v1/agents/{urn}/permissions` reads and saves the
  draft without one lock, so it can lose a rule that is saved in the same moment. (3) An agent with a hand-written policy
  gets no tool from the chat, also when the policy has nothing against it. (4) Two names that differ only in some rare
  invisible letters look the same on a card, without the id.
- From CH5. (1) A model whose provider gives the calls of each answer the same ids again: when the person undoes a pin
  and asks for the same one once more while the same task runs, the second call is taken for a repeat and does nothing.
  (2) Undo of several apps, one after the other: saving an order numbers the list anew, so an app that is put back later
  can stand a place or two off (the method of CH-R523). (3) A pin made while no chat is on the screen shows in the
  sidebar and on a dashboard with their own look every 30 seconds, not at once. (4) No test has a company's rule that
  denies `builtin:pin_app`. (5) `supports typing and keyboard enter submission` in Squrell-App's `chat-steer-stop.spec.ts`
  fails, also on the lane before App home came in.
- From CH2. (1) `open-on-a-dashboard-app-shows-the-app-view` in Squrell-App's `app-home.spec.ts` fails on the lane, also
  without CH2: a widget's row of buttons lies over its own Open button. It is App home's to look at. (2) For up to about
  two seconds after a task goes on, its answer can stand above the finished card. (3) The fix card, as before, takes a
  save that got no answer as saved. (4) On the desktop, a sign-in whose first request never ends keeps the next one on
  the same card waiting until the screen is left. (5) A person in an admin's row is shown by id when the app knows no name.
- A key type in `vam secrets set`.
- A form for a shared app's secrets, which Squrell App doesn't have.
- "Verify Binding" on Marketplace, Secrets checks nothing.
- From the review of KT1, all older than it: a key that is replaced between a request and its answer isn't removed from
  that answer; the host HTTP tool sends a `Host` header that the agent wrote; the guest's own proxy joins two lines of
  one header, so the second counts and the request isn't refused as KT-R111 says.
- Adding a secret "By its name" over a typed one of the same name keeps the type, and the form doesn't say so.
- From KT3b: a released `vamd` unpacks `gzip` in its HTTP library before VAM sees it, without a limit of its own. The
  64 KiB limit refuses a large result, but only after it was unpacked in memory.
- From KT2, older than it: after a secret is deleted, a new session sends its stand-in to the service as plain text. No
  secret leaves, but the agent isn't told that the secret is gone, as it is in an open session.
- `audience` as a setting of "Client id and secret", which some services need.
- A secret with a key type of a newer version, after going back to an older one: a broker still gets its plain value, as
  for every type.
- From the review of CH1. (1) An agent without a `permissions` block may reach the website of every secret it can use, so
  a secret from a card opens its website for such agents, as one saved in Settings does. (2) When a secret of the name
  exists for another website by the time a request is answered (two members ask for one name, say), the 409 says to save
  it again with the new website, and that would replace the first one. (3) The refusal of KT-R111 shows the text that a
  person typed before the key of a `header` type; the answer of CH-R123 doesn't. (4) The stand-in of a secret that was
  saved in Settings and deleted during a chat is forgotten when the chat goes on in a new machine, and then leaves as
  plain text. The key never does. (5) If a run could wait on two cards, only the one answered last decides whether it
  gets a fresh machine (CH-R142).
- **The assistant may propose only bearer, header and basic keys (CH-R106).** Let it propose the
  token types and AWS too once the card and the admin's row show the token address, because the
  client secret is sent there. The person can save any type today.
