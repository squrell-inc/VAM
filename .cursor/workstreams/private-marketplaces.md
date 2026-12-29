# Workstream: Private marketplaces

```yaml
status: shipped   # 2026-12-29, v0.1.0-rc.11
slug: private-marketplaces
current_phase: PM1
branch: feat/private-marketplaces
design_docs:
  - design/private-marketplaces.md
specs:
  - spec/features/private-marketplaces/1-vam-reads-private-repos.md
```

## Goal

An org admin installs agents from a private github.com repo with a read-only key, on nodes whose operator allows
it. Done when PM1 (VAM) and PM2 (Squrell App) are verified and released, node first.

## Out of scope

The spec's "Out of scope", and the later "Connect GitHub" with a Squrell GitHub app.

## Locked decisions

By pointer; do not re-litigate here.

1. `design/private-marketplaces.md` sections 2 to 9; the spec's `locked_decisions_relied_on` and "The fields".
2. Wave PRs run no CI (owner). The session runs the tests; a separate Sonnet reviewer checks each PR against the
   spec. CI runs on the release PR into `main`.
3. Commits: DCO sign-off, no AI trailers.

## Phases

| Phase | Name | Repo | Depends on | Plan |
|---|---|---|---|---|
| PM1 | VAM reads private repos | VAM | rc.10 on `main` | verified on the lane 2026-12-26 (#568, #573, #574) |
| PM2 | The Marketplace screen | Squrell-App | PM1's fields | built, verified against a made-up node (Squrell-App #156); a real PM1 node is open |

### Phase PM1: VAM reads private repos

**Exit:** the seven scenarios `active` and green, PM-R1 to PM-R28 `met`, the existing marketplace scenarios green.

#### Scenario delta

| Scenario | Proves | Red today because |
|---|---|---|
| `a-private-repo-is-added-with-a-key-and-its-agent-installs` | R5, R14, R18, R19, R23 | `accessKey` is an unknown field: 400 |
| `a-refused-key-changes-nothing` | R5, R6, R8, R12, R19, R21 | the 400 has another message |
| `an-expired-key-keeps-the-listings-until-a-new-one-works` | R4, R8, R9, R12, R13 | as the first |
| `a-removed-key-makes-the-marketplace-public-again` | R4, R9, R10, R23 | as the first |
| `private-marketplaces-are-off-unless-the-node-allows-them` | R1, R2, R7, R23 | no `privateAllowed` in the list |
| `turning-the-setting-off-pauses-private-marketplaces` | R2, R3, R4, R10 | as the first |
| `an-admin-manages-a-key-from-the-command-line` | R24, R25 | no such command |

#### Waves

One at a time, each a PR into the lane. Built by the session itself; reviewed by a read-only Sonnet 5.5 agent.

| Wave | Items | Requirements | Depends on | Status | PR |
|---|---|---|---|---|---|
| W0 | The runner: a repo that asks for a key, `marketplace-put` and `git-key` steps, `restart-vamd` with settings, the search for a key. The seven scenarios as `pending` | all, as tests | spec | [x] | #568 |
| W1 | The lock that ends too early, with a test that fails first (R22). The setting, the locked key, reading with it, the routes, the audit events, `openapi.yaml` and the SDK's types. Six scenarios `active` | R1 to R23 | W0 | [x] | #573 |
| W2 | `vam marketplace add --private` and `key`, `ls` marks, the guide and the docs. The seventh scenario `active` | R24 to R28 | W1 | [x] | #574 |

#### Open questions (defaults taken)

1. How a key goes with its marketplace when an older VAM removes it: a trigger in the database, because older code
   deletes only the rows it knows.
2. Where a key is opened: inside the one function that starts Git, for each network call, so no caller holds it.

## Before release

One test with a real private repo and a real read-only key, also expired and for a repo it may not read. Roshan
makes both. Cloud machines can't do it: their network adds its own GitHub login.

## Progress log

| Date | Phase | Note |
|---|---|---|
| 2026-12-26 | PM1 | Tracker opened; wave plan sent to the coordinator |
| 2026-12-26 | PM1 | W0 to W2 in the lane, each reviewed; spec `verified`. Open: the test with a real private repo (above), PM2 against a real node |
