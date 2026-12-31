---
feature: data-sets
code: DS (DS7 uses DS-R700 to DS-R799)
lane: feat/data-sets
phase: DS7
title: Bringing back
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator, under Roshan's delegation of 2026-12-24 19:31Z, with every item of "Beyond the design" (23:35Z) and the four last fixes (23:38Z)
approved_at: 2026-12-24T23:38:01Z
owner_page: https://claude.ai/artifact/JuC7gv7GxsNa7828JBqojD
design: https://claude.ai/artifact/RBfMrUXQ1NNYYBnGHKeKvn (sections 2 to 6, phase DS7); repo copy design/data-copies.md
tracker: .cursor/workstreams/data-sets.md
repos:
  - VAM           # vam-storage, vam-orchestrator, vam-cli, vam-e2e, e2e/, docs/
new_routes: []
changed_routes:
  - GET /v1/node/copies, PUT /v1/node/copies          # `olderCopies.why` gets `restored`, and `forgetOlder` takes it (beyond the design)
  - the route that starts an outside action of an app # an existing code, `agent_not_runnable`, at the start too (DS-R718)
depends_on_specs:
  - 1-history-file.md (DS1), 2-data-moves-in.md (DS2): the history, the register `data_sets`.
  - 6-copies-elsewhere.md (DS6): "On the storage", the reading half, DS-R609 to R614, R626 to R637, R645, with the additions under "Changes to earlier specs".
locked_decisions_relied_on:
  - A machine that isn't empty is refused, and VAM doesn't start with half of the data (design section 6).
  - VAM never stores the recovery key (section 3). `--check` changes nothing (section 9, 4).
---

# DS7: Bringing back

Line numbers are VAM `692c8b4`. Planned tests are in crate `vam-orchestrator`: a name with underscores and no path is in `restore::tests`, one with hyphens is a scenario. "Set", "list", "piece", "look", "note" and "check code" are DS6's words. Also:

| Word | Meaning |
|---|---|
| Old set, new set | The one brought back, and the one this machine then makes |
| Whole | An app with its files and every version its list names, all checked |
| Marker | The file `restore.json` beside VAM's database: a restore has begun. It holds a random id |
| Switch | The one database commit that makes the restore count (step 7) |

## Intent

An empty machine gets apps, data, owners and people back from the storage and the recovery key alone.
Two rules carry the phase: **nothing is back before every version was checked (DS-R709), and nothing leaves the old copy before the new one is complete (DS-R724).**

## Out of scope

- Restoring onto a machine that has data, one app alone, or two sets together.
- What isn't in the copies: chats, other files, whole agents, older published versions, pins, read statistics, connections, passwords, all keys, App limits.
- A set whose people list is damaged. Nobody would own the apps, so it is refused (DS-R705).
- Who else may use an agent: the copies name only the app's own people (DS-R618), so an admin approves the others again.
- The Copies card: DS8.

## How it runs

`vam node restore` starts the `vamd` beside it, as `vam node init` does (`node_install.rs:670`), as `vamd --restore`, with the settings of `/etc/vam/vamd.env`, and hands over the terminal.
So key and password are only ever in one process. `vamd` branches off before it opens a database or makes certificates (beside `--preflight`, `vamd.rs:203`).
For a new machine: `vam node init --no-start`, `vam node restore`, `systemctl start vamd`.

| Step | What | If cut off here |
|---|---|---|
| 1 | Take the lock. Is the machine empty? Ask for storage and key, read every list, show it, ask for a yes | Nothing changed |
| 2 | Write the marker and force it to disk | VAM refuses to start. The command, run again, clears the leftovers and starts at 1 |
| 3 | App by app: fetch each piece still locked, check it, build the history in `restore-work/`, check every version. If anything isn't whole, show it and ask for a second yes (DS-R731) | As 2 |
| 4 | Look at all lists again, and fetch again what changed | As 2 |
| 5 | Move histories, workspaces and pieces of files into place, forced to disk | As 2 |
| 6 | Make VAM's `secrets.key` if there is none, forced to disk | As 2 |
| 7 | **The switch: one commit, forced to disk,** with people, workspaces, apps, register, copy settings, both `copies/` secrets, the rows of both sets and the marker's id | Before it: as 2. After it: all is back, and a start of VAM or the command again does the rest |
| 8 | Remove marker and `restore-work/` | The next start of VAM does it |
| 9 | Write the take-over note into the old set, then look at its lists once more | VAM writes the note before it changes anything else on the storage (DS-R722) |
| 10 | Make an admin key if there is none, show it, print the list of what needs a hand | Run the command again: it does this step alone |
| Later | VAM sends the new set, and when that is complete removes the old one | The next round goes on |

## What the admin sees

