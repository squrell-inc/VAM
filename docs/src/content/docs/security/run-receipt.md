---
title: Run Receipt
description: The signed record of what the host observed during a run, how to verify it offline, and the node signing keys.
status: shipped
proves:
  - a-colleague-changes-a-shared-app-from-their-own-chat
  - an-agent-asks-and-presses-a-shared-app
  - receipt-separates-host-facts-from-model-text
  - allow-for-this-run-holds-until-the-run-ends
  - receipt-verifies-offline-and-fails-on-tamper
  - old-receipt-still-verifies
  - receipt-lists-each-external-effect-once
  - receipt-counts-effects-after-a-crash
  - receipt-shows-an-effect-settled-by-a-check
  - receipt-counts-an-unknown-effect-it-could-not-check
  - receipt-names-the-isolation-the-run-had
  - a-fitting-memory-comes-with-the-message
  - a-run-receipt-shows-cache-read-write-and-hit-ratio
  - a-run-without-cache-fields-has-no-hit-ratio
  - the-advisor-helps-after-a-loop-warning
  - the-judge-sends-work-back-once
  - a-run-with-triage-on-records-its-route
  - a-sixth-route-pick-is-refused
  - the-triage-lever-is-off-by-default-and-changes-nothing
  - node-reports-the-isolation-it-runs
  - crates/vam-cli/tests/receipt_cli.rs
  - crates/vam-orchestrator/tests/node_signing_keys_tests.rs
  - sharing-a-saved-fact-leaves-one-copy
---

A run receipt is one signed JSON document the node issues when a run reaches a
terminal state. It records what the host observed. It does not certify
compliance with any standard, and it does not vouch for what the model wrote.

## Two tiers

* **Host tier (`receipt`).** Facts the host observed: pins (agent, playbook,
  other versions with digests), the model and broker endpoint host, the
  isolation the run had, workspace HEAD before and after, every denied or asked
  tool call with its deciding rule and scope, who decided each approval or gate
  and from which surface, the run's harness (profile, version, digest and the
  switches the caller changed), token metering, and the trajectory digest. Tool
  arguments are never copied, only their digest and side-effect class.
* **Model appendix (`modelAppendix`).** Text the model wrote: its final reply and
  step summaries. It is labelled "written by the model, not verified by the
  host". The host tier carries only its digest (`modelAppendixDigest`).

The signature covers the host tier, and through the digest it binds the appendix.

Tool calls that a playbook guard constrained on a gate (`args_within` or
`allowed_when`) name the gate in `gateStep`, whether the call was allowed or
denied. Effects come from the host's effect journal (see below).

An approval line says how it was answered in `resolution`. A press of "Allow for this run" is
`approved-for-run`; "Always" is `approved-always` or `rejected-always`. A later call that such a choice
let through has `decidedBy: saved_choice`. Both lines stay after the choice is deleted.

## Effects

The `effects` object is built from the run's effect journal, the host's record of
every call that can change something outside the machine. It lists what the host
mediated and journaled. It does not see traffic a guest process sends directly, or
a vendor applying one request twice, and its `scope` sentence says so. The vendor's
own log stays the independent count.

```json
"effects": {
  "journaled": true,
  "scope": "Lists calls the host mediated and journaled. It cannot see traffic a guest process sends directly, or a vendor applying one request twice; the vendor's own log is the independent count.",
  "duplicates": 0,
  "unknown": 0,
  "counts": {"confirmed": 1, "failed": 0, "reconciled": 0, "notSent": 0, "identicalRepeats": 0, "reads": 1},
  "lines": [
    {"seq": 1, "tool": "echo_create_ticket", "adapter": "hsp", "class": "non_idempotent",
     "state": "confirmed", "attempts": 1,
     "keyDigest": "sha256:...", "argsDigest": "sha256:...", "resultDigest": "sha256:...", "at": 1700000100}
  ]
}
```

* **Lines.** One line per journal row that is not a read, oldest first, so an
  idempotent write is listed too. Reads (a verify read included) are only counted
  in `counts.reads`. A file written in the VM's own workspace is a turn commit, not
  a journal row, and is not listed. A line has no call id, no detail text, and no
  raw argument or result: `keyDigest` is the SHA-256 of the idempotency key, so a
  vendor log can be matched without printing the key. `seq` is the row's 1-based
  position in the journal (reads included), `parentSeq` names the calling step of a
  nested call, and `hostDerivedId: true` marks a call whose id the host made up
  because the guest sent none.
* **States.** `confirmed`; `reconciled` (confirmed by a check, `checkedBy:
  verify`); `failed` (a denial shows `attempts: 0`, it never left); `unknown` (the
  outcome is not known, and also a call recorded as sent with no answer when the run
  ended); `notSent` (decided and recorded, never left the host). A check that found
  nothing leaves the line `unknown` with `checkedBy: verify`. The counts are
  disjoint: `confirmed` does not include `reconciled`.
