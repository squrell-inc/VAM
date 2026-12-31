---
feature: data-sets
code: DS (DS6 uses DS-R600 to DS-R699)
lane: feat/data-sets
phase: DS6
title: Sending copies
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator, with the recommended answers and every item of "Beyond the design" (23:14Z), DS-R635 and `versionsNotCopied` (23:17Z), under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T23:17:58Z
design: https://claude.ai/artifact/RBfMrUXQ1NNYYBnGHKeKvn (sections 2 to 7, phase DS6); repo copy design/data-copies.md
owner_page: https://claude.ai/artifact/CDVc5CzzTvWmdna2oVZpUL
tracker: .cursor/workstreams/data-sets.md
repos:
  - VAM           # vam-storage, vam-orchestrator, vam-cli, vam-e2e, e2e/, docs/, sdk/typescript (generated types)
new_routes:       # approved in the design, section 9, question 1
  - GET /v1/node/copies
  - PUT /v1/node/copies
changed_routes:
  - GET /v1/notifications        # new kind `copies.stopped` (design)
  - /v1/secrets, /v1/secrets/{id}, /v1/secrets/resolve, /v1/org/secrets, /v1/org/secrets/{id}, /v1/apps/{id}/secrets/{name}
    # names starting with `copies/` are for the operator only (beyond the design, DS-R604)
depends_on_specs:
  - 1-history-file.md (DS1): the history, its version checksums.
  - 2-data-moves-in.md (DS2): the register `data_sets`, DS-R214 (no database).
  - 3-history-and-going-back.md (DS3): the mark `data_removals`, DS-R323, R324, R331, R340.
  - 4-cleanup.md (DS4): thinning, the files kept for an app (DS-R436).
locked_decisions_relied_on:
  - VAM never holds the recovery key. It has only the half that locks (design section 3).
  - A copy is deleted only because a person deleted something, never because something is missing (design section 5).
  - Only https, only to the address the operator set, no redirects (design section 5).
  - The list of an app is replaced last, in one step (design sections 2 and 3).
  - One key opens every app's data, and scrambled passwords are in the copies (design section 9, 3 and 5; Roshan looks at both before the release).
---

# DS6: Sending copies

Line numbers are VAM `692c8b4`. Planned tests are in crate `vam-orchestrator` (`src/`) unless marked. Words used here:

| Word | Meaning |
|---|---|
| History, register, mark | As in DS2 and DS3 |
| Set | All copies that one machine makes with one key in one place. It has its own folder with a random name |
| Piece | One locked file with data |
| List | One locked file that says which pieces to read. An app has one, and the set has one |
| Look | Asking the storage for a list's id, size and ETag (its own mark of the content), without reading it |
| Round | One pass of the sender: look what is new, send it |
| Key, check code | The public half of the recovery key, and a code made from its secret half (DS-R609) |

## Intent

A few minutes after each change, a locked copy of every app's data is on storage the company owns. What a person deletes leaves it too.
Two rules carry the phase: **VAM can't open what it sent (DS-R607 to R614), and nothing on the storage is replaced or deleted
because something is missing, older or damaged here (DS-R630 to R637).**

## Out of scope

- The restore command, `--check` and writing the take-over note: DS7. This phase reads that note, and builds the reading half as library code, because its tests need it.
- The Copies card in Squrell App: DS8.
- Pages that aren't apps, and apps with no data folder: they have no history, so no copy.
- Repairing an app from its copy. Copies that a broken-into machine can't delete. Chats, files and full agents.
- Removing copies from a place that VAM was moved away from (DS-R636). Storage with a certificate that isn't publicly trusted, or that can't replace a file on a condition (DS-R602).

## The route (settled, DS8 builds on it)

`GET` needs `users:admin` (operator and org admins). `PUT` needs `brokers:admin` (operator only) and an `Idempotency-Key`, as `/v1/node/notify`.
Both answer 200 with this body. Times are RFC 3339 in UTC.

```json
{
  "enabled": true,
  "state": "working",
  "stateSince": "2026-12-24T18:02:11Z",
  "lastCopyAt": "2026-12-24T18:07:11Z",
  "appsCopied": 14,
  "appsWaiting": 0,
  "deletionsWaiting": 0,
  "lastError": null,
  "problems": [],
  "storageKeepsOldFiles": false,
  "storage": { "endpoint": "https://abc.r2.cloudflarestorage.com", "region": "auto", "bucket": "acme-vam",
               "folder": "vam", "accessKeyId": "AK123", "secretKeyRef": "copies/storage-password" },
  "key": { "recipient": "age1..." },
  "olderCopies": [ { "endpoint": "https://...", "bucket": "acme-vam", "path": "vam/9c1f...", "why": "moved",
                     "since": "2026-12-01T09:00:00Z", "deletedInside": 1 } ],
  "updatedAt": "2026-12-24T17:00:00Z"
}
```

