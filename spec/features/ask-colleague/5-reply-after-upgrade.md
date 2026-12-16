---
feature: ask-colleague
code: AC
lane: fix/ask-reply
phase: AC5
title: Replies work from older and upgraded Spaces
status: approved
approved_by: coordinator for Roshan (rc.9 drive; Roshan said go on fix plan F1+F2)
approved_at: 2026-12-16
design: design/ask-colleague.md (sections 2 and 4, request_reply); fix plan F1 and F2 (owner page "Ask a colleague: fixes and follow-ups", Roshan's "go" 2026-12-16)
new_routes: none
changed_routes: none
repos:
  - VAM   # vamd only
locked_decisions_relied_on:
  - AC-R45 (AC2): request_reply and request_decline find the request from the run's thread, never from the arguments, and refuse `not_a_request_thread:` when the thread is not the request's thread.
  - Spaces pin their agent version (Apps and Spaces); an upgrade marks threads whose tools changed, and the next message continues each one in a new thread linked by `parent_thread` (self-aware S2).
  - Squrell PA 1.3.0 (AC4) is the first release with `ask` rules on builtin:request_reply and builtin:request_decline.
decision_changes:
  - F2 bends the Space pin for request threads only (fix plan Q1, approved with "go"): while a request is open, a run in its thread may use a newer release of the same agent. Every other thread keeps its pin, and the Space row never moves.
---

# AC5: Replies work from older and upgraded Spaces

## Intent

A colleague can answer a request even when their Space was made on an older Squrell PA, and
updating the Space never breaks a request that is still open. Two small vamd fixes:

- **F1.** When an upgrade continues a request thread in a new thread, the open request moves with
  it, so the reply check (AC-R45) matches the thread the reply comes from.
- **F2.** A run in a request thread uses the latest release of the same agent when the Space's
  pinned version doesn't offer `request_reply` and the latest one does.

## Out of scope

- I1 (follow-up asks without a new tag) and I2 (reuse one request thread per conversation).
- The request header that keeps showing "Waiting for a reply" (Squrell App item).
- Any route, proto, CLI or Squrell App change. Moving the Space's pin.

## Requirements

**AC-R301** WHEN a thread whose `origin_request_id` names an `open` request held by that thread
(same Space and `to_thread_id`) is continued in a new thread THE SYSTEM SHALL set the request's
`to_thread_id` to the new thread in the same step, so the thread view, `request_reply` and
`request_decline` find the request from the continuing thread. The new thread, the move and the
link are one transaction; her open `request.received` points at the new thread; and a reply or
decline checked on the old thread ends nothing.
Proves: Unproven (unit test: vam-orchestrator::spaces::tests::continuing_a_request_thread_moves_the_open_request)
Status: met

**AC-R302** WHEN the request is no longer `open`, or the thread does not hold it THE SYSTEM SHALL
leave the request row as it is.
Proves: Unproven (unit test: vam-orchestrator::spaces::tests::continuing_a_request_thread_leaves_an_ended_request)
Status: met

**AC-R303** WHEN a run starts in a thread holding an `open` request whose recipient is the run's
owner, the run is not an App's run, the run's agent version is a release that has no `ask` rule on
`builtin:request_reply`, and the latest release of the same agent is newer than the pin and has one THE SYSTEM SHALL
start that run on the latest release. A message queued to such a run starts the same way.
Proves: Unproven (unit test: vam-orchestrator::request_reply::tests::a_request_thread_runs_on_the_release_that_can_reply)
Status: met

**AC-R304** WHEN any condition of AC-R303 is not met (another thread, an ended request, someone
else's request, a draft pin, a pin that already offers the reply, or no release that offers it)
THE SYSTEM SHALL keep the Space's pinned version, as today.
Proves: Unproven (unit test: vam-orchestrator::request_reply::tests::other_runs_keep_the_space_pin)
Status: met

**AC-R305** WHEN AC-R303 lifts a run's version THE SYSTEM SHALL NOT change the Space's pinned
version or the version any other thread runs on.
Proves: Unproven (unit test: vam-orchestrator::request_reply::tests::a_request_thread_runs_on_the_release_that_can_reply)
Status: met