* **`duplicates`.** Sends beyond the first of one decided non-idempotent call (the
  sum of `attempts - 1`). The host re-sends only reads and idempotent calls, so this
  is 0 by construction; it is stated so it can be seen. An idempotent re-send under
  one key is not a duplicate.
* **`counts.identicalRepeats`.** Non-idempotent calls sent with the same tool and
  arguments digest as an earlier sent, not-failed call of the run (the model asked
  again, or a person allowed it after an unknown outcome). Each such line names the
  earlier one in `repeatOf`.
* **`unknown`.** Calls whose outcome was never settled. They are counted, never
  hidden.

A run with no journaled calls says `journaled: true` with zeros. A run created
before the node first started with this version keeps the earlier object,
`{"journaled": false, "statement": "effects not journaled on this version"}`; it
never claims a journal it cannot show. A receipt stored before this section existed
is never rebuilt and still verifies, because the signature covers the JSON as
stored. `vam receipt show` prints the headline numbers, the counts, one line per
effect and the scope sentence, or the old statement for an old receipt.

## Delegation fields

Optional host-tier keys sit beside `requestTrigger`, so the signature covers them. Each is absent for a run
that took no part in a delegation, which is why a receipt issued before they existed still verifies. They carry run
ids, agent URNs, states and digests, never a message or a reply.

| Run | Key | Value |
|---|---|---|
| The asking run | `delegations` | `[{childRunId, agentUrn, threadId, state, requestDigest}]`, oldest first; `requestDigest` is `sha256:` of the asked message |
| The asking run (background job) | `backgroundJobs` | `[{jobId, title}]`, oldest first, one per background job the run started. The job id and the title the person approved; never the brief or any file |
| The asking run (ask a colleague) | `requests` | `[{requestId, toUserId, messageDigest}]`, oldest first; `messageDigest` is `sha256:` of the message. Ids and digests only, never the message |
| The replying run (answered a colleague's request) | `replies` | `[{requestId, fromUserId, decision, textDigest}]`, oldest first; `decision` is `replied` or `declined`; `textDigest` is `sha256:` of the reply, or of the reason for a decline, and is left out for a decline with no reason. Ids and digests only, never the text |
| The report run (brings the answer back to the asker) | `requestReply` | `{requestId, outcome, repliedRunId}`; `outcome` is `replied`, `declined`, `expired` or `closed`; `repliedRunId` is left out for `expired` and `closed`. The two runs are linked by run id, not by digest |
| The child run | `requestDelegate` | `{parentRunId, agentUrn}`: the run that asked and its agent (the asker) |
| The report run | `requestReports` | `[{childRunId, receiptDigest}]`, one per child the run reports, in the order the children ended; `receiptDigest` is left out when the child had no receipt |
| A run that published pages | `pages` | `{lines: [{callId, pageId, version, manifestHash}]}`, one per `page_publish` call that stored a version, oldest first; a version published to a shared app also has `title` and `owner` (the owner's name), while the app exists; absent when the run published none |
| A run whose machine took app calls | `appCalls` | `{lines: [{callId, pageId, version, action, status, by, reportedBy, note}]}`, one per page app call the owner made while the run was live and one per press the run's own agent made with `use_app`, oldest first; `by` is `owner` or `agent`, `reportedBy` is `guest` and `note` reads "app call by owner, reported by the guest" or "pressed by the agent, reported by the guest" (the host records the call, the guest ran it and reported its result). An agent's press is listed once it was handed to the run's machine, also when the run moved to another machine later; never the input. A press in a shared app also has `title` and `owner` (the owner's name), while the app exists; absent when the run took none |
| A run that an org admin allowed a site for, for this task only | `taskHosts` | `[{host, decidedBy}]`, sorted by host, one per approved task-only site (read from the approved change requests, so a dropped allow is still listed); absent when the run had none |
| A run whose assistant asked for a secret, an account, or a website or tool of another agent, or pinned an app | `changes` | `[{change, target, website, forWhom, decidedBy, result}]`, oldest first, one per card that the person answered; `result` is `applied`, `refused`, `failed` when it could not be saved after a yes, or `sent` while an admin hasn't decided; `website` and `forWhom` are there only for a secret; never the value or the sign-in; absent when the run had none (see [Agent-proposed changes](/orchestrator/change-proposals/)). The pins that the assistant changed come after them, oldest first, each as `{change, target, result}` with `PIN_APP` or `UNPIN_APP` and the app's page id |
| A run that parked on a person while suspend was on | `suspend` | `{lines: [string]}`, oldest first: `resumed from suspend (snapshot age N s)` when the decision resumed the run on its saved machine, `suspend fell back: <reason>` when the snapshot could not be used and the run resumed on a fresh machine, `suspend skipped: <reason>` when the run could not be suspended at its park; absent when suspend did nothing for the run (the switch was off) |

## The harness line

`receipt.harness` names the harness the run used: `profile` (`base`), `version`,
`digest`, and `overrides` when the caller changed a switch (for example
`{"loop": {"detect": false}}`; absent when none). The digest is the SHA-256 of the
canonical form of the profile, version and the full switch tree, which stays on
the run record, so a changed switch changes the digest. `vam receipt show` prints
`Harness: base v0.1.4 (overrides: loop.detect=false)`. The field is signed like the
rest of the host tier; a receipt issued before this field existed has no
`harness` key and still verifies.

## Advisor and judge

`receipt.review` holds host facts about the run's extra models, never their text. `roleNotes` lists
the roles dropped at run start. When the run asked its advisor, `advisorCalls` counts the calls (made
or failed) and `advisorTriggers` lists why, once each: `loop_warning`, `repair` or `judge_fail`. When
it asked the judge, `judgeCalls` counts the calls and `judgeVerdict` is vamd's own reading of the
replies: `pass`, `fail_then_pass`, `fail` or `error`. When the run used job mode (`loop.jobMode: long`),
`jobCalls` counts its step calls. Each key is absent when the run made no such call.
`receipt.model[]` shows the advisor, the judge and job steps as their own rows, with role `advisor`,
`judge` or `job`.

## The triage line

`receipt.triage` is present only when the run's `loop.triage` switch was on (the switch itself shows as
`receipt.harness.overrides.loop.triage: true`). It reads the host's `run_routes` rows, never the model's text:
`firstRoute` and `lastRoute` (`""` when the run made no pick), `picks` (0 to 5), and `firstPriorCalls`, the number of
other tool calls the run had decided before its first pick (0 means the pick came first; 0 when there is none).
The `why` line the model wrote is not stored in the route facts or the receipt (it stays only in the thread transcript), so it cannot appear here. A pick whose row could not be
written is not counted. A receipt of a run with the switch off has no `triage` key and a receipt issued before the
field existed still verifies.

