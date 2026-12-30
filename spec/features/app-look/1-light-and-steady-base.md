---
feature: app-look
code: AL (AL1 uses AL-R100 to AL-R199)
lane: feat/app-look
phase: AL1 (size M)
title: Light and steady base
status: shipped
approved_by: Roshan
approved_at: 2026-12-27 11:31 IST
owner_page: https://claude.ai/artifact/WbQuuUPJ9d1yyjJsRyMfev
design: design/app-look-components.md (approved by Roshan, 2026-12-27 11:16 IST); https://claude.ai/artifact/7Z4MBeCcVpP1z2BnA1HtoX
tracker: this file
repos:
  - VAM           # the style, the rows, packing, base.css and runtime.js
  - Squrell-App   # filling the view, fonts, its copies of base.css and runtime.js, the desktop client
depends_on: App home (AH1 to AH4), already in feat/app-look in both repos
new_routes: []
changed_routes:   # docs/api/openapi.yaml, same fields
  - GET /v1/pages/{id}          # may be packed with gzip
  - POST /v1/pages/{id}/calls   # may be packed with gzip
changed_tools:
  - page_publish   # one new text in `warnings`
locked_decisions_relied_on:
  - The agent writes no script, and a page stays in the locked frame (scope section 10).
  - Up to 15,000 elements, only for pages VAM draws from Blocks (design section 9, choice 1).
  - The locked company colour covers only the main button (design section 9, choice 2).
  - Documents, decks and chat cards keep a frame that grows with them (design section 8).
  - Blocks adds and never removes (BK-R74).
---

# AL1: Light and steady base

Line numbers are VAM `584a0043` and Squrell-App `7edcef0c`.

- **Blocks page**: a card, an app or the built-in data card, drawn by `vam_spec::blocks::render`. Documents and decks are HTML and are not Blocks pages.
- **Piece**: one component of the Blocks catalog. **Row**: one row of a `Table` or one item of a `List`.
- **Shared limit**: the most rows that each `Table` and `List` of a page may show, when the page is too big (R110).

## Intent

Pages get light and stop breaking. A page brings only the style and font it uses, an app fills its view so that its questions open where you can see them, an app with a lot of data still opens, and Delete no longer looks like Save.

## Out of scope

- New pieces, options, icons and the new look (AL2 to AL4). Launch, hover and glow, and the two marks "in a widget" and "first open" (AL2). Holding new data while a pop-up is open (AL3).
- New theme fields, a dark set, who may change what (the themes design).
- The 512 KB limit of a page, `limit` at most 200 per table, and more rows by scrolling or paging.
- Documents and decks: their limits, fonts and frame. Cards drawn by a skill (Jig).
- A change to the agents' guide. `apps.md` has 2 bytes left, and `pieces.md` comes with AL2.

## Requirements

VAM scenarios are `e2e/scenarios/<name>.yaml`. App scenarios are in `e2e/page-frame.spec.ts`, `e2e/page-apps.spec.ts`, `e2e/pages.spec.ts` and `e2e/dashboard.spec.ts`. "Unit" is a test beside the code.

### Only the style it uses

**AL-R100** WHEN VAM draws a Blocks page THE SYSTEM SHALL send the shared style and the style of each piece that the program can reach from `root`, and no other piece's style. A piece counts also when `when:` hides it, a tab or section is closed, or its data is empty.
Scenario: `a-widget-brings-only-its-own-style`; unit `the_style_follows_the_pieces_of_the_program`. Status: met

**AL-R101** WHEN the same version of a page is drawn with other data THE SYSTEM SHALL send the same `css`, byte for byte. The app compares it (`sameLook`, `PageFrame.tsx`), and a difference would rebuild the app after a press. One case stays as today: an `Html` block with its own `<style>` that is repeated in a `List` or hidden by `when:`.
Scenario: unit `the_style_is_the_same_for_any_data` (full, empty, and more rows than fit). Status: met

**AL-R102** WHEN a page gets only its own style THE SYSTEM SHALL make it look as it does with the whole file: every rule of `blocks.css` that matches an element of the page is there, in the same order, the narrow, small and print rules included.
Scenario: unit `no_matching_rule_is_left_out` (each piece alone, all golden pages); `a-blocks-page-stacks-in-a-narrow-frame` and `a-small-widget-shows-its-number` (unchanged). Status: met

**AL-R103** WHEN an `Html` block's text holds `vam-b-` or `data-tone` THE SYSTEM SHALL send the whole style file, because such a block can use the look of any piece today.
Scenario: unit `an_html_block_that_borrows_a_look_gets_the_whole_style`. Status: met