```
This machine is empty: /var/lib/vam/state.db, /var/lib/vam/drive9
Storage address, region, bucket, folder, access key id: ...
Storage password (hidden):
Recovery key (hidden):

Copies: vam/9c1f, made by VAM 0.3.0. 14 apps, 9 people. No list: 1 app (folder 77ab)
Not readable with this key: vam/5e20, last written 24 Dec 2026 19:47 UTC
People list from: 24 Dec 2026 17:00 UTC. Newest change: 24 Dec 2026 19:42 UTC
  Orders      anna    24 Dec 2026 19:42
  ...
Can manage this VAM afterwards: anna, ben (org admins), and the operator
Other copies here: vam/03be, newest change 2 Nov 2026, 11 apps

Before you say yes:
- Do times and admins look right? Someone who can write to your storage could have put
  back an older state. VAM can't see that.
- Is the old machine off? What it didn't send isn't here. If it runs, stop it now.
- The old machine stops copying from now on, and its copies go once this machine has made
  new ones. Only trying? Stop here and use `vam node restore --check`.
- This machine's own admin "setup" goes. (Or: stays, because no admin in the copies can sign in.)
Bring this back? Type yes:
```

```
Back: 13 apps, 9 people, 1,204 versions, all checked.
Not whole:
  Orders (anna): back up to version 128, 24 Dec 19:12. Versions 129 to 134 are damaged.
  Folder 77ab: no list, not back.   Both old copies stay in vam/9c1f.
Needs a hand:
  Install again to chat: sales-helper 1.4.0, stock-bot 2.0.1. Until then apps send nothing out.
  Passwords: crm-token. Connections: linear. Machine image: vam/python:3 (stock-bot's apps can't start)
  New App keys and limits: Shop
  The operator's own password isn't in the copies. Use the admin key, or `vamd --reset-password operator`
Copies: on, in a new folder. The old copies go when the new ones are complete.
Admin key: vam_sk_... Save it now. It is not shown again.
Start VAM: systemctl start vamd
```

## Requirements

### The machine

**DS-R700** WHEN a restore starts THE SYSTEM SHALL take the machine as empty only if `data-sets/`, `workspaces/`, `sessions/` and `kept/` hold nothing and every table of VAM's database, if there is one, is empty except for what a start of VAM writes itself: `users` with `operator`, `local` and at most one more person; `api_keys` with `bootstrap` only; `models` of source `builtin`; the preconfigured row of `node_marketplaces`; `session_tokens`; `node_operator_settings`, `notification_migrations`, `receipt_effects_marker`, `thread_tool_use_since`, and DS4's `cleanup_clock` and `cleanup_passes`. Any other table, also one added later, has to be empty.
Proves: tests/restore_bin.rs: a_fresh_vamd_is_empty (a real init, start with a bootstrap admin, and sign-in); one_row_in_any_other_table_is_not_empty (lists the tables itself)
Status: met

**DS-R701** WHEN the machine isn't empty THE SYSTEM SHALL change nothing, ask for no secret, and say what it found ("3 apps, 12 people, 1 broker"), that a restore never overwrites, and the way out: stop VAM, move database and `drive9` to another place, `vam node init --no-start`, and this command again. No option SHALL skip this. One case is not a refusal: if a restore finished here and no admin key was ever shown, the command SHALL do step 10 alone.
Proves: a-machine-with-data-is-never-restored-over; a_refusal_changes_no_byte; a_cut_before_the_key_is_shown_makes_a_new_one
Status: met

**DS-R702** WHEN vamd starts to serve, or a restore starts, THE SYSTEM SHALL hold a lock on the file `vamd.lock` beside the database until it ends, and refuse with "VAM is running, stop it first" while another process holds it. A restore SHALL also be refused while any other process has the database open, which catches an older vamd that knows no lock. Today nothing locks the folder: a second vamd on another port runs beside the first, and on the same port it stops only after it changed things (`vamd.rs:405`, `:682`, `:1032`; tried on 2026-12-24).
Proves: tests/restore_bin.rs: a_restore_is_refused_while_vamd_runs (also one without the lock), a_second_vamd_on_the_same_folder_is_refused, the_lock_goes_with_a_killed_vamd
Status: met

**DS-R703** WHEN vamd starts and finds the marker THE SYSTEM SHALL go on only if the database holds that marker's id, and then do step 8 first; else it SHALL exit before it opens anything else, also with `--init` and never with the empty stand-in database (`vamd.rs:405`), and name the command to run. That command SHALL offer to start again or only to clear up. Either way it SHALL first check the database by DS-R700 again, then empty `data-sets/`, `workspaces/` and `restore-work/`, which were empty before the marker. If the database can't be opened or isn't empty then, it SHALL remove nothing and say so.
Proves: tests/restore_bin.rs: vamd_never_starts_on_half_a_restore, a_cut_off_restore_can_be_cleared; a_marker_beside_a_database_with_data_removes_nothing
Status: met