| Field | Meaning |
|---|---|
| `state` | `off`, `working`, `failing`, `stopped` (an hour without success, DS-R640), `taken_over`. Right after a `PUT` that turns copies on: `working`, with everything in `appsWaiting` |
| `lastCopyAt` | End of the last round after which nothing waited, else null, and null again when a new set starts. It moves every 5 minutes, also when nothing changed |
| `appsCopied` | Apps with a complete list in today's set |
| `appsWaiting` | Published apps with a data folder that aren't there yet or have a change that isn't |
| `deletionsWaiting` | Apps deleted, or emptied, by a person and still in today's set or in one that is being replaced, also while the delete itself isn't finished |
| `lastError` | Null, or `{ "code", "at", "storageCode" }`. `storageCode` is the storage's own short code, like `AccessDenied`, or null |
| `problems` | At most 20 of `{ "pageId", "code", "versionsNotCopied" }`: single apps that can't be copied while others can. `versionsNotCopied` counts the versions here that are newer than the copy, or is null if the history can't be read. `pageId` is null for a folder nobody knows (DS-R645). After a restore also `newer_in_old_copy` (DS7, DS-R712): the old set has changes that this machine doesn't |
| `storageKeepsOldFiles` | True when VAM saw that the storage keeps old files (DS-R605) |
| `olderCopies` | Other sets. `why`: `new_key` (VAM is removing it), `moved`, `started_over`, `taken_over`, `restored` (this machine was brought back from it, DS7), or `unknown` (found in the folder; it may be another VAM's, `since` is null). `deletedInside`: apps that a person deleted, or emptied, and that are still in there, also when that was before the set was left |
| `storage`, `key`, `olderCopies`, `storageCode` | **Operator only.** For an org admin these fields are left out |

Before any settings: `enabled` false, `state` `off`, counts 0, lists empty, and all else null.

**The body of a `PUT`.** It replaces the settings, as with `/v1/node/notify`; the CLI fills in what you don't name.

```json
{ "enabled": true, "storage": { "...": "as above, all six fields" }, "key": { "recipient": "age1..." },
  "basedOn": "2026-12-24T17:00:00Z", "startOver": false, "forgetOlder": [] }
```

`enabled` and `basedOn` are required. `basedOn` is the `updatedAt` you read, or null for the first time. `storage` and `key` may be null while `enabled` is false.
`startOver` and `forgetOlder` (paths out of `olderCopies`, only `moved`, `started_over`, `taken_over` and `restored`) are orders and aren't stored.

| Status | `errorCode` | When |
|---|---|---|
| 400 | `input_invalid` with `field`, the path as in the body, like `storage.region` | An unknown field; the address isn't plain `https://host[:port]`; a bad bucket, region or folder; a key that isn't an `age1...` key; `secretKeyRef` doesn't start with `copies/`, is missing in org scope, or its allowed destinations don't name the host; the key has no stored check code, or one of another key. Whether password and check code are there and fit is checked only while `enabled` is true, so copies can always be turned off |
| 403 | as today | Not allowed. App keys too |
| 409 | `copies_key_missing` | `enabled` without a key |
| 409 | `copies_settings_changed` | `basedOn` isn't today's `updatedAt` |
| 422 | `copies_test_failed` with `reason` and `storageCode` | The test failed. `reason` is one of the first ten codes below |
| 503 | as today | VAM's database can't be used |

**Codes** of `reason`, `lastError` and `problems`: `unreachable`, `not_trusted` (certificate), `redirected`, `refused`, `bucket_missing`, `wrong_region`,
`clock_wrong`, `cant_delete`, `no_safe_replace` (DS-R602), `storage_error`; `password_missing`, `check_code_changed` (DS-R610), `disk_full`, `list_changed` (DS-R631),
`data_went_back` (DS-R632), `data_unreadable` (DS-R633), `records_missing` (DS-R634, R645), `too_large` (DS-R622), `newer_in_old_copy` (DS-R712). A client treats an unknown code as "no reason given".

**What a `PUT` does to the copies**

| Change | Copies |
|---|---|
| Off | Nothing more is sent or deleted. What is there stays. `deletionsWaiting` goes on counting |
| On again, another password, access key or region | The same set goes on |
| A new key, same address, bucket and folder | A new set. The old one goes, app by app, once the new one has that app (DS-R635) |
| Another address, bucket or folder | A new set. Every older one stays, and the operator deletes it there (DS-R636) |
| `startOver` | A new set in the same place. Every older one stays, as above |
| Any of the last three after a take-over | A new set, and `taken_over` ends. The old set stays and is the other machine's to remove |

## On the storage (settled, DS7 builds on it)

```
<folder>/<set>/list                 people, and the names of the app folders
<folder>/<set>/taken-over           written by DS7, not locked, signed with the check code
<folder>/<set>/<app>/list           the app, its people, its agent, and its pieces in order
<folder>/<set>/<app>/<piece>        history or files
<folder>/vam-test-<random>          the test of a PUT, deleted at once
```

`<set>`, `<app>` and `<piece>` are 32 random lower-case hex characters. Every list is stored with the plain header `x-amz-meta-vam-list`: its `listId`, new for each write.
Requests use addresses of the form `https://host/bucket/path`, so the host is always the one the operator set.

**A locked file** is in the `age` v1 format, for one X25519 key. **Inside a list:** 32 bytes of HMAC-SHA256, then the JSON. The HMAC is over the text `vam-list-1 app` or `vam-list-1 set`,
one line feed, and the JSON as it is stored. **The check code** is 32 bytes. As HMAC key it is used raw, everywhere else it is written as 64 lower-case hex characters.
**Inside a piece:** records of one type byte, a length (4 bytes, big endian) and the content. JSON fields are in camel case, checksums in hex.

| Type | Content |
|---|---|
| `H` | First. `{format: 1, kind: "history"\|"files", from, to}`. A history piece holds everything after version `from`, up to `to`; a full copy starts at 0. A files piece has neither |
| `V` | `{n, atMs, cause, who, press, appVersion, totalBytes, checksum}`, a row of `version` |
| `F` | `{path, fromN, size, mode, gone}`, a row of `file` |
| `P` | `{path, idx, fromN, block}`, a row of `place`. `block` is the block's checksum, **never its row number**, because SQLite gives numbers again after a thinning |
| `B` | The bytes of one block, or of the next part of a file (1 MiB at most) |
| `N` | `{path, mode, size}`: a file of the app. Its bytes follow as `B` |
| `E` | Last. `{counts: {"V": 3, ...}}` |

**The set's list**

```json
{ "format": 1, "vamVersion": "0.1.0", "set": "…", "listId": "…", "writtenAt": "…", "seq": 41,
  "apps": ["<app>"], "removedApps": ["<app>"], "orgSharing": true,
  "people": [ { "userId": "", "username": "", "displayName": "", "namespace": "", "tenantId": "", "role": "",
                "passwordHash": "", "passwordUpdatedAt": 0, "createdAt": 0, "deactivatedAt": null } ] }
```

**An app's list**

```json
{ "format": 1, "vamVersion": "0.1.0", "set": "…", "app": "…", "listId": "…", "writtenAt": "…", "setSeq": 41,
  "page": { "pageId": "", "ownerUserId": "", "path": "", "title": "", "size": null, "refreshNote": null, "version": 7, "versionCreatedAt": 0,
            "createdAt": 0, "updatedAt": 0, "templateScope": null, "audience": "users", "audienceUserIds": [] },
  "workspace": { "spaceId": "", "label": "", "ownerUserId": "", "app": { "appId": "", "name": "", "kind": "shared", "stage": "",
                 "ownerUserId": "", "createdAt": 0, "deactivatedAt": null, "retention": null }, "refKey": null },
  "agent": { "urn": "", "displayName": "", "version": "", "ownerUserId": "", "imageRef": "", "vmSize": {}, "visibility": "org",
             "accessMode": "everyone", "userIds": [], "needs": { "passwords": [], "connections": [] } },
  "dataSet": { "folder": "", "createdAt": 0 },
  "history": { "to": 134, "versions": [ { "n": 134, "checksum": "" } ],
               "pieces": [ { "name": "<piece>", "bytes": 0, "sha256": "", "from": 0, "to": 128 } ] },
  "files": { "pageVersion": 7, "piece": { "name": "<piece>", "bytes": 0, "sha256": "" } } }
```

Numbers for times are VAM's own, as in its tables. `workspace.app` may be null. `refKey` is the stored key of `space_create_keys` (already a checksum) or null, `retention` is `apps.retention_json`, `orgSharing` the node's setting for sharing with the whole company. `needs` holds names only. `bytes` and `sha256` are of the locked file. `workspace` of an app's own place also has `"appPlace": true` (team-apps TA-R24), which every other list leaves out.

**The take-over note** is JSON: `format`, `set`, `by` (the new set), `at`, `mac`: hex HMAC-SHA256 with the check code over `vam-taken-over-1`, set, by and at, joined by single line feeds, with none at the end.

One fixed example of each (key, check code, both lists, a piece, a note) is kept in `crates/vam-storage/tests/copy-format-1/`, and DS7 has to read it. The example has every field shown above.

## New tables (VAM's database, only VAM writes them)

| Table | Holds |
|---|---|
| `node_copies_settings` | One row: the settings, as `node_notify_settings`, and the name of today's set |
| `data_copy_sets` | One row per set: name, address, bucket, folder, key, a checksum of its check code, made when, state `current`, `replaced` (VAM is removing it) or `left` (VAM never touches it again) and why; `restored` is a why of `replaced` (DS7). For its list: `seq`, and per confirmed and intended write the id, size, ETag, user ids and app folders |
| `data_copies` | One row per set and app: page id, folder name; the confirmed list (id, size, ETag, `to`, versions with checksums, pieces, a checksum of the facts) and every intended one with the same, and the number of the `removal` it was built after; names of pieces sent but not named yet; time of the last full copy, last success, last try, first failure; the last error; `seen` (DS-R632); and `removal` (`data` or `app`) with a number that goes up at each delete; and for a restored set whether the app came back whole (DS-R725) |

Every write that a later step on the storage relies on is forced to disk first, as DS2's step 6. An intended write is forgotten 24 hours after a later one was confirmed.

## One app in one round

| Step | What | If cut off here |
|---|---|---|
| 1 | Make sure the app has a folder name on disk in `data_copies` (a new one only by DS-R645), and that the confirmed set list has it (DS-R617) | A name without a list. The next round goes on with the same name |
| 2 | Look at the list: is it the one VAM wrote last (DS-R631)? | Nothing changed |
| 3 | Read what is new in short steps, check it, write the locked piece to `data-sets/copies-work/` | A locked file is left. Removed at the next start |
| 4 | Write down the piece's name, then send it | A leftover piece. It is never used again: the next try sends under a new name, and DS-R626 deletes it |
| 5 | Write down the next list (id, size, pieces, `to`). Read the take-over note, look at every piece it names, then replace the list **on the condition that it is still the one from step 2** | Old or new list, both complete. The id tells which |
| 6 | Write down that it is confirmed | Step 2 of the next round sees the intended id and does this step |
| 7 | Delete the pieces that no list names any more, by name | The next round does it, or the daily look (DS-R626) |

## Requirements

### The settings

**DS-R600** WHEN the operator saves the settings THE SYSTEM SHALL check them as the table of statuses says, before anything is stored or sent, and leave the old settings and copies as they were on any refusal; settings that are based on older ones than today's SHALL be refused, so two people can't undo each other's key.
Proves: node_copies::tests::bad_settings_are_refused_and_nothing_changes (one case per rule); node_copies::tests::an_old_form_never_brings_back_an_old_key; only-the-operator-sets-up-copies
Contract: PUT /v1/node/copies, 200, 400, 409
Status: met

**DS-R601** WHEN someone asks for the settings THE SYSTEM SHALL answer the shape above to the operator, the same without the operator-only fields to an org admin, 403 to everyone else and to App keys, and give no tool for agents.
Proves: only-the-operator-sets-up-copies; api::node_copies::tests::an_org_admin_never_sees_address_bucket_key_or_storage_code; host_tools::tests::no_tool_reads_or_sets_copies
Contract: GET /v1/node/copies, 200, 403; PUT /v1/node/copies, 403
Status: met

**DS-R602** WHEN settings with `enabled` are saved THE SYSTEM SHALL first write a small file of random bytes in the folder, read it back and compare, find it in a listing, see that a replace with a wrong `If-Match` and a first write with `If-None-Match: *` over that file are both refused and a replace with the right `If-Match` works, delete it and see that it is gone, all within 30 seconds, and answer 422 with the reason if any step fails; with `enabled` false it SHALL not contact the storage.
Proves: copies::storage::tests::the_test_needs_write_read_list_replace_and_delete; copies-that-fail-the-test-are-refused; copies::storage::tests::a_test_that_takes_too_long_leaves_no_file
Contract: PUT /v1/node/copies, 422
Status: met

**DS-R603** WHEN VAM talks to the storage THE SYSTEM SHALL use only https with a trusted certificate, only the host the operator set, follow no redirect, use no proxy from the environment, read at most 64 KiB of an error and keep of it only a code of up to 64 letters and digits. A private address is allowed, because only the operator can set it.
Proves: copies::storage::tests::a_redirect_is_never_followed; copies::storage::tests::plain_http_and_bad_certificates_are_refused; copies::storage::tests::a_storage_error_leaves_only_a_code
Status: met

**DS-R604** WHEN anything but the sender and the checks and test of a `PUT` (DS-R600, R602, R609) asks for a secret whose name starts with `copies/` THE SYSTEM SHALL refuse it, whatever its kind and scope: in both functions that decrypt (`decrypt_secret_at`, `decrypt_secret_at_checked`) and in both that build egress bindings, with one separate function for the sender, which reads org scope only, each time. For the storage password it checks the allowed destinations in the same read; a check code has none, so it is read only by the name of DS-R609, and its public key SHALL be the one in the set's row, or for a `PUT` the one in the request. Only a caller with `brokers:admin` SHALL write, see, resolve or delete such a name; lists leave them out for others. The restore (DS-R721) may write the storage password and the check code. The refusal to write SHALL sit in `put_host_secret_in` and `delete_host_secret`, `copies` SHALL be refused as the id of a connection, and a repeated request key SHALL never answer with the row of a secret of the copies that the request didn't name.
Proves: secrets::tests::copies_names_are_refused_on_every_way_out (agents, tools, models, egress, brokers, connections, and a Slack token setting that names one); api::tests::copies_names_are_the_operators_on_every_secrets_route (one case per route in `changed_routes`, for an org admin and for an operator's narrower key); the-storage-password-never-reaches-an-agent
Contract: the secrets routes in `changed_routes`, 403
Status: met

**DS-R605** WHEN an answer of the storage shows that it keeps old files (`x-amz-version-id` or a delete marker) THE SYSTEM SHALL set `storageKeepsOldFiles`, still save the settings, and have the CLI say that deleted data would stay and how to turn it off. False means "not seen", and the docs SHALL say so.
Proves: copies::storage::tests::a_storage_that_keeps_old_files_is_noticed; vam-cli cli_tests::copies_show_warns_about_old_files
Contract: PUT /v1/node/copies, 200; GET /v1/node/copies, 200
Status: met

**DS-R606** WHEN copies are turned on or off, or the key or place changes, or `startOver` or `forgetOlder` is used, THE SYSTEM SHALL write `vam.v1.node.copies_changed` to the audit log with who and what changed, with the public key but no password and no check code; a change SHALL wait for the request to the storage that is running, and no request with the old settings SHALL start after the answer, except those of DS-R635.
Proves: node_copies::tests::every_change_is_in_the_audit_log_without_secrets; copies::sender::tests::nothing_goes_to_the_old_place_after_a_change
Contract: PUT /v1/node/copies, 200
Status: met

### The key

**DS-R607** WHEN `vam node copies new-key` runs THE SYSTEM SHALL make the recovery key in that process with the operating system's random numbers, show it once on the terminal and never write it to a file, a log, standard output that isn't a terminal, or a request; it SHALL refuse without a terminal, and when the VAM address is this same computer, unless `--on-this-computer` is given, which warns that someone who breaks into it could have read the key. After the confirmation it SHALL clear the screen and say to clear the scrollback.
Proves: vam-cli copies_key::tests::the_key_is_in_no_request (every request and every error); vam-cli cli_tests::new_key_on_a_real_terminal (every file the command wrote); vam-cli cli_tests::new_key_needs_a_terminal; vam-cli cli_tests::new_key_refuses_on_the_vam_machine
Status: met

**DS-R608** WHEN the key is shown THE SYSTEM SHALL say in plain words that this key together with the storage opens every app's data, that without it nobody can open the copies, Squrell included, and that two trusted people should keep it, together with the storage's address, region, bucket, folder and a way to a new storage password, because nothing else knows them when the machine is gone; then ask for its last 6 characters and 6 from its middle, and after three wrong answers stop with nothing sent and nothing changed. If there is a key already, it SHALL first say what a new one does (DS-R635) and ask for a yes. At the end it SHALL read the settings back and say that VAM uses this key, or that it doesn't.
Proves: vam-cli cli_tests::new_key_asks_for_two_parts_of_the_key; vam-cli cli_tests::a_second_key_asks_first; vam-cli cli_tests::new_key_reads_the_settings_back
Status: met

**DS-R609** WHEN the key is confirmed THE SYSTEM SHALL send VAM only the public key and the check code: HMAC-SHA256 with the text of the recovery key (as `age` prints it, upper case, no spaces) as key, over `vam-copies-check-1`. The check code is stored as the secret `copies/check-<first 16 hex of the SHA-256 of the public key>` with the value `<public key>:<hex>`; VAM works this name out itself, and a `PUT` SHALL refuse a key without that secret or with one that names another public key.
Proves: vam-cli copies_key::tests::the_check_code_has_a_fixed_example (the same example as in vam-storage); node_copies::tests::a_check_code_of_another_key_is_refused; copies-open-with-the-recovery-key-alone
Unproven: that the hex itself is right. VAM can't check it without the recovery key. Only `new-key` and the restore write it, and DS7's `restore --check` proves it.
Contract: PUT /v1/node/copies, 400
Status: met

**DS-R610** WHEN a list is made or a note is checked THE SYSTEM SHALL take key and check code from the row of that set, never from the settings, compare the stored check code with the checksum in that row, and on a difference or a missing one send nothing to that set, with `check_code_changed`; a check code that a set uses SHALL not be overwritten or deleted. A person's delete SHALL still remove the app's files then. So lock and signature never come from different keys, also when making a key is cut off half way.
Proves: copies::tests::an_old_set_is_signed_with_its_own_key; copies::tests::a_changed_check_code_stops_the_sender; node_copies::tests::a_half_made_key_change_changes_nothing; secrets::tests::a_check_code_in_use_stays
Contract: GET /v1/node/copies, 200; PUT and DELETE of a secret, 409 `copies_check_code_in_use`
Status: met

### Locking

**DS-R611** WHEN anything but the take-over note and the test file is sent THE SYSTEM SHALL lock it first for the key of its set, and never write its unlocked content to a file.
Proves: copies::tests::every_file_on_the_storage_is_locked (searches the pretend storage, and `copies-work/` after a kill, for marks put in data, title, names and passwords)
Status: met

**DS-R612** WHEN someone has VAM's whole disk and settings, but not the recovery key, THE SYSTEM SHALL have nothing there that opens a copy; and a body of `PUT /v1/node/copies` or of any route that stores a secret SHALL be refused with 400 before it is read further if it holds `AGE-SECRET-KEY-` in any case, with a fixed text that repeats nothing of the input.
Proves: copies::tests::nothing_on_the_machine_opens_a_copy (tries every secret and setting as a key); node_copies::tests::a_recovery_key_in_any_field_is_refused_and_never_repeated
Contract: PUT /v1/node/copies, 400
Status: met

**DS-R613** WHEN a file is stored THE SYSTEM SHALL show on the storage only random names, sizes, times and the id of DS-R631, never a page id, a user id, a name or a title.
Proves: copies::tests::names_and_headers_say_nothing
Status: met

**DS-R614** WHEN copies are read with the recovery key THE SYSTEM SHALL refuse a list unless its signature fits for its kind, its `set` and `app` are the folders it lies in and its `listId` is the one in its header, and say "opens, but wasn't signed with this key" apart from "wrong key"; a set list with a lower `seq` than the `setSeq` of any app list; a folder in `removedApps`; and a piece unless its size and checksum are those in the list, it ends with `E`, and every version that the list names comes out with its checksum from DS1. It SHALL refuse absolute paths, `..`, links and folder names that aren't 32 hex characters, also in signed files.
Proves: copy_format::tests::a_forged_swapped_cut_or_changed_file_is_refused (storage; a list moved to another app or set, an app list as a set list, a piece from another app, one flipped byte, a file cut at every record); copy_format::tests::an_older_people_list_is_refused (storage); copy_format::tests::the_fixed_example_opens (storage)
Status: met

### What is sent

**DS-R615** WHEN copies are on THE SYSTEM SHALL do a round 5 minutes after the end of the last one, at once after a `PUT` that turns them on, and within a minute after a start of vamd, with one request at a time, and never two rounds together. Deletions SHALL come first in a round, and be looked for again before each app and between the pieces of one; then the app that has waited longest since its last try.
Proves: copies::sender::tests::rounds_follow_each_other_and_never_overlap; copies::sender::tests::a_delete_during_a_long_first_copy_goes_next; copies-open-with-the-recovery-key-alone; copies::tests::many_waiting_deletes_are_done_one_after_the_other; copies::tests::a_delete_goes_between_the_pieces_of_a_big_app
Status: met

**DS-R616** WHEN an app has a row in the register THE SYSTEM SHALL copy its history, its published files (those DS-R436 keeps) and the facts in its list, and send a new list also when only a fact changed: a publish, a new title, or who may see it.
Proves: copies::tests::taking_a_reader_away_reaches_the_copy; copies::tests::a_new_publish_replaces_the_files_piece; copies-open-with-the-recovery-key-alone
Status: met

**DS-R617** WHEN a person is added, renamed, switched off, or gets another role or password, or an app gets a folder, or `orgSharing` changes, THE SYSTEM SHALL send a new set list in the next round, with every user except VAM's built-in ones (also the rows `marketplace:<id>`) and `seq` one higher; no app list SHALL be stored in a set before a set list that names its folder is confirmed, and each app list names the `seq` of the set list confirmed then. A restore SHALL bring back the apps of the old machine's `operator`, which is in no list, as this machine's `operator`'s, and SHALL say how many.
Proves: copies::tests::a_new_password_replaces_the_old_one_in_the_copy; copies::tests::people_come_before_apps; copies::tests::a_folder_is_in_the_set_list_before_it_is_used; an-operators-app-comes-back-to-the-operator; restore::tests::people::the_operators_apps_come_back_to_the_operator
Status: met

**DS-R618** WHEN an app's list is written THE SYSTEM SHALL name its agent with exactly the fields shown above, where `userIds` are those of the app's people who may use it and `needs` the names of the stored passwords and connections it asks for, and nothing else of the agent: no instructions, tools or values.
Proves: copies::tests::the_agent_entry_has_exactly_these_fields
Status: met

**DS-R619** WHEN versions were added THE SYSTEM SHALL send one piece with all rows of the history after the last copied version, and the bytes of every block these rows name unless an earlier piece of the list has that block, so that with the earlier pieces every version that the list names is rebuilt exactly, also after a thinning, after going back to a version that was never copied, and after SQLite used a row number again. It SHALL do so only while the last copied version is still in the history with the copied checksum. If that version is gone and the newest one is higher, a full copy is due at once, because a thinning may have dropped the row that says a file is gone (`last_uses` in `thin.rs`). If the newest one is lower, or the copied version is there with another checksum, that is `data_went_back` (DS-R632), never a full copy. Both hold between the pieces of one full copy too.
Proves: copy_format::tests::every_named_version_comes_back_from_the_pieces (storage; 1,000 random histories with saves, deleted files, thinnings by age and by size, going back, emptying and copies between them); copy_format::tests::a_file_deleted_in_a_thinned_version_stays_deleted (storage); copies-open-with-the-recovery-key-alone
Status: met

**DS-R620** WHEN an app has no copy in the set, or DS-R619 asks for it, or its pieces hold rows of versions that have left the history (those its list names, and those an earlier list named) and its last full copy is 24 hours old, or its data was deleted (DS-R627), THE SYSTEM SHALL send a full copy: pieces with everything the history has now, and a list that names only those.
Proves: copies::tests::a_full_copy_follows_a_thinning_once_a_day; copies::tests::a_save_after_a_thinning_does_not_hide_the_old_rows; copies::tests::many_thinnings_a_day_make_one_full_copy
Status: met

**DS-R621** WHEN a history is read for a copy THE SYSTEM SHALL hold its file for no longer than 100 ms at a time, take no workspace lock or turn, and never make a press, a save or a start fail or wait longer than that; if the versions up to the copied one change meanwhile, it SHALL throw the piece away and try again in the next round.
Proves: copies::tests::presses_go_on_during_a_big_copy (200 MB; measures the longest save); copies::tests::a_thinning_during_the_read_ends_that_piece
Status: met

**DS-R622** WHEN a piece is made THE SYSTEM SHALL start a new one at the next version after 1 GiB, stop an app's copy before a version over 4 GiB with `too_large` and the number of versions not copied (DS-R639), and keep 1 GiB of the disk free, else stop with `disk_full` and remove its file; `copies-work/` SHALL be 0700 with files 0600, and be emptied when vamd starts.
Proves: copies::tests::a_big_history_goes_in_several_pieces; copies::tests::a_version_that_is_too_large_is_counted_and_named; copies::tests::a_copy_never_fills_the_disk
Status: met

**DS-R623** WHEN a file was sent THE SYSTEM SHALL count it as stored only after the storage answered success to a request with its `Content-MD5` and a look shows its size, and replace a list only when a look, made just before, finds every piece it names.
Proves: copies::tests::a_list_never_names_a_piece_that_is_not_there; copies::storage::tests::a_damaged_upload_is_not_counted
Status: met

**DS-R624** WHEN vamd is killed at any moment of a round THE SYSTEM SHALL have on the storage, for every app that was copied before, a list whose pieces are all there and whose versions rebuild exactly, and go on in the next round without a person.
Proves: a_killed_sender_leaves_whole_copies (tests/copies_kill.rs)
Status: met

**DS-R625** WHEN a round has sent what it had THE SYSTEM SHALL count an app as copied only up to the version its confirmed list names, and never show "nothing waits" while a change, a deletion or a set list isn't on the storage.
Proves: copies::tests::the_numbers_match_the_storage; copies-catch-up-after-the-storage-was-down
Contract: GET /v1/node/copies, 200
Status: met

### What is deleted

**DS-R626** WHEN a list is confirmed THE SYSTEM SHALL delete, by name, the pieces it sent for that app, leftovers of cut-off tries included, that neither this list nor an intended one that could still arrive names, old published files too. Once a day, and at a start of vamd, it SHALL list its sets and, in a folder whose list is VAM's last one, delete every file older than 24 hours that no list names, so a piece that a cut-off request stored late goes too. It SHALL leave the folders of apps that weren't brought back whole alone (DS-R725).
Proves: copies::tests::only_named_pieces_stay; copies::tests::files_of_an_older_publish_leave_a_quiet_app; copies::tests::a_piece_that_arrives_late_is_removed; copies::tests::the_daily_look_goes_past_a_file_that_stays
Status: met

**DS-R627** WHEN a person deleted an app's data THE SYSTEM SHALL send, in the next round, a full copy of what the history has now, then delete the older pieces, and delete the app's folder in every set that is being replaced, so that no file there holds the deleted data. If the history can't be read then, or no new copy can be made for another reason of the app's own, it SHALL delete the app's list and pieces all the same, because a person asked for it. Each intended list SHALL hold the number of the `removal` it was built after. A `removal` of kind `data` SHALL end only when a list with that number is confirmed, or when list and pieces are gone (one of kind `app` ends by DS-R628), so an older list that arrives late doesn't end it, and it never counts for data entered later. The same write SHALL set `seen` to that list's `to` and checksum, or clear it, because a new history can start at a low number.
Proves: deleted-app-data-leaves-the-copies; copies::tests::deleted_data_goes_even_when_the_history_is_damaged; copies::tests::a_finished_delete_never_costs_later_data; copies::tests::a_list_from_before_the_delete_never_ends_it; copies::tests::a_new_history_after_a_delete_is_not_going_back; copies::tests::a_later_version_that_is_too_large_costs_nothing_after_a_delete
Status: met

**DS-R628** WHEN a person deleted an app, alone or with its workspace (`appData=delete`), THE SYSTEM SHALL, in the next round and in every set that is `current` or `replaced`, delete its list first, then move its folder from `apps` to `removedApps` in the set list, then delete all files of its folder. While a `removal` is noted, a list that isn't there means "go on deleting", and any id that VAM ever intended there counts as its own. If the set list can't be replaced, the files SHALL go all the same and the set list follow when it can. The row and its `removal` SHALL stay until a set list with the folder in `removedApps` is confirmed and a daily look, 24 hours or more after that, finds the folder empty; only then is the folder forgotten. Once its files are gone, the app no longer counts in `deletionsWaiting`.
Proves: a-deleted-app-leaves-the-copies; copies::tests::a_deleted_app_is_gone_from_every_set; copies::tests::a_list_that_arrives_after_the_delete_is_deleted; copies::tests::a_blocked_set_list_does_not_keep_a_deleted_app (and new apps are still copied once the set list works again); a_killed_sender_leaves_whole_copies (kills during deletes); copies::tests::a_full_storage_does_not_keep_a_deleted_app; copies::tests::an_old_list_that_could_not_be_written_follows_later
Status: met

**DS-R629** WHEN DS3 or DS4 sets a mark of kind `data` or `app` to `done` THE SYSTEM SHALL write the `removal` of that page's rows in the same transaction, on or off, so it isn't lost when DS4 removes the mark, a delete that is taken back leaves none, and one made while a copy runs is done again after it. While a mark is `started`, nothing of that app SHALL be sent.
Proves: page_data::tests::a_done_delete_is_noted_for_the_copies_in_one_step; copies::tests::a_delete_during_an_upload_wins; copies::tests::a_delete_while_copies_are_off_is_done_when_they_are_on; copies::tests::a_delete_while_a_piece_is_locked_keeps_it_here
Status: met

### What is never deleted or replaced

**DS-R630** WHEN VAM would delete or replace something on the storage THE SYSTEM SHALL do so only for a reason in this table.
Proves: copies::tests::a_damaged_machine_changes_nothing_on_the_storage (one case each: an empty register, page table, user table, `data_copies` or `data_copy_sets`, one lost row of each, `data-sets/` gone, every history cut, an empty database, the fallback store; all files compared byte by byte); copies::tests::a_list_that_vanished_costs_no_piece; copies::tests::a_vanished_list_is_replaced_in_one_step
Status: met

| What | Only when |
|---|---|
| An app's list, replaced | It is the list VAM wrote last (DS-R631), its records are there (DS-R634), and the history went forward (DS-R632) and is whole (DS-R633), or a person deleted the data |
| An app's pieces | A confirmed list doesn't name them any more (DS-R626; pieces of a list that vanished from the storage stay until a new one is confirmed), or a person deleted the data or the app |
| An app's folder | A person deleted the app (or its data, in a set being replaced), or the operator made a new key and the new set has the app (DS-R635), or the set was restored here, the app came back whole and the new set is complete (DS-R724) |
| The set's list, replaced | It is the list VAM wrote last, and no person or app is missing without a reason (DS-R634) |
| The set's list, deleted | The set is being replaced and its last app folder is gone (DS-R635, R724) |
| The take-over note, written or replaced | This machine was restored from that set (`node_restores`), after the switch, and it is still the note that the restore read, one whose signature doesn't fit, or none (DS-R722) |
| The take-over note, deleted | Never |
| The test file | At the end of its test |
| Anything else in the bucket | Never |

**DS-R631** WHEN VAM is about to replace a list THE SYSTEM SHALL look at it, go on only if its id, size and (once known) ETag are those of the confirmed or an intended write, and send the new one with a condition: only if the ETag is still that of the look (`If-Match`), or for a first list only if there is none (`If-None-Match: *`). Before each group of deletes it SHALL look again. Anything else there means that another machine, or this one before it was set back, wrote it: that app or set SHALL be left alone with `list_changed`. The list of people and apps of a set with why `restored` is left alone too, but without a problem, whoever changed it and whenever: once the restore has ended VAM needs nothing from it any more, and apps that this machine still has are named by `newer_in_old_copy` where they differ (DS-R712). Changes to people there after the restore read it are not named. A 404 counts as "no list" only if VAM never confirmed one there; otherwise VAM SHALL first read the take-over note and look at the set list, and send a full copy only if that is still its own.
Proves: copies-never-overwrite-another-machines; copies::tests::two_clones_never_destroy_a_copy (every order of their steps); copies::tests::a_list_request_that_arrives_late_is_refused; copies::tests::a_machine_set_back_to_yesterday_overwrites_nothing; copies::tests::a_refused_look_is_not_a_missing_list; copies::tests::a_list_the_old_machine_changed_is_no_problem; an-app-deleted-on-both-machines-leaves-no-problem
Contract: GET /v1/node/copies, 200
Status: met

**DS-R632** WHEN copies are set up, also while they are off or failing, THE SYSTEM SHALL note every 5 minutes, without contacting the storage, the newest version number and checksum it saw of each app (`seen`). In step 5 it SHALL check the history against `seen` once more and raise `seen` to the new list's `to` and checksum in the same write as the intended list, so nothing is ever copied that `seen` doesn't know. It SHALL take it as "went back" when the newest number is lower than `seen`, or the seen version is there with another checksum, and no `removal` is noted. Then it SHALL leave that app's copy alone with `data_went_back`, which is stored and ends only by a person's delete of the data or app or by `startOver`, not by later versions.
Proves: copies::tests::an_older_history_never_replaces_a_newer_copy (also when it is put back to a moment between a note and a round, and when new versions were made since); copies::tests::went_back_is_not_forgotten_after_a_thinning; copies::tests::a_long_outage_is_not_going_back
Contract: GET /v1/node/copies, 200
Status: met

**DS-R633** WHEN a history can't be opened, or a row or block that would be sent doesn't fit its checksum, THE SYSTEM SHALL leave that app's copy as it is, with all its pieces, use `data_unreadable`, set DS2's state `unreadable`, and go on with the other apps.
Proves: copies::tests::a_full_copy_with_one_bad_block_is_never_sent; copies::tests::one_damaged_app_does_not_stop_the_others
Contract: GET /v1/node/copies, 200
Status: met

**DS-R634** WHEN a copied app has no register row, no page or no published files, or a user id or app folder of the last confirmed set list isn't in VAM's database, and nobody deleted them, THE SYSTEM SHALL keep their copy and the last list as they are, and use `records_missing`. VAM has no way to delete a user today; if one comes, it has to say so here.
Proves: copies::tests::a_missing_row_never_removes_a_copy; copies::tests::people_never_disappear_from_the_list
Contract: GET /v1/node/copies, 200
Status: met

**DS-R635** WHEN the key was changed in the same place THE SYSTEM SHALL send everything into a new set, and delete an app's folder in the old set only once the new set has a confirmed list for that app that reaches at least the old one's `to` (or that of a list that vanished from the storage), and the old set list after the last folder. The new rows SHALL take over `seen`, a waiting `removal`, the user ids and any stored problem of the old ones: what DS-R631 to R634 leave alone in the old set isn't written to the new one either, and its old copy stays, which only the old key opens. While the old set has a folder that no row names, or a folder in `apps` of its set list has no row (DS-R645), an app without a row in the old set SHALL get no folder in the new one either, with `records_missing`; `startOver` is the way out, which makes the old set `left`. `olderCopies` SHALL show that set until it is gone. If the place changes or `startOver` is used meanwhile, it becomes `left`. A set with why `restored` follows DS-R724 and R725 instead, but it becomes `left` in the same way, and also with any new set after a take-over.
Proves: a-new-recovery-key-replaces-the-copies; copies::tests::a_new_key_never_costs_a_copy (went back, unreadable, lost user rows, `list_changed`); copies::tests::a_new_key_never_hides_a_lost_row; copies::tests::a_replaced_set_whose_last_answer_got_lost_is_gone; copies::tests::a_broken_new_copy_does_not_end_the_old_one; copies::tests::a_vanished_old_list_does_not_end_the_old_pieces
Contract: GET /v1/node/copies, 200
Status: met

**DS-R636** WHEN the place was changed, or `startOver` was used, THE SYSTEM SHALL never touch an older set again, name it in `olderCopies` with how many deleted apps are still in it, those whose `removal` was waiting when it was left included, and have the CLI say, at that `PUT` and in `show`, that it still holds app data, how many deleted apps are among it, and that later deletes don't reach it, so the operator should delete that folder there. The entry SHALL go only when the operator says so (`forgetOlder`, also for `restored`, which makes that set `left`), never by time, and these sets SHALL not count in `deletionsWaiting`, `lastCopyAt` or the notice.
Proves: copies::tests::an_old_place_is_left_alone_and_named; copies::tests::a_waiting_delete_is_still_counted_after_a_move; vam-cli cli_tests::copies_show_names_older_copies; copies::tests::a_piece_that_was_to_go_is_counted_after_a_move
Contract: GET /v1/node/copies, 200; PUT /v1/node/copies, 200
Status: met

**DS-R637** WHEN a round starts, and right before each list is replaced and each group of deletes in a set, THE SYSTEM SHALL read the take-over note of that set, and if the signature of any fits and its `by` isn't a set in this machine's own `data_copy_sets`, send and delete nothing more in any set, set state `taken_over`, and send the notice of DS-R640 at once with its own text. Only a `PUT` that makes a new set or turns copies off ends this. A note whose signature doesn't fit SHALL be ignored and logged. A note that can't be looked up is a failed round.
Proves: an-old-machine-stops-copying-after-a-takeover; copies::tests::a_note_that_comes_during_a_round_stops_it; copies::tests::a_note_in_the_set_being_replaced_counts; copies::tests::a_forged_takeover_note_is_ignored; copies::tests::a_take_over_is_not_forgotten_while_copies_are_off; copies::notice::tests::a_take_over_is_told_although_a_notice_is_open
Contract: GET /v1/node/copies, 200
Status: met

**DS-R645** WHEN the look at a start of vamd or the daily look finds a folder in VAM's own set that no row names, or a folder in `apps` of the confirmed set list has no row, or copies are on and today's set has no row, THE SYSTEM SHALL touch nothing of it, give no app a new folder in that set, and use `records_missing`, because VAM lost its own notes: a second folder would hide the first one from later deletes. A new folder name SHALL be given only when today's set has its row, a look at that set since vamd started found no folder without a row, and every folder in `apps` of its confirmed set list has a row; the last is checked in the same step as the name. For a set that a `PUT` just made, that look SHALL be done at the start of its first round, and a set list that was never written counts as empty. `startOver` is the way out. A set in the same folder that no row names SHALL be shown in `olderCopies` as `unknown`.
Proves: copies::tests::lost_notes_never_make_a_second_copy (one row lost while vamd runs, and before a start); copies::tests::an_unknown_set_is_shown_and_left_alone
Contract: GET /v1/node/copies, 200
Status: met

### Failing, and the notice

**DS-R638** WHEN the storage can't be used THE SYSTEM SHALL end the round, set `failing`, and try again after 5, 10, 20, 40 and then every 60 minutes, without any effect on presses, saves, starts, publishes or deletes, which never wait for the storage. A request SHALL fail after 60 seconds without progress, not after a total time.
Proves: copies-catch-up-after-the-storage-was-down; copies::sender::tests::waiting_grows_to_an_hour; copies::storage::tests::a_slow_upload_that_moves_is_not_cut
Contract: GET /v1/node/copies, 200
Status: met

**DS-R639** WHEN one app can't be copied for a reason of its own THE SYSTEM SHALL go on with the others and name it in `problems`, with how many of its versions aren't in the copy. After a failed upload or delete one small request decides: if that works, the failure is the app's own. An old file that can't be deleted, and that nobody asked to delete, is named too, but no change waits for it.
Proves: copies::tests::one_damaged_app_does_not_stop_the_others; copies::sender::tests::one_upload_that_always_fails_holds_up_nobody; copies::tests::one_file_that_can_not_be_deleted_holds_up_nobody; copies::tests::an_old_piece_that_can_not_be_deleted_stops_no_copy; copies::tests::an_app_with_a_damaged_row_does_not_stop_the_others
Contract: GET /v1/node/copies, 200
Status: met

**DS-R640** WHEN the storage has failed, or a change or deletion of any app has waited after a failed try, for one hour THE SYSTEM SHALL set `stopped` and send one notice `copies.stopped`, severity `warn`, to every active operator and org admin, and again once a day while it lasts, also after restarts of vamd. The hour is measured on the running clock. An app that only has `data_unreadable` doesn't count here, since DS-R336 already told its owner, but it stays in `problems`.
Proves: copies::notice::tests::one_hour_then_once_a_day (the clock is set by the test); copies::notice::tests::a_restart_neither_repeats_nor_forgets
Contract: GET /v1/notifications, 200
Status: met

**DS-R641** WHEN the notice is written THE SYSTEM SHALL say in VAM's own words why, how many apps wait, and, if so, that deletions wait, or for `taken_over` that this machine's copies were restored on another one and what to do, with `action.target` `{kind: "node_setting", id: "copies"}`, and no address, app title or text from the storage; it SHALL resolve it when nothing waits any more and the state is `working`, or when copies are turned off.
Proves: copies::notice::tests::the_notice_says_why_and_that_deletions_wait; copies::notice::tests::working_again_clears_the_notice; copies::notice::tests::a_piece_with_deleted_data_that_stays_is_a_waiting_deletion
Status: met

**DS-R642** WHEN VAM's database can't be opened (DS-R214) THE SYSTEM SHALL run no round.
Proves: copies::sender::tests::the_fallback_store_sends_and_deletes_nothing
Status: met

**DS-R643** WHEN a round, error or event is logged THE SYSTEM SHALL give page id, code, counts and sizes, never a password, check code, signed address, title, file name or app data; a signed address SHALL be valid for 15 minutes at most, cover the `Content-MD5`, condition and list id headers, and be taken out of every error of the HTTP library. When a deletion has fully left the copies it SHALL write `vam.v1.node.copies_removed` with the page id to the audit log.
Proves: copies::tests::logs_and_errors_hold_no_secret (runs a failing and a good round and searches all output); copies::tests::a_finished_removal_is_in_the_audit_log
Status: met

**DS-R646** WHEN anything is sent THE SYSTEM SHALL leave out chats, other workspace files, connections, stored passwords, API keys, share-page statistics, pins, older published versions and calls of apps; and `vam node copies show` and the docs page SHALL say so in plain words each time, so nobody takes the copies for a full backup of VAM.
Proves: copies::tests::only_the_named_things_are_in_the_copies (puts a mark in each, unlocks everything on the pretend storage and searches it); vam-cli cli_tests::copies_show_says_what_is_not_copied
Status: met

### The command

**DS-R644** WHEN the operator uses `vam node copies set` THE SYSTEM SHALL send today's settings with the named changes (`--on`, `--off`, `--endpoint`, `--region`, `--bucket`, `--folder`, `--access-key-id`, `--password-ref`, `--start-over`, `--forget-older <path>`), and take a password only as the name of a stored secret; `vam node copies show` SHALL print state, the public key, last copy, waiting apps and deletions, problems, with the number of versions not copied, and warnings in plain words. `--off` SHALL say that copies and waiting deletions stay on the storage, and where. `--start-over` SHALL ask first.
Proves: vam-cli cli_tests::copies_set_lays_changes_over_the_settings; vam-cli cli_tests::copies_show_in_plain_words; vam-cli cli_tests::copies_off_says_what_stays
Status: met

## Where the code goes

| Part | Place |
|---|---|
| Records, lists, locking, reading and rebuilding | `crates/vam-storage/src/copy_format.rs`, with one new read in DS1's library: rows and blocks after a version, in short steps |
| Storage requests, sender, notice, settings | `crates/vam-orchestrator/src/copies/`, `node_copies.rs`, `api/node_copies.rs` |
| The commands and the key | `crates/vam-cli/src/cmd/node_copies.rs`, `copies_key.rs` |

New libraries, both named in the design: **`age` 0.11** without default features (vam-storage, vam-cli, vam-e2e) and **`rusty-s3` 0.8** (vam-orchestrator), which only signs; VAM's `reqwest` sends.
Tried on 2026-12-24 in an empty project with Rust 1.97: a file is locked, unlocked and, when cut, refused, and a request with `Content-MD5` and the list id is signed.
They add 36 crates to the lock file, most of them translation helpers of `age`. By `cargo tree` all have licences that `deny.toml` allows. `cargo deny` was not run: it is the first step of the build, which stops if it fails.
`age` uses `curve25519-dalek` 4.1.3, which `deny.toml` already ignores with a reason (RUSTSEC-2026-0620, review by 2027-02-18). That reason still holds, but the crate now guards app data.

## Tests to add

- `tests/copies_kill.rs`: a real child process with a real database and three histories sends to a pretend storage that lives in the test and survives the kills. 200 kills after a random wait and one after each step above, with saves, thinnings, deletes of data and of an app, and one new key in between.
  After each kill the reading half opens every list with the key and rebuilds every named version. At the end no unlocked file holds a deleted text. The test fails if a step was never hit, and prints its seed.
- `a_damaged_machine_changes_nothing_on_the_storage` is written before any code that deletes.
- The pretend storage can fail each request in every way of the codes, answer late, store a request it reported as failed, keep old files, and change a byte.
- **e2e:** `mock-provider` gets `provider: object-storage`, reached through the seam `VAMD_PROCESS_CONNECTOR_ENDPOINTS` (key `copies:<https origin>`, process mode only), so https stays the rule in real nodes. A process-only variable `VAMD_PROCESS_COPIES_EVERY_SECS` shortens the 5 minutes.
  New steps: `copies-key` (the runner makes a key and keeps it), `copies-settings`, and `expect: copies` (opens everything on the pretend storage with the key alone and looks for apps, people and texts).
- `two_clones_never_destroy_a_copy` runs two senders with the same database copy against one pretend storage and tries every order of their requests.
- **What no test here proves:** Amazon S3, Cloudflare R2, a slow line or a real machine. One run against a real test bucket is needed before the release (Roshan has to provide it), for DS-R602, R605, R623, R626 and R631. It must show that the conditions of DS-R631 are honoured. And that a whole machine comes back: DS7.

## Scenarios to add (VAM `e2e/scenarios/`, process)

- `copies-open-with-the-recovery-key-alone` (a press, a round, then the app, its rows and its owner are read with nothing but storage and key)
- `only-the-operator-sets-up-copies`
- `copies-that-fail-the-test-are-refused`
- `the-storage-password-never-reaches-an-agent`
- `deleted-app-data-leaves-the-copies`
- `a-deleted-app-leaves-the-copies`
- `copies-catch-up-after-the-storage-was-down` (presses work meanwhile)
- `copies-never-overwrite-another-machines`
- `a-new-recovery-key-replaces-the-copies`
- `an-old-machine-stops-copying-after-a-takeover`

Existing scenarios stay as they are and must stay green.
Docs in the same phase: a new page "Copies elsewhere" (setting up, the key, turning off old versions on S3, what leaves the copies and when), `storage/overview.md`, `orchestrator/notifications.md`, `telemetry/event-catalog.md`, `api/openapi.yaml`.

## When deleted data has left the copies (the docs say this)

| Deleted | Gone from the copies |
|---|---|
| An app or its data | In the next round, about 5 minutes, if copies are on and the storage answers. If a big file is being sent, after that file. In rare cases a cut-off request arrives late; what it stored goes a day later |
| A row in an app | With the last version that holds it (30 days that the computer was on, DS4), and up to two days more: one for the clean-up, one for the full copy |
| Older files of an app, after a new publish | In the next round |
| Anything, while copies are off | When they are on again, or when the operator empties the folder |
| Anything, in an older set that was left | When the operator deletes that folder |

## Hand-off

- **DS7 (bringing back)** builds on "On the storage" and the reading half.
  - A restored machine uses a new set. It writes the take-over note into the old one with the check code it makes from the recovery key.
  - **It must also remove the old set** once its own is complete, only as DS-R724 and R725 say, and keep the note as the last file. Otherwise later deletes never reach the old copies.
  - Listing `*/list` finds the apps. A folder in `apps` that has no list is reported as missing. One in neither `apps` nor `removedApps` is new and comes back. One in `removedApps` never does.
  - Several sets can lie in one folder. The one stored last by the storage's own time whose list opens is the default, and the command shows the others (exceptions in DS-R705).
  - **What the signature can't show:** someone who can write to the storage can put back an older state that fits together, with people who were switched off since. So the restore shows the time of the people list and of each app's newest change, and names every operator and org admin, before it goes on.
  - "Signed" means "by a machine that had the check code". A thief of the machine has it. After a theft or break-in the admin changes the storage password and makes a new recovery key; the docs of this phase say so too.
  - The agent entry has no permissions. Until the agent is installed again, an app's outside actions must be refused.
- **DS8 (Copies card)** builds on the route above, and adds `copies.stopped` to the notification settings. The form can set all but the key; for that it shows the command. It sends `basedOn`, and reads again on `copies_settings_changed`.
- **DS3 and DS4 builds:** the transaction that sets a mark to `done` also writes `removal` (DS-R629), and `deletionsWaiting` counts `started` marks of copied apps. If they are built first, DS6 adds it there.
- **Release:** Roshan looks at the two choices of the design (one key opens all, scrambled passwords). Team apps wait for DS7.

## Beyond the design

1. **`accessKeyId`** in the settings. S3 needs a name beside the password, and the design forgot it.
2. **More in the answer:** `stateSince`, `appsCopied`, `deletionsWaiting`, `problems` with `versionsNotCopied`, `storageKeepsOldFiles`, `olderCopies`, and fixed codes for errors.
3. **`startOver`** in `PUT`, and `--start-over`. It is the way out when VAM refuses to overwrite a copy (DS-R631, R632, R645) and after a take-over.
4. **`basedOn`** in `PUT`, with 409 `copies_settings_changed`, so an old form can't bring back an old key. **`forgetOlder`** takes an old place off the list.
5. **While copies are off, deletions wait too.** VAM contacts the storage for nothing, and says that copies and waiting deletions stay there (DS-R644).
6. **An old place is left alone** when the address, bucket or folder changes. VAM may no longer have access there. The operator deletes it (DS-R636).
7. **Names starting with `copies/`** can be used, seen and changed only by the operator, on all secrets routes. Today an org admin can change every org secret. A check code in use can't be changed at all (409 `copies_check_code_in_use`). The storage password must have such a name (DS-R604, R610).
8. **Storage that can't replace a file on a condition is refused** (DS-R602). It keeps two copies of one machine from destroying each other's data. Amazon documents it. Cloudflare's page only names such headers for its own extensions, so the test bucket has to show it.
9. **A copy that is newer than the machine is never overwritten** (DS-R631, R632). The design named this only for a missing app. It can stop one app's copies until the operator starts over.
10. **A list for the whole set** with the people and the names of the app folders, and two more tables. `data_copies` has one row per app and set.
11. **The agent entry also has** the machine image and size, without which a button can't start the right machine, and the names of passwords and connections it asks for, so the restore can list what is missing.
12. **The command** asks for 6 characters from the middle of the key too, because the last 6 are only its checksum, and refuses to make a key on the VAM machine unless told to.
13. **Not in the copies** either: pins, older published versions, the names of the buttons that made each version, and apps without a data folder. The command and the docs say so each time (DS-R646).
14. **Limits:** an app's copy stops before a version over 4 GiB (`too_large`, with `versionsNotCopied`), and 1 GiB of the disk stays free.
15. Two audit records, one notice target, a notice at once after a take-over, three e2e steps and one process-only variable.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | DS-R635 | approved with the spec | the coordinator, 23:17Z, for Roshan | none | Found in review: a new key must not hide an app whose record was lost |
| 2026-12-24 | DS-R622, R639, R644, R646 | approved with the spec | asked for by the coordinator, 23:14Z, for Roshan | none | Admins see what isn't in the copies: `versionsNotCopied`, and a plain list in the command and the docs |
| 2026-12-24 | DS-R600, R604, R608, R609, R617, R626, R630, R635, R636, R637, the route, both lists, two tables | approved with DS7's spec | the coordinator, 23:35Z, for Roshan | none | Found while DS7 and DS8 were specced: a restore needs six more facts and its own rules for the old set, and copies must be able to be turned off without a password. Text in 7-bringing-back.md, "Changes to earlier specs" |
| 2026-12-25 | DS-R620 | A (wording) | none needed | the build's PR | Found by the kill test: after a save that follows a thinning, the list no longer names the old versions, but the pieces still hold their rows. The text now says what "When deleted data has left the copies" promises |
| 2026-12-25 | DS-R604, R615, R627, R630, R635, R639 | A (wording) | none needed | the build's PR | Found by the spec review: a file that the storage refuses to delete is its app's own problem, pieces of a vanished list may be the newest bytes there are, and a delete that a person asked for doesn't wait for a full disk or a big app. The answer to a repeated request key stays as it was for all other secrets |
| 2026-12-25 | DS-R631 | B | the coordinator, 09:49Z, for Roshan | the fix's PR | Found by DS8 on a real node: after a delete on both machines `list_changed` stayed for good, turned the state to `stopped` after an hour and advised to start over, though nothing was wrong |
| 2026-12-30 | DS-R616 | B | Roshan 2026-12-30 04:20Z | the build's PR | The list has the mark of an app's own place, so that a restore makes it again without an agent (team-apps TA-R24) |
| 2026-12-30 | DS-R616 | B | Roshan 2026-12-30 18:53Z | the build's PR | The list of a shared app has the levels, each optional, and also names the people beside `org` (team-apps TA-R61) |
| 2026-12-30 | DS-R617 | B | the coordinator, for Roshan | none | Found on a real storage: apps that `operator` owns (made with the node's admin key) were copied and then left out of a restore. A restore gives them to the new machine's `operator` and says how many. Only `operator`; the format of the copies doesn't change |
