---
title: Space upgrade
status: shipped
proves:
  - space-shows-a-newer-released-version
  - owner-moves-a-space-to-the-latest-version-and-the-next-run-uses-it
  - space-upgrade-waits-for-the-live-task
  - space-upgrade-can-be-rolled-back
  - member-cannot-move-another-members-space
  - thread-that-used-a-removed-tool-continues-in-a-new-thread
  - thread-that-never-used-the-removed-tool-keeps-going
  - yanked-version-refuses-new-runs-and-asks-to-upgrade
description: How a Space moves to a newer agent version, goes back, and is told to move off a withdrawn version, with the routes, the refusals and the commands.
---

A Space pins the version of its agent at its first run and keeps it. When the agent gets a better release, the Space does not move by itself. Its owner moves it with one call, and can go back.

## What a Space shows

`GET /v1/spaces/{id}` and `GET /v1/spaces` carry the version of the Space:

| Field | Meaning |
|---|---|
| `agentVersion` | The pinned version (`1.2.0`, or `1.0.0-draft`). Empty before the first run. |
| `previousAgentVersion` | The pin before the last change, for a rollback. |
| `latestVersion` | The newest released version that was not withdrawn and that you may run. Empty for a draft pin. |
| `updateAvailable` | `latestVersion` is newer than `agentVersion`. |
| `pinnedVersionYanked` | The publisher withdrew the pinned version. |

The Space row is the authority for the pin. A Space made before this feature takes the version its `workspace.json` holds the first time it is read, so every existing Space keeps its version. `workspace.json` then holds the version last run in the Space, and the host moves it at the next session start.

## Moving a Space

`POST /v1/spaces/{id}/agent-version` with an `Idempotency-Key` and one of:

- `{ "version": "1.3.0" }` or `{ "version": "latest" }`
- `{ "rollback": true }`, which swaps the current and previous versions.

| Check | Refusal |
|---|---|
| The caller owns the Space. | 404, the text of a missing Space. |
| The Space has run, and the version is for its agent. | 400 |
| The version is released, or the caller's own draft, and the caller may run the agent. | 404 as a missing version; 403 `agent_access_required`. |
| The version was not withdrawn. | 409 with a `VERSION_STALE` denial. |
| No task holds the Space and no run is starting on it. | 409 `space_busy: run '<id>'`, a `SPACE_BUSY` denial whose fix is `STOP_RUN` on that run. |

The busy check and the write run while no run start is in progress on the Space, and a run start waits for them. A Space is never moved while a run is being admitted. A retry with the same `Idempotency-Key` answers with the Space as it is.

A move writes the audit record `vam.v1.space.agent_version_changed` and an `agent.updated` notification to the owner, so a second app window refreshes. The answer is the Space, with `threadsStartingFresh` when threads are affected.

## Threads after a move

The host marks only the threads the move can hurt. It records the permission targets each thread's runs called, and when a move changes only the agent's skill refs it compares the skill tools of the two versions (name and a digest of the whole tool definition). A live thread is marked when it called a skill tool the new version removed or changed. A thread that never used one keeps going in the same thread.

Two cases still mark every live thread: a change to the overlay, and a version the host cannot read. A thread with no record of any call is marked too, since the host cannot say what it used. A marked thread's next message continues in one new thread linked by `parentThread`. The old thread stays, with `freshStart` and `continuedBy`. Its log is never rewritten. A rollback clears the marks. No conversation is carried into the new thread. The new thread keeps the origin of the thread it continues.

## Withdrawing a version

`POST /v1/agents/{urn}/versions/{version}/yank` with `{ "reason": "..." }` withdraws a released version. It takes the same rights as a release (the publisher, the agent's admins, org admins). A draft cannot be withdrawn.

A new run on a withdrawn version is refused 409 with a `VERSION_STALE` denial. When a newer release exists, its fix is `SET_SPACE_VERSION` to that version, with the route above. Without one, the fix is for the publisher to release a new version. A session already running on the version finishes. The latest-release lookup skips withdrawn versions.

## Commands

```bash
vam space show <space>                      # agent, pinned, previous and latest version
vam space upgrade <space>                   # to the latest release
vam space upgrade <space> --to 1.3.0
vam space upgrade <space> --rollback
```