**AL-R104** WHEN VAM draws a small widget THE SYSTEM SHALL send at most 8 KB of `css`, and for a page with every piece at most 24 KB, both counted before packing. Small widgets are the golden page `card-small` and one page for each of `Stat`, `Text`, `Badge`, `Progress`, `KeyValue`, `List` and `Table`. A small widget with a chart may send 2 KB more (FA-R305), so `card-small` has at most 10 KB.
Scenario: unit `the_style_stays_small`. Status: met

### Packed answers

**AL-R105** WHEN a request to `GET /v1/pages/{id}` or `POST /v1/pages/{id}/calls` accepts gzip THE SYSTEM SHALL send an answer of 1 KB or more packed, with `Content-Encoding: gzip` and `Vary: Accept-Encoding`. Unpacked, it is the same answer. Without that header it is sent as today. No other route changes, and no stream is packed.
Scenario: `a-page-answer-is-packed-when-asked`; unit `a_call_answer_is_packed_when_asked`, `other_routes_and_streams_are_not_packed`. Contract: a line on both routes in `openapi.yaml`. Status: met

**AL-R106** WHEN the desktop app reads or presses a page THE SYSTEM SHALL ask for gzip and unpack it (`reqwest` feature `gzip`; it has none today). A limit on the size of an answer SHALL count unpacked bytes. The web app needs no change, because the browser does this.
Scenario: Rust unit `a_packed_answer_reads_like_a_plain_one`, `the_size_limit_counts_unpacked_bytes`. Status: met

### Many rows

**AL-R110** WHEN a Blocks page would be over 15,000 elements or over the 512 KB limit THE SYSTEM SHALL draw it again with one shared limit for all its Tables and Lists: the largest number from 1 to 200 with which the page fits. A list that is shorter stays whole. A cut list ends with today's line "and 40 more", which counts every row past the limit. It takes at most 8 more drawings, inside the 5 seconds that opening a page has today.
Scenario: `an-app-with-too-many-rows-still-opens`; unit `one_shared_limit_cuts_only_the_long_lists`, `the_largest_limit_that_fits_is_used`. Status: met

**AL-R111** WHILE VAM draws a Blocks page THE SYSTEM SHALL allow 15,000 elements in it. This also holds for `try_app`, which draws with the same code. A document, a deck and the check of one `Html` block SHALL keep 5,000.
Scenario: unit `eight_hundred_rows_with_a_button_fit` (four tables of 200 rows, five columns and one button), `a_document_keeps_the_limit_of_5000`, `try_app_draws_a_page_over_5000_elements`. Status: met

**AL-R112** WHEN a page is still too big with one row in each list THE SYSTEM SHALL refuse it with today's reason. A page refused for any other reason SHALL not get a shared limit.
Scenario: unit `a_page_too_big_without_its_rows_is_refused`. Status: met

**AL-R113** WHEN an agent publishes a card or an app that needs a shared limit with today's data THE SYSTEM SHALL publish it and add this to `warnings`, after the size warning and before the notes from Blocks, inside the limit of 10, and to the stored report with the path `/rows`:
`With today's data this page is too big. Each table and list shows at most 120 rows. Set a lower limit, or show totals.`
For this an app is drawn once when it is published. Today only a card is (CO-R206). The drawing of an app, and the search for the shared limit of a card or an app, have their own 2 seconds. When they fail or run out of time, the page SHALL be published as today, without this warning. A run that only refreshes a pinned card gets no such warning (as AH-R308).
Scenario: `an-agent-hears-that-its-page-shows-fewer-rows` (an app and a card); unit `a_refresh_brings_no_rows_warning`, `a_failed_or_slow_trial_drawing_publishes_the_app`. Status: met

**AL-R114** WHILE an app has its own print style THE SYSTEM SHALL keep that style and count it when it looks for the shared limit. So the style of a page stays the same as its data grows (R101). The limit is looked for with the print style in place. A page refused for another reason, such as too many images, is still drawn without its print style (CO-R210), and only then does its style change.
Scenario: unit `a_big_page_keeps_its_print_style`; `a_print_style_never_stops_a_page_from_opening` (unchanged). Status: met

### Apps fill their view

**AL-R120** WHILE a page of kind `app` is open in the app view, beside a chat, at `/pages/<id>`, at `/p/<id>`, in the pop-up of a card, or as an older version in its History THE SYSTEM SHALL make its frame as wide and as tall as the space under the bar, and scroll inside the frame. It uses today's `fixed` mode (`height` of `PageFrame`). Only one thing scrolls, and nothing scrolls sideways except a table. When the space changes, the frame follows without a new document, so typed text and open tabs stay.
Scenario: `an-app-fills-its-view-and-scrolls-inside` (app view, and typed text after a resize), `an-app-fills-every-place-it-opens` (the other five places), `an-app-fills-its-view-on-a-phone` (390 px). Status: met

