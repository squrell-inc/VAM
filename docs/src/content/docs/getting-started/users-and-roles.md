---
title: Users and roles
description: Create the first admin, use the operator bootstrap key, pick org admin, publisher, or member, name users, and change a password.
status: shipped
proves:
  - promotion-widens-a-default-key-but-not-a-narrowed-one
  - demotion-takes-catalog-writes-from-a-publisher-key
  - member-key-minted-with-catalog-write-cannot-write-the-catalog
  - member-builds-and-runs-own-draft-agent-from-a-released-skill
  - crates/vam-orchestrator/tests/key_scope_mode_tests.rs
  - crates/vam-orchestrator/tests/login_tests.rs
  - email-username-signs-in-in-any-letter-case
  - members-with-the-same-email-local-part-get-their-own-namespaces
  - new-user-gets-a-generated-id-it-cannot-choose
  - username-differing-only-in-letter-case-is-refused
  - user-path-resolves-by-id-then-by-login-name
  - generated-id-and-email-login-survive-a-restart
  - a-member-sets-their-display-name-and-sees-it-everywhere-they-appear
  - a-display-name-that-breaks-the-rules-is-refused
  - an-org-admin-names-a-user-and-creates-one-with-a-name
  - an-access-request-shows-the-requesters-display-name
  - an-org-admin-names-users-from-the-cli
  - a-catalog-agent-shows-its-owners-display-name
  - crates/vam-orchestrator/tests/vamd_username_clash.rs
  - crates/vam-orchestrator/tests/user_identity_migration_tests.rs
  - member-chats-with-a-released-agent
  - member-changes-own-password-and-signs-in-with-the-new-one
  - password-change-signs-out-every-session-and-keeps-api-keys
  - wrong-current-password-is-refused-and-attempts-are-limited
  - api-key-cannot-change-a-password
  - new-password-equal-to-current-is-refused
  - password-change-needs-an-idempotency-key
  - crates/vam-orchestrator/tests/api_tests.rs::change_my_password_success_writes_one_identity_audit_record_without_secrets
---

Isolation is always on. Every durable row has an owner. This page is how to create people on a fresh node and which login to use next.

Architecture stays on [User Isolation](/orchestrator/user-isolation/). Role and scope tables stay on [Users, keys and ownership](/orchestrator/user-isolation/#roles-and-default-scopes). Env names stay on [Daemon](/orchestrator/overview/).

## Create the first loginable admin

There is no invite email and no UI for the first user. Set a username and password **before** `vamd` starts:

```bash
export VAMD_BOOTSTRAP_ADMIN=admin
export VAMD_BOOTSTRAP_ADMIN_PASSWORD='…'
# daemon start, or:
vamd --bootstrap-admin admin   # still needs VAMD_BOOTSTRAP_ADMIN_PASSWORD
```

That user is **`org_admin`** unless the username is the seeded `operator`. The same username again is idempotent. A second distinct bootstrap admin is refused.

Then sign in:

```bash
vam login --username admin
```

The VAM app password sign-in uses the same user.

On [macOS + Lima](/getting-started/macos-lima/), export the two vars **before** `./scripts/start-vamd-lima.sh`. The script forwards them into the VM.

## Login names and user ids

A user has two names. The **login name** (`username`) is what people type. The **user id** (`userId`) is
what the node uses inside: `usr_` and 26 lower-case letters and digits, such as
`usr_mfrggzdfmztwq2lknnwg23tpoa`. The node generates it when the user is created. You cannot choose it:
`POST /v1/users` with a non-empty `userId` is a 400. It is not made from the login name, so renaming a
login name never changes the id.

A login name is ASCII letters, digits and `._+@-`, with at most one `@`, up to 254 characters. An email
address works. It may not start with `usr_`, may not be `bootstrap` (reserved), and may not equal
another user's id. The name keeps the case it was typed in, and every screen shows it that way.

Names are unique ignoring letter case: `Ada@Example.com` and `ada@example.com` are one name, and the second
create is a 409. Sign-in ignores case too, so `ADA@EXAMPLE.COM` signs in as `Ada@Example.com`. Login also
accepts a user id.

Routes under `/v1/users/{x}/keys` and `vam keys create --user-id` take either a user id or a login name in
any case. The node reads `x` as a user id first, then as a login name. If a legacy name and a different
user's id are the same string, the id wins. Routes that take only an id (`deactivate`, `password`,
`publish-grant`, catalog reassign) still take only an id.

