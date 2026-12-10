---
feature: Task board
code: TB
lane: task-board (branch feat/task-board)
phase: TB4
status: verified
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation; Roshan confirmed in thread 2026-12-10 03:53Z
design: design/task-board.md (§2 sequence, §9 GET /v1/stream, §10, §11 rows 3 and 7, §5 TB4; questions 4, 5 and 6)
depends_on: [TB1]
tracker: .cursor/workstreams/task-board.md
new_routes:
  - GET /v1/stream (approved T5, Roshan 2026-12-09)
changed_routes: []
locked_decisions_relied_on:
  - T5 (Roshan 2026-12-09): one resumable SSE stream, first cut; polling stays as fall-back
  - Telemetry decision T13: WAL cursor replay from the outbox sequence (the gRPC telemetry stream already does it)
  - Run read visibility rules: a person sees only the runs they may read today
---

# TB4: Live stream

Notes: read against VAM main `0ae71a9`. Every stored event has a global sequence
(`workflow_outbox.sequence`); the app already reads run events after N. `telemetry_stream.rs`
replays from the store and then follows `BroadcastEventBus` for gRPC; this phase gives the same
pattern an HTTP door. The app authenticates with a bearer token (`apiClient.ts:402`), so it reads
the stream with `fetch` streaming, not `EventSource`.

## Intent

A signed-in app opens one stream and gets every stored event of the person's runs as it happens,
plus a hint when their notifications change. A dropped connection resumes from the last id it saw.
Nothing about stored events or REST reads changes; polling keeps working.

## Out of scope

- `reply.delta` reply chunks (second cut); App keys and the SDK; phone push.
- Writing through the stream: steer, stop and questions stay POST routes.
- A new event store or any change to event payloads.

## Allowed routes

`GET /v1/stream` (new, `openapi.yaml` gains it). No other route.

## Requirements

**TB-R39.** WHEN `GET /v1/stream` is called with a user token holding `runs:write` THE SYSTEM SHALL answer 200 `text/event-stream` with `Cache-Control: no-cache`; without auth 401; without the scope 403; with an App key 403 `app_keys_not_supported`.
Scenario: `the-app-stream-carries-a-runs-events-live` (new); unit test `stream_refuses_app_keys` (new)
Status: met

**TB-R40.** WHEN an outbox event is stored for a run the caller may read (by the same rule as `GET /v1/runs/{id}/events`) THE SYSTEM SHALL send it as one SSE event with `id` = its outbox sequence, `event` = its type, and `data` = `{"runId": ..., "payload": <stored payload>}`; events of other people's runs are never sent.
Scenario: `the-app-stream-carries-a-runs-events-live` (new), `a-stream-never-shows-another-persons-run` (new)
Status: met

**TB-R41.** WHEN the request carries `Last-Event-ID` or `?after=<seq>` (the header wins) THE SYSTEM SHALL first send, in sequence order, the caller's stored events after that sequence, then live events, with no gap and no duplicate across the switch.
Scenario: `a-dropped-stream-resumes-without-missing-events` (new); unit test `replay_then_live_has_no_gap` (new)
Status: met

**TB-R42.** WHEN the replay would hold more than 1,000 events or start before events older than 24 h THE SYSTEM SHALL send one `stream.reset` event (`data` `{"latest": <seq>}`) instead of the replay, then live events.
Unit test: `old_cursor_gets_reset` (new)
Status: met

**TB-R43.** WHEN one of the caller's notifications is created, read or acted on THE SYSTEM SHALL send a live-only `notifications.changed` event with no id and `data` `{}`; it is never replayed.
Unit test: `notification_hint_is_live_only` (new)
Status: met

**TB-R44.** WHILE a stream is open THE SYSTEM SHALL send an SSE comment line every 20 s.
Unit test: `heartbeat_every_20s` (new, paused clock)
Status: met

**TB-R45.** WHEN a person opens a 5th stream THE SYSTEM SHALL close their oldest open stream; a token that expires or is revoked SHALL end its stream at the next event or heartbeat.
Unit tests: `fifth_stream_closes_oldest`, `revoked_token_ends_stream` (new)
Status: met

**TB-R46.** WHEN a slow client falls more than 1,000 live events behind THE SYSTEM SHALL send `stream.reset` and drop the backlog rather than buffer without bound.
Unit test: `slow_client_gets_reset` (new)
Status: met

**TB-R47.** WHEN TB4 ships THE SYSTEM SHALL document the stream (`openapi.yaml`, a client page with a `fetch` reading example and the polling fall-back).
Check: docs CI
Status: met

## Scenarios (new)

- `the-app-stream-carries-a-runs-events-live`: open stream, start a run, see `plan.snapshot` and run end with ids.
- `a-dropped-stream-resumes-without-missing-events`: close mid-run, reopen with `Last-Event-ID`, get the missed events once.
- `a-stream-never-shows-another-persons-run`: two members; each stream sees only its own run.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | TB-R39 | A | coordinator | | No `runs:read` scope exists. The route needs the scope a run read needs today (`runs:write`, as `GET /v1/runs/{id}/events`), and the App-key refusal is 403 with a message starting `app_keys_not_supported:`. |
| 2026-12-10 | TB-R40 | A | coordinator | | A run of a shared App is never sent, even to the owner who may read it over REST: those runs belong to the App's end users. Narrows the rule, never widens it. |
| 2026-12-10 | TB-R41, TB-R42 | A | coordinator | | The stream has one read path (resume and live share a cursor), so no gap or duplicate is possible. A cursor beyond the end of the outbox is answered with `stream.reset`. `stream.reset` carries `id` = `latest`. Event age comes from a new `workflow_outbox.emitted_at` column (set by a trigger); rows older than the column read as old. |
| 2026-12-10 | TB-R46 | A | coordinator | | The feed is pulled by the connection, so a slow client costs no memory; the check runs when it reads again and drops the backlog with one reset. |
| 2026-12-10 | TB-R40 | A | coordinator | | A run is placed (its App and Space stamped) before its first event is stored, so the events a shared App's run starts with are never read as a person's own. The start path stamps right after the run row is written, before `model.resolved`. |
| 2026-12-10 | TB-R42 | A | coordinator | | The first read of a resume looks at the outbox in slices of at most 5,000 sequences, one store lock per slice, so a fresh `after=0` never holds the store while it scans a long outbox. The answer (replay or `stream.reset`) is the same as one whole scan. |
| 2026-12-10 | TB-R45 | A | coordinator | | The token is checked again before each frame is sent, queued frames included, not only when frames are read from the outbox: a revoked, expired, narrowed or re-owned token sends nothing more. |

No class B change.
