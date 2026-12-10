---
title: Live event stream
status: shipped
proves:
  - the-app-stream-carries-a-runs-events-live
  - a-dropped-stream-resumes-without-missing-events
  - a-stream-never-shows-another-persons-run
  - crates/vam-orchestrator/src/stream/tests.rs::replay_then_live_has_no_gap
  - crates/vam-orchestrator/src/stream/tests.rs::a_person_never_gets_another_persons_events_or_a_shared_apps
  - crates/vam-orchestrator/tests/stream_api_tests.rs::stream_refuses_app_keys
description: GET /v1/stream, the signed-in app's one resumable server-sent event stream of a person's own runs, with a fetch reading example and the polling fall-back.
---

`GET /v1/stream` is one long-lived [server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html) connection for a signed-in app. It pushes every stored event of the person's own runs as it happens (run state, `inbox.*`, `plan.snapshot`, `plan.step`, approvals and question cards: whatever `GET /v1/runs/{id}/events` returns), plus a hint when their notifications change. Nothing about stored events or the REST reads changes; polling keeps working.

## Who may open it

- A **user token**: a login session or a personal key, holding the scope that reads runs (`runs:write`, the same one `GET /v1/runs/{id}/events` needs). No token is 401, a token without the scope is 403.
- An **App key** is refused with 403 `app_keys_not_supported`.
- The bearer goes in the `Authorization` header. A browser `EventSource` cannot send it, so read the stream with `fetch`.

The stream carries the caller's own runs and nothing else: a run another person owns is never sent, and a run of a shared App is not sent either (those belong to the App's end users). The caller is the authenticated token's person, never a value in the request.

## What arrives

Every message is one of these. Set `Accept: text/event-stream`; the answer is `200` with `Content-Type: text/event-stream` and `Cache-Control: no-cache`.

| Message | `id` | `event` | `data` |
|---|---|---|---|
| A stored event of the caller's run | the event's outbox sequence (the `sequence` the events read returns) | its type, such as `vam.v1.plan.snapshot` | `{"runId": "<run urn>", "payload": <stored payload>}`; the payload is parsed JSON when it is JSON, otherwise one string |
| A notification of the caller's changed (created, read, acted on) | none | `notifications.changed` | `{}`; live only, never replayed |
| The replay or backlog was too long | the newest sequence | `stream.reset` | `{"latest": <seq>}` |
| Heartbeat | | | a comment line, `: keep-alive`, every 20 s |

On `notifications.changed` (and after every reconnect) re-read `GET /v1/notifications/summary`.

## Resuming

Send `Last-Event-ID: <last id you saw>` (a browser sends it on its own; a `fetch` client sets it), or `?after=<seq>`. The header wins when both are present. The stream first sends the caller's stored events after that sequence, in order, then live events, each exactly once. With no cursor it carries live events only.

A resume is answered with one `stream.reset` instead of the replay when more than 1,000 events are waiting, when the first of them is older than 24 hours, or when the cursor is beyond the end of the outbox. On `stream.reset` reload the run and notification state with REST, then keep reading: live events follow from `latest`. A client that reads so slowly that more than 1,000 events pile up behind it gets the same message and its backlog is dropped; the server never buffers without bound. A cursor that is not an event id is a 400.

## Limits

- A person holds at most 4 open streams; opening a fifth closes the oldest.
- A token that expires or is revoked ends its stream at the next event or heartbeat.
- A node restart drops every stream; clients reconnect with their last id.

## Reading it with `fetch`

```ts
async function readStream(token: string, lastId: string | null, onEvent: (e: StreamEvent) => void) {
  const res = await fetch(`${base}/v1/stream`, {
    headers: {
      Authorization: `Bearer ${token}`,
      Accept: "text/event-stream",
      ...(lastId ? { "Last-Event-ID": lastId } : {}),
    },
  });
  if (!res.ok || !res.body) throw new Error(`stream ${res.status}`);
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buf = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return; // reconnect with the last id you saw
    buf += value;
    let end;
    while ((end = buf.indexOf("\n\n")) >= 0) {
      const frame = buf.slice(0, end);
      buf = buf.slice(end + 2);
      const ev: StreamEvent = { id: null, event: "message", data: "" };
      for (const line of frame.split("\n")) {
        if (line.startsWith(":")) continue; // heartbeat
        const [k, ...rest] = line.split(":");
        const v = rest.join(":").replace(/^ /, "");
        if (k === "id") ev.id = v;
        else if (k === "event") ev.event = v;
        else if (k === "data") ev.data += v;
      }
      if (ev.id) lastId = ev.id;
      onEvent(ev);
    }
  }
}
```

Reconnect when the body ends or errors, after a short delay that grows (and resets after a good read), sending the last `id` you saw. On a `401`, sign in again; on a `403`, do not retry.

## Polling fall-back

When the stream cannot open (a proxy that buffers, an old node, a refusal), poll instead; both doors read the same events:

- `GET /v1/runs/{urn}/events?after=<seq>` for a run you are watching.
- `GET /v1/notifications/summary` about every 60 seconds.

Use the stream when it is open and fall back to polling only while it is not.
