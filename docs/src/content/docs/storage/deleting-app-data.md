---
title: What "deleted" means for app data
status: shipped
proves:
  - an-app-that-was-deleted-leaves-nothing-on-the-disk
  - deleting-a-workspace-with-app-data-needs-a-choice
  - deleting-a-workspace-and-its-app-data-leaves-nothing-on-the-disk
  - a-workspace-deleted-with-keep-still-runs-its-app
  - an-idle-workspace-with-an-app-is-emptied-and-the-app-still-works
  - a-run-can-still-be-exported-after-its-workspace-was-cleaned
  - a-moved-app-outlives-its-old-workspace
  - deleting-a-moved-app-leaves-nothing-on-the-disk
description: "What goes, when it goes and what stays when an app's data, an app or a workspace is deleted, and how long old versions are kept."
---

App data is what a page app stores when people use it. This page says what happens to it when you delete something. How VAM saves it is in [Turn Commits & Thread Log](/storage/turn-commits/).

## What you can delete

| You delete | What goes at once | What stays |
|---|---|---|
| An app's data | Every version of the data, the app's picture and its stored answers. | The app. It starts empty. |
| An app | The app with all of that. | The workspace. |
| A Space of a shared App with `appData=delete` | Its chats, files and apps, with their data, and [what agents remember for the Space](/hosted/memory/#when-a-space-is-deleted). | The [records of its runs](#what-stays). |
| A Space with `appData=keep` | Everything but its apps that have data. | Those apps with their address, pins, people and history. |

A Space that has an app with data can't be deleted without saying which of the two you mean: VAM answers 409 `app_data_choice_needed`. With the CLI:

```bash
vam apps spaces delete app_01 sp_01 --app-data keep
vam apps spaces delete app_01 sp_01 --app-data delete
```

A Space that is only idle for too long is never deleted with its apps' data. VAM empties it, as `keep` does. After a shared App has been switched off for 30 days its apps are for looking only: a press answers 403 `agent_not_runnable`.

## An app that was shared

The first time you share an app made of files, it moves out of its workspace into a place of its own, with its data and history. From then on, emptying or deleting that workspace doesn't touch the app, and the workspace's choice between `keep` and `delete` isn't about it. Only deleting the app or its data does. The workspace keeps the app's files without its data, and saved copies from before the move are cleaned as described below.

## Old copies

Before app data had its own history file, it was part of the workspace's saved file lists, and disk images and other copies may still hold it. A clean-up runs once a day and removes such copies:

- **Of data that you deleted:** with the first passes that can reach them. A copy that something still needs, such as a run that can be resumed, goes when nothing needs it any more.
- **Others:** after 30 days.

A piece of a file is removed only when no saved file list and no run record names it, and nothing is ever removed because a record of it is missing.

## How long old versions are kept

All versions of the last 24 hours, the last one of each hour for 7 days, the last one of each day for 30 days, and always the newest. A history that is larger than `VAMD_APP_DATA_HISTORY_MAX_BYTES` (2 GiB) loses its oldest versions sooner, but never its newest two.

"30 days" means days that the computer was on. While it is off, nothing gets older, and a wrong date removes nothing early. Because the clean-up runs once a day, it can take up to two days more.

## If deleting fails

- **An app can't be deleted.** VAM answers 503. The Space and the other apps stay as they were. Apps that were deleted before that one stay deleted: `deletedPageIds` names them and `failedPageId` names the one that failed.
- **It is cut off, or fails later.** The answer is 503 with the reason `deleting`. The Space is closed: no run, press, upload or publish. VAM goes on when it starts and at least once an hour, and the same call tries at once.
- **It fails three times.** The owner, the org admins and the operators get one `workspace.removal_stuck` notice a day until it works.

Once a delete has begun, only `appData=delete` finishes it. `keep` answers 409 `app_data_delete_begun`.

## What stays

- **Records of runs.** If an agent printed app data or got it as input, the run's events, receipt and evidence still hold it, also after the app or the Space is deleted.
- **Copies on another storage**, if the operator set them up, lose the data a little later. See [Copies elsewhere](/storage/copies-elsewhere/#when-deleted-data-has-left-the-copies).
- **Chats** that mention the data stay until their workspace is deleted.
- **The disk itself.** The files are gone, but VAM doesn't overwrite the disk where they were. Use an encrypted disk if that matters.