**AL-R121** WHEN an app asks "Are you sure?" THE SYSTEM SHALL show the question whole and inside the visible part of the app, wherever you have scrolled to.
Scenario: `are-you-sure-opens-in-view-in-a-long-app` (last row of 200, app view and beside a chat). Status: met

**AL-R122** WHILE an app that fills its view (R120) has an error line or a question about an outside action THE SYSTEM SHALL show it under the app and in view, and make the app shorter by that much. An app SHALL never be under 240 px tall: in less space, the area around it scrolls, and a new error or question is scrolled into view.
Scenario: `an-apps-error-and-question-stay-in-view`; `an-app-error-rolls-back-the-tick-and-shows-under-the-frame` (unchanged). Status: met

**AL-R123** WHILE a document, a deck, a card or the data card is open THE SYSTEM SHALL size its frame as today. Widgets on the dashboard do not change either.
Scenario: `a-document-opens-in-the-viewer-and-prints`, `a-deck-opens-in-the-viewer`, `a-published-card-shows-in-chat-in-a-fixed-frame`, `a-small-widget-shows-its-number` (unchanged). Status: met

**AL-R124** WHEN an app that fills its view is printed THE SYSTEM SHALL print all of it, not only the visible part.
Scenario: `an-app-that-fills-its-view-prints-whole` (a PDF of the app's print form, made in Chromium, has the last row). Real printing is a hand check. Status: met

**AL-R125** WHEN an open app is built again, for a new version or a changed theme, THE SYSTEM SHALL put you back where you had scrolled to. In `fixed` mode the fixed script SHALL send today's `scroll` message as you scroll, at most 10 a second, and the app already keeps the last one. No new message. Today the space around the app keeps your place, and R120 takes that away.
Scenario: `an-app-keeps-your-place-when-it-gets-a-new-version`; unit in `runtime.test.ts`. Status: met

### The company font

**AL-R130** WHEN the app builds the frame of a Blocks page THE SYSTEM SHALL load the theme's body and heading fonts, besides the fonts that the page names. It SHALL load the theme's font for code only if the page has `code`, `pre`, `kbd` or `samp`, or its style names a monospace font. The app knows a Blocks page by its outer `main.vam-b-page`. VAM's `fonts` field stays as it is, so an older VAM works too. Documents and decks do not change.
Scenario: `the-company-font-shows-in-a-widget`; unit `only a Blocks page gets the theme's fonts`. Status: met

**AL-R131** WHEN the fonts of a Blocks page are loaded THE SYSTEM SHALL leave out the italic files unless the page has `em`, `i`, `cite`, `dfn`, `var` or `address`, or its style says `italic` or `oblique`. From a family with one file for each weight, it SHALL load only the files a browser picks for the weights 400, 600 and 700.
Scenario: unit `the italic file loads only for italic text`, `a family with nine weights loads three`. Status: met

**AL-R132** WHEN several widgets use the same font THE SYSTEM SHALL download each file once, until the app is reloaded or the font changes. This keeps today's cache (`fonts.ts`), which the theme's fonts must use too.
Scenario: `twenty-widgets-download-the-font-once`. Status: met

**AL-R133** WHEN a font has not arrived after 1 second, or fails, THE SYSTEM SHALL show the Blocks page with the computer's own font. The download goes on for the pages opened after it, and the page that is open is not built again.
Scenario: unit `a slow font does not hold up the page`. Status: met

### The company colour on buttons

**AL-R140** WHILE the company colour is locked THE SYSTEM SHALL force it on main buttons only: every button except those with the class `vam-b-btn` and the tone `neutral` or `danger`. With the default theme, "Delete" is then red, and "Cancel" and other quiet buttons are grey. Links, `.vam-accent`, the colour variable and the logo stay locked as today. Buttons of documents and decks have no tone, so they stay in the company colour.
Scenario: `delete-is-red-and-cancel-is-grey-with-a-locked-company-colour`; `a-page-shows-in-the-locked-frame-with-the-org-theme` (unchanged). Status: met

**AL-R141** WHEN `base.css` or `runtime.js` changes THE SYSTEM SHALL keep the app's copy the same as VAM's, byte for byte, with the new digest (`specDigest.ts`).
Scenario: unit `specDigest.test.ts` (unchanged; the pinned digest in `specDigest.ts` changes). Status: met

## Measured for this spec

Drawn with today's code and the limits lifted, release build. Each table has five columns.

| Page | Elements | Size | Drawn in |
|---|---|---|---|
| 800 rows, one button each | 9,665 | 462 KB | 17 ms |
| 1,000 rows, one button each | 12,080 | 578 KB | 21 ms |
| 400 rows, a button with "Are you sure?" | 6,865 | 420 KB | 16 ms |
| 800 rows, a button with "Are you sure?" | 13,665 | 840 KB | 30 ms |

- **So 800 rows fit with a plain button, and about 480 with "Are you sure?" on each row.** There the 512 KB limit comes first, not the number of elements. More rows are cut by R110.
- One number widget needs about 2.5 KB of style (0.7 KB packed), and `card-small` about 5.7 KB. All of it is 12.6 KB today.
- The answer for 200 rows with buttons goes from 140 KB to 5 KB when packed. These are rows that look alike, so real data packs less well.

## Failures and limits

| What happens | What you see |
|---|---|
| An older app with a new VAM | Works. The style is smaller, and nothing else changes |
| A new app with an older VAM | Works. Apps fill their view, fonts load, buttons are right. Rows are still refused |
| A list is cut | Search and sort in that table cover only the shown rows, as with `limit` today |
| Data grows after publishing | You see "and 40 more". The agent isn't told until it publishes again |
| A page copies VAM's button class in a document | It can escape the locked colour on that button. It could already draw its own button |

## Not proven by these tests

By hand before the release: the app view, "Are you sure?" and typing with the keyboard open, on the Mac app, an iPhone and an iPad; print in the Mac app; a dashboard of 20 widgets on a Mac, for time and memory. In Chromium, the design's timing script (project files, `app-look/design-components/tests/perf.js`) runs again at the end of the build: 20 widgets with the font in about 0.2 seconds.

## Delivery

- **Waves:** 1. Style by piece and packing (R100 to R105). 2. Rows (R110 to R114). 3. `base.css` and `runtime.js` in both repos, and the app's frame (R120 to R125, R140, R141). 4. Fonts and the desktop client (R106, R130 to R133). Waves 1 and 2 are VAM and can run beside 3 and 4.
- **Order of release:** the app first, then VAM (design section 7).
- The golden pages in VAM (`spec/page/blocks/golden/`) hold the style. Make them again and copy them to the app's `e2e/fixtures/blocks/`.
- `try_app` draws inside the guest (`vam-doc`), so the guest image is built again with the VAM release.
- No CI on the lane. Each wave runs its own tests.
- **Notes in shipped specs**, one dated line each under "Spec changes", with the old text kept:

| Rule | Note |
|---|---|
| BK-R15, BK-R18 | Only the style of the pieces used (R100); 15,000 elements (R111) |
| PP-R67 | Blocks pages also get the theme's fonts (R130) |
| PP-R39 | `scroll` is also sent while you scroll in `fixed` mode (R125) |
| The lock in `base.css` (page-protocol design) | Main buttons only (R140) |
| CO-R206, CO-R210 | A page that is too big shows fewer rows (R110); an app is drawn once when published (R113); a big page keeps its print style (R114) |
| UA-R5, AH-R310 (Squrell-App) | One more warning can stand before the notes from Blocks (R113) |

## Beyond the design

Approved by Roshan with this spec, 2026-12-27, as recommended. No route, field or message is new.

1. **An open app keeps your place when it is built again** (R125). It needs a few lines in the fixed script, which the design's list does not have. Approved.
2. **An app is drawn once when it is published** (R113). The approved warning can't be given without it. Approved.
3. **A refresh of a pinned card brings no rows warning** (R113), like the size warning. Approved.
4. **A big page keeps its print style and shows fewer rows** (R114). Today it loses the print style. Approved.
5. **A page waits at most 1 second for the font** (R133). Approved.
6. **Links keep the locked company colour** (R140). The approved choice speaks of buttons. Approved.
7. **Smaller rules.** One shared limit for all lists of a page (R110). An app is at least 240 px tall, with errors and questions under it (R122). Printing gives the whole app (R124). The code font and italic files load only when used (R130, R131). An `Html` block that borrows Blocks' look gets the whole style (R103).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-27 | AL-R100 | A | build thread | #581 | What paper leaves out (`@media print`) is one rule of the shared style and stays whole on every page. `an-app-prints-with-its-own-style` expects it. |
| 2026-12-27 | AL-R100, AL-R125 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | The style is sent without spaces (AL-R204), and the app keeps the open screen too (AL-R213). |
| 2026-12-28 | AL-R140 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | In a Blocks page the lock holds a shade of the company colour that is readable in the look that shows, and links have a shade of their own (AL-R603). |
| 2026-12-28 | AL-R110 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | In a `Filter` the last line of a cut list also says that the choices miss those rows (AL-R333). |
| 2026-12-28 | AL-R104 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | 32 KB for a page with every piece. The 8 KB of a small widget stay (AL-R350). |
| 2026-12-30 | AL-R104 | B | coordinator 2026-12-30T19:24Z (FA12 spec, `spec/features/full-apps/12-charts.md`) | FA12 | A small widget with a chart, such as `card-small`, may have 10 KB: its 8 and the 2 of FA-R305. |
