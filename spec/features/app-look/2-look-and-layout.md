---
feature: app-look
code: AL (AL2 uses AL-R200 to AL-R299)
lane: feat/app-look
phase: AL2 (size M)
title: Look and layout
status: shipped
approved_by: Roshan
approved_at: 2026-12-27 19:05 IST
design: design/app-look-components.md (approved by Roshan, 2026-12-27 11:16 IST); https://claude.ai/artifact/7Z4MBeCcVpP1z2BnA1HtoX
owner_page: https://claude.ai/artifact/QEcpqwVFsQLVYVJbKF7U6b
tracker: this file
repos:
  - VAM           # the pieces, the new look, runtime.js, the bridge schema, the agents' guide
  - Squrell-App   # the two marks, the open screen, its copies of runtime.js and the schema
depends_on: AL1
new_routes: []
changed_routes: []
changed_messages:   # spec/page/bridge.schema.json
  - scroll          # one new field, `screen` (R213, approved by name)
changed_format:     # spec/page/blocks/catalog.json, only additions
  - blocks/1        # 6 pieces, 7 options, 64 icon names
locked_decisions_relied_on:
  - The pieces, options and widget rules of the design (sections 3 and 5), and the sample you agreed to.
  - The agent writes no script, and a page stays in the locked frame (scope section 10).
  - Blocks adds and never removes (BK-R74).
  - The locked company colour covers only the main button (AL-R140).
  - The layout changes that Roshan approved (2026-12-27 18:21 IST); https://claude.ai/artifact/TjebSsfck3rQbYFenZVENX
  - The themes design (design/app-look-themes.md, approved 2026-12-27 18:22 IST): new pieces read its named colours.
---

# AL2: Look and layout

Read against VAM `0a12174b` and Squrell-App `0df793b`, both with AL1.

- **Blocks page**, **piece** and **row**: as in AL1.
- **Widget**: a card or an app on the dashboard, and every page drawn as a still tile (`tile` of `PageFrame`), such as a card in a chat.
- **Box**: a white area with a thin line and round corners. `Section`, `Card`, `Stat`, `Table`, `List`, `Form` and charts are boxes.

## Intent

Apps look finished. A big app gets a menu in place of one long page, and it fits a wide window, the space beside a chat and a phone. Icons, cards and banners make a page easy to scan, and an app comes in with a short movement. Agents use the width of the screen, where they stacked everything in one column.

## Out of scope

- Filter, Detail, Menu, Dialog, and holding new data while a pop-up is open (AL3). Row glow and the next seven pieces (AL4). Its other recipes (work list in AL3, board and calendar in AL4) and the paid, blind test (AL5).
- An item that opens beside its list, and `actions` that open a pop-up (AL3). Pictures that an agent looks at (only if they win in AL5).
- Themes, light and dark, spacing and motion settings (AL6 to AL9). R201 only prepares the names they set.
- Photos in Avatar, own icons, links to a screen. Documents, decks, cards drawn by a skill (Jig), and the Inbox.

## Requirements

VAM scenarios are `e2e/scenarios/<name>.yaml`. New ones there: `an-app-with-a-menu-is-published-and-opens`, `a-card-with-a-menu-is-refused-with-a-fix`, `an-agent-reads-the-guide-for-the-new-pieces`, `an-agent-hears-that-its-app-is-one-long-column`. All other named scenarios are in the app, in `e2e/page-apps.spec.ts`, `e2e/page-frame.spec.ts` and `e2e/dashboard.spec.ts`. "Unit" is a test beside the code.

### The new look

**AL-R200** WHEN VAM draws a Blocks page THE SYSTEM SHALL use the new look: boxes on a light grey background, 14 px text, larger numbers, tinted badges and changes, a table that reaches the edges of its box, and fields and buttons 36 px high (28 px in a table row). A box inside a `Section` or a `Card` loses its frame. On a touch screen, fields have 16 px text, so an iPhone doesn't zoom in. **Every card and app that exists gets this look when VAM is updated, with no new publish.** A pinned data card gets it at its next refresh, because its drawn page is stored (AH-R312).
Scenario: unit `an_existing_app_is_drawn_with_the_new_look`; `text-in-the-new-look-is-easy-to-read`. Status: met

**AL-R201** THE SYSTEM SHALL read every colour, corner, shadow, tint and time of movement through one set of `--b-*` helpers, set once at the top of `blocks.css` from the `--vam-*` values. The themes design asks that new pieces read named colours, but gives no names. AL2 fixes them here and AL6 sets them. Until then each has a fallback:

