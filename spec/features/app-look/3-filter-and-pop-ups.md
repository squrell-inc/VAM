---
feature: app-look
code: AL (AL3 uses AL-R300 to AL-R399)
lane: feat/app-look
phase: AL3 (size M)
title: Filter and pop-ups
status: shipped
approved_by: Roshan
approved_at: 2026-12-28 01:54 IST
design: design/app-look-components.md (approved by Roshan, 2026-12-27 11:16 IST); https://claude.ai/artifact/7Z4MBeCcVpP1z2BnA1HtoX
owner_page: https://claude.ai/artifact/DcxUVVxJF5XgdEfkSywZ9w
tracker: this file
repos:
  - VAM           # the pieces, the style, the page cleaner, runtime.js, the agents' guide
  - Squrell-App   # its copy of runtime.js, and the scenarios
depends_on: AL2, and the Start button (`Ask`, TD-R50 to TD-R59), which changes the same files
new_routes: []
changed_routes: []
changed_messages: []   # the bridge stays as it is
changed_format:        # spec/page/blocks/catalog.json, only additions
  - blocks/1           # 4 pieces (Filter, Detail, Menu, Dialog), 1 option (`detail`)
locked_decisions_relied_on:
  - The pieces, options and widget rules of the design (sections 3 and 5).
  - The agent writes no script, and a page stays in the locked frame (scope section 10).
  - Blocks adds and never removes (BK-R74).
  - The locked company colour covers only the main button (AL-R140).
  - The recipe "work list" comes with AL3 (layout page, approved 2026-12-27 18:21 IST).
  - New pieces read the named colours of AL-R201.
---

# AL3: Filter and pop-ups

Read against VAM `483dcb8e` and Squrell-App `603161e3`, both with AL2.

- **Piece**, **row** and **widget**: as in AL1 and AL2.
- **Box**: here only the pop-up of a `Dialog` or a `Detail`.
- **Panel**: the box of a `Detail`. It stands **beside** the list in a wide app, and **over** the app in a narrower one.
- **Changed box**: a field in it differs from how it was drawn: text, a choice, a date or a tick.
- **Pop-up**: a box, the list of a `Menu`, "More" or "Are you sure?".

## Intent

A button opens a form, a row opens its details, and a few round choices make a long list short. New data never takes away what you are typing. So an app no longer needs a form above its list, or a table with twelve columns.

## Out of scope

- `Detail` on Board and Calendar, the row glow, and the next seven pieces (AL4). The paid, blind test (AL5).
- Themes, light and dark, spacing (AL6 to AL9). AL6's new message must leave an open box open.
- A filter that asks VAM for more rows, a filter on charts or numbers, and two filters in one another.
- A link to an open item, a `Dialog` for each row, and pop-ups in cards, documents and decks.

## Requirements

VAM scenarios are `e2e/scenarios/<name>.yaml`. New ones there: `an-app-with-pop-ups-is-published-and-opens`, `a-card-with-a-pop-up-is-refused-with-a-fix`, `an-agent-hears-that-a-filter-has-too-many-values`. The guide is in `an-agent-reads-the-guide-for-the-new-pieces`. All other named scenarios are in the app, in `e2e/page-apps.spec.ts`. "Unit" is a test beside the code.

### Opening and closing

**AL-R300** WHEN you press the button of a `Dialog` or a row with a `Detail` THE SYSTEM SHALL open its box, with no trip to VAM. The fixed script opens it. A `Dialog` always stands over the app, and the page behind it can't be pressed. A panel does the same while the app's frame is under 1,000 px wide. From 1,000 px on it stands beside the list at the right, the app makes room for it, and it covers nothing. One box is open at a time: opening another closes the first. When the width crosses 1,000 px while a panel is open, the panel moves beside or over and keeps its text. A `Menu` is opened by the browser, as "More" is today.
Scenario: `a-dialog-opens-a-form-and-sends-it`; `a-row-opens-beside-its-list`. Status: met

