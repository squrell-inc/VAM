# Workstream: Full-blown apps

```yaml
status: active
slug: full-apps
current_phase: FA1
design_docs:
  - design/full-apps-small-app.md
specs: spec/features/full-apps/
branch: feat/full-apps   # VAM and Squrell-App
```

## Goal

An agent writes an app as a folder of short files, and the guest program `vam-app` runs it. This part covers apps with
one screen: they open at once, wake in the background, and keep their data when the tables change.

## Out of scope

- Many screens, own blocks, logic and design files (later parts of the lane). Sharing with colleagues (team apps).

## Locked decisions

Do not re-litigate without editing this list. All are from the design, approved 2026-12-29.

1. The app folder is the only app format in the end. Old apps keep working on the lane until its last part.
2. The published version is what runs. The machine sends back data only; VAM draws the page.
3. VAM never opens an app's database. The core has no network and reaches only the app's data folder.
4. The core is started for each request. It is kept running only if FA8 misses a speed goal.
5. One new route, `POST /v1/pages/{id}/open`. No new agent tool.
6. Every agent can make and use apps without a setting. A rule that names the tool as denied still wins.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

| | Phase | Needs | Spec |
|---|---|---|---|
| [ ] | FA1 The core | | `1-the-core.md`, approved 2026-12-29 |
| [ ] | FA2 Publish and press | FA1 | |
| [ ] | FA3 Tables that change | FA2 | |
| [ ] | FA4 Agents test and use it | FA2 | |
| [ ] | FA5 Every agent | FA4 | |
| [ ] | FA6 Open and wake | FA2 | |
| [ ] | FA7 In Squrell App | FA6 | |
| [ ] | FA8 The speed goals | FA7 | |
| [ ] | FA9 Company rules | FA4 | |

## Follow-ups

- **Local time in SQL.** `date('now')` is UTC, so in India "today" is wrong until 05:30. FA1 leaves it so, and FA4's
  guide says it. Later: give an app the person's own date (FA1 question 4).
- **Virtual tables**, such as full-text search, are refused for now (FA1 question 1).

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-29 | FA1 | Spec approved by the coordinator under the owner's delegation; tracker opened. Nothing built |
