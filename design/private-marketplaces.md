# Private marketplaces: design

26 December 2026. Read against VAM main `51058d0` and Squrell App main `c374a85`. Nothing has been built. The scope is approved: [scope page](https://claude.ai/artifact/RgijDDvGKyMLEo8qCYYw58).

**Approved by Roshan on 26 December 2026**, with the three answers in section 9.

## 1. What it solves

A company can install its own agents from a private GitHub repo, so its work is no longer public. Squrell turns this on per node, so it can be a paid feature.

## 2. How it works

**Adding a private marketplace**

```mermaid
flowchart TD
  A["Admin enters address, domain and key"] --> S{"Setting on?"}
  S -->|"no"| R1["Refused: private marketplaces are off on this node"]
  S -->|"yes"| C{"Address and<br/>key type OK?"}
  C -->|"no"| R2["Refused, saying what is wrong"]
  C -->|"yes"| G["VAM reads the repo with the key"]
  G -->|"GitHub says no"| R3["Nothing is saved. The message says what to check"]
  G -->|"the index is broken"| R4["Nothing is saved. Same message as today"]
  G -->|"works"| K["Marketplace and locked key are saved together"]
  K --> L["Shown with Unverified and Private badges"]
```

**Replacing a key**

```mermaid
sequenceDiagram
  actor Admin
  participant App as Squrell App
  participant VAM
  participant GitHub
  Admin->>App: Pastes a new key
  App->>VAM: Change marketplace, with accessKey
  VAM->>GitHub: Lists the repo's tags with the new key
  alt GitHub refuses it
    GitHub-->>VAM: No
    VAM-->>App: 400, and the old key stays
  else It works
    GitHub-->>VAM: Tags
    VAM->>VAM: Locks the new key over the old one
    VAM->>GitHub: Full read, as Refresh does
    VAM-->>App: The marketplace, never the key
  end
```

**The states of a marketplace**

```mermaid
stateDiagram-v2
  state "Public: no key saved" as Public
  state "Private: read with the key" as Private
  state "Key refused: shows an error" as Refused
  state "Paused: setting is off" as Paused
  [*] --> Public: added without a key
  [*] --> Private: added with a key
  Public --> Private: key added
  Private --> Refused: key expired or removed on GitHub
  Refused --> Private: new key works
  Private --> Paused: setting turned off
  Paused --> Private: setting turned on
  Private --> Public: key removed
```

- **"Private" means that VAM holds a key.** There is no second switch that could disagree with it.
- **After a key is removed,** VAM reads the repo without a login, like any public one. If the repo is still private, the reads fail and the app says so.
- **Installed agents keep working in every state.**

**How Git gets the key.** VAM starts Git with the key in that one process's private environment, tied to `https://github.com/`. It is not in the command line or in a file. Git's network path stays the same as today.

I tested this with Git 2.43 and a small stand-in server:

| Check | Result |
|---|---|
| A good key reads the repo | Yes |
| The key reaches VAM's own network guard | No |
| The repo redirects to another host | Git stops. Even with redirects allowed, the key isn't sent there |
| A wrong key and no key | Git gives the same unclear message, so VAM writes its own |

Not tested: a real private GitHub repo. This machine's network adds its own GitHub login, so a test here would prove nothing.

## 3. Data

One new table, `node_marketplace_keys`. VAM alone reads and writes it.

| Field | Type | Meaning |
|---|---|---|
| `marketplace_id` | text, one row per marketplace | Which marketplace |
| `nonce`, `ciphertext` | bytes | The key, locked with the vault's master key |
| `added_at` | time | Shown in the app |
| `added_by` | user id | Who added it |

- **Why not the normal secrets table:** a tool, a connector or the secrets screen can ask for those by name. This table has no such way in.
- The marketplace and its key are saved, and deleted, together.

## 4. Interfaces

No new route. All of these stay for org admins only.

| Route | New in the request | New in the answer |
|---|---|---|
| `GET /v1/marketplaces` | | `privateAllowed` on the list. `private` on each marketplace, and `accessKeyAddedAt` when it has a key |
| `POST /v1/marketplaces` | `accessKey`, optional | The same two fields |
| `PUT /v1/marketplaces/{id}` | `accessKey`: a new key replaces, an empty one removes. `enabled` becomes optional, but one of the two must be there | The same two fields |

| Error | When |
|---|---|
| 400 | Wrong kind of key, not github.com, or GitHub refuses the key. An empty key when adding |
| 403 | Not an org admin, as today |
| 409 | The setting is off, or the marketplace is Squrell's own |

**Setting:** `VAMD_PRIVATE_MARKETPLACES=on` or `off`. Not set means off. With any other value VAM doesn't start, and it says why.

**Command**

| Command | What it does |
|---|---|
| `vam marketplace add <url> --publisher-domain <domain> --private` | Asks for the key without showing it |
| `vam marketplace key <id>` | Replaces the key. `--remove` takes it away |
| `--access-key-from-env <NAME>` on both | For scripts: reads the key from a variable, as `vam users create` does |

**Squrell App,** on the Marketplace screen:

- A "Private repo" tick box, shown only when `privateAllowed` is true. It opens the key field and a link to the guide.
- A Private badge, and "Key added on 26 December 2026".
- "Replace key" and "Remove key" on each private marketplace. Removing asks first.
- "Paused: private marketplaces are off on this node" when the setting is off.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Nobody can read the key back | No answer, log, error or list holds it. VAM also strips it from any text Git prints |
| Agents and tools can't reach it | It isn't in the secrets they can ask for, and it never enters an agent's machine |
| It goes to github.com only | The address must be exactly `github.com`, checked on every read |
| VAM only reads | It never pushes. A read-only key makes sure of it |
| The same checks before an install | Fixed versions, reserved domains and the summary of what a listing can reach stay |

**VAM can't tell from the key itself** whether it is read-only or limited to one repo. The guide shows the right boxes to tick.

**The limits of the lock:** someone with full control of the node's machine can get the key, as with every secret in the vault. The repo's files that VAM has read also sit unlocked in its data folder.

## 6. Failure paths

| What happens | Result |
|---|---|
| The key expires or is removed on GitHub | The marketplace shows "GitHub refused the access key. It may be wrong, expired, or not allowed to read this repo." The last listings stay visible. Installs and updates stop |
| The company must approve keys and hasn't yet | The same message. The guide explains it |
| GitHub is down or slow | Today's network error, not the key message |
| A private repo is added without a key | "This repo doesn't exist, or it is private." |
| The setting is turned off | VAM stops reading private repos. Adding, refreshing, installing and updating answer 409. A key can still be removed |
| VAM stops while a key is being saved | Either the old state or the new one, never half |
| The vault's master key is lost | The key can't be opened. The admin pastes a new one |
| VAM goes back to an older version | Private marketplaces fail to read. Installed agents keep working |

## 7. What it changes in existing designs

| Existing piece | Effect |
|---|---|
| Decision D23, "a public Git repo" | **Deviates.** Approved by Roshan on 26 December 2026 |
| How VAM runs Git (`marketplace/fetch.rs`) | Extends: one header for one host |
| The vault (`secrets.rs`) | Extends: locks and opens a key for the new table |
| Marketplace routes and the 6-hour check | Extends |
| Install, version pins, access rules, badges for trust | Builds on, unchanged |
| Audit log | Extends: two events (decision 2) |

## 8. Phases

1. **PM1, VAM reads private repos:** the setting, the locked key, the routes, the command and the guide. Size M. After the release now being prepared.
2. **PM2, the app:** the tick box, the badge, and replacing or removing a key. Size S. Can be built beside PM1, against the fields above.

**Before release:** one test with a real private GitHub repo and a real read-only key. Roshan makes both.

## 9. Decisions

Taken by Roshan on 26 December 2026.

1. **VAM accepts only GitHub's "fine-grained" keys.** They start with `github_pat_` and can be limited to one repo and to reading. The older "classic" keys open every repo that person can reach. The catch: an outside collaborator can't make a fine-grained key for the company's repo, so a member must do it.
2. **Adding, replacing and removing a key goes in the audit log:** who, when and which marketplace, never the key. Two event names: `vam.v1.marketplace.key.put` and `vam.v1.marketplace.key.deleted`.
3. **`vam marketplace key <id>` is a new command,** to replace or remove a key.

Sources: GitHub Docs on [access keys and their limits](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) and [company rules for keys](https://docs.github.com/en/organizations/managing-programmatic-access-to-your-organization/setting-a-personal-access-token-policy-for-your-organization). I read these through search results.