**AL-R301** THE SYSTEM SHALL mark these parts with five new attributes: `data-vam-open` (the box that a button opens), `data-vam-close`, `data-vam-pick` (the filter of a choice), `data-vam-is` (the value of a row) and `data-vam-none` (the line "Nothing here"). Only VAM's Blocks renderer writes them. WHEN an agent writes one in its own HTML (an `Html` block, a document, a deck) THE SYSTEM SHALL refuse it, as TD-R52 does for `data-vam-ask`. This extends PP-R7 and PP-R13.
Scenario: unit `only_a_drawn_page_may_open_boxes` (`vam-page`), `an_html_block_cannot_open_a_box`. Status: met

**AL-R302** WHILE a box is open THE SYSTEM SHALL close it with its x and with Escape. A box over the app also closes with a press beside it, but not when it is a changed box. Escape closes an open question or menu first. When a `Dialog` opens, its first field has the focus; in a panel, the panel itself. When it closes, the focus goes back to the button that opened it, also after new data. After new data the button is found by its text and place, not by its id, because ids shift. If it is gone, nothing gets the focus.
Scenario: `a-dialog-keeps-your-text-while-new-data-waits`; `a-row-opens-beside-its-list` (keyboard only); unit in `runtime.test.ts`. Status: met

**AL-R303** WHEN a press inside a box is answered THE SYSTEM SHALL do this:

| Answer | What happens |
|---|---|
| A `render`, or a `result` that is ok and has no message | The box closes, then the new page is swapped in |
| A `result` that is ok and has a message. Today only an outside action sends one, and it brings no new page | The box stays open and shows the message. Its fields go back to how they were drawn, so it is not sent twice by mistake |
| A `result` that failed | The box stays open with its text, and the reason stands in the form |

This holds for every press inside, also one behind "Are you sure?". An answer closes only the box it was pressed in, and only if that box was not closed since; otherwise it closes nothing. It still does so after more than 30 seconds. Today the script forgets a press after 30 seconds, and an outside action can wait longer for your yes.
Scenario: `a-dialog-opens-a-form-and-sends-it` (first a failure, then a success); unit in `runtime.test.ts` (a message, a late answer, a box opened again since). Status: met

**AL-R304** WHILE a pop-up is open THE SYSTEM SHALL keep back a `render` that doesn't answer a press from inside the open box. It keeps only the newest, frees the press of that `render` at once, and swaps it in when the last pop-up closes. One exception: a `render`, or a `result` that is ok, for a press in the app **beside** an open panel closes the panel, unless it is a changed box. So the new page comes in at once, also when the app has to read it first. Otherwise the press would seem to do nothing. This changes PL-R9, PL-R12 and CO-R122, which swap at once. Without it a failed press would lose the text too, because the app reads the page again after it. A `dialog` or popover that an agent drew in its own HTML SHALL never keep data back. A new version, a changed theme and Reload still build the app again, which closes the box and drops its text, as for every form today.
Scenario: `a-dialog-keeps-your-text-while-new-data-waits`; `a-panel-shows-new-data-when-it-closes` (also a press in the list beside it, with and without typed text); unit in `runtime.test.ts` (two answers, only the newest; a document with an open `dialog`). Status: met

**AL-R305** WHEN you choose another screen or tab, or close a section, and the open panel belongs to a row there, THE SYSTEM SHALL close the panel. The same when a `Filter` or a `search` leaves out its row, unless it is a changed box. Otherwise it would stand there for a row that nobody sees, and keep new data back.
Scenario: `a-panel-closes-when-you-leave-its-screen`. Status: met

**AL-R306** THE SYSTEM SHALL show each pop-up whole and inside the visible part of the app at every width, with no sideways scroll of the page. A box with more content scrolls inside. A panel takes the whole width while the app is under 520 px wide. Every colour comes from `--b-*` (R201). A `Dialog` and a `Menu` grow in 0.25 seconds and a panel slides in, with the times of R251 and nothing at all under R252.
Scenario: `pop-ups-fit-every-width` (1200, 1000, 999, 900, 390 and 320 px, also with a question in a panel and in a menu); `nothing-moves-when-the-device-asks-for-none`; `text-is-easy-to-read-in-every-look`. Status: met

