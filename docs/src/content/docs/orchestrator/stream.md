---
title: Live event stream
status: shipped
proves:
  - the-app-stream-carries-a-runs-events-live
  - a-dropped-stream-resumes-without-missing-events
  - a-stream-never-shows-another-persons-run
  - an-answer-arrives-live-while-it-is-written
  - text-before-a-tool-call-arrives-before-the-tool-step
  - a-reopened-stream-gets-the-answer-from-its-beginning
  - a-helper-agents-text-is-not-live
  - job-steps-and-reasoning-are-never-live
  - a-stored-secret-in-a-live-answer-is-masked
  - a-tool-call-written-as-text-runs-and-stays-hidden
  - crates/vam-orchestrator/src/stream/tests.rs::replay_then_live_has_no_gap
  - crates/vam-orchestrator/src/stream/tests.rs::a_person_never_gets_another_persons_events_or_a_shared_apps
  - crates/vam-orchestrator/tests/stream_api_tests.rs::stream_refuses_app_keys
description: GET /v1/stream, the signed-in app's one resumable server-sent event stream of a person's own runs, with a fetch reading example and the polling fall-back.
---

`GET /v1/stream` is one long-lived [server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html) connection for a signed-in app. It pushes every stored event of the person's own runs as it happens (run state, `inbox.*`, `plan.snapshot`, `plan.step`, approvals and question cards: whatever `GET /v1/runs/{id}/events` returns), the words of an answer while the model writes it, and a hint when their notifications change. Nothing about stored events or the REST reads changes; polling keeps working.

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
| New words of an answer being written | none | `reply.delta` | `{"runId": "<run urn>", "payload": {"reply": <n>, "at": <n>, "text": "<words>"}}`; live only, see below |
| The replay or backlog was too long | the newest sequence | `stream.reset` | `{"latest": <seq>}` |
| Heartbeat | | | a comment line, `: keep-alive`, every 20 s |

On `notifications.changed` (and after every reconnect) re-read `GET /v1/notifications/summary`.

## Live answer text

While the model writes the main answer of a chat run that you started, the stream sends the new words about every 250 ms as `reply.delta`. A **reply** is the answer to one model request. A run with tool calls has several.

- `reply` is a whole number. A later reply of the same run has a larger one.
- `at` is the number of UTF-16 code units (a JavaScript string's `length`) of that reply's live text before this piece. Append `text` at `at`. A piece with `at` 0 starts the reply again: replace what you hold for it.
- `text` is at most 16 KB. Longer text arrives as several messages.
- The message has no `id`. It does not move your resume point.

On a stream that stays open and keeps up, the last words of a reply arrive before the tool step it asked for. Join pieces by `runId` and `reply`, not by arrival order: a slow stream can get two replies before the step between them.

A new stream, a reconnect and a `stream.reset` send the newest reply of each running run again from `at` 0, and no earlier one. A reconnect may get that text before the stored events it missed.

Live text is for showing only. It is kept in memory, never stored and never replayed. Replace it with the saved answer when that arrives.

**Who gets it.** Only the person who started the run. No live text is sent for helper agents, background jobs, schedules, triggers, reports, colleague requests, card refreshes, shared Apps, job mode steps, summaries, advisor or judge calls, reasoning, or native tool calls.

**Secrets.** Every secret stored for the organisation or for you shows as `***`. If a secret cannot be read, the run sends no more live text. Words that may be the start of a secret wait until it is clear.

**Tool calls written as text.** A JSON object whose first key is `name`, `tool`, `cmd`, `tool_input`, `arguments`, `args` or `parameters` waits until it is complete. If VAM reads it as a tool call, it and the text after it are held until the reply ends, and the call is left out.

**Limits you should know.**

- The last words (up to 250 ms of text) may arrive only with the saved answer, because live text stops when the run ends.
- A reply that fails or is retried just stops. The app should drop its text when the run shows the error, or when a larger `reply` starts.
- A reply sends at most 256 KB. The saved answer is complete.
- A stored secret or address that shares 12 or more characters with a word or link masks that part live, although the saved answer keeps it.
- A tool call written as text whose name comes late may show a little of the call. The stream never takes text back.
- An answer that is JSON with a `name`, such as `{"name": "Asha"}`, can be taken for a tool call and then is not shown live.
- A model that writes its thinking inside the answer text shows it live, as the saved answer does.
- Agents that finish with `task_complete` have no live final answer. Text they write before it is live.
- A node restart loses the live text. The saved answer is not affected.

## Resuming

Send `Last-Event-ID: <last id you saw>` (a browser sends it on its own; a `fetch` client sets it), or `?after=<seq>`. The header wins when both are present. The stream first sends the caller's stored events after that sequence, in order, then live events, each exactly once. With no cursor it carries live events only.

A resume is answered with one `stream.reset` instead of the replay when more than 1,000 events are waiting, when the first of them is older than 24 hours, or when the cursor is beyond the end of the outbox. On `stream.reset` reload the run and notification state with REST, then keep reading: live events follow from `latest`. A client that reads so slowly that more than 1,000 events pile up behind it gets the same message and its backlog is dropped; the server never buffers without bound. A cursor that is not an event id is a 400.

## Limits

- A person holds at most 4 open streams; opening a fifth closes the oldest.
- A token that expires or is revoked ends its stream at the next message or heartbeat.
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

Polling has no live answer text. Use the stream when it is open and fall back to polling only while it is not.