Users that exist already keep their ids and names. Nothing is renamed on upgrade.

Each user gets a URN namespace of their own when they are created. It is the login name lowercased; for an
email name the part before the `@`, without a `+tag`: `Ada.Lovelace+work@Example.com` gives `ada.lovelace`.
When another user already has it, a short suffix is added (`ada.lovelace-k3f2qa`). It never changes, a
rename included. `GET /v1/me` shows it as `defaultNamespace`, and `GET /v1/users` as `namespace`. On the
first start after an upgrade, `vamd` gives existing users one and logs a line for each user whose
namespace changed; their drafts stay theirs. See [Member agents](/orchestrator/member-agents/#namespaces).

### Two names that clash

A node that held `Bob` and `bob` before this rule refuses to serve, and refuses `--init`, until all but one
name in each group is renamed. It exits with code 1, lists each group with the user ids, and names the fix.
Rename offline, from the host, with the id from the list:

```bash
vamd --rename-user usr_mfrggzdfmztwq2lknnwg23tpoa bob-2
```

`--rename-user <user_id> <new_username>` checks the new name by the rules above, prints the old and new
name and exits. Like `--reset-password`, it works on a database that has clashes. Start `vamd` again after
the last rename. There is no HTTP route for a rename.

## Display names

A user can have a **display name**, the name other people see. It is optional. Until one is set, people see
the login name. The user sets their own with `PUT /v1/me/display-name`, and an org admin sets anyone's with
`PUT /v1/users/{id}/display-name` or `vam users set-name <user-id> "<name>"`. An empty name clears it.
`POST /v1/users` and `vam users create --display-name` take one at create time, and `vam users ls` shows a
NAME column.

A display name is trimmed and is 1 to 64 characters. It may not hold a control character, a
bidirectional control or a zero-width character, and it may not equal another user's login name (ignoring
letter case). Two users may share a display name. A refused name is a 400 that starts
`display_name_invalid:`. A new login name that equals another user's display name is a 409
(`username_matches_display_name:`).

The node reads the name from the user each time, so a change shows on the next read everywhere:
`displayName` on `GET /v1/me`, `POST /v1/login` and the users list, `label` on access requests and agent
admins, and `owner` (`userId`, `label`, `username`) on agents, skills and skill packages that a user owns.
Items installed from a marketplace have no `owner`.

## Operator is not that admin

- Seeded user `operator`. There is one.
- Signs in with the **bootstrap API key** (`VAMD_BOOTSTRAP_API_KEY`, or the admin key `vam node init` shows once on the first run; `vamd` never logs it). That is not a password.
- Node owner: `keys:admin`, `brokers:admin`, plus user admin. Use it for the daemon, broker install, and CI.
- Do not use it as a tenant login in the VAM app day to day.
- `bootstrap` is reserved to that key. No user can be named `bootstrap` (any letter case), and no API key can be minted with the name `bootstrap` or the principal `User::"bootstrap"`; the node answers 400.

`admin` in conversation means **`org_admin`**, not operator.

## Four profiles

Exactly one role per user.

| Profile | Who | When to use |
|---|---|---|
| `operator` | Bootstrap key / seeded `operator` | Host, keys, brokers. Not a tenant persona. |
| `org_admin` | First `VAMD_BOOTSTRAP_ADMIN` user, later tenant admins | Create users, reset passwords, grant publish, org secrets, models and the money limit per run, reassign catalog. Org settings in the VAM app. |
| `publisher` | Member who received `publish:grant` | Write catalog and **release**. Save own draft agents with no member rules. Draft + released workspaces. |
| `member` | Default, including seeded `local` | Run released agents, and save and run **own draft agents** built from released parts (`agents:draft`, see [Member agents](/orchestrator/member-agents/)). Own sessions, runs, user-scope secrets. No skill, playbook or policy write, no release. |

A key's scopes follow the live role of its user. A key minted with no scope list gets the role's scopes, so promoting the user widens it and demoting the user narrows it. A key minted with a list is capped by the role and never widened past that list. The bootstrap key keeps its scopes. The key listing shows the list the key was minted with; `GET /v1/me` shows the scopes it has now. The scope `agents:draft` is in every role's defaults and lets a key save the owner's own draft agents. Releasing an agent needs `catalog:write` and `publish:grant` on the key, and the key's user must own the agent. For example, a key minted with no list for a member gets the member scopes, and the same key gets the publisher scopes after a promotion. A key minted with `["agents:draft", "runs:write"]` keeps those two scopes whatever the role, and a demotion can only remove from them. A queued message starts with the live scopes of its sender.

