---
title: Use a private GitHub repo as a marketplace
description: Make a read-only access key for one GitHub repo, give it to your node, and replace it before it ends.
status: shipped
proves:
  - a-private-repo-is-added-with-a-key-and-its-agent-installs
  - a-refused-key-changes-nothing
  - an-expired-key-keeps-the-listings-until-a-new-one-works
  - a-removed-key-makes-the-marketplace-public-again
  - private-marketplaces-are-off-unless-the-node-allows-them
  - turning-the-setting-off-pauses-private-marketplaces
  - an-admin-manages-a-key-from-the-command-line
---

Your company can keep its agents, skills and connectors in a private repo on github.com and install them on a
VAM node like those of a public marketplace. The node reads the repo with an **access key** that you make on
GitHub. An org admin gives the key to the node once. Nobody can read it back, and no agent or tool can reach it.

## Before you start

- **The node allows it.** Private marketplaces are off by default. Whoever runs the node sets
  `VAMD_PRIVATE_MARKETPLACES=on` for vamd and restarts it.
- **Git 2.31 or newer** is installed on the node.
- **The repo is on github.com.** Other Git hosts work for public marketplaces only.
- **You are a member of the company that owns the repo on GitHub.** An outside collaborator can't make this kind of
  key for the company's repo. Ask a member to make it.
- You are an org admin on the node.

## Make the key on GitHub

VAM takes only GitHub's *fine-grained personal access tokens*. They start with `github_pat_`. The older "classic"
tokens open every repo a person can reach, so VAM refuses them.

1. On GitHub, open **Settings**, then **Developer settings**, **Personal access tokens**, **Fine-grained tokens**,
   and choose **Generate new token**.
2. **Token name:** one you will recognise later, such as `VAM marketplace`.
3. **Expiration:** pick an end date, and put a reminder in your calendar a week before it.
4. **Resource owner:** the company or person that owns the repo.
5. **Repository access:** **Only select repositories**, then pick the one repo.
6. **Permissions:** under the repository permissions, set **Contents** to **Read-only**. GitHub adds read-only
   **Metadata** by itself. Give it nothing else.
7. Choose **Generate token** and copy it. GitHub shows it once.

:::caution
VAM can't tell from the key whether it is read-only or limited to one repo. Check steps 5 and 6 yourself.
:::

### When the company must approve the key

Some companies approve each key first. GitHub then marks yours `pending`, and until an owner of the company approves
it, it can't read the private repo. VAM says "GitHub refused the access key" in that time. An owner finds the request
in the company's settings on GitHub, under **Personal access tokens**, **Pending requests**. Add the marketplace after
the approval.

If the company isn't in the **Resource owner** list, it has blocked these keys, or you aren't a member of it.

## Add the marketplace

```bash
vam marketplace add https://github.com/acme-example/vam-agents \
  --publisher-domain agents.acme.example --private
```

The command asks for the key and doesn't show it. In a script, put the key in a variable and name the variable:

```bash
vam marketplace add https://github.com/acme-example/vam-agents \
  --publisher-domain agents.acme.example --access-key-from-env REPO_KEY
```

The node reads the repo with the key before it saves anything. If GitHub refuses the key, nothing is added.
After that, everything works as with a public marketplace: `vam marketplace ls` marks it `private`, and
`vam catalog import` installs from it.

## Replace the key

Make a new key as above, then:

```bash
vam marketplace key <id>
```

The id is in `vam marketplace ls`. The node tries the new key first and keeps the old one if GitHub refuses the new
one, or if GitHub can't be reached. Then delete the old key on GitHub.

The same command gives a key to a marketplace you added while its repo was still public.

## When a key ends

`vam marketplace ls` shows "GitHub refused the access key. It may be wrong, expired, or not allowed to read this
repo." The last listings stay visible and installed agents go on working. Installing and updating from this
marketplace stop until you replace the key.

## Remove the key

```bash
vam marketplace key <id> --remove
```

The node then reads the repo without a key, which works only if it is public. `vam marketplace rm <id>` removes the
marketplace and its key together; the node refuses it while something from the marketplace is installed. Neither
command deletes the key on GitHub, so delete it there too.

## When the setting is turned off

The node stops reading private marketplaces, and `vam marketplace ls` marks them `private, paused`. Installed agents
go on working. You can still remove a key, or a marketplace with nothing installed from it. When the setting is on again, everything continues with
the saved key.

## Where the key goes

- The node keeps it locked with the [vault](/security/secret-management/)'s master key. It isn't among the secrets that
  agents, skills and connectors can use.
- The node sends it to `https://github.com` only, and only to read.
- It isn't in answers, logs or errors. The [audit log](/telemetry/overview/) records who added, replaced or removed a
  key, and when.
- Someone with full control of the node's machine can get it, as with every secret in the vault. The files that
  the node has read from the repo are in its data folder without a lock.
