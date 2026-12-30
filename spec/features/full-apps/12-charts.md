---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA12 (size S)
title: Charts that answer the mouse and stay readable
status: verified
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:24Z
spec_page: https://claude.ai/artifact/NRbXTdnqpHZxjW3MQZdBbA
design: "design/full-apps-many-screens.md (approved 2026-12-30), section 8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []
changed_internal_messages: []
new_dependencies: []
changed_requirements: [AL-R102, AL-R104]
id_range: FA12 uses FA-R300 to FA-R306 (FA-R307 to FA-R309 stay free)
depends_on_specs:
  - app-look/1-*.md and 2-look-and-pieces.md (AL-R101 to AL-R104, AL-R200 to AL-R204)
locked_decisions_relied_on:
  - VAM draws all charts. No script runs in a page but the fixed one.
  - A page's style is the same for any data (AL-R101).
---

# FA12: Charts

Read on `feat/full-apps` `b2db45cd`. It holds for `BarChart`, `LineChart` and `PieChart` in every Blocks page: apps, cards and pinned pages, old and new.
A **category** is one place on the axis or one slice. A **value card** is the small box with its values.

## Intent

You point at a chart and read the exact values. Months read as months, and the text is readable in a narrow and in a wide box.

## Out of scope

- New kinds of charts, zooming, and choosing a period in the chart.
- A press on a bar that opens something. A table beside it does that.

## Allowed routes

None.

## Requirements

**FA-R300** WHEN the mouse is over a category, or a finger taps it, THE SYSTEM SHALL show a value card with the category and each series that has a value there, its colour, name and value. The value is written exactly, with the separators that the axis's locale uses. A line chart also shows a line down at that place. In a pie the slice's name, value and share show, and the other slices fade, also when you point at one of the first twelve legend entries. It works by style alone, without a script.
Proves: a-chart-shows-its-values-under-the-mouse; Unproven (browser test: each kind, stacked and lying bars, a tap, the first and the last category)
Status: met (legend entries to the twelfth; browser checks in Chromium only, see Spec changes)

**FA-R301** WHEN a value card shows THE SYSTEM SHALL keep it whole inside the drawing, above everything drawn there, and readable in light, dark, high contrast and the company look (AL-R202). It moves nothing on the page and is not printed. Names are cut at 28 characters, series names at 20.
Proves: a-chart-shows-its-values-under-the-mouse; Unproven (unit test: vam-spec long names, six series on the smallest chart)
Status: met (light, dark and high contrast looked at in Chromium; the company look was not, it uses the same theme colours)

**FA-R302** WHEN a chart has more than 40 categories THE SYSTEM SHALL draw it without value cards and keep today's `<title>` of each mark. With value cards the `<title>` is left out, so no second box pops up. The description for screen readers stays as it is.
Proves: Unproven (unit test: vam-spec 40 and 41 categories)
Status: met

**FA-R303** WHEN every category of a chart is a month such as `2026-07`, a day such as `2026-07-12`, or a day with a time THE SYSTEM SHALL write it in the page's language: `Jul`, `12 Jul`, for a day with a time also `12 Jul 14:00`, or only `14:00` when all are of one day, and the year at the first one and wherever it changes. The value card has it in full, such as `July 2026` or `12 July 2026, 14:00`. If one category is something else, all stay as they are written. The order stays that of the rows.
Proves: months-in-a-chart-read-as-months; Unproven (unit test: vam-spec over New Year, `2026-13`, one empty category, German)
Status: met

**FA-R304** WHEN a chart stands in a box from 280 to 1200 pixels wide THE SYSTEM SHALL show its letters between 10 and 16 pixels high, with no two labels over each other and none cut by the edge. It draws the chart 320, 480 or 720 units wide, by the share of the page's columns that its box has, and steps by the width of the chart's own box (`@container`, as the menu does) make letters larger and hide every second label, which is marked for it when drawn. Below 280 pixels letters are under 10 pixels high; they too are larger for the drawing than before, and every second label hides. So a chart over the full width isn't a small one blown up.
Proves: Unproven (browser test: each kind at 280, 340, 480, 720 and 1200 pixels, in one, two and three columns, with 3, 12 and 40 categories)
Status: met (checked in Chromium by a throwaway script; there is no browser test in the repo)

**FA-R305** THE SYSTEM SHALL send the new style only with a page that has a chart, at most 2 KB more before packing, and at most 24 KB of value cards for one chart: over that, that chart has none. A small widget without a chart stays byte for byte as it is, and all pieces together stay under the 32 KB of AL-R104.
Proves: Unproven (unit test: vam-spec the byte budgets; 40 categories with six series)
Status: met

**FA-R306** WHEN the page is checked THE SYSTEM SHALL let the new drawing through the page check with the classes and tags of a fixed list only. No text of the data can become a tag, a class or a style. The golden pages are made again, and only pages with a chart differ.
Proves: Unproven (unit test: vam-spec names with `<`, `"` and `&`; the golden pages)
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| a-chart-shows-its-values-under-the-mouse | FA-R300, FA-R301 |
| months-in-a-chart-read-as-months | FA-R303 |

## Safety

Nothing new can come in from an agent: there is no new word in blocks, so no new way to get something into the page.

## Delivery

- Starting point: the playground's changes in `svg.rs`, `style.rs` and `blocks.css` on `claude/project-thread-ofsxjd` (`hover`, `Chart::tips`, `MAX_TIPS`). They were seen only in Chromium. Take over what fits; the fading of slices costs the most style, so write it short.
- Uses only style features that AL-R203 lists; `:has` is added there by hand if it isn't yet, and the chart works without it.
- Pinned cards and published pages get the new drawing at their next drawing, without a publish.

## Hand-offs

- **FA14**: an app's own CSS may colour a chart by the names of its parts; keep `.BarChart`, `.LineChart` and `.PieChart` in mind when naming.
- **FA16**: the guide says that months may stay `2026-07` in SQL.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | AL-R102, AL-R104 | B | coordinator 2026-12-30T19:24Z | | Up to 2 KB more style for a page with a chart (FA-R305) |
| 2026-12-30 | FA-R300 | A | build | | Clarified: the axis shortens numbers (`1.2K`), the value card writes them in full with the same locale's separators. Was: "written as the axis writes numbers" |
| 2026-12-30 | FA-R300 | B | build; the coordinator has not confirmed it | | Legend entries from the thirteenth light no slice and fade none: each needs a style rule of its own, and 28 more do not fit in the 2 KB of FA-R305. A slice under the mouse works for all 40 |
| 2026-12-30 | FA-R301 | A | build | | A series name is cut shorter than 20 characters where its value needs the room, so that the value stays whole |
| 2026-12-30 | FA-R304 | A | build | | Clarified: below 280 pixels the small-box style applies too. Was: "Below 280 pixels it stays as today" |
