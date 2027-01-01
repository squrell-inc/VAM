---
title: When the machine is lost
status: shipped
proves:
  - an-empty-machine-gets-everything-back
  - people-sign-in-after-a-restore
  - a-restored-app-takes-a-press-and-its-outside-actions-are-refused
  - a-deleted-app-never-comes-back
  - a-damaged-copy-costs-one-app-its-last-versions-only
  - a-machine-with-data-is-never-restored-over
  - a-restore-rehearsal-changes-nothing
  - copies-go-on-after-a-restore-and-the-old-ones-go
  - the-old-machine-stops-after-a-restore
  - an-operators-app-comes-back-to-the-operator
description: "Bring people, apps and their data back onto an empty machine from the copies on your own storage, and rehearse it before you need it."
---

If you send [copies elsewhere](/storage/copies-elsewhere/), one command brings people, apps and all their data back onto a new, empty machine.

## What you need

Keep these outside the VAM machine:

- the **recovery key**. Without it nobody can open the copies, Squrell included;
- the storage's address, region, bucket, folder and access key id;
- the storage's password, or a way to make a new one.

## Rehearse it every few months

```bash
vam node restore --check
```

It reads every copy, opens it and checks every version of every app's data. It changes nothing, on this machine or on the storage, so it can run beside a working VAM or on any other Linux computer that has `vam` and `vamd`. At the end it says what would come back, what is damaged, what would need a hand here and how much disk a restore needs. It doesn't try whether the password may write.

## Bring everything back

1. **Stop the old machine** if it still runs. What it didn't send isn't in the copies.
2. **Set up the new machine without starting VAM**, with the same version or a newer one.

   ```bash
   sudo vam node init --no-start
   ```

3. **Restore.** Run it on a terminal. The password and the key are asked for and never shown. They can't be given as options.

   ```bash
   sudo vam node restore --endpoint https://abc.r2.cloudflarestorage.com --region auto \
     --bucket acme-vam --folder vam --access-key-id AK123
   ```

4. **Read what it shows before you type `yes`.** It names every app with its owner and the time of its newest copy, and who can manage this VAM afterwards. Someone who can write to your storage could have put back an older state, and VAM can't see that.
5. **Save the admin key** if it shows one. It is shown once.
6. **Start VAM**, and work through the list "Needs a hand".

   ```bash
   sudo systemctl start vamd
   ```

If the command is cut off, for example by a power cut, VAM doesn't start on half of the data. Run the same command again: it clears up and starts from the beginning.

### If it stops

| What it says | What to do |
|---|---|
| This machine isn't empty | A restore never overwrites anything. Stop VAM, move its database and its `drive9` folder to another place, run `vam node init --no-start` and then the command again. |
| VAM is running, stop it first | Stop VAM on this machine. |
| Another machine brought these copies back | Somebody else restores from the same copies. Only one machine can go on with them, so find out first. |
| Another copy may hold more | There is more than one copy in this folder, and it says how they differ. Choose one with `--set <NAME>`. Two copies are never mixed. |
| Not readable with this key | It was locked with another recovery key. Try the older or the newer one. |
| Not everything can come back | It names each app, the version it comes back with, and what is lost. Type `yes` to bring back the rest. The damaged copy stays on the storage. |

The exit code says the same for scripts: `0` all whole, `9` something isn't whole, `5` not empty, running or this VAM is too old, `3` wrong key or password, `4` no copies there, `8` the storage can't be reached, `2` no terminal or a wrong option, `1` anything else.

## After a restore

- **People** sign in once more, with the passwords they had. Who was switched off stays off.
- **Apps** open at the same address, for the same people, with every kept version of their data. Their owners' buttons work. Apps made with the admin key belong to the `operator`, and come back as the new machine's `operator`'s. The restore says how many.
- **Agents** aren't in the copies. Install them again to chat with them. Until then their apps can't send anything out.
- **Copies** go on by themselves, into a new folder on the same storage, with the same recovery key. The old copies go when the new ones are complete. If an app came back in part, or the old machine still sent something newer, its old copy stays until a person deletes the app here, or you delete the folder. `vam node copies show` names such apps.
- **The old machine**, if it still runs, stops copying and tells the operator and the org admins.
- **Deleted rows** stay in older versions for up to 30 days. After a restore those 30 days start again.

These don't come back, because the copies don't hold them: chats, files that aren't an app's, connections, stored passwords, API keys, statistics of share pages, and the operator's own password. Set that with `vamd --reset-password operator`. A shared app needs new App keys and limits.