| Name | For | Until it is set |
|---|---|---|
| `--vam-link` | Links | The company colour |
| `--vam-raised` | Boxes, pop-ups, fields | `--vam-surface` |
| `--vam-chart-1` to `--vam-chart-6` | Chart series and `Avatar`. Themes fill six, also when a look has fewer colours of its own | Today's six series colours |
| `--vam-shadow` | The shadow of a box | The shadow of the new look |
| `--vam-menu`, `--vam-menu-text` | The menu of `Nav` | `--vam-raised`, `--vam-text` |
| `--vam-motion` | A number that the times of R251 are multiplied by: `normal` 1, `none` 0; AL6 chooses the one for `calm`. The launch has no such factor: with `none` the app leaves its mark out | 1 |

No colour stands in the file except as a fallback. AL2 sets none of these names. It SHALL use only the font weights 400, 600 and 700, no italic and no code font, so that AL-R131 stays true.
Scenario: unit `the_helpers_are_set_in_one_place`, `each_theme_name_has_a_fallback`. Status: met

**AL-R202** WHILE the default theme is used THE SYSTEM SHALL keep text at 4.5 to 1 or more against what is behind it: on tints, buttons, the menu, counts and in boxes. The one exception is a `Link` outside a box, or in a table row under the pointer: at least 4.2 to 1, because the company colour of links is locked.
Scenario: `text-in-the-new-look-is-easy-to-read`. Status: met

**AL-R203** THE SYSTEM SHALL use no browser feature that is newer than the one "Are you sure?" needs today (`popover`, Safari 17). In an older browser a tint is missing, and its text shows in the normal text colour. The test holds the list of at-rules, functions and selectors that the file may use, and a new one is added there by hand.
Scenario: unit `the_style_uses_only_known_features`. An older Mac is a hand check. Status: met

**AL-R204** WHEN VAM sends the style of a Blocks page THE SYSTEM SHALL send it without line breaks and extra spaces, and send a `@keyframes` rule only with a rule that uses it, a helper only when a sent rule reads it, and the rules of the launch only with an app, because a card never plays it. AL-R101 (the same style for any data), AL-R102 and AL-R104 (8 KB for a small widget, 24 KB for every piece) keep holding. The build writes the measured size of the whole style into this file, for AL3.
**Measured after the build (2026-12-27): the whole style is 22,508 bytes of 24,576, so about 2 KB are left for AL3 and AL4. `card-small` is 7,933 of 8,192 bytes, so 0.25 KB are left there.**
Scenario: `a-widget-brings-only-its-own-style` (its checks change to the new spacing); unit `the_style_stays_small`, `the_style_is_the_same_for_any_data`, `movement_comes_only_with_its_piece`, `a_card_brings_no_launch_rules`. Status: met

### The menu

**AL-R210** WHEN an app has `Nav([Screen(name, [...]; icon, count)])` THE SYSTEM SHALL draw a menu and one screen for each `Screen`, with its name as a heading. `Nav` is the only child of `Page`, there is one, and it holds 2 to 8 screens. `Screen` stands only in `Nav`. Neither takes `when` or `span`. A card with a `Nav`, a second child beside it, or a `Nav` elsewhere is refused (`not_allowed_here`), and so is a wrong number of screens (`too_many`, or `wrong_type` for one), with the place and a fix. An `Html` block can't make a screen: `data-vam-*` is refused there today.
Scenario: `an-app-with-a-menu-is-published-and-opens`; `a-card-with-a-menu-is-refused-with-a-fix`; unit `a_nav_stands_alone_and_only_in_an_app`, `a_nav_has_two_to_eight_screens`. Status: met

**AL-R211** WHEN VAM draws the screens THE SYSTEM SHALL use today's `data-vam-screen` and `data-vam-go`, name each screen by its place (`s1`, `s2`), hide all but the first, and mark the first menu item with `aria-current="page"`. So without the script the first screen shows.
Scenario: unit `only_the_first_screen_shows_as_drawn`. Status: met

**AL-R212** WHEN you choose another screen THE SYSTEM SHALL show it from its top, mark its menu item, and close "More" when you chose it there. The fixed script does this, only in `fixed` mode and only where a page marks an item. Documents and decks stay as they are. After a press, the page SHALL keep its screen, place and open tab, as today (PL-R9 to PL-R21).
Scenario: `a-menu-opens-screens-at-their-top-and-keeps-them-after-a-press`; unit in `runtime.test.ts`. Status: met

