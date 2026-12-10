---
feature: Background agents
code: BG
lane: background-agents (branch feat/background-agents, VAM and Squrell-App)
phase: BG3
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10 21:15Z, under Roshan's harness delegation (class A rows and BG3's class B app-scope rows included)
design: design/background-agents.md (§2 flow and states, §4 "The review gate" card fields and decisions, events and task board, §5 "Nothing lands without the person", §6 failed jobs Discard only, §8 BG3)
depends_on: [BG1, BG2]   # their JSON, not their builds: scenarios run against a mocked vamd
tracker: .cursor/workstreams/background-agents.md
new_routes: []      # BG3 adds no vamd route, field, event or protocol
changed_routes: []  # it reads only what BG1 and BG2 froze
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - Background agents design question 2 (approved): the review card is an approval of kind `gate`, step id `background_review`, decided through `POST /v1/approvals/{id}/decide`; no new route
  - Design §5 and BG-R21: only the owner decides the gate; agents cannot; the app sends only what the person pressed
  - BG1 as built (PR #433): BG-R15 (`origin.kind` and `children[]` `kind`/`jobId`/state), R17 (failed job is Discard only, line "The background job failed"), R20 (card data from host facts, paths escaped and capped at 200 with totals, reply labelled as the agent's own words), R27 (`applyRefused`, 403), R32 (`vam.v1.background.*` on the main thread's run), R34 (board moves), R38 (`link.kind: "background"`)
  - BG2 (draft): R39 to R41 (SUBMITTED `{choice: "changes", message}`, 1 byte to 8 KiB, not whitespace only; 400, 409, 403 refusals), R49 (`record` with `state: "running"`)
  - TB5 (built): one stream per sign-in, read with `fetch` (TB-R50..R54); thread re-read as fall-back (TB-R56); board text is plain text (TB-R49)
  - App tests run in the Squrell-App PR test workflow (`.github/workflows/pr-tests.yml`; PA4 owner decision 11)
---

# BG3: App review card

Notes:

- File and line references are Squrell-App main `30a0544` (TB5 merged, PR #102); re-check at /build.
- **What vamd sends (read on VAM `ea3b7423`).** The review gate is an approval with
  `claims.kind` gate, `claims.stepId` `background_review`, `claims.runId` = the background run (not
  the main thread's), and `claims.requestedArgs` built by `review_card`
  (`crates/vam-orchestrator/src/background/review.rs:296`): `kind: "background_review"`, `title`,
  `state` (`review` or `failed`), `expiresAt` (unix seconds), and for a review `changedFiles {total,
  files: [{path, change: added|changed|deleted, size}]}`, `conflicts {total, paths: []}` and, when the
  agent replied, `reply {text, label}`; for a failed job `line` instead of the lists. A refused Apply
  adds `applyRefused` (the reason, `apply.rs:134`). Paths come escaped (control and bidi characters as
  `\u{…}`) and cut to 256 chars. The main thread's read lists the job under `children` with `kind:
  "background"`, `jobId`, `spaceId` (the hidden copy Space), `threadId` (the background thread),
  `label` and `state`. Events `vam.v1.background.{started, review_ready, applied, discarded, expired,
  record}` arrive on the main thread's run with payload `{jobId, title, threadId, state, …counts}`,
  where `threadId` is the **background** thread (`review.rs:150` `job_event`).
- **No direct link from the gate to the job.** The card data carries neither `jobId` nor the main
  thread. The app ties a gate to a `children` entry through the gate's run: `GET /v1/runs/{id}`
  answers `spaceId` and `threadId` (sent by vamd, `RunStatus` fields 20 and 21; `openapi.yaml`'s
  `RunStatus` does not list them yet, but `threadPathOfRun`, `src/components/pinboard/threadPath.ts`,
  already relies on them). The copy Space holds only the background thread, so a match on both ids is
  exact. Each run is read once and kept for the page's life.
- **Where it fits.** The chat page's header strip (`src/pages/ChatPage.tsx:494-510`) holds the origin
  badge, `ThreadChildrenPanel` (`src/components/chat/ThreadOrigin.tsx:63`) and the board
  (`ThreadBoardPanel.tsx`, `assigneeLabel` at 19). The review card goes in that strip, under the
  children panel. The thread read is `parseThreadRead` (`src/services/workspaces.ts:1297`;
  `ThreadChild` at 1199 has no `kind` or `jobId` yet). Approvals are `fetchApprovals` and
  `decideApproval` (`src/services/approvals.ts:17, 38`). Today a `background_review` gate is drawn as a
  generic gate: `approvalToActionCard` (`approvals.ts:156`) and the notifications drawer
  (`cardPlan`, `src/types/vamNotifications.ts:233`; `NotificationsPanel.tsx:578`) show the card text
  with no usable button. Stream events reach `useThreadRead` (`src/hooks/useThreadRead.ts:92`).
  `hasLiveChild` (`src/utils/childRefresh.ts:4`) re-reads only `queued`, `running` and `waiting`.
- **The background thread is read-only from the app.** vamd refuses a run start that names the hidden
  copy Space (BG-R11), and messages reach a background job only through Ask for changes. The owner can
  still read the thread and press Stop (BG-R11, R16).
- **TB-R49 label.** BG-R65 changes the board label for assignee `background` from "background" to
  "Background" (a class A change to TB-R49's wording; the unit test `ThreadBoardPanel.test.tsx` that expects "background" on the `background` step is updated).
- **Check: RunStatus fields.** BG3 relies on `RunStatus.spaceId` and `threadId`, which `openapi.yaml` does not yet document; they are documented in VAM in BG2's docs (BG-R51).
- **Stream events carry `runId`.** Checked in Squrell-App `src/services/liveStream.ts` (`runId` is read from the event's top level, else `null`), as `useThreadRead` already relies on.
- **How proofs run.** `yarn test` (vitest) and `yarn test:e2e --project='Desktop Web'
  e2e/background-review.spec.ts` (Playwright against `yarn dev`, vamd mocked), in the style of
  `e2e/task-board.spec.ts`, with a stateful mock `e2e/fixtures/backgroundReviewMock.ts` on top of
  `e2e/fixtures/taskBoardMock.ts` that serves the thread read, `GET /v1/approvals`,
  `GET /v1/runs/{id}`, `POST /v1/approvals/{id}/decide` (recording bodies), `GET /v1/notifications`
  and the stream. Bodies follow BG1 and BG2's JSON, kept under `e2e/fixtures/bg3/`; one pass on JSON
  printed by a VAM test from `review_card`, `job_event` and `children_json` closes the phase.
  Requirement ids never appear in test or fixture files.

## Intent

When a background job comes back, the person sees its review card in the main thread: the job's
title, what the background agent said (marked as its own words), the files it changed, any
conflicts, and when the review expires. Apply, Ask for changes and Discard are buttons; the card
offers only the ones the job can take, asks before discarding, and keeps Ask for changes inside
vamd's message limit. The card moves when the stream says the job moved. The "Started from here"
panel marks background jobs with a "Background" badge and their state and opens their thread, and
the board labels background steps "Background". All of it is plain text from vamd's JSON; nothing
new is asked of vamd.

## Out of scope

- Any vamd or Rust change; any new route, field or event.
- Notifications when a review is ready (vamd's existing `gate.opened` record is only drawn with the
  right card, BG-R63).
- The primary agent pressing Apply or Discard (`background_apply`, `background_discard`).
- Undo apply; a keep-one-side conflict picker; line-level diffs or file contents on the card.
- A live stream on Tauri builds (they keep polling, as TB5).

## Allowed routes

None new. Reads `GET /v1/workspaces/{id}/threads/{thread}` (`origin`, `children`, `plan`),
`GET /v1/approvals`, `GET /v1/runs/{id}` (`spaceId`, `threadId`), `GET /v1/notifications/…` as the
drawer does today, and `GET /v1/stream`; writes only `POST /v1/approvals/{id}/decide` with decision
1 (APPROVED), 2 (REJECTED) or 4 (SUBMITTED with `response {choice: "changes", message}`), as frozen
by BG1, BG2 and TB4.

## Requirements

### Reading the job and its gate

**BG-R52.** WHEN the thread read carries `children[]` entries with `kind: "background"` or `origin.kind: "background"` THE SYSTEM SHALL add only the new `kind` and `jobId` fields to `ThreadChild` (the existing fields are unchanged) and keep `fromSpaceId`, `fromThreadId` on the origin (`parseThreadRead`); an entry with `kind: "background"` and no `jobId` is kept as a plain child, and a malformed entry is skipped without losing the rest of the read.
Unit tests: `src/services/threadRead.test.ts` "reads background children and origin" (new)
Status: pending

**BG-R53.** WHEN an approval has `claims.stepId` `background_review` (or `requestedArgs.kind` `background_review`) and is of kind gate THE SYSTEM SHALL read it into a review view: `title`, `state` (`review` or `failed`), `expiresAt`, changed files (`path`, `change` one of `added`, `changed`, `deleted`, `size`) with `total`, conflict paths with `total`, `reply {text, label}`, `line` and `applyRefused`, skipping file rows with no path or an unknown change, and SHALL never turn it into a playbook gate, question or tool card (`approvalToActionCard`, `cardPlan`).
Unit tests: `src/services/backgroundReview.test.ts` "reads a review gate", "reads a failed gate", "is never a playbook gate" (new)
Status: pending

**BG-R54.** WHEN the open thread has a background child in state `review` or `failed` THE SYSTEM SHALL find its gate among the pending approvals (`GET /v1/approvals`, following `nextPageToken` up to 4 pages) by reading the run id of each `background_review` gate from `claims.runId.urn` (stripping the URN prefix, as `findApprovalForRun` does), reading that run once (`GET /v1/runs/{id}`) and matching its `spaceId` and `threadId` to the child's, and SHALL look again when the child's state changes, on a background event (BG-R60) and after a decision; a child in `review` or `failed` with no matching gate shows the state line only, with no buttons.
Unit tests: `backgroundReview.test.ts` "reads the run id from claims.runId.urn", "matches a gate to its child by the run's ids", "reads each run once" (new)
Status: pending

### The review card

**BG-R55.** WHEN a background child of the open thread has a matched gate THE SYSTEM SHALL show a review card in the chat header strip, under "Started from here", with: the title; for a review, "Review ready: {n} files changed, {m} conflicts"; the agent's reply under the heading "Reply ({label})" using vamd's `label` (else "the background agent's own words, not checked by VAM"); the changed files, one row each with path, "Added", "Changed" or "Deleted" and the size in B, KB or MB, then "and {k} more" when `total` exceeds the rows; the expiry as "Expires {local date and time}"; and for a failed job the `line` and no lists. One card per such child.
Scenario: `a-background-job-in-review-shows-its-card-and-applies` (new); unit tests `src/components/chat/BackgroundReviewCard.test.tsx` "shows title, reply, files and expiry", "shows a failed job" (new)
Status: pending

**BG-R56.** WHEN the gate lists conflicts or carries `applyRefused` THE SYSTEM SHALL show the conflicts as a separate highlighted section (warning colour, heading "Conflicts ({m}): the Space changed these files too, so they cannot be applied", one path per row, "and {k} more" past the rows) and `applyRefused` as an alert at the top of the card.
Scenario: `a-conflicting-or-failed-job-offers-only-what-it-can-take` (new); unit test `BackgroundReviewCard.test.tsx` "highlights conflicts and a refusal" (new)
Status: pending

**BG-R57.** WHEN the card shows the title, reply, paths, `line`, `applyRefused` or the event title THE SYSTEM SHALL render them as plain text nodes, never as markdown, HTML or links, so a path such as `<img src=x onerror=alert(1)>.md` or `[x](javascript:alert(1))` and a reply with `**bold**` or `<script>` show literally and add no element.
Scenario: `background-paths-and-reply-show-as-plain-text` (new); unit test `BackgroundReviewCard.test.tsx` "renders paths and reply as plain text" (new)
Status: pending

### Buttons

**BG-R58.** WHEN the card is drawn THE SYSTEM SHALL offer buttons by the gate's state only: a review with no conflicts and no `applyRefused` offers Apply, Ask for changes and Discard; a review with conflicts offers Apply disabled with the reason "Files conflict: ask for changes or discard" (vamd would refuse the Apply, so the button says why instead of failing), Ask for changes and Discard; a gate with `applyRefused` offers Discard only; a failed job offers Discard only; and while a decision is being sent every button is disabled.
Scenario: `a-conflicting-or-failed-job-offers-only-what-it-can-take` (new); unit test `BackgroundReviewCard.test.tsx` "offers buttons by state" (new)
Status: pending

**BG-R59.** WHEN the person presses Apply, sends Ask for changes or confirms Discard THE SYSTEM SHALL send exactly `{decision: 1}`, `{decision: 4, response: {choice: "changes", message}}` (`message` as typed, not trimmed) or `{decision: 2, rejectionReason: "Discarded by the person"}` to `POST /v1/approvals/{id}/decide` (through `decideApproval`), then replace the buttons with "Applying: the files land in this Space when it is free", "Sent back for changes" or "Discarded" until the next thread read; on 403 it SHALL show the answer's reason and look up the gate again (showing `applyRefused`), on 409 show "Already decided" and re-read, and on any other error keep the buttons and show the error.
Scenario: `a-background-job-in-review-shows-its-card-and-applies` (new; asserts the body), `a-conflicting-or-failed-job-offers-only-what-it-can-take` (new; 403); unit tests `backgroundReview.test.ts` "sends the three decision bodies", "handles 403 and 409" (new)
Status: pending

**BG-R60.** WHEN the person presses Ask for changes THE SYSTEM SHALL open a message box with Send and Cancel, enable Send only while the message is not whitespace only and its UTF-8 size is 1 byte to 8 KiB (8192 bytes), show the bytes left once fewer than 1 KiB remain, keep the text in the box when vamd answers 400 (showing its message), and send nothing on Cancel.
Scenario: `asking-a-background-job-for-changes-sends-the-message` (new); unit test `backgroundReview.test.ts` "checks the message size in bytes" (new)
Status: pending

**BG-R61.** WHEN the person presses Discard THE SYSTEM SHALL ask "Discard "{title}"? Its changes are dropped and nothing in this Space changes." with Discard and Cancel, and send the decision only on Discard.
Scenario: `discarding-a-background-job-asks-first` (new)
Status: pending

### Live updates

**BG-R62.** WHEN a `vam.v1.background.started`, `.review_ready`, `.applied`, `.discarded`, `.expired` or `.record` event arrives whose payload `threadId` is a background child of the open thread or is the open thread itself (the background thread view), or whose `runId` the app's run list places in the open thread, THE SYSTEM SHALL re-read the open thread and look up its gates again (BG-R54), at most once per second for a burst, and never build file lists from the event; WHILE the stream is not `live`, a thread with a child in `applying` SHALL be re-read every 10 s like a running child (`hasLiveChild`).
Scenario: `a-background-job-in-review-shows-its-card-and-applies` (new; `review_ready` makes the card appear, `applied` moves the child to Applied); unit tests `src/hooks/useThreadRead.test.tsx` "re-reads on background events" (new), `src/utils/childRefresh.test.ts` "applying counts as live" (new)
Status: pending

### Badge, background thread, approvals list and board

**BG-R63.** WHEN "Started from here" lists a background child THE SYSTEM SHALL show a "Background" badge, the label and the job state in words (running "Working", review "Review ready", applying "Applying", applied "Applied", failed "Failed", discarded "Discarded", expired "Expired", anything else as sent), and tapping it SHALL open the background thread; WHEN the open thread's origin is `background` its header SHALL show "Background job" linked to the main thread (`fromSpaceId`, `fromThreadId`), the same review card matched by the thread's own ids, and in place of the composer the line "A background job takes messages through Ask for changes on its review card", while Stop stays for a live run.
Scenario: `the-children-panel-and-board-show-background-jobs` (new); unit tests `src/components/chat/ThreadOrigin.test.tsx` "badges a background child with its state", "links a background thread to its main thread" (new)
Status: pending

**BG-R64.** WHEN a notification of kind `gate.opened` carries a `background_review` approval THE SYSTEM SHALL draw the review card (BG-R55 to R61) in the notifications drawer instead of the generic gate card, reading the approval from `detail.approval` and falling back to the generic gate card when that is absent or malformed, and the Inbox tile row for such an approval SHALL read "Review: {title}".
Scenario: `the-review-card-in-the-notifications-drawer` (new); unit tests `src/types/vamNotifications.test.ts` "plans a background review card" (new), `src/components/pinboard/InboxTile.test.tsx` "titles a background review" (new)
Status: pending

**BG-R65.** WHEN a board step has assignee `background` THE SYSTEM SHALL label it "Background" (TB-R49 wording, was "background"), and WHEN its `link` is `{kind: "background", id}` with `id` equal to a child's `jobId` SHALL add that job's state in words (BG-R63) and open the background thread when the label is tapped; with no matching child the label stands alone.
Scenario: `the-children-panel-and-board-show-background-jobs` (new); unit test `src/components/chat/ThreadBoardPanel.test.tsx` "labels a background step with its job state" (new)
Status: pending

### Tests

**BG-R66.** WHEN BG3 ships THE SYSTEM SHALL add `e2e/background-review.spec.ts` to `E2E_SPECS` (`.github/workflows/pr-tests.yml`) and keep every mocked spec there green.
Check: Squrell-App PR tests CI; the JSON closing pass: the bg3 fixtures under `e2e/fixtures/bg3/` are compared with JSON printed by a VAM test from `review_card`, `job_event` and `children_json`, and any difference is fixed before the phase closes
Status: pending

## Scenarios (new, `e2e/background-review.spec.ts`, Desktop Web)

- `a-background-job-in-review-shows-its-card-and-applies`: the main thread's children hold one
  background job `running`; the stream sends `background.review_ready`; the app re-reads, finds the
  gate through the run read and shows the card: title, "Review ready: 2 files changed, 0 conflicts",
  the reply under its label, `report.txt` Added and `old.txt` Deleted, the expiry. Apply sends
  `{decision: 1}`; the card says "Applying…"; the stream sends `background.applied`; the child reads
  Applied and the card is gone.
- `asking-a-background-job-for-changes-sends-the-message`: Ask for changes opens the box; Send is
  disabled when empty, for spaces only and at 8193 bytes; "Add a summary line" sends
  `{decision: 4, response: {choice: "changes", message: "Add a summary line"}}`; the card says "Sent
  back for changes" and the child reads Working after the re-read. A 400 keeps the text in the box.
- `discarding-a-background-job-asks-first`: Discard, then Cancel, sends nothing; Discard, then
  Discard, sends `{decision: 2, rejectionReason: "Discarded by the person"}`; the child reads
  Discarded.
- `a-conflicting-or-failed-job-offers-only-what-it-can-take`: a review with conflict `shared.txt`
  shows the highlighted section and Apply disabled with its reason; a failed job shows "The
  background job failed" and Discard only; Apply answered 403 shows the reason, the gate read again
  carries `applyRefused`, and only Discard is left; an Apply pressed on a clean review that the stream then moves to `applying` and back to `review` (the apply was refused) shows the card again with `applyRefused` and Discard only.
- `background-paths-and-reply-show-as-plain-text`: paths `<img src=x onerror=alert(1)>.md` and
  `[x](javascript:alert(1))`, and a reply with `**bold**` and `<script>`, show literally; the card holds
  no `img`, `script` or `a` element from them.
- `the-children-panel-and-board-show-background-jobs`: the children panel shows "Background" and
  "Review ready"; board step 2 (assignee `background`, `link {kind: "background", id}`) reads
  "Background · Review ready"; tapping opens the background thread, whose header shows "Background
  job" linking back, the review card, and no composer.
- `the-review-card-in-the-notifications-drawer`: a `gate.opened` notification with the
  `background_review` approval shows the review card in the drawer; Discard there sends the decision.

Existing specs that must stay green: `e2e/task-board.spec.ts`, `e2e/ask-colleague.spec.ts`,
`e2e/notifications.spec.ts`, `e2e/dashboard.spec.ts`, and every other spec in `E2E_SPECS`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | BG3 app scope beyond the design's BG3 row | B | coordinator 2026-12-10 | | Adds: background-thread header and no composer (BG-R63 second half); drawer card and Inbox tile title "Review: {title}" (BG-R64); job state and tap-to-open on the board (BG-R65); `hasLiveChild` counts `applying` (BG-R62). App only; no vamd change |
| 2026-12-10 | TB-R49 | A | coordinator 2026-12-10 | | Board label for assignee `background` changes from "background" to "Background" (BG-R65); update the `ThreadBoardPanel.test.tsx` test that expects "background" |
