---
title: Copies elsewhere
status: shipped
proves:
  - copies-open-with-the-recovery-key-alone
  - only-the-operator-sets-up-copies
  - copies-that-fail-the-test-are-refused
  - the-storage-password-never-reaches-an-agent
  - deleted-app-data-leaves-the-copies
  - a-deleted-app-leaves-the-copies
  - copies-catch-up-after-the-storage-was-down
  - copies-never-overwrite-another-machines
  - a-new-recovery-key-replaces-the-copies
  - an-old-machine-stops-copying-after-a-takeover
description: "Send locked copies of every app's data to a storage of your own: setting it up, the recovery key, what is not in the copies, and when deleted data has left them."
---

VAM can send a locked copy of every app's data to a storage that your company owns, a few minutes after each change. The copies are locked with a **recovery key** that VAM never has. If the machine is lost, the storage and the recovery key together hold the data, and [one command brings it back](/storage/when-the-machine-is-lost/).

VAM never deletes or replaces a copy because something is missing, older or damaged on its own disk. Data leaves the copies only when a person deleted it, when old versions reach their age, or when you make a new recovery key and the new copy is complete.

## What is in the copies

- Each published app that has data: its files, its data with the [kept versions](/storage/deleting-app-data/#how-long-old-versions-are-kept), its workspace, who may use it, and which agent it belongs to.
- The people of VAM with their roles and their scrambled passwords, so they can sign in again after a restore.

**The copies are not a full backup of VAM.** These are not in them:

- chats, and workspace files that aren't an app's;
- connections, stored passwords and API keys;
- the statistics of share pages;
- pins, older published versions of an app, the stored answers of button presses, and the names of the buttons that made each version;
- apps without a data folder;
- the operator's own password.

`vam node copies show` says this too, and names each app that can't be copied and why.

## Set it up

You need a bucket with an S3 interface, at an `https` address with a publicly trusted certificate. Use a bucket, or at least a folder, that nothing else writes to. The access key must be allowed to list the bucket and to read, write and delete objects in it.

1. **Store the storage's password.** Secrets named `copies/...` are for the operator only. No agent, App or admin can read, use or change them. The allowed destination must be the storage's host.

   ```bash
   vam secrets set copies/storage-password --kind egress --scope org \
     --allowed-destination abc.r2.cloudflarestorage.com --from-env STORAGE_PASSWORD
   ```

2. **Make the recovery key on your own computer**, not on the one that runs VAM.

   ```bash
   vam --host https://vam.example.com node copies new-key
   ```

   The key is shown once, on the terminal. The command asks for two parts of it, to be sure that you saved it. VAM gets only the public half, which can lock and not open, and a check code.

3. **Turn copies on.**

   ```bash
   vam node copies set --on --endpoint https://abc.r2.cloudflarestorage.com --region auto \
     --bucket acme-vam --folder vam --access-key-id AK123 --password-ref copies/storage-password
   ```

VAM tests the storage before it takes the settings: it writes, reads, replaces and deletes a small file. If one step fails, nothing is changed and the answer says which. A storage that replaces a file although the condition on the request doesn't hold is refused (`no_safe_replace`), because two machines could then overwrite each other.

## Keep the recovery key safe

- The key and the storage together open **every** app's data, whoever may see the app in VAM. They also open the list of people.
- Nobody can open the copies without it, Squrell included. There is no other way in.
- Let two trusted people keep it, each in a safe place that isn't the VAM machine and isn't the storage.
- Keep with it the storage's address, region, bucket and folder, and a way to a new storage password.

After a theft or a break-in on the VAM machine, change the storage's password and make a new recovery key. The thief can't open the copies with what is on the machine, but has the password and the check code.

With a new key, VAM sends everything again and removes the old copy, app by app, once the new one has that app. Keep the old key until `vam node copies show` names no older copy.

## Turn off old versions in the bucket

Some storages can keep a hidden old version of each file that is replaced or deleted. Deleted data would then stay in the bucket. Turn that off:

- **Amazon S3:** in the bucket's Properties, Bucket Versioning must be off or suspended. If it was on before, add a lifecycle rule that permanently deletes noncurrent versions. Object Lock keeps files as well, so use a bucket without it.
- **Other storages:** look for "versioning", "object lock", "retention" or "soft delete".

When an answer of the storage shows that old files are kept, `storageKeepsOldFiles` is true and the CLI says so. False only means that VAM hasn't seen it.

## When deleted data has left the copies

| Deleted | Gone from the copies |
|---|---|
| An app, or its data | In the next round, after about 5 minutes, if copies are on and the storage answers. If a big file is being sent, after that file. In rare cases a request that was cut off arrives late. What it stored goes a day later. |
| A row in an app | With the last version that holds it (30 days that the computer was on), and up to two days more. |
| Older files of an app, after a new publish | In the next round. |
| Anything, while copies are off | When they are on again, or when you empty the folder yourself. |
| Anything, in an older copy that was left | When you delete that folder on the storage. |

`deletionsWaiting` counts the apps that were deleted or emptied here and are still in the copies.

## Changing the settings

| Change | What happens to the copies |
|---|---|
| Off | Nothing more is sent or deleted. What is there stays. |
| On again, or another password, access key or region | The same copy goes on. |
| A new recovery key | A new copy. VAM removes the old one once the new one is complete. |
| Another address, bucket or folder | A new copy. The old one stays, and you delete it there. |
| `--start-over` | A new copy in the same place. The old one stays, and you delete it there. |

`vam node copies show` lists older copies with their path. Once you have deleted one on the storage, take it off the list with `--forget-older <PATH>`.

## If something goes wrong

A storage that doesn't answer never slows an app down. VAM tries again, waits longer after each failure, and sends what is missing when the storage is back. After one hour without success, the operator and the org admins get a `copies.stopped` [notification](/orchestrator/notifications/), and again once a day.

One app that can't be copied never holds up the others. `problems` names it, with how many of its versions are not in the copy:

| Code | Meaning and what to do |
|---|---|
| `list_changed` | Something other than this machine changed that copy. VAM leaves it alone. If this machine is the right one, use `--start-over`. |
| `data_went_back` | The data here is older than the copy, for example after the disk was replaced by an old image. VAM keeps the newer copy. If the older data is right, use `--start-over`. |
| `data_unreadable` | The app's data on this machine is damaged. The last good copy stays. |
| `records_missing` | VAM lost its own notes about this copy, so it leaves the copy alone. Use `--start-over`. |
| `too_large` | One version is larger than 4 GiB and can't be sent. |
| `cant_delete` | The storage refuses to delete a file of this app, for example because of a retention rule. Everything else goes on. |
| `newer_in_old_copy` | After a restore: the old machine sent something that isn't here, or somebody deleted this app there. It is only in the older copy. |
| `storage_error` | The storage refuses a file of this app, while other files work. |
| `check_code_changed` | The stored check code of the recovery key is missing or was changed. Make a new recovery key. |
| `disk_full` | The disk of the VAM machine has no room to prepare a copy. |

If the copies were restored on another machine, this one stops sending and says so (`taken_over`).

After a restore, `vam node copies show` lists the old copy as `restored` for as long as something in it isn't whole here.

## For org admins

Org admins see in `GET /v1/node/copies` whether the copies work, what waits and which apps have a problem. The storage's address, the key and older copies are left out for them. Only the operator changes the settings.