**AL-R213** WHEN an open app is built again, for a new version or a changed theme, THE SYSTEM SHALL put you back on your screen and at your place. Today the app hears of the screen only with a press, so you would land on the first screen. For this the `scroll` message gets one optional field, `screen` (text or null, as in `action`), and is also sent when the screen changes, inside the same limit of messages. Without the field the app keeps the screen it knew. If that screen is gone, the app opens at the top of the first.
Scenario: `an-app-comes-back-to-its-screen-when-it-is-built-again`; unit in `runtime.test.ts` and `bridge.test.ts`. Contract: `bridge.schema.json`, `scroll.screen`. Status: met

**AL-R214** THE SYSTEM SHALL fit the menu to the width of the app itself, not of the window:

| Width of the app | Menu |
|---|---|
| 760 px and more | At the left, 200 px, icons with names. The page's title, subtitle and "Updated" stand above it |
| 520 to 760 px | At the left, 60 px, icons only. The title stands above both parts |
| Under 520 px | A bar at the bottom, icons with small names. With more than five screens: the first four and "More" |

The menu stays in view while you scroll. Nothing scrolls sideways except a table. The bar takes its own space, so it covers neither the last row nor "Are you sure?".
Scenario: `an-app-with-a-menu-fits-every-width` (1200, 760, 640, 519, 390 and 320 px). Status: met

**AL-R215** WHILE only the icon of a menu item shows THE SYSTEM SHALL keep its name for screen readers and as a tip under the pointer. A screen without an icon gets the first letter of its name in a small square. Menu items, "More" and its list work with the keyboard, and Escape closes the list.
Scenario: `an-app-with-a-menu-fits-every-width`; `more-opens-and-closes-on-a-phone`. Status: met

### Widgets and paper

**AL-R220** WHILE a page is a widget THE SYSTEM SHALL mark its document with `data-vam-widget`, and show an app with a `Nav` as its page title and first screen: no menu, no screen heading, no launch. A widget has a white background, no shadows, and nothing in it lifts. Existing `Tabs` keep working in an app that runs in a widget. `PageFrame` can't see where it stands, so it gets a new prop, `widget`. A `tile` always has it, and `PinTile` sets it for a pinned app that runs.
Scenario: `a-widget-shows-the-first-screen-without-the-menu`. Status: met

**AL-R221** WHILE a widget is narrower than 300 px THE SYSTEM SHALL keep the small look of AH-R311, with the title and the first number in view at 136 px. Boxes and the drawing of an empty list are left out there.
Scenario: `a-small-widget-shows-its-number` (unchanged, with the new golden page). Status: met

**AL-R222** WHEN VAM checks if an app fits its size (AH-R309) THE SYSTEM SHALL count only the first screen of a `Nav`, because only that one shows in the widget.
Scenario: unit `only_the_first_screen_of_a_menu_counts`. Status: met