```json
"triage": {"firstRoute": "do", "lastRoute": "ask", "picks": 2, "firstPriorCalls": 0}
```

## Prompt cache metering

Each served model in `receipt.model[]` carries `cacheReadTokens` and `cacheWriteTokens`: the
prompt tokens the provider read from its cache and wrote to it, summed over the run's calls to
that model. `metering` carries the run's totals under the same names. A provider that reports
nothing about the cache adds 0.

`metering.cacheHitPermille` is `floor(cacheReadTokens x 1000 / promptTokens)`, an integer from 0
to 1000. Prompt tokens already include cache reads and writes, so it is a true share. It is left
out when no call of the run reported cache fields, or when the run has no prompt tokens: a missing
ratio means "not known", never 0. The node counts the calls that reported cache fields to tell a
reported 0 from no report; rows written before this field read as not reported.

```json
"metering": {"promptTokens": 20000, "completionTokens": 12, "approvals": 0, "turns": 1,
             "cacheReadTokens": 15120, "cacheWriteTokens": 1230, "cacheHitPermille": 756}
```

`vam receipt show` adds one line to its Metering section when the ratio is present, the percent
rounded down and the counts with thousands separators:
`Cache: 75% (read 15,120 / written 1,230)`. With no ratio there is no cache line. The fields are
signed like the rest of the host tier and were added without changing any other field, so
receipts issued before them still verify.

## Memory changes

`receipt.memory.writes` lists each fact the run `saved`, `replaced` or had `forgotten`, by id and scope, never its words. A write to a person's [About you](/hosted/memory/#about-you) list has the scope `about_you`; sharing a personal fact lists it as `saved` with `about_you` and `replaced` with `personal`. A search of it counts as `personal` in `reads`. See [Tools](/runtime/tools/#memory).