### Dialog and Menu

Where the new pieces may stand, in an app. Anything else is refused with `not_allowed_here`:

| Place | Dialog | Menu | Filter |
|---|---|---|---|
| Page, Section, Row, Column, Grid, Tab, Screen, Card | yes | yes | yes |
| `actions` of Page, Screen, Section, Card | yes | yes | no |
| `Filter` | yes | yes | no |
| `actions` of a Table, a `List` row | no | yes | no |
| Form, Detail, Dialog, Menu, a table cell | no | no | no |

The nearest of these places decides, at any depth: a `Card` in a `List` row takes no `Dialog`, also not in its `actions`. All three take `when` and `span`. A `Filter` holds what a `Section` holds, except a `Filter`. A `Detail` stands only in `detail:` and takes neither. `Dialog` and `Menu` are fixed parts of a `Row` (R244). In `actions` they count toward today's limit of three, and a collapsed `Section` still takes no `actions` (R246). `Ask` counts as a `Button`: it may stand in `actions`, a `Menu`, a `Dialog` and a `Detail`, and a press closes the pop-up. This changes R244, R246, BK-R37 and BK-R38.

**AL-R310** WHEN an app has `Dialog(title, [...]; label, icon)` THE SYSTEM SHALL draw a main button with `label`, or the title without one, and a box with the title, an x and the children. The children are those of a `Section`, except `Nav`, `Dialog`, `Menu`, `Filter`, and a `Table` or `List` with `detail`. In a row the refusal says to use `detail` with a `Form`.
Scenario: `an-app-with-pop-ups-is-published-and-opens`; unit `a_dialog_stands_where_the_table_says`, `a_dialog_holds_no_other_pop_up`. Status: met

**AL-R311** WHEN an app has `Menu([...]; label)` with 1 to 8 of `Button`, `Link` and `Ask` THE SYSTEM SHALL draw a grey button with `label`, or "More" in the language of the page, and a list of quiet items. More than eight is `too_many`, and an empty list `wrong_type`. An item keeps its `confirm`, `when`, `icon` and `tone`. If `when` hides every item, there is no button. A press on an item closes the menu, and an error then shows under the app, as today (AL-R122).
Scenario: `a-menu-opens-under-its-button` (a press, and one with a question); unit `a_menu_holds_one_to_eight_items`, `a_menu_without_items_has_no_button`. Status: met

**AL-R312** WHERE the browser knows `position-area` THE SYSTEM SHALL open a `Menu` right under its button, or above it when there is no room below. In an older browser it opens in the middle. `position-area` is newer than R203 allows. So R203 gets one exception: a newer feature may stand inside `@supports` when the page works without it.
Scenario: `a-menu-opens-under-its-button` (1200 and 390 px); unit `the_style_uses_only_known_features`. Status: met

### Detail

**AL-R320** WHEN a `Table` has `detail: Detail(title, [...])` THE SYSTEM SHALL make the content of the first cell of each row a button that opens the row's panel, with a small "›". A press elsewhere on the row opens it too, but not on a button, link or field, and not while text is selected. If the first cell is empty, the button is named after the title of the panel. A `Link` in the first column is refused, with the fix to put it in the panel. The panels are drawn after the table, and the "›" and the name of an empty cell are not text of the cell (style and `aria-label`), so sort and search still read only what the row shows.
Scenario: `a-row-opens-beside-its-list`; unit `a_link_cannot_be_the_first_cell_of_a_row_that_opens`, `a_panel_stands_outside_its_table`, `a_cell_that_opens_keeps_its_text`. Status: met

**AL-R321** WHEN a `List` has `detail` THE SYSTEM SHALL draw a "›" button at the right of each item, named after the title of its panel. A press elsewhere on the item opens it too, as in R320.
Scenario: `a-list-item-opens-its-details`; unit `a_list_item_has_one_opener`. Status: met

