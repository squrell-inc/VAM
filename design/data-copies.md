# A copy elsewhere: design

Part 2 of the [data layer scope](https://claude.ai/artifact/EYaJ99MsUxWMw3BsYrTra7). It builds on [Part 1, safe data](https://claude.ai/artifact/GaqZKrjPmamacFXwAtWtUy). VAM's code was read, not run. The idea was tested with a small prototype (section 3). Nothing is built yet.

**Approved on 24 December 2026 by the coordinator, under Roshan's delegation of the same evening,** with yes to all five questions. The choices in section 9 were made by the coordinator, not by Roshan, so he can still change them.

> **For Roshan to look at before the release:** choice 3 (one key opens every app's data) and choice 5 (people's scrambled passwords are in the copies).

## 1. What it solves

Part 1 protects an app's data from mistakes, but everything is still on one machine. If that machine is lost, every app is lost. After this part, VAM sends encrypted copies to storage your company owns, a few minutes after each change. An empty machine can bring back the apps, their data, their owners and the people.

## 2. How it works

```mermaid
flowchart TD
  K["Admin makes a recovery key<br/>on their own computer"] --> PM["The key goes into the company's<br/>password manager. VAM never gets it"]
  K --> HALF["VAM gets only the half that locks"]
  HALF --> ON["Copies are on"]
  PRESS["Someone presses a button"] --> V["New version in the history file (Part 1)"]
  V --> W["Every 5 minutes: what is new?"]
  ON --> W
  W --> LOCK["Lock the new blocks with VAM's half"]
  LOCK --> SEND{"Send to the company's storage"}
  SEND -->|"sent"| LIST["Update the app's list of pieces, always last"]
  LIST --> SAFE["Copied"]
  SEND -->|"failed"| R["Try again, less and less often"]
  R --> SEND
  R -->|"failing for 1 hour"| N["Notice to admins: copies have stopped"]
  LOST["The machine is lost"] --> NEW["Empty machine: restore command<br/>and the recovery key"]
  PM --> NEW
  SAFE -.-> NEW
  NEW --> BACK["Apps, data, owners and people are back"]
```

**Making a copy:**

```mermaid
sequenceDiagram
  participant H as History file
  participant VAM
  participant S as Company storage
  VAM->>H: Anything after version 128?
  H-->>VAM: Versions 129 to 134, 31 changed blocks
  VAM->>VAM: Lock them, compute checksums
  VAM->>S: Store the piece under a new name
  S-->>VAM: Stored
  VAM->>S: Replace this app's list: now up to 134
  Note over VAM,S: Cut off before this step? The old list still works
```

**Bringing everything back:**

```mermaid
sequenceDiagram
  participant Admin
  participant New as New machine
  participant S as Company storage
  Admin->>New: vam node restore
  New->>Admin: Storage address, password and recovery key?
  Admin-->>New: Typed in, never saved in the command history
  New->>S: Read the lists and the pieces
  New->>New: Unlock, check every checksum, rebuild every app
  New-->>Admin: 14 apps, 9 people, newest change 19:42. Missing: 2 passwords, 1 image
  Admin->>New: Start VAM
```

**The state of copying:**

```mermaid
stateDiagram-v2
  [*] --> Off
  Off --> Working: storage and key set, and a test worked
  Working --> Failing: a copy could not be sent
  Failing --> Working: a later try worked
  Failing --> Stopped: 1 hour without success
  Stopped --> Working: a later try worked
  Working --> Off: an admin turns it off
  Working --> TakenOver: another machine was restored from these copies
```

## 3. Data

**What is on the storage.** Every piece is locked. Someone with only the storage password sees random names, sizes and times.

| Piece | Holds |
|---|---|
| One list per app | The app, its owner, the people allowed to see it, its published version, and which pieces to read. It is replaced in one step |
| Pieces per app | A full copy of the history, then small pieces with only what is new. Once a day, if old versions went, a new full copy replaces them all |
| The app's files | The published page, buttons and logic |
| The app's agent | One entry: name, version and who may use it. **The buttons can't run without it** (choice 2) |
| People | Name, sign-in name, role, whether they are active, and their password in the scrambled form VAM keeps |

**New in VAM's database:**

| Where | Holds |
|---|---|
| Table `data_copies`, one row per app | How far it is copied, which pieces, last success, last error, or "to be deleted" |
| Node settings | Storage address, bucket, region, folder, the names of the two stored passwords, VAM's half of the key, and on or off |
| VAM's secret store | The storage password, and a check code |

**The key.** It uses `age`, an open standard for locked files. VAM holds only the half that locks, so a stolen VAM machine can't open old copies. The check code is made from the recovery key. With it, the restore refuses a list that VAM didn't write.

**Measured with the prototype** (three apps, a pretend S3 storage on the same computer):

| Test | Result |
|---|---|
| Stop the sender 60 times at random moments, 17 of them in the middle of a copy | Nothing lost |
| Rebuild in an empty folder from the copies and the key alone | 150 of 150 versions exact, 111,406 newest rows equal |
| Delete a row, then let its old versions go | 0 pieces still hold it |
| Wrong key, or a forged list | Both refused |
| Time to lock 200 MB | 0.4 s |

Not tested: real Amazon or Cloudflare storage, a real machine, a slow network.

**Cost.** 100 apps with 32 MB of history each are about 3.2 GB. On Cloudflare R2 that is about 5 US cents a month at [today's price](https://developers.cloudflare.com/r2/pricing/), and it fits in the free 10 GB.

## 4. Interfaces

**Commands**

| Command | What it does |
|---|---|
| `vam node copies new-key` | Makes the recovery key on the admin's own computer and shows it once. Asks for its last 6 characters, to be sure it was saved. Sends VAM only its half |
| `vam node copies set` and `show` | The storage settings, and how copying is going |
| `vam node restore` | On an empty machine: brings everything back |
| `vam node restore --check` | A rehearsal on any machine: reads and compares everything, then throws it away. Changes nothing (choice 4) |

**Route** (new, choice 1): `/v1/node/copies`. It works like today's `/v1/node/notify`.

| Method | Who | Answer | Errors |
|---|---|---|---|
| `GET` | Operator and org admins | On or off, state, last copy, number of apps waiting, last error. Org admins don't see the storage address | 403 |
| `PUT` | Operator only | Saved, after a test: VAM writes, reads and deletes a small file | 400 not https, or a named password is missing; 409 `copies_key_missing`; 422 `copies_test_failed` with the storage's reason |

**Notice:** `copies.stopped`, to the operator and org admins, after 1 hour without success and then once a day.

**Tools for agents:** none.

**In Squrell App,** a "Copies" card in the admin settings: the state in plain words ("Last copy 3 minutes ago, 14 apps"), and the storage form for the operator. The key is made with the command, because it must never pass through a server.

**New building blocks in VAM:** the libraries `age` for locking and `rusty-s3` for signing storage requests. Both have licences that VAM's rules already allow.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Who can open the copies | Only someone with **both** the recovery key and the storage. Not Squrell, not the storage company |
| That person can read every app's data | True for any backup. Part 1 says that an admin can't see the data, so this is an exception (choice 3). Keep the key with two trusted people |
| Who sets it up | The operator, because the settings decide where all data goes |
| The storage password | Stays in VAM's secret store. VAM never gives it to an agent, tool or app, and names starting with `copies/` are refused there |
| The network | Only https, only to the address the operator set, and VAM doesn't follow redirects |
| Record | Turning on or off, a new key, a new address and a restore go to the audit log |
| Not in the copies | Chats, workspace files, connections, stored passwords, API keys and share-page statistics |

### Deleted data in the copies

| What happens | In the copies |
|---|---|
| You delete an app or its data | Removed with the next copy, minutes later |
| You delete a row | It goes with the last version that holds it, within 30 days. The daily full copy leaves it out and removes the old pieces |
| The storage can't be reached | VAM keeps trying, and the notice says that deletions are waiting |

**VAM never deletes a copy because an app "is not there".** It only deletes when someone deleted the app. Otherwise a damaged machine could wipe its own backup.

**The storage must not keep old files itself.** Amazon S3 can do this ("versioning"), and deleted data would then stay. Cloudflare R2 can't. The guide says to leave it off, and VAM warns if it can see that it is on.

## 6. Failure paths

| What happens | Result |
|---|---|
| Storage down, or its password expired | Apps keep working. Presses never wait for a copy. VAM tries again and tells the admins |
| VAM stops in the middle of a copy | The old list still works. Leftover pieces go with the next full copy |
| The machine is lost | You lose what was changed since the last copy, normally about 5 minutes |
| The recovery key is lost, but VAM still runs | Make a new key. VAM sends everything again and then removes the old copies |
| The recovery key **and** the machine are lost | **The data is gone. Nobody can help, including Squrell.** The command and the guide say this clearly |
| Restore is cut off | Run it again. VAM doesn't start with half of the data |
| A piece is missing or damaged | That app is named and brought back up to its last good version. The other apps come back fully |
| The new machine isn't empty | Refused. Nothing is overwritten |
| The old machine comes back after a restore | It sees that another machine took over, stops copying and tells the admins. The new machine uses its own folder, so they can't mix |
| The new machine has an older VAM | Refused, with the version to install |

**After a restore,** people sign in with the password they had. The admin gets a new admin key. Some things need a hand, and the command lists them: stored passwords, connections, and machine images that this machine doesn't have. Agents need to be installed again before you can chat with them, but the apps work without that.

## 7. What it changes in existing designs

| Existing piece | Change | |
|---|---|---|
| History file (Part 1) | Builds on: read only, no change to its format | |
| Daily cleanup (Part 1, DS4) | Extends: also cleans the copies | In the scope |
| "The local disk is the only place" (storage docs) | Extends: app data gets a second place | In the scope |
| "An admin can't see the data" (Part 1) | **Deviates** for the person with the recovery key and the storage | Choice 3, made by the coordinator |
| Agents are not backed up (scope) | **Deviates a little:** one entry per agent that has an app | Choice 2, made by the coordinator |
| Node settings, secret store, notices | Builds on: same pattern as the Slack notices | |

## 8. Phases

Same lane, `feat/data-sets`. The numbers go on from Part 1.

1. **DS6, sending copies:** the key, the settings, the route, sending, deleting, and the notice. Size M. After DS2 and DS4.
2. **DS7, bringing back:** the restore command and the rehearsal, proven on an empty machine by comparing every row. Size M. After DS6.
3. **DS8, Squrell App:** the Copies card. Size S. Can start with DS6's route shape.

The spec for DS6 is written once DS2 has settled. Team apps can be released only after DS7.

**Later, tracked:** chats, files and agents in the same storage. Repairing one damaged app from its copy on a running machine. Copies that even a broken-into machine can't delete.

## 9. Decided by the coordinator, Roshan can change it

These are new since the scope. Each has a yes from the coordinator, for Roshan:

1. **May VAM get one new route, `/v1/node/copies`?** Decided: yes. The scope has the settings but didn't name a route.
2. **May each copy carry one entry about the app's agent?** Decided: yes. Without it, restored apps can be looked at, but no button works until the agent is installed again.
3. **For Roshan to look at before the release.** **Is it fine that the recovery key together with the storage opens every app's data?** Decided: yes. Any backup that can be restored works like this. The command says it when it makes the key.
4. **May the restore command have a rehearsal, `--check`?** Decided: yes. A backup that nobody ever tried is not a backup.
5. **For Roshan to look at before the release.** **May the copies hold people's scrambled passwords?** Decided: yes, because they are locked like everything else. Otherwise everybody needs a new password after a restore.

**Needed from Roshan before the release:** a small test bucket on Amazon S3 or Cloudflare R2, for one real run before the release. Until then we test with a pretend storage.

## 10. Next

The design is on the lane `feat/data-sets` as `design/data-copies.md`. Part 3, ask the data, gets its own page.