**AL-R223** WHEN an app with a `Nav` is printed THE SYSTEM SHALL print every screen with its heading, each after the first starting on a new sheet (a rule in `blocks.css`), and leave out the menu, on every platform (PP-R40, PP-R77). An app's own print style still wins (CO-R208). `Tabs` stay as they are (CO-R202).
Scenario: `an-app-with-a-menu-prints-every-screen` (the print form and the frame's own document, made into a PDF in Chromium). Status: met

### The new pieces

Where they may stand. Anything else is refused with `not_allowed_here`, as today:

| Piece | In Page, Section, Row, Column, Grid, Tab, Screen, Card | In a `List` row | In a table cell | `when`, `span` |
|---|---|---|---|---|
| Card, Banner | yes | yes | no | yes |
| Icon, Avatar | yes | yes | yes (R235) | yes |
| Nav, Screen | R210 | no | no | no |

**AL-R230** WHEN a program has `Card([...]; title, subtitle, icon)` THE SYSTEM SHALL draw a box with its parts. A `Card` in a `Card` or `Section` has no frame. An error no longer turns `Card` into `Section`.
Scenario: unit `a_card_in_a_card_has_no_frame`, `the_new_pieces_stand_where_the_table_says`. Status: met

**AL-R231** WHEN a program has `Icon(name; tone, size)`, or `icon:` on Screen, Card, Banner or Button, THE SYSTEM SHALL draw one of these 64 icons of lucide 1.69, the set that the Squrell App uses:

`home`, `layout-dashboard`, `inbox`, `list`, `list-todo`, `calendar`, `clock`, `history`, `folder`, `search`, `settings`; `user`, `users`, `building-2`, `briefcase`, `handshake`; `wallet`, `credit-card`, `banknote`, `receipt`; `chart-column`, `chart-line`, `chart-pie`, `trending-up`, `trending-down`, `target`; `file-text`, `clipboard-list`, `clipboard-check`, `book-open`, `paperclip`, `image`; `package`, `truck`, `shopping-cart`, `store`, `tag`, `map-pin`, `plane`, `wrench`; `mail`, `phone`, `message-square`, `bell`, `send`, `globe`, `link`; `info`, `check`, `circle-check`, `circle-alert`, `triangle-alert`, `star`, `flag`, `lightbulb`, `shield-check`, `lock`; `plus`, `pencil`, `trash-2`, `copy`, `download`, `upload`, `refresh-cw`.

A page defines each icon it uses once (`<symbol>`, inside `main`) and points to it. Icons are hidden from screen readers: the guide says to put words beside them. The names go into the catalog, and the test of BK-R74 keeps them for ever. `NOTICE` names lucide (ISC) and Feather (MIT), because 12 of these come from Feather.
Scenario: `an-app-with-a-menu-is-published-and-opens`; unit `each_icon_is_defined_once`, `no_icon_name_is_ever_removed`. Status: met

**AL-R232** WHEN a program writes an icon name that doesn't exist THE SYSTEM SHALL refuse it (`bad_token`) with the closest names, also for common words such as `people` (`users`), `money` (`banknote`) and `warning` (`triangle-alert`). WHEN the name comes from `data` or `item` and doesn't exist, the page SHALL open with no icon there.
Scenario: `a-card-with-a-menu-is-refused-with-a-fix` (a second try with a wrong icon name); unit `an_icon_from_live_data_never_stops_a_page`. Status: met

**AL-R233** WHEN a program has `Avatar(name; label)` THE SYSTEM SHALL draw a circle with up to two initials (the first and the last word), in one of the six chart colours, picked from the name, so that a person always has the same colour. `label` is the text beside it. Without a label, screen readers get the name. An empty name gives a grey circle with a dash.
Scenario: unit `initials_and_colour_follow_the_name` (one word, three words, not Latin, empty). Status: met

**AL-R234** WHEN a program has `Banner(text; title, tone, icon)` THE SYSTEM SHALL draw a tinted strip. The tone is `info` unless set. The icon is `circle-check` for success, `triangle-alert` for warning, `circle-alert` for danger and `info` for the rest, unless set.
Scenario: unit `a_banner_has_an_icon_for_its_tone`. Status: met

**AL-R235** WHILE a table is drawn THE SYSTEM SHALL also allow `Icon` and `Avatar` as the value of a `Col`, beside Badge, Link, Progress and Text.
Scenario: unit `a_cell_takes_an_icon_and_an_avatar`. Status: met

### New options

**AL-R240** WHEN a `Stat` has `trend: data.x, trendBy: "field"` THE SYSTEM SHALL draw a small line under the number, in the tone of the `Stat`, or in the company colour when it has none. One without the other is refused, and so is a trend in a row template (`nested_rows`). Values that are not numbers are left out. The line shows the last 60 numbers, and with fewer than two numbers there is no line.
Scenario: unit `a_trend_needs_two_numbers`, `a_trend_shows_the_last_60`. Status: met

**AL-R241** WHEN a `Button` has `quiet: true` THE SYSTEM SHALL draw it without background or line: red with the tone `danger`, else in the text colour. It is sent as `neutral` or `danger`, so the locked company colour leaves it alone with no change to `base.css`. The menu items are drawn in the same way. `icon:` puts an icon before the label.
Scenario: `a-quiet-button-and-the-menu-stay-quiet-with-a-locked-company-colour`; `delete-is-red-and-cancel-is-grey-with-a-locked-company-colour` (unchanged). Status: met

**AL-R242** WHEN a `Tab` or a `Screen` has a `count` THE SYSTEM SHALL show it in a small round mark, as "99+" when it is over 99, and show nothing when it is empty or 0. A count that changes after a press SHALL not close the open tab.
Scenario: unit `a_count_of_nothing_shows_nothing`; `a-menu-opens-screens-at-their-top-and-keeps-them-after-a-press`. Status: met

**AL-R243** WHEN a `List` has `cols` (1 to 4) THE SYSTEM SHALL show its items side by side, and one under the other when the app is under 520 px wide. WHEN a `Table` or `List` has no rows THE SYSTEM SHALL show its `empty` text as one small line at the left. A small drawing stands above it only if it is the first `Table` or `List` that is drawn on the page, or on its `Screen`, in the order of the program. If that first one has rows, no other gets a drawing, because an empty side list must stay small. Charts without data stay as today.
Scenario: unit `a_list_has_columns`, `only_the_first_empty_list_has_a_drawing`. Status: met

**AL-R244** WHEN a `Row` is drawn THE SYSTEM SHALL give each **fixed part** its own width, and share the rest among the other parts. A fixed part is a `Button`, `Link`, `Badge`, `Icon` or `Avatar`, or a `Row` of only these. Today every part gets an equal share, so buttons and labels stretch.

- A `Row` of only fixed parts stays side by side at every width and wraps, as today for Button, Badge and Link. Its parts are centred from top to bottom. `align` still sets their place from left to right.
- Under 520 px, the parts that are not fixed take a whole line, as today, except beside an `Icon` or `Avatar`, which keep their text beside them. Fixed parts never stretch to the line.

Scenario: `an-app-uses-the-width-and-stacks-when-narrow`; unit `fixed_parts_keep_their_width`. Status: met

**AL-R245** WHILE an app is under 760 px wide THE SYSTEM SHALL show a `Grid` as one column, in the written order, if it holds a part with a `span` of 2 or more that is not a `Stat`. So a side column doesn't get too narrow beside a chat. Every other grid stays as today, also under 520 px, where a grid of only `Stat` keeps two columns.
Scenario: `an-app-uses-the-width-and-stacks-when-narrow` (1000, 640 and 390 px). Status: met

**AL-R246** WHEN a `Page`, `Screen`, `Section` or `Card` has `actions: [...]` with 1 to 3 of `Button` and `Link` THE SYSTEM SHALL draw them at the right of its title, and under the title when there is no room.

- More than three, or an empty list, is refused (`too_many`, `wrong_type`), and so is any other piece (`not_allowed_here`), a `Card` with `actions` and no `title` (`missing_prop`), and a `Section` with both `actions` and `collapsed` (`not_allowed_here`), because a button can't stand in a line that opens.
- In a `List` row, the actions of a `Card` may read `item`.
- With a `Nav`, the actions of the `Page` stand with the page's title, above the menu. Those of a `Screen` stand at its heading.
- In a widget, the first screen's heading is hidden (R220), and its actions with it. Under 300 px all `actions` are hidden, so the first number stays in view (R221).
- They are left out on paper, like every button.

Scenario: `an-app-has-its-main-button-at-the-top` (a press works, at 1000 and 390 px); unit `actions_are_at_most_three_buttons_or_links`, `actions_need_a_title_that_does_not_fold`. Status: met

### Movement

**AL-R250** WHEN an app opens for the first time since the Squrell App was loaded THE SYSTEM SHALL play the launch once: boxes rise one after another, trend lines draw, bars grow. It all ends within 1 second. The app marks that first document with `data-vam-launch`. The app keeps the page ids that have played, in memory only, and `PageView` alone passes the new `launch` prop of `PageFrame`, also for a person the app is shared with. The script removes the mark after 1 second, before the first new data, or when you choose a screen. A widget, a card, a document, an older version in History, and an app that is built again SHALL never play it.
Scenario: `an-app-plays-its-launch-once` (app view, closed and opened again, a press in the first second, a new version). Status: met

**AL-R251** WHERE there is a real pointer THE SYSTEM SHALL lift a `Card` or `Stat` box by 2 px in 0.2 s, and change the colour of table rows, tabs, buttons and menu items in 0.15 s. A pressed button dips in 0.1 s, and a question opens in 0.25 s. Nothing can be reached only by pointing at it.
Scenario: `a-card-lifts-under-the-pointer`; `nothing-moves-when-the-device-asks-for-none`. Status: met

**AL-R252** WHILE the device asks for less movement, or the page is printed, THE SYSTEM SHALL move nothing. Colours may still change.
Scenario: `nothing-moves-when-the-device-asks-for-none`; unit `movement_is_only_for_screens`. Status: met

### The agents' guide

**AL-R260** WHEN VAM seeds the `vam-pages` skill THE SYSTEM SHALL add `pieces.md`, at most 8 KB for all phases, with AL2's pieces, options and icon names, when to use tabs (2 to 4 views) and a menu (5 to 8), "put the main number first, because a widget shows only the first screen", and one example that passes the check. It SHALL say that `actions` hold the main button. `SKILLS.head.md` SHALL tell agents to read it before they write an app or a card with these pieces. `apps.md` stays as it is. The layout guide is already in `reference.md` (VAM #584), and stays.
Scenario: `an-agent-reads-the-guide-for-the-new-pieces`; unit `the_pieces_example_passes_the_check`, `vam_pages_stays_within_its_size`. Status: met

**AL-R261** THE SYSTEM SHALL fail a test when a piece, option or icon name of the catalog stands, between backticks, in neither `reference.md` nor `pieces.md`. Icon names count only in the icon list of `pieces.md`, because words like `list` and `link` stand elsewhere too. No test ties the guide and the catalog together today.
Scenario: unit `the_guide_names_everything_in_the_catalog`. Status: met

**AL-R262** WHEN `page_publish` saves an app whose layout wastes the width THE SYSTEM SHALL put one sentence for each cause first in `warnings` of its answer, with the place of the first case and the fix: `Grid([Column([...], span: 2), Column([...], span: 1)], cols: 3)`. It never refuses the app. The causes:

1. **A stack.** A `Page`, `Screen`, `Tab`, open `Section`, `Card` or `Column` has four or more boxes under one another. A box is a `Section`, `Card`, `Table`, `List`, `Form` or chart. A `Row`, a `Grid` or `Tabs` counts as one. A `Column` inside counts as its own boxes. A collapsed `Section`, and every other piece (such as `Text`, `Banner`, `Stat`, `Heading` or a button), counts as none. Boxes with `when` count.
2. **A form in the way.** In one such stack a `Form` stands before the first `Table` or `List`, each alone or inside a `Section` or `Card`. A form in a collapsed `Section`, beside the list in a `Grid` or `Row`, or in a stack without a list brings no warning.

Cards, documents and decks get none. The check reads the program only, so it is the same for any data. `SKILLS.head.md` SHALL say to change the layout and publish once more, and not again if a warning stays.
Scenario: `an-agent-hears-that-its-app-is-one-long-column`; unit `a_stack_of_four_boxes_warns`, `a_form_before_its_list_warns`, `the_guides_examples_bring_no_warning`. Status: met

**AL-R263** WHEN VAM seeds the `vam-pages` skill THE SYSTEM SHALL add `recipes.md`, at most 8 KB for all phases, with three pages to start from, each a `page.blocks` with its `actions` and a sample of its data: **numbers** (3 to 4 numbers in a row, the main chart in two thirds, a short list beside it), **records** (numbers in a row, the table in two thirds, the form beside it) and **form** (the form in two thirds, help beside it). `SKILLS.head.md` SHALL tell agents to choose one before they write an app, and to change it to fit. Each recipe SHALL pass the check, bring no layout warning, and be drawn at 1000 and 390 px without sideways scroll.
Scenario: `an-agent-reads-the-guide-for-the-new-pieces` (also reads `recipes.md`); unit `every_recipe_passes_the_check` (with no warning of R262); `an-app-uses-the-width-and-stacks-when-narrow` (also draws the three recipes). Status: met

## Measured for this spec

In a copy of VAM with a trial `blocks.css`, and in Chromium 159 with AL1's `base.css`, the app's frame rules and `runtime.js` plus about 1 KB. The page with the menu was written by hand and went through the real cleaner with no warning. Files: `app-look/al2/tests`.

| Style | Today | Trial | As AL1 sends it (with spaces) |
|---|---|---|---|
| One `Stat` | 2.5 KB | 4.2 KB | 5.2 KB |
| A page with one table | | 6.6 KB | 8.1 KB |
| `card-small` | 5.7 KB | **7.9 KB** (limit 8) | |
| Every piece | 12.6 KB | **19.8 KB** | 24.1 KB |

- **The layout changes add 0.4 KB, and the names of R201 0.3 KB,** measured in the same way. The whole style is then 20.4 KB (20,882 bytes). `card-small` is 7,248 bytes, or 8,019 with the rules of the launch, which is why R204 leaves them out of a card. Files: `mk2.py`, `slice.py`.
- **So the style must be sent tight (R204).** About 3.5 KB of the design's 24 KB is left for AL3 and AL4, which bring 11 more pieces. That may not be enough. AL3's spec measures it and asks Roshan if the limit must change.
- **`card-small` has about 0.9 KB of its 8 KB left.** The limit stays.
- **Widths:** 1200, 760, 759, 640, 520, 519, 390 and 320 px. No sideways scroll. On a phone the last of 60 rows ended 17 px above the bar, and the question could be answered.
- **Screens:** "More" opened, and closed with Escape, a choice and a press outside. New data kept the screen, the place (1,500 px) and the open tab while its count changed. A page built again came back to screen 3 at 1,500 px. 40 fast choices sent 2 messages.
- **Launch:** ended at 0.95 s and did not play again after new data. With less movement asked for, nothing ran.
- **Locked colour:** quiet buttons and the menu stayed quiet. Main buttons stayed in the company colour.
- **Contrast:** lowest 4.6 on a button, 4.8 on a count, 4.32 for a link outside a box.
- **Small widget:** the number of `card-small` ended at 75 px, in frames of 155 and 134 px.
- **Layout:** three apps drawn by VAM (the new Today layout, and two that a model wrote from the new guide), at 1000, 640 and 390 px, with the changed style. No sideways scroll of the page, buttons and badges at their own width, side column gone at 640 px. The head with `actions`, the drawing for only the first list, and the warnings are not built.
- **Do models follow a layout guide?** Four apps each, one try. Before: Sonnet 0 of 4 and Haiku 0 of 4 used a side column. With the first text, on the page that Roshan approved: 4 and 2. With the text that is now in `reference.md`, whose example app also has a side column: 4 and 4. Files: `app-look/layout/tests` (`g`, `gh`, `final/r1`, `final/r2`).
- **Paper:** 7 screens gave 9 sheets, one of them three sheets long.

## Failures and limits

| What happens | What you see |
|---|---|
| An older VAM gets an app with new pieces | It refuses it and names the piece |
| An older Squrell App with a new VAM | The new look and the menu work. The mark stays on the first item, "More" stays open after a choice, and a widget shows the menu. So the app is released first |
| An app that exists has one long column | It gets the look, and buttons and badges at their own width. Its order changes only when an agent writes it again |
| The main button should open a form, such as "New ticket" | Not before AL3, which brings Dialog. Until then `actions` hold buttons that act at once, and links |
| An agent adds a screen in front | Screens are known by place, so you may come back to the one before yours |
| The first screen starts with a banner | A small widget shows the banner, not the number. The guide says so |

## Not proven by these tests

By hand before the release: the menu, "More", the launch and pointing in the Mac app (only Chromium was tried); the bar with the keyboard open, and above the home line, on an iPhone and an iPad; print in the Mac app; a dashboard of 20 widgets with `perf.js`, as in AL1.

## Delivery

- **Waves:** 1. The look, helpers and sizes (R200 to R204, R221, R251, R252). 2. The pieces and options (R230 to R246). 3. The menu in VAM, `runtime.js` and the schema (R210 to R212, R214, R215, R222, R223). 4. The app: marks, the open screen, launch, widgets (R213, R220, R250). 5. The guide, recipes and warnings (R260 to R263). Waves 1 to 3 share files, so they run in order. Wave 4 needs the script of wave 3. `text-in-the-new-look-is-easy-to-read` grows with waves 2 and 3.
- **Order of release:** the app first, then VAM. The guest image is built again with VAM, because `try_app` draws there.
- `runtime.js` and the schema change in both repos, byte for byte, with new digests (AL-R141). `base.css` does not change.
- Make the golden pages again, add `app-menu`, and copy all to `e2e/fixtures/blocks/`. When AL2 is done, `catalog.blocks-1.json` gets its pieces, options and icon names.
- **Tests that change with the look:** `a-blocks-card-shows-in-the-locked-frame-with-the-org-theme` (it wants the plain green on a badge); `an-app-prints-with-its-own-style` and `a-widget-brings-only-its-own-style` (spacing). In VAM's units: those that look for spaces in the style (print, tabs, `Html`, the narrow rules, `SMALL_LOOK` in `page_publish.rs`), the count of 29 pieces, and the one where `Card` points to `Section`. App tests that measure an app in its first second must wait for the launch.
- **Notes in shipped specs**, one dated line each under "Spec changes", with the old text kept:

| Rule | Note |
|---|---|
| BK-R37, BK-R38 | 35 pieces, and where the new ones may stand (R210, R230 to R235) |
| BK-R70, BK-R71 | The menu by the app's width (R214); a count on a tab (R242) |
| BK-R70 | A grid with a wide part is one column under 760 px (R245); a row gives buttons their own width (R244) |
| BK-R74 | Icon names are kept too (R231) |
| PP-R13, PP-R39 | The marked item and a screen's top (R212); `scroll` carries the screen (R213) |
| PP-R57 | A tile is marked as a widget (R220) |
| CO-R201, CO-R203 | The menu is left out on paper (R223); the screen look changes (R200) |
| HP-R1, HP-R5, HP-R7 | `pieces.md` and `recipes.md`, their pointers and 8 KB each (R260, R263); the layout warning (R262) |
| AL-R100, AL-R125 | The style is sent tight (R204); the screen is kept too (R213) |
| AH-R309, AH-R311 (Squrell-App) | Only the first screen counts (R222); the look changes from 300 px too (R200) |

## Beyond the design

Approved by Roshan with this spec, 2026-12-27 19:05 IST, all as recommended, points 1 and 2 by name. No new route, table, permission or tool. The layout changes are approved (2026-12-27 18:21 IST): the option `actions` (R246), warnings (R262), small empty lists (R243), own width for buttons and badges (R244), the shape guide and three recipes (R263). They move the recipes from AL5 to AL2.

1. **May the `scroll` message carry the open screen?** (R213) It is one new field. Without it, a new version or theme puts you back on the first screen. Approved: **yes**.
2. **Does an app with a menu print all its screens?** (R223) The Mac app can't know which one is open, so "only the open one" would differ between computers. Approved: **all screens**.
3. **Icon and Avatar in a table cell** (R235). A list of people needs it. Approved: **yes**.
4. **Each screen shows its name as a heading** (R210), as in the sample. Approved: **yes**.
5. **On a phone, "More" from the sixth screen on** (R214). From the components page you agreed to. Approved: **yes**.
6. **A link outside a box is slightly weaker than 4.5 to 1** (R202). A nearly white background would repair it, but boxes would stand out less. Approved: **accept for now**.
7. **The style is sent without spaces** (R204). Without this, AL2 alone fills the 24 KB. Approved: **yes**.
8. **A side column goes under the main one below 760 px** (R245). This was not in the layout page. Beside a chat, a third of the app is about 190 px. Approved: **yes**.
9. **`actions` also on Screen and Card** (R246). The layout page named Page and Section. Approved: **yes**, one rule for every piece with a title.
10. **The names that themes set** (R201). Seven kinds, listed there. Nothing sets them before AL6. Approved: **yes**.
11. **Smaller rules.** At most three `actions`, none on a collapsed `Section`, hidden in the smallest widget (R246). Four boxes, or a form before its list, bring a warning (R262). `recipes.md` has at most 8 KB (R263). Screens are known by place (R211). A letter stands in for a missing icon (R215). "99+" (R242). `trend` needs `trendBy` (R240). A size warning counts only the first screen (R222). 16 px text in fields on touch screens (R200). A quiet button is grey or red (R241). A trend shows the last 60 numbers (R240). A widget is white and flat (R220). Text has a lowest contrast, and the style a lowest browser version (R202, R203). A pressed button dips and a question grows in, as in the sample (R251).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-27 | AL-R262 | A | | this wave | The test page of `a-size-that-does-not-fit-is-published-with-a-warning` had its form above its table, which now brings a layout warning. The table comes first there; what the scenario checks is unchanged |
| 2026-12-27 | AL-R262 | A | | this wave | The unit `an_app_hears_how_many_rows_it_shows_with_todays_data` expects the layout warning first; `the_narrow_rules_are_container_queries_under_520px` expects the media query of R245 |
| 2026-12-27 | AL-R235 | A | | this wave | A table sorts and searches a column of `Avatar` by the name, so the name stands before the initials in the text |
| 2026-12-28 | AL-R200, AL-R220 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | The light grey and the white are those of the light set. Dark and high contrast have their own (AL-R601). |
| 2026-12-28 | AL-R201 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | The app sets the names (AL-R600). The space inside boxes follows the theme (AL-R632), and accent words use the link colour (AL-R603). |
| 2026-12-28 | AL-R202 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | Links have no exception any more (AL-R602), and high contrast asks for 7 to 1 (AL-R633). `text-is-easy-to-read-in-every-look` takes the place of `text-in-the-new-look-is-easy-to-read`. |
| 2026-12-28 | AL-R233 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | The initials have 45% of their colour with 55% of the text colour (AL-R633). |
| 2026-12-28 | AL-R251 | A | build, for AL-R633 (AL6 spec) | AL6 | Under the pointer a main or red button shows a soft ring of its colour, in the same 0.15 s, in place of a darker face. The filter that made it darker took contrast from its text. A grey button changes as before. |
| 2026-12-28 | AL-R203 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | A newer feature may stand in `@supports` when the page works without it (AL-R312). |
| 2026-12-28 | AL-R244, AL-R246 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | `Dialog` and `Menu` keep their own width in a row, and may stand in `actions`. |
| 2026-12-28 | AL-R260, AL-R262, AL-R263 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | The guide has the new pieces, a form in a `Dialog` brings no warning, and there is a fourth recipe (AL-R351, R360, R361). The text about a form in the way also names `Dialog`; the `then` of `an-agent-hears-that-its-app-is-one-long-column` follows it (2026-12-29). |
| 2026-12-28 | AL-R201 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | New name `--vam-line`, the width of a box's line (AL-R712). `--vam-menu`, `--vam-menu-text` and `--vam-motion` are set now (AL-R713, AL-R715). |
| 2026-12-28 | AL-R213 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | A changed theme no longer builds an open app again (AL-R730). The screen is still kept when the app is built again for another reason. |
| 2026-12-29 | AL-R263 (app-look) | A | coordinator 2026-12-29 12:03Z | | `recipes.md` gets a note on how to write a recipe as a small app (FA-R104) |
| 2026-12-30 | AL-R210 | B | coordinator 2026-12-30T19:20Z | | In apps made of files `Nav` names routes, with 1 to 8 entries (FA-R244). From FA10, `full-apps/10-screens.md`. |