**AL-R322** WHILE a `Detail` is checked and drawn THE SYSTEM SHALL let its title and children read `item` (this extends BK-R48), and allow what a `List` row allows, with `Form`. A `Table`, a `List` or a chart in it is refused (`nested_rows`, as in a row today), and so is a `Dialog`, `Menu` or `Filter` (`not_allowed_here`). Only rows that are drawn get a panel. The panels count toward the limits of AL-R110, so an app with many of them may show fewer rows.
Scenario: unit `a_detail_reads_its_row`, `a_detail_holds_no_rows_and_no_pop_ups`, `many_panels_bring_a_shared_limit`. Status: met

### Filter

**AL-R330** WHEN an app has `Filter(field, [...]; options)` THE SYSTEM SHALL draw a row of round choices above its children: "All" first and chosen, then `options`, in the form that `Select` takes, or without them the values in all of today's rows, before any limit: lists in the order of the program, rows in the order of the data. At most eight, plus All. More `options` are refused (`too_many`). With more values in the data, the first eight show, rows with the others stand only under All, and `page_publish` adds a warning to `warnings`, before the notes from Blocks:
`Filter "customer" has 23 values today and shows the first 8. Set options, or filter by a field with fewer values.`
An empty value gets no choice. Yes and no show in the language of the page, and a number as its text. Without any value and without `options`, no row of choices is drawn. The choices work with the keyboard.
Scenario: `a-filter-and-a-search-work-together`; `an-agent-hears-that-a-filter-has-too-many-values`; unit `a_filter_shows_the_values_of_today` (two lists, one of them cut), `an_empty_value_has_no_choice`. Status: met

**AL-R331** WHEN you choose a value THE SYSTEM SHALL show, in every `Table` and `List` inside the `Filter` whose rows have the field, only the rows with that value. Numbers, charts and other lists don't change. A row shows only if the choice and the `search` of its table both allow it, whichever you used first. If they leave nothing, that list says "Nothing here" in the language of the page.
Scenario: `a-filter-and-a-search-work-together`; unit in `runtime.test.ts`. Status: met

**AL-R332** WHEN new data is swapped in THE SYSTEM SHALL keep your choice by its value, as it keeps an open tab (CO-R118). If the value is gone, it goes back to All. Today's rule for tabs takes the one at the same place when the number of tabs is equal. That rule SHALL not hold for a `Filter`, and a `Filter` that comes or goes SHALL not change which tab is open.
Scenario: `a-filter-keeps-your-choice-after-a-press`; unit in `runtime.test.ts` (a value gone and another new). Status: met

**AL-R333** WHILE a `Table` or `List` stands in a `Filter` and has no `limit` THE SYSTEM SHALL show up to 200 rows, not 50, because a choice finds only rows that are in the page. If its rows are cut, by a limit or by AL-R110, its last line says "and 40 more, not in this filter", in the language of the page. In a card both stay as without a `Filter`, because no choices show there.
Scenario: unit `a_filtered_list_shows_200_rows`, `a_cut_list_says_that_the_filter_misses_rows`, `a_card_keeps_fifty_rows`. Status: met

**AL-R334** WHEN a `Filter` has no `Table` or `List` inside, at any depth, THE SYSTEM SHALL refuse it (`wrong_type`). WHEN none of them has the field, THE SYSTEM SHALL refuse it as any unknown field, with the closest names (`bad_path`). Lists without a known shape are not checked, as today.
Scenario: unit `a_filter_needs_a_list_with_its_field`. Status: met

### Cards, widgets and paper

**AL-R340** WHEN a card has a `Dialog`, a `Menu` or `detail` THE SYSTEM SHALL refuse it with `not_allowed_here`, the place and the fix to publish it as an app. A `Filter` is allowed, and only its children show.
Scenario: `a-card-with-a-pop-up-is-refused-with-a-fix`; unit `a_card_shows_a_filter_without_its_choices`. Status: met

**AL-R341** WHILE an app is a widget (R220) THE SYSTEM SHALL show no choices of a `Filter`, no `Dialog` or `Menu` button and no "›", and open nothing when a row is pressed.
Scenario: `a-widget-shows-no-pop-ups`. Status: met