### Asking and showing

**DS-R704** WHEN the command needs the storage password or the recovery key THE SYSTEM SHALL read them only from a hidden prompt on a terminal, refuse without one or with `--json`, have no option, variable, file or pipe for them, and never print, log, send or store them, except the password in VAM's secret store at the switch. Core dumps SHALL be off in this process. The other storage settings may be options, named as in `vam node copies set`.
Proves: tests/restore_bin.rs: the_secrets_are_nowhere (searches arguments, environment, output, files and requests), no_terminal_no_restore; an_error_never_repeats_what_was_typed
Status: met

**DS-R705** WHEN copies are read THE SYSTEM SHALL list the folder, open every set's list and app lists with the key by DS-R614, and take the set whose newest list was stored last. It SHALL order sets by the storage's own times, because machine clocks differ and `writtenAt` is inside the locked list. There SHALL be no default, and the command goes on only with `--set <name>`, if another set that opens has an app (by page id) that this one lacks, a higher version of one, or another checksum for a version number that both name, or if a set that this key doesn't open was stored after this one or in the 7 days before it. It SHALL say what is different, and for a set that doesn't open that it may hold newer apps and that the other recovery key may open it, because a key change is done app by app (DS-R635). It SHALL never mix sets: an app that the newer one lacks may have been deleted. "Wrong key", "opens, but wasn't signed with this key", "no copies here" and "the people list is damaged" SHALL be told apart. A set with a valid note SHALL be shown as "already brought back on another machine", with the time.
Proves: the_newest_set_is_taken; a_set_that_lacks_an_app_is_never_taken_silently; a_newer_set_with_older_data_is_never_taken_silently; a_half_done_key_change_is_named; each_refusal_has_its_own_words
Status: met

**DS-R706** WHEN a set was chosen THE SYSTEM SHALL first show all that the text above names: the time of the people list, each app's owner and newest change, every active org admin, the operator, the other sets, what can't be read, and the four warnings; also that the old machine seems to be running if a list is younger than 15 minutes, and else that an older list doesn't show that it is off, because VAM sends a list only when something changed. It SHALL go on only after a typed `yes`.
Proves: the_question_names_times_admins_and_other_sets; without_a_yes_nothing_changed
Status: met

**DS-R707** WHEN any list has a higher `format` than this VAM knows, or a higher `vamVersion` than its own by the rules of version numbers, THE SYSTEM SHALL refuse and name the version to install. For a development build, whose number says nothing, only the format counts. A later VAM SHALL read every older format.
Proves: an_older_vam_is_refused_with_the_version (also `rc` numbers); copy_format::tests::the_fixed_example_opens (storage, kept for good)
Status: met

### Bringing back

**DS-R708** WHEN a restore writes app data THE SYSTEM SHALL do so only in `restore-work/` in VAM's own data folder (0700, files 0600) and then move it into place, and refuse before the marker if less than twice the size of the set's pieces plus 1 GiB is free. Leftovers are removed (steps 2 and 8), but not overwritten on the disk, as in DS4.
Proves: a_full_disk_is_refused_before_anything_changed; a_disk_that_fills_up_leaves_no_half_restore; nobody_else_can_read_the_work_folder
Status: met

**DS-R709** WHEN an app is brought back THE SYSTEM SHALL check each piece's size and checksum before it opens it, build a history with the same version numbers, times, causes, people and presses, then read it back, compute every version's checksum anew and compare it with the one in the list, and count the app as whole only if all are equal.
Proves: restore::tests::equal: a_restored_machine_equals_the_source; one_wrong_block_is_never_whole; an-empty-machine-gets-everything-back
Status: met

**DS-R710** WHEN a piece of a history is missing or damaged, or a version doesn't fit its checksum, THE SYSTEM SHALL bring the app back up to the last version before it and name app, owner, that version, its time and what is lost. If no version is left, the app SHALL not come back, never with empty data. The other apps SHALL come back whole.
Proves: a_bad_piece_costs_only_what_came_after_it (each piece in turn; missing, cut, one flipped byte); a-damaged-copy-costs-one-app-its-last-versions-only
Status: met

**DS-R731** WHEN step 3 or 4 finds anything that isn't whole THE SYSTEM SHALL show it as in the final list, before the switch and before the old machine is stopped, and go on only after a second typed `yes`; on anything else it SHALL clear up as DS-R703 and leave machine and storage as they were. A request that failed (no answer, 5xx, refused) SHALL be tried again for 10 minutes and then end the restore with exit 8, never count as a missing piece. Only the storage's own "not there", or bytes that don't fit, are damage.
Proves: damage_is_shown_before_the_switch; a_storage_that_fails_is_not_damage
Status: met

