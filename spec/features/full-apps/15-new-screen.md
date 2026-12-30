---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA15 (size M), the part in VAM
title: The page script shows a new screen
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:27Z
spec_page: https://claude.ai/artifact/SDLz7u12LKRxiaMUkgjxfj
design: "design/full-apps-many-screens.md (approved 2026-12-30), section 4, choice 2"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, Squrell-App]
new_routes: []
changed_messages:
  - "`render` gets one optional field, `fresh`"
changed_requirements: [PL-R9, PL-R11, FA-R186]
id_range: FA15 uses FA-R360 to FA-R389; FA-R385 to FA-R388 are here, the others in Squrell-App's spec/features/full-apps/15-screens.md
depends_on_specs:
  - page-live-update/1-rendered-page-and-render.md (PL-R8 to PL-R21), full-apps/7-typed-text.md
---

# FA15 in VAM: a new screen in the page

FA15 is about Squrell App, and its spec is there. Only `spec/page/runtime.js`, `spec/page/bridge.schema.json` and the new
`spec/page/accents.json` (FA-R380) change here, and their copies in Squrell App.

## Requirements

**FA-R385** WHEN `render` has `fresh` THE SYSTEM SHALL take the body as a new screen: forget what was typed, ticked, opened and filtered before, close pop-ups and panels, show the page at the height `fresh.scrollY`, and put the focus on the page itself and not on the control that was pressed. `fresh` is an object with only `scrollY`, a whole number from 0. A wrong one makes the message invalid, and the page stays. Without `fresh` nothing changes.
Proves: Squrell-App src/pageframe/runtime.test.ts "an update waits for the open box, a new screen closes it and keeps nothing", "shows the first screen at the height asked for, also beyond the end, with the focus on the page", "frees the press it answers and shows its message", "a wrong `fresh` leaves the page and the press as they are"; src/pageframe/bridge.test.ts "may say the body is a new screen: a height and nothing else"
Status: met

**FA-R386** WHEN a page is first shown, or drawn by a `render` with `fresh`, THE SYSTEM SHALL set `data-vam-opening` on `<html>` and take it off after 2 seconds, or before any later body is swapped in. An update never plays an opening again. It is not set in documents, decks and cards, nor when `init` has a `restore`, so not when the page is built again. Squrell App sends one also for a move whose screen it had to build anew.
Proves: Squrell-App src/pageframe/runtime.test.ts "marks the opening of the first show and of a new screen for 2 seconds", "an update takes the mark off before 2 seconds and plays no opening again", "marks no opening when the page is built again, but for a new screen after it", "marks no opening in documents, decks, cards and widgets"
Status: met

**FA-R387** WHEN moves are pressed THE SYSTEM SHALL send them as every action, one message for each click, also while another move waits. So nothing new goes from the page to the app.
Proves: Squrell-App src/pageframe/runtime.test.ts "sends one message for each click on a move, also while another waits"
Status: met

**FA-R388** WHEN `data-vam-opening` stands on a page THE SYSTEM SHALL have it as a name that agents can't write themselves: the page check refuses it in HTML from an agent.
Proves: vam-page tests::reserved::the_opening_mark_is_not_for_agents
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | PL-R9, PL-R11, FA-R186 | B | coordinator 2026-12-30T19:27Z | | With `fresh` the screen, the height, the focus and typed text are not kept (FA-R385) |