**AL-R342** WHEN an app is printed THE SYSTEM SHALL leave out boxes, menus, their buttons, the choices and the "›", and give an open panel no space. In the browser, rows that a choice leaves out are not printed. The Mac app prints all rows. Both are as with `search` today.
Scenario: `an-app-with-pop-ups-prints-its-list` (with an open panel, and with a choice). Status: met

### Size and checks

**AL-R350** WHEN VAM draws a page with every piece THE SYSTEM SHALL send at most 32 KB of `css`, counted before packing. This changes the 24 KB of AL-R104. The 8 KB for a small widget stays, and a page without the new pieces gets none of their own rules. The build writes the measured size of the whole style into this file, for AL4.
Scenario: unit `the_style_stays_small`. Status: met

**AL-R351** THE SYSTEM SHALL look inside the new pieces wherever VAM checks a page today:

| Check | What changes |
|---|---|
| Actions: names, fields, unused, `askFirst` (UA-R2) | A `Button` or `Form` in a `Detail`, `Dialog` or `Menu` counts as any other |
| Layout warnings (R262) | A `Filter` counts as its children. A `Form` in a `Dialog` or `Detail` brings no warning. The text about a form in the way also names `Dialog` as a fix |
| Size on the dashboard (AH-R309) | A `Filter` counts as its children. `Dialog`, `Menu` and `Detail` count as nothing |
| An app that takes no presses (shared, older version, data not there) | The buttons inside do what those outside do today. Opening and filtering still work |

Scenario: `an-app-that-is-shared-still-opens-its-rows`; unit `an_action_in_a_pop_up_counts`, `a_form_in_a_dialog_brings_no_warning`, `pop_ups_do_not_count_for_the_size`. Status: met

### The agents' guide

**AL-R360** WHEN VAM seeds the `vam-pages` skill THE SYSTEM SHALL add the four pieces and `detail` to `pieces.md`, still at most 8 KB: `Dialog` for "new", `detail` for one row, `Menu` for the rare buttons, `Filter` for a field with few values. The sentence that a button in `actions` can't open a form goes. The test of AL-R261 covers the new names. This extends R260.
Scenario: `an-agent-reads-the-guide-for-the-new-pieces`; unit `the_guide_names_everything_in_the_catalog`, `vam_pages_stays_within_its_size`. Status: met

**AL-R361** WHEN VAM seeds the `vam-pages` skill THE SYSTEM SHALL add a fourth recipe to `recipes.md`, still at most 8 KB: **work list**, a `Filter` around a `Table` with `detail`, and a `Dialog` in `actions`. It passes the check, brings no layout warning, and is drawn at 1000 and 390 px without sideways scroll. This extends R263.
Scenario: unit `every_recipe_passes_the_check`; `an-app-uses-the-width-and-stacks-when-narrow` (also draws this recipe). Status: met

## Measured for this spec

A trial in Chromium: a page written by hand with today's templates, `blocks.css` with the new rules, and today's `runtime.js` plus about 4.4 KB. More than 40 checks passed. Files: `app-look/al3/tests`.

- **Style:** the whole style is 22,508 of 24,576 bytes today. The trial adds about 2,950, so it would be about 25.5 KB, over by about 0.9 KB. AL4's seven pieces, `Ask` and AL6 (0.3 KB) still come on top. Hence R350.
- **Rows with a panel** (four columns; in the panel three facts, a text, a form, two buttons and one question): 200 rows are 540 KB and 8,874 elements. So about 185 such rows fit in the 512 KB of a page. Beyond that AL-R110 cuts.
- **Speed with 200 rows:** the app opened in 0.29 seconds, a panel in 23 ms, and a choice filtered in 9 ms.
- **Widths:** 1200, 900, 390 and 320 px. No sideways scroll, boxes inside the view, and so was a question inside a panel and a menu.
- **Text:** typed text stayed through new data, a press beside the box and a failed press. The held data came in when the box closed.
- **With a menu:** an app with a `Nav` at 1000, 1100, 1160, 1170 and 1300 px. The panel covered nothing.
- **A panel moved** from beside to over and back by hand kept its typed text.
- **Locked colour:** the button in a row stayed without the company colour.
- **Not in the trial:** the move between beside and over by the script, R305, the late answer of R303, the new focus rule of R302, a `List` with `detail`, `Ask`, and VAM's real renderer.

