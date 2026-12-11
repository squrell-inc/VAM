---
feature: gap-notes
code: GN
lane: feat/gap-notes (VAM docs; Squrell-App code on its own feat/gap-notes)
phase: GN2
title: What would have helped (Squrell App)
status: shipped
shipped: 2026-12-11
approved_by: coordinator for Roshan (Roshan 2026-12-10 03:53Z allows the coordinator to approve), 2026-12-10 23:27Z; section after Change requests, named "What would have helped"
approved_at: 2026-12-10
design: design/gap-notes.md (section 4 "App (GN2)", 5, 8 row GN2)
tracker: .cursor/workstreams/gap-notes.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - GN1 route GET /v1/node/gap-notes (approved by Roshan 2026-12-10), unchanged; the app only reads it.
  - Org settings is admin only today (AppLayout canOpenOrgSettings = hasAdminScope); the server's users:admin check decides what anyone reads.
  - Harness decision 6: the page grants nothing and changes nothing; it only shows host facts.
---

# GN2: What would have helped

## Intent

Org admins see, in Squrell App, what held their agents back: one row per thing that was refused
(or a loop or spent repair budget), as a plain sentence, with the fix it needed, how many runs and
agents it hit, and when it was last seen, for a date range they pick. The page reads GN1's route and
writes nothing.

## Out of scope

- Any vamd change, new route or field. Acting on a row (applying the fix) stays in Change requests and fix cards.
- Per-person data (the route names no user), charts, CSV export, the agent's own notes (GN4).
- Showing the page to non-admins.

## Allowed routes

`GET /v1/node/gap-notes?from&to` (GN1). Desktop through the generic `vamd_get` command; no new
Tauri command.

## Requirements

**GN-R17.** WHEN an org admin opens Org settings, THE SYSTEM SHALL list a section "What would have helped" (id `gap-notes`, after Change requests) that opens at `/org-settings/gap-notes`; the section SHALL exist only inside Org settings, which non-admins cannot open.
Unproven: app UI; unit tests in `src/components/sidebar/OrgSettingsNavList.test.tsx` (or the page test) and `src/pages/OrgSettingsPage.test.tsx`.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R18.** WHEN the section opens, THE SYSTEM SHALL read `GET /v1/node/gap-notes` with `from` and `to` set to the last 30 days (UTC, today inclusive) and show the rows in the order the route returns, with the totals line "N runs held back, M notes" for the range.
Unproven: app UI; unit test `src/components/org/OrgSettingsGapNotesWorkspace.test.tsx`.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R19.** THE SYSTEM SHALL show each row as one fixed sentence built from `kind`, `reason` and `subject`, for example "Agents were refused the site portal.vendor.com" (denial EGRESS_RULE), "A secret was missing: SLACK_TOKEN" (SECRET_MISSING), "Agents hit a usage limit" (QUOTA), "Agents repeated the same call: read_file" (loop_warning), "Runs were stopped for looping" (loop_stop), "Runs used up their repair budget" (repair_budget); an unknown kind or reason SHALL fall back to "Agents were held back: <subject>".
Unproven: app UI; unit test (sentence table, every DenialReason and kind, and the fallback).
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R20.** THE SYSTEM SHALL show beside each sentence the fix in words (for example ALLOW_HOST as "Allow the site", none as "No fix"), runs, hits, agents (count, plus up to 5 agent names from `agentUrns`) and last seen as a local date and time.
Unproven: app UI; unit test.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R21.** THE SYSTEM SHALL render every subject, reason and agent name as plain text: never a link, never HTML, and long values cut with an ellipsis at 120 characters with the full value in the title.
Unproven: app UI; unit test with a subject of `<a href=...>` and `https://...` text.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R22.** WHEN the admin changes the From or To date and applies, THE SYSTEM SHALL read the route again with those days; WHEN the route answers 400 `invalid_range` (for example over 92 days), THE SYSTEM SHALL show the message "Pick a range of 92 days or less, with From before To." and keep the last good rows.
Unproven: app UI; unit test.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R23.** WHEN the range has no rows, THE SYSTEM SHALL show "Nothing held your agents back in this range."; WHEN the read fails (network, 401, 403), THE SYSTEM SHALL show an error box with a Retry button and no rows.
Unproven: app UI; unit test.
Status: met (Squrell-App PR 105, merge 39af00c)

**GN-R24.** THE SYSTEM SHALL count the route's int64 fields (`runs`, `hits`, `agents`, totals) whether they arrive as JSON numbers or decimal strings.
Unproven: app parsing; unit test in `src/services/gapNotes.test.ts`.
Status: met (Squrell-App PR 105, merge 39af00c)

## Spec changes

| date | requirement | class | approved by | PR | note |
|------|-------------|-------|-------------|----|------|