Proved by `promotion-widens-a-default-key-but-not-a-narrowed-one`, `demotion-takes-catalog-writes-from-a-publisher-key` and `member-key-minted-with-catalog-write-cannot-write-the-catalog`. A member saving their own draft is proved by `member-builds-and-runs-own-draft-agent-from-a-released-skill`.

## Who can change a password

There are three ways, for three situations.

| You want | Who may do it | How | What it needs | What happens |
|---|---|---|---|---|
| Change your own password | Anyone signed in with a password session, any role, the operator too | `vam passwd`, or `POST /v1/me/password` | Your current password | Every session of yours is signed out. Your API keys keep working. Five wrong current passwords, then a wait. |
| Reset another user's password | An org admin (`users:admin`). Not the operator's password. | `POST /v1/users/{id}/password` | No current password | Their sessions are revoked. Their API keys keep working. |
| Reset any password, the operator's too | Whoever has a shell on the node host | `vamd --reset-password` | Host access | Sets the password from the host. |

An API key cannot change a password, not even the key of the same user. Run `vam login` first, then `vam passwd`.

A successful change of your own password is recorded in the audit ledger as `vam.v1.user.password_changed`, with no password in it (`crates/vam-orchestrator/tests/api_tests.rs::change_my_password_success_writes_one_identity_audit_record_without_secrets`). An admin reset (`POST /v1/users/{id}/password`) and `vamd --reset-password` are not audited yet.

### Change your own password

```bash
vam login --username admin --password-from-env OLD_PW
vam passwd
```

`vam passwd` asks for the current password, the new one, and the new one again. Nothing you type shows on screen. It prints:

```text
Current password:
New password:
Repeat new password:
password changed; every session was signed out. Run vam login.
```

A script names the two variables instead of typing. The password is never an argument:

```bash
vam passwd --current-password-from-env OLD_PW --new-password-from-env NEW_PW
```

After a change, sign in again with the new password. The node signs out every session of that user, this one included, and the CLI drops the stored session from its config file. An API key that was stored with `vam config set-key` stays.

What the node refuses, as `vam passwd` shows it:

```text
Error: Wrong: current password is incorrect.
Expected: your current password (five wrong tries, then a wait).
Fix: vam passwd.

Error: Wrong: new password must differ from the current password.

Error: Wrong: changing a password needs a password session (vam login); API keys cannot change a password.

Error: Wrong: too many wrong password attempts; retry after 33s.
```

The limit is five wrong current passwords per user. One more try comes back every 60 seconds. It is on even when `VAMD_RATE_LIMIT=off`. A node restart clears the count (no test proves that part).

Login names and ids are proved by `new-user-gets-a-generated-id-it-cannot-choose`, `username-differing-only-in-letter-case-is-refused`, `email-username-signs-in-in-any-letter-case`, `user-path-resolves-by-id-then-by-login-name` and `generated-id-and-email-login-survive-a-restart`; the clash refusal and `--rename-user` by `crates/vam-orchestrator/tests/vamd_username_clash.rs`. Passwords are proved by `member-changes-own-password-and-signs-in-with-the-new-one`, `password-change-signs-out-every-session-and-keeps-api-keys` (sessions end, keys stay), `wrong-current-password-is-refused-and-attempts-are-limited` (the wrong password and the limit), `api-key-cannot-change-a-password`, `new-password-equal-to-current-is-refused`, and `password-change-needs-an-idempotency-key`. The route and its errors are on [Host API](/orchestrator/api/).

## Which page next

| You want | Open |
|---|---|
| Mac + Lima copy-paste | [macOS + Lima](/getting-started/macos-lima/) |
| Five-minute daemon start | [Quickstart](/getting-started/quickstart/) |
| Install CLI and `--bootstrap-admin` | [Installation](/getting-started/installation/) |
| `vam login` / keys | [CLI reference](/getting-started/cli/) |
| Full `VAMD_*` table | [Daemon](/orchestrator/overview/) |
| Role and scope tables | [Users, keys and ownership](/orchestrator/user-isolation/#roles-and-default-scopes) |
| Member draft agents | [Member agents](/orchestrator/member-agents/) |
| Isolation invariants | [User Isolation](/orchestrator/user-isolation/) |
