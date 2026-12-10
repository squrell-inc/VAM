---
feature: Harness pages for every agent
code: HP
lane: harness-pages (branch feat/harness-pages in VAM and Squrell-App)
phase: HP2
status: shipped (2026-12-10, release harness-pages HP1-HP3)
verified_at: 2026-12-10 (VAM #409, Squrell-App #100; CI green, Sonnet spec review PASS)
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/harness-pages.md (§2 flow and sequence, §3 Data row 2, §4 Interfaces table, §5, §6 rows 5 and 6, §8 HP2, §9 answer 3)
tracker: .cursor/workstreams/harness-pages.md (to be created at breakdown)
new_routes: []
locked_decisions_relied_on:
  - P1 (approved 2026-12-09): offer facts as a new field on card events, drawn by the app
  - P3: no page_pin tool; pinning stays the person's tap (Pin button unchanged)
  - Harness decision 6: Cedar gates every call; schedule_create keeps its own rule (ask first)
---

# HP2: Refresh offer on page cards

## Intent

A published card tells the app which buttons it may draw. vamd adds `offers` to every page card
event; today the only offer is `refresh_daily`, set when the card's run may call
`schedule_create`. Squrell-App draws "Refresh every morning" on such a card; a tap puts a ready
request in the message box, and the person sends it, so the agent sets up the schedule through
`schedule_create`, which asks first.

## Out of scope

- Any new route, any schedule the app creates itself, any change to `schedule_create` or pins.
- Other offers ("Open as page", "Share"); offers on documents, decks, apps or tool cards.
- The pages memory kind (HP3).

## Allowed routes

None. `outbox.card` gains one field.

## Requirements

### vamd

**HP-R15.** WHEN `page_publish` posts the `outbox.card` event of a page (show true), THE SYSTEM SHALL put `offers`, an array of strings, in its data, and SHALL include `"refresh_daily"` only when the kind is `card` and `schedule_create` is in the run's advertised tools (allowed or asks first) at publish time.
Scenario: `a-published-card-offers-a-daily-refresh-when-schedules-are-allowed` (new)
Status: met

**HP-R16.** WHEN the kind is not `card`, or `schedule_create` is not advertised to the run, THE SYSTEM SHALL send `offers` as an empty array.
Scenario: `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` (existing, gains a `data.offers: []` check in `when`, an added step not a changed `then`); unit test `page_card_offers_follow_kind_and_schedule` (new)
Status: met

**HP-R17.** THE SYSTEM SHALL keep every other field of the page card event, the receipt page lines and the publish tool result unchanged.
Scenario: `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` (existing) still passes
Status: met

### Squrell-App

**HP-R18.** WHEN the app reads a page card event, THE SYSTEM SHALL read `offers` as a list of known offer names, dropping unknown values and non-strings, and treat a missing or malformed `offers` as none.
Unproven: app parsing; unit test in `src/utils/pageCard.test.ts` (new cases).
Status: met

**HP-R19.** WHEN a chat card of kind `card` carries the `refresh_daily` offer, THE SYSTEM SHALL draw a "Refresh every morning" button beside Pin; a tap SHALL put `Please refresh the card "<title>" every morning: set up a schedule that refreshes it.` in the message box and focus it, and SHALL send nothing by itself.
Unproven: app UI; component test in `src/components/pages/PageCard.test.tsx` and a `DashboardChatView` test (new cases).
Status: met

**HP-R20.** WHEN a card has no `refresh_daily` offer (an old event included), THE SYSTEM SHALL draw no refresh button, and Pin and Open SHALL work as today.
Unproven: app UI; component test in `src/components/pages/PageCard.test.tsx` (new case).
Status: met

## Scenarios (new)

| Id | Proves |
|---|---|
| `a-published-card-offers-a-daily-refresh-when-schedules-are-allowed` | Agent allowed `page_publish` with `schedule_create` asked first publishes a Blocks card; the `outbox.card` event carries `offers: [refresh_daily]`. |

Needs a world piece: an agent allowed `read_file`, `write_file`, `page_publish` and the schedule broker's `schedule_create` (ask).

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | HP-R19 | A | coordinator, 2026-12-10 | none | Design said the tap "sends a normal chat message"; the first cut fills the message box and the person presses Send (simplest, no send path while a run is live, person stays in control). No route or decision change. |