`receipt.memory.suggested` lists the ids of the facts [shown with the person's message](/hosted/memory/#memories-with-a-message), in the order of the note, never their words. The key is left out when there are none. Such ids alone make the `memory` object, with empty `reads`, and they count in no `reads`. An id stays when the fact is forgotten later.

## Run cost and token ceilings

Each served model in `receipt.model[]` carries `costMicro`: what the run's calls to that model
and role cost, in micro-USD, as the node priced them from its model records when they were served
(`run_models`, [Prices](/runtime/inference/#prices)). A memory
embedding row has role `embedding`. `metering.costMicro` is the sum of the rows, and
`metering.unpricedCalls` counts the calls of rows no model record priced (no record id and cost 0,
the same rule as `vam node usage`): no record, or one whose input and output prices are both 0. Both are on every new receipt, 0 allowed.

`metering.ceilingHit` is `run` when the run's token ceiling (`loop.maxRunTokens`) refused a model
call, else `step` when a job step's ceiling (`loop.maxStepTokens`) did; it is absent when neither
did. vamd reads it from the run's `QUOTA` denial events, so it holds across sessions
([Agent loop](/runtime/agent/#harness-switches)).

```json
"metering": {"promptTokens": 120000, "completionTokens": 8, "approvals": 0, "turns": 1,
             "cacheReadTokens": 0, "cacheWriteTokens": 0,
             "costMicro": 120000, "unpricedCalls": 0, "ceilingHit": "run"}
```

The fields are signed like the rest of the host tier. Verification reads the emitted JSON, so
receipts issued before them still verify.

A run that stopped at its [money limit](/runtime/inference/#money-limit-per-run) (the node's, or its own
`maxFinancialBudget`) ends failed. The answer that crossed the limit is in `receipt.model[]` and
`metering.costMicro`; the refused call is not.

## Show a receipt

```bash
vam receipt show <run-id>          # markdown
vam receipt show <run-id> --json   # the signed document, as stored
```

The receipt exists once the run has ended. While the run is live or parked, the
API answers 409. `vam evidence receipt` is an alias of `vam receipt show` and is
removed after 0.1.0.

## Verify a receipt offline

```bash
vam receipt show <run-id> --json > receipt.json
vam receipt verify receipt.json
```

`verify` needs no daemon, host or token. It checks the Ed25519 signature over
the host tier, that the appendix matches its digest, and prints the key id. Exit
code 0 means it passed; any change to the host tier or appendix fails with
exit code 9 and a message naming the signature.

## Trust

Without more input, `verify` checks the public key embedded in the receipt. That
proves the document is unchanged since that key signed it; it does not prove the
key belongs to your node, so the output says "key not pinned". To pin, save the
node's keys and pass them:

```bash
vam node keys > node-keys.json
vam receipt verify receipt.json --trusted-keys node-keys.json
```

With `--trusted-keys`, a receipt signed by any other key fails. Retired keys
stay listed by `vam node keys`, so receipts signed before a rotation still
verify.

## In the evidence pack

`vam evidence export <run-id> --out <dir>` includes `receipt.json` byte for byte
and, when the run has one, `attestation.envelope.json` (the signed attestation).
`vam evidence verify <dir>` verifies the receipt signature, that its run id and
trajectory digest match the pack, and that the attestation was signed by the
same node key. Attestations signed before the node key was introduced are
reported as "unverifiable" and do not fail the pack, and packs without a receipt
still verify.

The pack also carries `ledger.json`, the run's work ledger: one item per route
pick, plan step, Cedar decision, denial, journaled effect, gap note, background
job, suspend and receipt, in time order. Each item names its source table and
row key, its state and time, a few fixed facts (tool name, effect class, reason
code) and digests, never message, step or tool text; a plan step carries the
sha256 of its words. It is built from the rows when the pack is exported, so a
row removed by Space erase is gone from it too. `vam evidence verify` checks its
hash when present, and packs without it still verify. `"partial": true` means a
source could not be read or the run passed 10,000 items.

## Node signing keys

Two secret files live in `<state dir>/signing/`, created on first start with mode 0600 (the
directory 0700) and read back on every later start (`crates/vam-orchestrator/src/signing.rs:1-20`):

* `node-ed25519.key` is the Ed25519 seed that signs receipts and run attestations. The key id is
  `ed25519:` plus the first 16 hex characters of the SHA-256 of the public key.
* `session-master.key` holds 32 random bytes. Each session's own Ed25519 key is derived from it with
  HMAC-SHA256. That key signs capability tokens and the audit ledger, so rotating the receipt key does
  not touch session tokens.

`vam node keys` prints the public keys only. There is no built-in or fallback key: with nothing
installed, the session does not start. To rotate, move `node-ed25519.key` into `signing/retired/`
and restart; the retired public half stays listed, so older receipts still verify by key id.

Proved by `crates/vam-orchestrator/tests/node_signing_keys_tests.rs` (the node status lists public
signing keys and never a secret).

## Proved by

| Claim | Proof |
|---|---|
| The host tier is kept apart from model text | `receipt-separates-host-facts-from-model-text` |
| A receipt verifies offline and a change fails | `receipt-verifies-offline-and-fails-on-tamper`, `crates/vam-cli/tests/receipt_cli.rs` |
| The receipt names the isolation the run had | `receipt-names-the-isolation-the-run-had` (microVM lane) |
| Public keys only are published | `crates/vam-orchestrator/tests/node_signing_keys_tests.rs` |

## Not built yet

Receipts aggregated per agent version and a release diff are planned.