**DS-R732** WHEN the app folders of a set are read THE SYSTEM SHALL name a folder in `apps` without a list as missing, bring back one that is in neither `apps` nor `removedApps`, because it is new, and never bring back one in `removedApps`, whatever lies in it.
Proves: each_app_folder_is_told_apart; a-deleted-app-never-comes-back
Status: met

**DS-R711** WHEN only the files piece of an app is missing or damaged THE SYSTEM SHALL bring back its page, workspace and data all the same, with a published version that has no files, say that it opens again once its agent publishes it at the same address, and count it as not whole. Until then presses answer 503, as today for a version without `page.json` (`app_call.rs:462`), and DS6 names it in `problems` (DS-R634).
Proves: good_data_comes_back_without_its_files; a_publish_at_the_same_path_finds_the_data
Status: met

**DS-R712** WHEN a list or piece changes or goes while it is read, as a running VAM does every 5 minutes, THE SYSTEM SHALL read the list again and start that app anew, at most 5 times, before it calls anything damaged. If lists changed by step 4, it SHALL say that the old machine is still sending and ask again. The look of step 9 SHALL come after the note is written, whoever writes it (DS-R722), so nothing can change unseen after it. An app whose list there is new or changed since the restore SHALL be kept there as DS-R725, be named by the command, in `problems` with the new code `newer_in_old_copy`, and in a notice, because its newest changes are only in the old copy. If its folder is in `removedApps`, it SHALL say that the app was deleted on the old machine, so a person should delete it here too. If only its list is gone, it SHALL say that it is no longer in the old copy, also why that can be (another restored machine may be clearing it), and not to delete it here before checking.
Proves: a_list_that_is_replaced_while_read_is_not_damage; an_old_machine_that_still_sends_is_named (also when the note is written only at a later start); an_app_deleted_on_the_old_machine_meanwhile_is_named; a_missing_list_is_never_called_a_delete
Status: met

**DS-R713** WHEN all is built and checked THE SYSTEM SHALL write all rows in one commit of VAM's database that is forced to disk, with the files of step 5 forced to disk before it. The same commit SHALL remove all sessions, and this machine's own person beside `operator` and `local`, but only if the restored people have at least one active org admin with a password. Else that person SHALL stay, and the question and the final list say so; if a restored person has the same id, name or namespace, the restore SHALL then be refused before the switch, with the advice to set this machine up again with another name for its admin.
Proves: the_order_is_files_sync_rows (a hook at every step); the_first_admin_stays_when_no_restored_admin_can_sign_in (also with a name clash); restore::tests::kill
Unproven: a real power cut. The order and the calls are checked, not the disk.
Status: met

**DS-R714** WHEN a restore is killed at any moment THE SYSTEM SHALL have either a VAM that doesn't start until the command runs again, or one that starts with everything, and the storage SHALL still hold every list and piece of the old set.
Proves: restore::tests::kill: a_killed_restore_is_nothing_or_everything
Status: met

### People and apps

**DS-R715** WHEN people come back THE SYSTEM SHALL keep every field of the list: ids, names, namespaces, roles, times and scrambled passwords, so they sign in as before, once more each; someone who was switched off stays off; API keys are gone. It SHALL refuse the set if two people have the same id, name (ignoring case) or namespace, or if one has the id or role of the operator, which a sound list never has.
Proves: people-sign-in-after-a-restore; a_clash_in_the_list_is_refused; this_machines_own_admin_goes_and_its_name_is_free
Status: met

**DS-R716** WHEN apps come back THE SYSTEM SHALL give page and workspace the ids, paths, titles, owners, audience and times of the lists, make the workspace's files from the published files of its apps, keep one published version with its old number, make the register row with state `safe`, and set the workspace's last use to now, so no clean-up takes it as idle. So a page's address and the people it is shared with stay. If two lists name the same path in one workspace, the page made later comes back, and the other is named.
Proves: restore::tests::equal; two_apps_in_one_workspace_share_its_files; a_restored_workspace_is_not_idle; an-empty-machine-gets-everything-back
Status: met

**DS-R717** WHEN a shared app comes back THE SYSTEM SHALL bring back its App with id, owner, name, stage and whether it was switched off, and the key under which a program finds each workspace (`space_create_keys`), so the same customer gets the same workspace, and how long its idle workspaces are kept (`apps.retention_json`). If sharing with the whole company was switched off, it SHALL stay off. A new machine has it on (`node_sharing.rs:24`), which would open pages to everyone.
Proves: the_same_ref_finds_the_same_workspace; company_sharing_stays_off; a_kept_app_stays_kept
Status: met

