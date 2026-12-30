# Workstream: Sharing apps with colleagues

```yaml
status: active
slug: team-apps
current_phase: 1
design_docs:
  - design/team-apps.md
specs: spec/features/team-apps/
branch: feat/team-apps   # VAM and Squrell-App
```

## Goal

A team opens, uses and improves one app on one set of data, and nobody gets into the owner's workspace.

## Out of scope

- Sharing a workspace. Moving an app back into a workspace. Sharing an app in the old format.

## Locked decisions

Do not re-litigate without editing this list. All are from the design, approved 2026-12-30.

1. A shared app lives in its own hidden workspace, with its own machine and data, and no agent.
2. The app and its data move once, at the first share, in one database step.
3. VAM checks the person's level at every step. An agent has the level of its person, never more.
4. Publishing to a shared app always asks on a card.
5. Three new routes, all in later phases: `versions/restore`, `activity` and `owner`. No new agent tool.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

- [ ] 1, the app's own place: spec approved 2026-12-30 (`1-own-place.md`). The parts about an open need FA6 in the lane.
- [ ] 2 to 9: see section 8 of the design.

The lane is not released before phase 5: until then no agent can change a shared app.
