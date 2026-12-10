---
feature: Harness pages for every agent
code: HP
lane: harness-pages (branch feat/harness-pages)
phase: HP3
status: shipped (2026-12-10, release harness-pages HP1-HP3)
verified_at: 2026-12-10 (VAM #409, Squrell-App #100; CI green, Sonnet spec review PASS)
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/harness-pages.md (§3 Data row 3, §4 "(HP3) memory kind pages", §5 bullet 5, §6 row 4, §8 HP3, §9 answer 6)
tracker: .cursor/workstreams/harness-pages.md (to be created at breakdown)
new_routes: []
locked_decisions_relied_on:
  - N3 (approved 2026-12-09): new host-answered memory kinds, pages now
  - P2 (approved 2026-12-09): the agent lists the person's pages and pins through a host-answered pages kind, not a new tool
  - Ledger and memory rule (N0): the kind is host truth answered live, nothing stored
---

# HP3: Pages memory kind

## Intent

The agent can ask `memory` with `kind: "pages"` for the person's pages in this Space (title,
kind, path, version, pinned or not), so it updates a page instead of making a duplicate. vamd
answers live from the `pages` and `pins` tables; nothing is stored.

## Out of scope

- Pages of other people or other Spaces; page content; pins of tool cards or the Inbox.
- App runs (shared or not): the kind is not offered there in this cut. When the App switches lane lands, its memory switch decides; until then App runs never get it.
- Any new tool, route, table or column; changes to the other kinds.

## Allowed routes

None.

## Requirements

**HP-R21.** WHEN a run starts that is not an App run and has a Space id, THE SYSTEM SHALL offer the `pages` memory kind, written into `memory_kinds` after `space` (order `run,agents,personal,space,pages`); an App run or a run with no Space id SHALL not be offered it.
Unproven: run input; unit test `pages_kind_offered_off_apps_with_a_space` (new). Scenario: `an-agent-lists-the-persons-pages-in-this-space` (new).
Status: met

**HP-R22.** WHEN the guest offers `memory` with the `pages` kind, THE SYSTEM SHALL list `pages` in the kind enum and add one description sentence ("kind pages: the person's pages in this Space, newest first; pass query to filter by title, or no query to list them"), and SHALL accept `kind: "pages"` with no query or with a query, refusing `open` as for other host kinds.
Unproven: guest checks; unit test `pages_kind_takes_an_optional_query` (new).
Status: met

**HP-R23.** WHEN vamd answers `kind: "pages"`, THE SYSTEM SHALL return JSON `{"pages":[{pageId,title,kind,path,version,updatedAt,pinned}],"more":bool}` for the pages the run's person owns in the run's Space, newest `updatedAt` first, at most 20, keeping only titles containing every query word (case ignored) when a query is given, with `pinned` true when that person has a pin on the page, and the answer within 4 KiB (pages dropped whole to fit, `more` true).
Scenario: `an-agent-lists-the-persons-pages-in-this-space` (new); unit test `pages_answer_lists_own_pages_in_this_space` (new)
Status: met

**HP-R24.** WHEN `kind: "pages"` reaches vamd for an App run, a run with no Space id, or a run whose `memory_kinds` lacks `pages`, THE SYSTEM SHALL answer `memory_kind_unavailable:` and read nothing.
Unproven: host recheck; unit test `pages_answer_refuses_unoffered_runs` (new).
Status: met

## Scenarios (new)

| Id | Proves |
|---|---|
| `an-agent-lists-the-persons-pages-in-this-space` | Agent allowed `page_publish` and `memory` publishes a card, then asks `memory` kind `pages`; the tool result names the card's title and kind and `pinned` false. |

Needs a world piece: an agent allowed `read_file`, `write_file`, `page_publish` and `memory`.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | HP-R21, HP-R23 | A | coordinator, 2026-12-10 | none | Design said "up to 50" and "App-key runs follow the lane 5 memory switch"; the first cut lists at most 20 (4 KiB answer cap shared with other kinds) and offers no App run until lane 5's switch exists. |