**DS-R718** WHEN an app's agent isn't installed THE SYSTEM SHALL let the owner press buttons if the copy's agent entry names them, with its machine image and size, read from a table of its own and never from the catalog; chat SHALL answer as for an unknown agent, and outside actions SHALL be refused with `agent_not_runnable` at the start and at the confirm (`outside_action_confirm.rs:749`). Once a version of that agent is released here, only the catalog counts. A row in the catalog would block that: a released version can't be replaced (`catalog_publish.rs:283`).
Proves: a-restored-app-takes-a-press-and-its-outside-actions-are-refused; app_call::tests::a_person_not_named_in_the_entry_cant_press; the_same_agent_version_can_be_installed_again
Contract: POST /v1/pages/{pageId}/calls, 200, 403
Status: met

**DS-R719** WHEN an agent entry comes back THE SYSTEM SHALL also restore who may use the agent: its visibility, its access mode and those of the app's people who may use it (all that the copy has, DS-R618), because an agent without these rows is open to everyone once it is installed again (`agent_access.rs:336`).
Proves: a_restricted_agent_stays_restricted
Status: met

**DS-R720** WHEN a restore ends THE SYSTEM SHALL list what needs a hand, by name and never with a value: agents to install, passwords, connections, missing machine images (their apps open, but presses answer 503), shared apps that need new keys and limits, and the operator's password.
Proves: the_list_names_everything_missing_and_no_value; an_app_without_its_image_opens_and_refuses_presses
Status: met

### Copies afterwards

**DS-R721** WHEN a restore switches THE SYSTEM SHALL turn copies on: a new set with the same key in the same place, the typed settings, the password as `copies/storage-password` for that host only, the check code made from the key, and `seen` (DS-R632) at each app's newest version. If the storage then refuses to write, that SHALL show as any failure of DS6 does, with its notice, never as "off".
Proves: copies-go-on-after-a-restore-and-the-old-ones-go; a_password_that_can_only_read_shows_as_failing
Contract: GET /v1/node/copies, 200
Status: met

**DS-R722** WHEN a restore has switched, and never earlier and never by `--check`, THE SYSTEM SHALL write the note into the old set, on the condition that the one there is still the one it read. If that fails, or was cut off, the restore still counts, the command says so, and VAM SHALL send and delete nothing in any set until the note is written. A valid note whose `by` is a set of this machine counts as written, so a cut right after writing it changes nothing. The look of step 9 is due until it was done. If any other valid note is there that isn't the one it read, another machine was restored from the same set first: the state SHALL be `taken_over`, with its notice (DS-R637), instead of waiting for ever. A note whose signature doesn't fit SHALL be read again and replaced. A note that can't be written is a failed round, with DS6's waiting and notice (DS-R638, R640).
Proves: no_note_before_the_switch; copies::tests::a_note_that_is_due_comes_before_everything_else; copies::tests::of_two_restores_one_goes_on; copies::tests::a_cut_after_the_note_is_no_takeover; the-old-machine-stops-after-a-restore
Status: met

**DS-R723** WHEN VAM reads a note whose `by` is one of the sets in its own `data_copy_sets` THE SYSTEM SHALL not take it as a take-over; any other valid note stops it as DS-R637 says, also one that a second restore from the same old set wrote.
Proves: copies::tests::a_restored_machine_isnt_stopped_by_its_own_note; copies::tests::a_second_restore_stops_the_first_one
Status: met

**DS-R724** WHEN every app that came back whole has a confirmed list in the new set that reaches at least the old one's `to`, or was deleted by a person since, THE SYSTEM SHALL remove those apps from the old set one by one, each only if its list there is still the one that was restored (DS-R631), then the set's list if no app is left, and keep the note for good. "The new set" is today's set, also after a new key was made meanwhile; the old set follows only this rule, never DS-R635's app by app. Another place, `startOver`, or any new set after `taken_over` SHALL make the old set `left`, so VAM never touches it again (DS-R636). A removal SHALL be noted before its first delete, and while it is noted a missing list means "go on deleting" (as DS-R628). Before that it SHALL remove nothing there, so one set is always complete. Only a person's delete reaches the old set at once (DS-R627, R628).
Proves: copies::tests::nothing_leaves_the_old_set_before_the_new_one_is_complete (stops after each app); copies::tests::a_delete_reaches_the_old_set_too; copies::tests::a_cut_removal_goes_on; copies::tests::a_new_key_before_the_new_set_is_complete; copies::tests::a_move_before_the_new_set_is_complete_leaves_the_old_one_alone; copies-go-on-after-a-restore-and-the-old-ones-go
Status: met