## Failures and limits

| What happens | What you see |
|---|---|
| An older VAM gets an app with the new pieces | It refuses it and names the piece |
| An older Squrell App with a new VAM | `Dialog` buttons, rows and choices do nothing, and a `Menu` opens. So the app is released first |
| The script did not start | The same as in an older app |
| A panel stays open beside its list | The list keeps its old rows until you close the panel or press a button in the list |
| The data can't be used while a box is open | Its buttons look on until the box closes. A press is refused with the reason |
| You close a box with typed text by its x or Escape | The text is still there when you open it again, until new data comes in |
| A panel is beside the list in an app with a menu | The app has 380 px less. From 1,000 to 1,139 px its menu shows only icons then |
| An outside action worked, but its answer has no new page | The box shows the message. The list beside it stays as it was, as today |
| You typed in `search` and new data comes in | The search is empty again, as today. The choice of the `Filter` stays |
| A choice has rows only past the limit | "Nothing here", and under it "and 40 more, not in this filter" |

## Not proven by these tests

By hand before the release, in the Mac app, on an iPhone and on an iPad: open, type, send and close a box; a form in a box with the keyboard open; a menu under its button; Escape and focus. Print in the Mac app. An app with a menu and a panel, at 1,000 to 1,200 px. An older Mac, where a menu opens in the middle.

## Delivery

