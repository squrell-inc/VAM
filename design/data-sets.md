# Safe data for apps: design

Part 1 of the [data layer scope](https://claude.ai/artifact/EYaJ99MsUxWMw3BsYrTra7). Read against VAM main `51058d0` and Squrell App main `c374a85`, with the unreleased app repairs. VAM's code was read, not run. The new way of storing versions was tested with a small prototype (section 3). Nothing is built yet.

**Approved on 24 December 2026 by the coordinator, under Roshan's delegation of the same evening,** with yes to all five questions. The choices in section 9 were made by the coordinator, not by Roshan, so he can still change them.

## 1. What it solves

Today an app's data is a file inside a workspace. Nobody can see its earlier versions, the disk fills up, and it disappears with the workspace. After this part, each app's data has an owner and a 30-day history. You can go back to an earlier version, and deleted data is really deleted.

## 2. How it works

App data moves out of the workspace's saved files into its own **history file**, one per app. VAM puts the data folder into the machine when it starts, and takes a new version after each press. The app's code sees the same folder as today.

```mermaid
flowchart TD
  P["You press a button"] --> M["VAM starts the machine with<br/>the newest version of the data"]
  M --> L["The app's logic changes its file"]
  L --> F["The machine holds still for a moment"]
  F --> C{"Did anything change?"}
  C -->|"no"| SAVED["Saved"]
  C -->|"yes"| W{"Write the changed blocks<br/>and force them to disk"}
  W -->|"done"| SAVED
  W -->|"failed"| BAD["Not saved safely yet.<br/>The owner gets a notice"]
  BAD --> AGAIN["The next press, or a normal stop, tries again"]
  AGAIN --> W
  H["Owner opens History"] --> S["Looks at an earlier version"]
  S --> G["Go back"]
  G --> E["VAM stops the app's machine"]
  E --> N["The old version is added on top as a new version"]
  N --> SAVED
  D["Once a day: cleanup"] --> T["Thins the history, removes deleted data"]
```

**One press:**

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant VAM
  participant M as App's machine
  participant H as History file
  App->>VAM: Press Add
  VAM->>M: Run the logic
  M->>M: Row added, file held still
  VAM->>H: Add version 128: 9 changed blocks, who and when
  H-->>VAM: On disk
  VAM->>M: Carry on
  VAM-->>App: Done, saved
```

**Going back:**

```mermaid
sequenceDiagram
  participant Owner
  participant VAM
  participant H as History file
  Owner->>VAM: Show the history
  VAM-->>Owner: Versions, with time and who
  Owner->>VAM: Look at version 90
  VAM-->>Owner: The page as it was then, buttons off
  Owner->>VAM: Go back to version 90
  VAM->>VAM: Is an agent working here? If so, refuse
  VAM->>H: Add version 129, same blocks as 90
  VAM-->>Owner: Done. Version 128 is still in the list
```

**The life of an app's data:**

```mermaid
stateDiagram-v2
  [*] --> Safe: app published, or moved in
  Safe --> NotSaved: a version could not be stored
  NotSaved --> Safe: a later try worked
  Safe --> Unreadable: history file damaged
  Unreadable --> Safe: repaired by an admin
  Safe --> Deleted: owner or admin deletes it
  Deleted --> [*]
```

## 3. Data

**New table `data_sets`** in VAM's database, one row per app. Only VAM writes it.

| Field | Type | Meaning |
|---|---|---|
| `data_set_id` | text | Also the name of the history file |
| `page_id` | text, unique | The app |
| `owner_user_id` | text | Taken from the app. The people who may see it are the app's own people |
| `space_id`, `folder` | text | Where VAM puts the data in the machine |
| `state` | `safe`, `not_saved`, `unreadable` | See the picture above |
| `state_reason`, `state_since` | text, time | Why, and since when |
| `created_at` | time | |

**The history file,** `data-sets/<id>.db` on VAM's own disk. It is itself a SQLite file, so writing a version is all or nothing. VAM still never opens the app's own database. It only cuts files into blocks of 4 KB and compares them.

| Table | Holds |
|---|---|
| `version` | Number, time, cause, who, the press it came from, the app version then in use, size |
| `block` | The bytes of each changed block, and its checksum |
| `place` | Which block sits where in which file, from which version on |
| `file` | Size and rights of each file, from which version on |

The cause is one of: press, failed press, agent edit, went back, moved in.

**Measured with the prototype:**

| Test | Today | New |
|---|---|---|
| 500 presses on a 10 MB app | 4.3 GB | 32 MB |
| The same after thinning to one version an hour | never thinned | 16 MB |
| 500 presses on a 1 MB app | 507 MB | 24 MB |
| Storing one version, 10 MB app | not measured alone | 19 ms |
| Storing one version, 206 MB app | not measured alone | 0.4 s |
| Rebuild random old versions and compare | | 220 of 220 exact |
| Rebuild the newest version of a 206 MB app | not measured alone | 0.35 s |
| Kill the writer at a random moment | | 200 of 200 kept the last saved version |

The numbers for today come from the brainstorm's test. Not tested: a real machine, or a power cut. The build repeats the kill test on real machines.

**How long versions stay:** every version for 24 hours, then the last of each hour for 7 days, then the last of each day up to 30 days. The newest version always stays, however old.

## 4. Interfaces

**Routes.** All need the same sign-in as the app's page. App keys are refused, as on the other page routes.

| Route | Who | Answer | Errors |
|---|---|---|---|
| `GET /v1/pages/{id}/data` | Owner | State, size, and versions in parts: number, time, cause, who, button, app version | 404 not yours, or no data |
| `GET /v1/pages/{id}?dataVersion=90` | Owner | **Existing route, new option.** The page drawn with that version's data | 404 version gone; 503 with the reason |
| `POST /v1/pages/{id}/data/restore` with `{"version": 90}` | Owner | The new version number | 404 version gone; 409 `app_in_use`; 409 `app_busy`; 503 not saved |
| `DELETE /v1/pages/{id}/data` | Owner or admin | Empty. The app stays and starts with no data | 409 `app_in_use` |
| `DELETE /v1/pages/{id}` | Owner | **Existing route.** Now also deletes the app's data | as today |
| `DELETE /v1/apps/{id}/spaces/{space}` | as today | **Existing route, new option** `appData=keep` or `appData=delete` | 409 `app_data_choice_needed` if the workspace has app data and the option is missing |

The scope planned one more route for "look at one". The existing page route does that job, so it is dropped.

**Between VAM and the machine:** no new message.

**Tools for agents:** none in this part.

**Notice:** `app_data.not_saved`, to the owner, once a day per app at most.

**Node setting:** `VAMD_APP_DATA_HISTORY_MAX_BYTES`, 2 GB per app. Over it, the oldest versions go first, never the newest two (chosen by the coordinator for Roshan, 2026-12-24).

**In Squrell App:**

- After a press: a quiet "Saved", or a clear "Not saved safely yet". Today VAM already reports a failed save, but the app ignores it.
- **History** in the app's menu: versions grouped by day, "Look", then "Go back" with a confirm. Buttons are off while you look at an old version.
- **Delete data** in the same place. The confirm says that it can't be undone.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Who sees the history, looks and goes back | The owner only |
| Who deletes | The owner. An admin can also delete, but can't see the data |
| Agents | Can't list, go back or delete. An agent in your own workspace can still edit the file. That edit becomes a version when its run ends |
| "Saved" | Only after the version is forced to disk. Today VAM doesn't force it, so a power cut could lose a press that said it was saved |
| Record | Every version names who and what caused it. Going back and deleting are also written to VAM's audit log |
| Size of the data | As today: 256 MB and 10,000 files |
| Outside the machine | Nothing leaves it in this part. The history file is as well protected as VAM's other files, and is not encrypted. Copies sent elsewhere will be (Part 2) |

### What "deleted" means

| You do this | Gone at once | Gone after the daily cleanup | Gone within 30 days |
|---|---|---|---|
| Delete data, or the app | The history file, the last page picture, stored answers | Disk images and cached files with that data | Leftovers in saved work of failed runs |
| Delete a row in the app | It leaves the app | | It leaves the history |
| Delete a workspace and its app data | The same as the first row, plus chats and files | Its pieces in the shared store, and its disk images | Leftovers in saved work of failed runs |

I found three places in the code that nothing cleans today: the shared store, the disk images VAM keeps per workspace, and the saved work of failed runs.

**The cleanup must not remove too much.** The shared store also holds records of runs, such as receipts' evidence. The cleanup function that exists today, but is never started, would delete them. So the new cleanup looks only at pieces that a deleted workspace or old app data used. It removes a piece when nothing else uses it on two days in a row.

### When a workspace goes

| What happens | Chats and other files | Apps with data |
|---|---|---|
| A shared agent's workspace is idle for 30 days | Deleted, as today | **Stay and keep working.** The workspace is emptied, not removed |
| A shared agent is switched off, after 30 days | Deleted, as today | Stay, for looking only |
| Someone deletes the workspace | Deleted | They must say: keep or delete |

This needs no separate place for "data without an app". The app keeps its address, and your pins still work.

## 6. Failure paths

| What happens | Result |
|---|---|
| Disk full while storing | The press worked but says "Not saved safely yet". The last good version stays |
| The machine or VAM crashes | The next start uses the newest version. Only a press that never said "Saved" can be lost |
| An agent's run is stopped | Its other files roll back as today. App data keeps its newest version |
| Go back while an agent works in the workspace, or its run is paused | Refused: "Try again when the agent has finished". Otherwise the run could bring the newer data back |
| Go back while someone presses | Waits for that press to finish |
| VAM stops in the middle of going back | Either it happened or it didn't. Nothing in between |
| The app changed since that version | You see a warning. Going back changes the data, not the app |
| The history file is damaged | Presses are refused with the reason. **VAM never starts the app with empty data.** Agents can still work in the workspace, but nothing is saved over the data |
| An old answer is still stored | Going back or deleting clears it, so a page never shows data from before |
| A background agent works on a copy | The copy gets today's data. "Apply" never brings its test data into your app |

## 7. What it changes in existing designs

| Existing piece | Change | |
|---|---|---|
| Copy after every press | Extends: into the history file | In the scope |
| App data is deleted with its workspace | Deviates | In the scope, choice 3 |
| A workspace's saved files include app data | **Deviates.** They no longer do. The Files panel still shows the data folder, but you can't upload into it | Choice 1, made by the coordinator |
| Deleting a workspace through the API erases everything | **Deviates.** With app data, the caller must choose | Choice 2, made by the coordinator |
| Saved work of failed runs is never removed | **Deviates.** Removed after 30 days | Choice 3, made by the coordinator |
| Crash recovery and the short hold during saving | Used as is | |
| Going back to an older version of an app | Not here. It comes with team apps | |
| The guide's step that deletes the database | Agents' `try_app` replaces it (apps Part 1, UA3), so nothing to do here. If this lane is released first, it takes a one-line fix | |

**Moving today's apps over.** VAM does it by itself, the first time a workspace starts or in the daily job. The current data becomes version 1. Older copies aren't listed. They stay on disk for 30 days, then go.

**The move is the riskiest step, so DS2 must prove two things:**

- A move that is cut off at any moment loses nothing. The next start sees that it didn't finish and does it again.
- The old copy stays untouched until version 1 is safely on disk and matches it, file by file.

**No way back to an older VAM.** An older VAM would show apps with the data from before the move. The release note must say so, and Roshan hears it before any release.

**Unreleased lanes it needs:** `fix/app-repairs` and `fix/chat-order`, because both change how apps are published and opened. I tried the merge: small conflicts in the app guide and `page_publish.rs`, the same ones the apps lane is solving. It doesn't need `feat/always-allow` or the models lane.

## 8. Phases

Lane `feat/data-sets`, in both repos. Requirement ids start with DS.

1. **DS1, the history file:** store, rebuild and thin versions, with the kill test. Nothing visible changes. Size M. Needs nothing.
2. **DS2, data moves in:** the register, today's apps move over, and every start, press, stop and background copy uses the history. It proves that a cut-off move loses nothing. Size L. After DS1.
3. **DS3, history and going back:** the routes to list, look, go back and delete, and the "not saved" notice. Size M. After DS2.
4. **DS4, cleanup:** daily thinning, real deletion, and apps that stay when a workspace goes. Size M. After DS2, beside DS3.
5. **DS5, Squrell App:** Saved or not saved, History, go back, delete. Size M. Can start with DS3's route shapes.

**Later, tracked:** a list of all app data for admins, passing data on when a person leaves, going back for single rows, and removing pieces of workspaces deleted before this release.

## 9. Decided by the coordinator, Roshan can change it

These are new since the scope. Each has a yes from the coordinator, for Roshan:

1. **May app data leave the workspace's saved files?** Decided: yes. Otherwise each stop of the app writes a full copy that can't be thinned or deleted. The cost: no uploads into the data folder, and no way back to an older VAM.
2. **Must a program that deletes a workspace say what happens to app data?** Decided: yes. Silently keeping it breaks a promise to erase, and silently deleting it breaks choice 3 of the scope. A program that doesn't say gets a clear error, only when there is app data.
3. **May saved work of failed runs be removed after 30 days?** Decided: yes. Today it stays forever, so deleted data could survive there.
4. **Does deleting an app delete its data?** Decided: yes, and the confirm says so.
5. **Is a limit of 2 GB of history per app fine?** Decided: yes. In our test, 500 presses used 32 MB.

## 10. Next

The design is on the lane `feat/data-sets` as `design/data-sets.md`. The spec for DS1 comes next. Part 2, a copy elsewhere, gets its own page.