**DS-R725** WHEN an app came back in part, without its files or not at all THE SYSTEM SHALL touch nothing of its folder in the old set, leftover pieces included, until a person deletes the app or its data here (DS-R627, R628; not possible for an app that didn't come back) or the operator says `forgetOlder`, which deletes nothing there; `olderCopies` and `show` SHALL name that set, with why `restored`. Such a folder SHALL never keep other or new apps from being copied into the new set: DS-R635's rule for folders without a row, and the problems it carries over, don't hold for a set with why `restored`.
Proves: copies::tests::new_apps_are_copied_after_a_damaged_restore; copies::tests::the_old_copy_of_a_damaged_app_stays; vam-cli cli_tests::copies_show_names_older_copies
Contract: GET /v1/node/copies, 200; PUT /v1/node/copies, 200
Status: met

**DS-R726** WHEN the restore has switched and the machine has no admin key THE SYSTEM SHALL make one, show it once, and store it only after it was shown, so a cut never leaves a key that nobody saw. If `vam node init` made one here, that one stays and the command says so. The keys of the old machine never work here.
Proves: a_cut_before_the_key_is_shown_makes_a_new_one; the_key_of_node_init_stays
Status: met

**DS-R727** WHEN a restore has switched THE SYSTEM SHALL have written `vam.v1.node.restored` to the audit log in the same commit, with the old set, counts, and page ids and versions of apps that aren't whole; no log line or error SHALL hold a secret, a title or app data.
Proves: the_audit_record_is_part_of_the_switch; logs_hold_no_secret_and_no_data
Status: met

### The rehearsal

**DS-R728** WHEN `vam node restore --check` runs THE SYSTEM SHALL change nothing: it opens no database, takes no lock, writes no marker, and sends only reads. Pieces may lie on the disk only while locked, one at a time, in a file without a name, so a kill leaves nothing; what is unlocked SHALL stay in memory. So it can run beside a working VAM, and on any computer with `vam` and `vamd`.
Proves: a-restore-rehearsal-changes-nothing (VAM runs and copies meanwhile; all files of the node and the storage are compared); tests/restore_bin.rs: a_killed_check_leaves_no_file, check_sends_only_reads
Status: met

**DS-R729** WHEN `--check` ends THE SYSTEM SHALL have checked every version of every app in the set by the same code as DS-R709, and report the same as a restore would: apps, people, times, what isn't whole, what would need a hand here, and how much disk a restore needs. It SHALL say that the key fits, that the list was signed with its check code, which proves the one VAM stores (DS-R609), and that writing to the storage wasn't tried. It SHALL ask for key and password, but not for a yes.
Proves: check_and_restore_find_the_same_damage; a_wrong_check_code_is_found_by_check; a-restore-rehearsal-changes-nothing
Status: met

**DS-R730** WHEN either command ends THE SYSTEM SHALL use the exit codes that `vam` has (`output.rs:45`): 0 all whole; 9 something isn't whole; 5 not empty, running, or VAM too old; 3 wrong key, password refused, or not signed with this key; 4 no copies there; 8 storage can't be reached; 2 no terminal or a wrong option; 1 anything else, a "no" included.
Proves: tests/restore_bin.rs: every_exit_code
Status: met

## Where the code goes

| Part | Place |
|---|---|
| Reading and checking a set | DS6's reading half, `vam-storage/src/copy_format.rs`: one reader with two ends, "only check" and "build" |
| Steps, prompts, texts | `vam-orchestrator/src/restore/`, called from `bin/vamd.rs` |
| Note, removing the old set | `vam-orchestrator/src/copies/` |
| Starting `vamd --restore` | `vam-cli/src/cmd/node_restore.rs` |

New in the history library: make a history from given rows and blocks, and check every version without writing its files (`thin.rs:199` does this inside a thinning).
New tables: `node_restores` (id, old set, time, note written or due, per app how far it came back) and `restored_agents`. `vamd` gets `rpassword`, as `vam` has.

## Tests to add

**Written first in the build.** These four rules were approved after the last review and not reviewed again. Each gets a test that also kills VAM or the restore around the step in question, before any code that deletes:

| Rule | Test |
|---|---|
| Moved copies, `startOver` or a new set after a take-over leave the old set alone (DS-R724) | a_move_before_the_new_set_is_complete_leaves_the_old_one_alone |
| A missing list is never called a delete (DS-R712) | a_missing_list_is_never_called_a_delete |
| VAM knows its own note after a cut (DS-R722) | a_cut_after_the_note_is_no_takeover |
| This machine's first admin stays if no restored admin can sign in (DS-R713) | the_first_admin_stays_when_no_restored_admin_can_sign_in |

- **`tests/restore_equal.rs`, the proof of the phase.** A machine with 5 apps in 3 workspaces (presses, thinnings, going back, deleted files and data, a shared app, a switched-off owner) sends to the pretend storage of DS6, and an empty one restores.
  Then **every row of every history, every version rebuilt to files, every published file, and every row of every table** are compared. The test lists the tables itself, and a field that may differ is on a short list with its reason, so a new one fails until someone decides.
- A property test: 300 random histories, each also with one random damage. What comes back is an exact beginning of the source, and the report names the rest.
- **`tests/restore_kill.rs`:** a real `vamd --restore` with a real database, killed once after each step and 100 times at random; again while the old set is removed. After each kill VAM is started: it refuses, or everything is there, and the storage holds a complete set. The test fails if a step was never hit, and prints its seed.
- **Typing the secrets:** tests and the e2e runner open a pseudo terminal and type into it, so the released command needs no second way in.
- **e2e:** steps `empty-machine` (a second data folder, the same pretend storage), `restore` (`check`, `set`, answers, exit, contains, absent) and `expect: same-data`.
- **What no test here proves:** Amazon S3, Cloudflare R2, a slow line, a power cut, a real lost machine, and an app on a real microVM after a restore (build threads have no KVM). Before the release: a real `--check` and a restore from the test bucket onto an empty VM machine, with a press in an app.

## Scenarios to add (`e2e/scenarios/`, process)

- `an-empty-machine-gets-everything-back`
- `people-sign-in-after-a-restore` (and someone switched off can't)
- `a-restored-app-takes-a-press-and-its-outside-actions-are-refused`
- `a-deleted-app-never-comes-back`
- `a-damaged-copy-costs-one-app-its-last-versions-only`
- `a-machine-with-data-is-never-restored-over`
- `a-restore-rehearsal-changes-nothing`
- `copies-go-on-after-a-restore-and-the-old-ones-go`
- `the-old-machine-stops-after-a-restore`

Docs: a page "When the machine is lost" (what to keep, the commands, a rehearsal every few months, what doesn't come back), `telemetry/event-catalog.md`.

## Changes to earlier specs

Put into both specs in the same commit as this file. DS6 isn't built yet.

| Where | Change |
|---|---|
| App's list | `workspace` gets `refKey` (the stored key, already a checksum, or null). `workspace.app` gets `ownerUserId`, `createdAt`, `deactivatedAt`, `retention`. **Without `refKey` a program that asks for its customer's workspace gets a new, empty one** |
| Set's list | Gets `orgSharing`. DS-R617 also sends a new one when it changes. The fixed example gets all these fields |
| DS-R608 | `new-key` also says to keep address, region, bucket, folder and a way to a new storage password **with the key**. When the machine is gone, nothing else knows them |
| DS-R604, R609 | The restore may also write the two `copies/` secrets |
| DS-R617 | "Built-in" also means the rows `marketplace:<id>` in `users`, which aren't people |
| `data_copy_sets`, `data_copies` | Why `restored` for a set in state `replaced`, and per app "not whole" |
| DS-R626 | The daily look leaves folders of apps that aren't whole alone |
| DS-R639 and the codes | New code `newer_in_old_copy` in `problems`: the old copy has changes that this machine doesn't (DS-R712) |
| Hand-off to DS7 | The default set is the one stored last by the storage's time, not by `writtenAt` |
| DS-R635 | The whole rule is for a new key only, never for a set with why `restored` (DS-R724). That includes its rule for folders without a row and the problems it carries over (DS-R725) |
| "The route", DS-R636 | `why` gets `restored`, in the field table too; `forgetOlder` takes it too, and the set becomes `left` |
| DS-R600, the 400 row | Found with DS8: whether `secretKeyRef` and the check code are there is checked only while `enabled` is true. **Else copies can't be turned off once the password is missing** |
| `field` in a 400 | Found with DS8: always the path as in the body, like `storage.region` |
| `lastCopyAt` | Found with DS8: null again when a new set starts |
| DS-R637 | "The signature of any fits" becomes "... and its `by` isn't a set in this machine's own `data_copy_sets`" |

**Rows for the table of DS-R630:**

| What | Only when |
|---|---|
| The take-over note, written or replaced | This machine was restored from that set (`node_restores`), after the switch, and it is still the note the restore read, or one whose signature doesn't fit, or there was none |
| The take-over note, deleted | Never |
| An app's folder, one more reason | The set was restored here, the app came back whole, and the new set is complete (DS-R724) |
| The set's list, deleted, one more reason | The set was restored here and its last app folder is gone. The note stays |

**DS2:** DS-R214 gets a sentence: with a marker, vamd doesn't use the stand-in database either (DS-R703).

## Hand-off

- **DS8:** a text for `why` `restored`: see its table in DS-R807. Copies of apps that didn't come back whole stay, so nobody should delete them by hand before checking.
- **Release:** DS6 and DS7 go out together, after the real run named under "Tests". Roshan has to provide the test bucket.
- **After a restore the 30 days start again.** DS4 counts from when this machine first saw a version (DS-R401, R403), so a deleted row can stay up to 30 days longer. The docs say so.

## Beyond the design

1. **`vamd.lock`** (DS-R702), because nothing today tells a restore that VAM runs. Cost: two vamds can't share a folder any more.
2. **"Empty" is strict** (DS-R700): brokers, models or passwords set up before count as "not empty". Cost: an admin who set up first begins again.
3. **This machine's first admin goes** (DS-R713), so nobody can manage VAM who isn't in the copies. It stays if no restored admin can sign in. Cost: one account made minutes ago. An admin key made by `vam node init` stays (DS-R726).
4. **Copies go on by themselves** (DS-R721). Otherwise a restored machine has none and nobody notices. Cost: none.
5. **The old set goes only when the new one is complete** (DS-R724), not app by app at once. Else a second loss in between leaves two halves. Cost: double storage until then.
6. **Old copies of apps that aren't whole stay** until someone decides (DS-R725), because they may be the only good data. Cost: storage.
7. **No default when an older set has an app the newest lacks**, and never a mix or has older data, or when a set doesn't open with the key typed (DS-R705). Cost: one more question in a rare case.
8. **Data comes back without its app's files** (DS-R711) rather than not at all. Cost: that app waits for its agent.
9. **Agent entries live in their own table** (DS-R718), and who may use an agent comes back (DS-R719), so a re-install works and opens nothing. Cost: one table.
10. **Company sharing, App owner, switched-off mark and `refKey`** in the lists. Without them a restore opens pages or loses customers' workspaces. Cost: six fields in DS6.
11. **`--check` keeps unlocked data in memory only** (DS-R728), and needs `vamd` on that computer. Cost: about 100 MB of memory for a history of 2 GB (estimated).
12. **A second yes** when something isn't whole, before anything counts (DS-R731). Cost: someone has to stay near the keyboard.
13. **A new code, `newer_in_old_copy`,** and a notice, when the old machine sent something after the restore read it (DS-R712). Cost: one more text in DS8.
14. **Exit codes, `--set`, one audit record, three e2e steps.** For scripts, the rare choice, and the tests. Cost: small.
15. **Limits:** the operator's own password isn't in the copies (DS-R617). A cut-off restore starts from the beginning. A set with a damaged people list can't be brought back.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | DS-R712, R713, R722, R724 | approved with the spec | the coordinator, 23:38Z, for Roshan | none | Found in the last check. Not reviewed again, so their tests are written first |
| 2026-12-25 | DS-R700 | A | the build | see tracker | Empty folders `work` and `copies-work` in `data-sets/` count as nothing: a start of VAM makes them |
| 2026-12-25 | DS-R727 | A | the build | see tracker | The audit log is a file, so a commit of the database can't hold its record. The commit holds what the record says, and VAM writes it at its next start, once |
| 2026-12-25 | DS-R708 | A | the build | see tracker | The work folder is 0700, so nobody else reaches what lies in it. Histories are 0600. Pieces of published files get the mode VAM always gives them |
| 2026-12-25 | DS-R712, R725 | A | the build | see tracker | From the review. What VAM's own later look finds missing in the old copy is named in `problems` and the notice too, with the same code. A list that the old machine still changed becomes VAM's to delete, so that a person's delete here reaches it |
| 2026-12-25 | DS-R728 | A | the build | see tracker | A piece lies in a file without a name on Linux. Elsewhere the file loses its name right after it was made. A `vamd` for macOS isn't shipped, so the docs name Linux only |
| 2026-12-25 | DS-R718 | A | the build | see tracker | Until the agent is installed again, the next copies carry the facts that came back, so a second restore keeps them too |
| 2026-12-25 | DS-R709, R713, R714, R716 | A | the build | see tracker | `restore_equal` and `restore_kill` are the unit test modules `restore::tests::equal` and `restore::tests::kill`, because they need the inside of vamd. The 300 random histories with damage are in `vam-storage`. `use-machine` is a fourth e2e step |
| 2026-12-29 | DS-R716 | B | coordinator 2026-12-29 19:22Z | #623 | A workspace made again gets no `page.json` of an app made of files (full-apps FA-R39) |
| 2026-12-30 | DS-R716 | B | Roshan 2026-12-30 18:53Z | the build's PR | The people of an app come back with their levels; a list without levels brings it back for its owner alone (team-apps TA-R61) |
| 2026-12-30 | DS-R617 (with DS-R716) | B | the coordinator, for Roshan | none | The apps and workspaces that the old machine's `operator` owned come back as this machine's `operator`'s, and the question and final list name `operator` as their owner. The list says how many. `vam node restore` needs no new guard: it works on the machine's own files, at a terminal, with the storage password and the recovery key. Scenario `an-operators-app-comes-back-to-the-operator` |