- **Waves:** 1. The marks, the cleaner and the script in both repos (R300 to R305). 2. `Dialog`, `Menu` and `Detail`, with style and checks (R306 to R322, R350, R351). 3. `Filter` (R330 to R334). 4. Cards, widgets and paper (R340 to R342). 5. The guide and the recipe (R360, R361). Waves 2 to 4 share files, so they run in order.
- **When:** the Start button is merged (VAM #592), so the build can start. AL6 may come before or after.
- **Order of release:** the app first, then VAM. The guest image is built again with VAM, because `try_app` draws there.
- `runtime.js` changes in both repos, byte for byte, with the new digest (AL-R141) and its hash in `nginx.conf` and `tauri.conf.json`. The bridge schema and `base.css` don't change.
- Make the golden pages again, add `app-work-list`, and copy all to `e2e/fixtures/blocks/`. When AL3 is done, `catalog.blocks-1.json` gets its pieces and the option.
- No CI on the lane. Each wave runs its own tests.
- **Notes in shipped specs**, one dated line each under "Spec changes", with the old text kept:

| Rule | Note |
|---|---|
| BK-R37, BK-R38 | Four more pieces, and where they may stand (R310, R311, R320, R330) |
| BK-R48, BK-R79 | `item` also in `detail`; rows inside it are refused too (R322) |
| PP-R7, PP-R13 | Five more marks, only from VAM's renderer (R301); a choice and a search work together (R331) |
| PL-R9, PL-R12 | New data waits while a pop-up is open (R304) |
| CO-R122 (Squrell-App) | A later read waits while a pop-up is open (R304) |
| PL-R20 | The focus goes back to the button that opened the box (R302) |
| CO-R118 (Squrell-App) | The choice of a `Filter` is kept by its value only (R332) |
| HP-R1, HP-R5, HP-R7 | The new parts of `pieces.md` and `recipes.md` (R360, R361) |
| UA-R2 | It also counts buttons and forms in pop-ups (R351) |
| UA-R5 | One more warning can stand before the notes from Blocks (R330) |
| AL-R110 | In a `Filter` the last line of a cut list has more words (R333) |
| AL-R104 | 32 KB for a page with every piece (R350) |
| AL-R203 | A newer feature may stand in `@supports` when the page works without it (R312) |
| AL-R244, AL-R246 | `Dialog` and `Menu` keep their own width, and may stand in `actions` |
| AL-R260, AL-R262, AL-R263 | The guide, a form in a `Dialog`, the fourth recipe (R351, R360, R361) |
| AH-R309 (Squrell-App) | What counts in a `Filter` and in pop-ups (R351) |

## Beyond the design

Approved by Roshan with this spec, 2026-12-28 01:54 IST, all as recommended, points 1 and 2 by name. No new route, message, table, permission or tool.

1. **May the style of a page with every piece grow from 24 to 32 KB?** (R350) Only a page that uses every piece gets near it. The 8 KB of a small widget stays. Approved: **yes**.
2. **May our fixed script open the boxes, with five new marks that only VAM can write?** (R300, R301) The design says that pop-ups are plain browser features. With those alone, the page behind a form could be pressed, and a press beside it would lose your text. In an older Squrell App the boxes then don't open at all, where the design says that they may open out of sight. Approved: **yes**.
3. **A panel stands beside the list from 1,000 px, and over the app below that** (R300). Approved: **yes**.
4. **A press beside a box with typed text doesn't close it** (R302). Approved: **yes**.
5. **No `Dialog` for each row** (R310). One row is edited in its panel, with a `Form`. Approved: **yes**.
6. **A list in a `Filter` shows up to 200 rows when the agent sets no limit** (R333). Approved: **yes**.
7. **A press in the list beside an open panel closes the panel and shows the new list, unless you typed something in the panel** (R304). If it waited, it would look as if nothing happened. Approved: **yes**.
8. **Smaller rules.** Approved: **yes** to all.
   - At most eight choices and a warning (R330). An empty value stands only under All (R330). A choice that is gone goes back to All (R332).
   - "and 40 more, not in this filter" (R333). A card keeps 50 rows (R333) and shows a `Filter` without its choices (R340).
   - No `Link` in the first column of a table that opens (R320). The whole row can be pressed (R320, R321).
   - A panel closes when you leave its screen, tab or section, or filter out its row (R305), and is full width on a phone (R306).
   - A widget shows no choices of a `Filter` (R341). `Ask` may stand in a `Menu` and a box. A menu uses a newer browser feature for its place, and older browsers show it in the middle (R312).
   - After an outside action the box stays open and shows its answer (R303). A late answer still closes its box (R303). The focus finds its button by text and place (R302).
   - A `Menu` is called "More" without a label (R311). The Mac app prints all rows (R342).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-28 | Measured | A | build | AL3 | The whole style, with every piece on one page, is 27,358 of 32,768 bytes with AL7 in it, so AL4 has about 5.3 KB. `card-small` has 8,141 of 8,192 bytes, and AL3 added nothing to it. |
| 2026-12-28 | R306 | A | build | AL3 | `text-is-easy-to-read-in-every-look` (AL6) took the place of the test named here. |
| 2026-12-28 | R301, R304 | A | build | AL3 | Our own pop-ups are known by `data-vam-close` and by the classes of VAM's menus and questions, outside an `Html` block. A box that anything else opens, such as a `popovertarget` in an `Html` block, is closed at once, because its x would not work. |
| 2026-12-28 | R302 | A | build | AL3 | Tabs and the search of a list in a box are not fields, so they don't make a changed box and are not set back. |
| 2026-12-28 | R303 | A | build | AL3 | A failed answer after more than 30 seconds shows its reason, but doesn't put the old text back over what was typed since. |
| 2026-12-28 | R330 | A | build | AL3 | `options` that come from the data can't be counted when the page is checked. The first eight show, with the same warning. |
| 2026-12-28 | R341 | A | build | AL3 | `a-widget-shows-no-pop-ups` is in `e2e/dashboard.spec.ts`, where the widgets are. |
| 2026-12-28 | Waves | A | build | AL3 | One pull request in each repo holds all waves. New golden pages: `app-pop-ups` and `app-work-list`. |
| 2026-12-29 | AL-R333 | B | coordinator 2026-12-29 11:36Z | FA2 part 3 | When the question itself was cut, a `Table` or `List` of an app made of files ends with "There are more rows", in a `Filter` too (FA-R48). From FA2, `full-apps/2-publish-and-press.md`. |
