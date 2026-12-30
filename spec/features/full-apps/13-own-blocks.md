---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA13 (size M)
title: Own blocks, made of blocks or of HTML with holes
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:47Z
spec_page: https://claude.ai/artifact/Vu5itAoFBNWeNAbJjtNemY
design: "design/full-apps-many-screens.md (approved 2026-12-30), sections 2, 4 and 5"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, Squrell-App]   # Squrell-App only for the copy of the page script
new_routes: []
changed_routes: []
changed_internal_messages: []
new_dependencies:
  - "minijinja (Apache-2.0), only in vam-spec with the feature `blocks`"
changed_requirements: [FA-R2, FA-R34, FA-R249, and the page script's question before an `:ask` press]
id_range: FA13 uses FA-R310 to FA-R325 (FA-R326 to FA-R329 stay free)
depends_on_specs:
  - full-apps/10-screens.md (the reader, FA-R246 to FA-R249, FA-R253)
  - page-protocol (the page check), app-look/3-filter-and-pop-ups.md (`data-vam-ask`)
locked_decisions_relied_on:
  - VAM draws and checks every page. The machine gives only data.
  - No script of an agent runs in a page.
---

# FA13: Own blocks

Read on `feat/full-apps` `58f1c060`.

An **own block** is a block that an agent writes once and uses like a piece of VAM. A **blocks part** is made of other blocks, an
**HTML part** of HTML with **holes** for data. A **use** is one place in the files where it is written, not one row of a list.

## Intent

An agent writes `PersonCard(p) = Card(...)` once and uses it on every screen. What no piece of VAM can draw, such as a heat map, it
writes as HTML with holes, and VAM fills in the data.

## Out of scope

- The app's own style, `class:`, and house colours (FA14). Parts with a script. Parts shared between apps.

## Allowed routes

None.

## Requirements

### Blocks parts

**FA-R310** WHEN an app is read THE SYSTEM SHALL accept `parts/<name>.blocks` and `parts/<name>.html`, with names and counting as in FA-R240. In a `.blocks` part, a screen or `app.blocks`, `PersonCard(p, big) = Card(...)` makes an own block with 0 to 8 parameters. `parts/*.blocks` holds nothing else. An own block may be used in every file of the app, also in one without screens. Its name is `[A-Z][A-Za-z0-9]{0,31}`, once per app, and not that of a piece of VAM or of one of its other names. A parameter can't be named `data`, `item` or `here`. At most 60 own blocks.
Proves: an-own-block-is-written-once-and-used-everywhere; Unproven (unit test: vam-spec a name twice, `Card(x) = …`, 61 blocks, 9 parameters, a plain statement in a part)
Status: pending (unit tests met; publish takes own blocks, and the scenario turns green, in W7)

**FA-R311** WHEN an own block is used THE SYSTEM SHALL put its body in that place, on the read program and not on the text, with each parameter replaced by what was given: a text, a number, a path such as `item` or `data.person`, an expression, or a list of blocks. `p.name` goes on from the path that was given; on anything but a path it is a fault. Parameters are also filled in `{…}` inside texts. Values are given in order or by name. `when` and `span` may be added to a use and go to the outermost piece; if that has its own `when`, both must hold. A parameter can't stand as the name of an action, a tool button or a screen: those are written out in the block, or data could choose what a button does. In a `confirm` it is filled as plain text. The text of an old `Html(…)` is never filled.
Proves: an-own-block-is-written-once-and-used-everywhere; Unproven (unit test: vam-spec each kind of value, a text with `{` or a quote in it, `p.a.b`, a parameter as an action, `Html` with `{p}`, a wrong number of values, `when` on both)
Status: pending (unit tests met; publish takes own blocks, and the scenario turns green, in W7)

**FA-R312** WHEN the body of an own block is read THE SYSTEM SHALL let it use VAM's pieces, own blocks, its parameters, `data.…` and the names of screens in moves, and nothing else: no names of statements, and no `item` that wasn't given, but its own lists have theirs.
Proves: Unproven (unit test: vam-spec each, a list inside a part that is used in a list)
Status: met

**FA-R313** THE SYSTEM SHALL refuse more than 300 uses on one screen with its frame, uses inside uses counted, more than 8 inside each other, and an own block that uses itself, also over others. It stops counting there, so a small file can't grow without end.
Proves: Unproven (unit test: vam-spec 300 and 301, 8 and 9, A uses B uses A, 60 blocks that each use the next one twice are refused in under 1 s)
Status: met

**FA-R314** WHEN something in an own block is wrong THE SYSTEM SHALL name the file and line of the block, and "used in screens/people.blocks, line 7" when the fault comes from what was given. The same fault from many uses is listed once. An own block that is never used is still read, and warns.
Proves: a-mistake-in-an-own-block-names-both-places; Unproven (unit test: vam-spec)
Status: pending (unit tests met; publish takes own blocks, and the scenario turns green, in W7)

**FA-R315** WHEN a screen uses own blocks THE SYSTEM SHALL count the questions, reading logic and moves inside them for that screen (FA-R245 to FA-R247, FA-R249), and draw exactly what the written-out pieces would give.
Proves: an-own-block-is-written-once-and-used-everywhere; Unproven (unit test: vam-spec the same page written out, byte for byte)
Status: pending (unit tests met; publish takes own blocks, and the scenario turns green, in W7)

### HTML parts

**FA-R316** WHEN `parts/<name>.html` is read THE SYSTEM SHALL take its first line `<!-- StageBar(stages, title) -->` as name and parameters, by the rules of FA-R310, one for each file, and the rest as HTML with holes: `{{ … }}`, `{% for %}`, `{% if %}`, `{% set x = … %}` and comments. The long form `{% set %} … {% endset %}` is refused, because it makes HTML that counts as safe. A use may be given texts, numbers and paths, also a whole list. The template sees only its parameters.
Proves: an-html-part-draws-the-data-of-its-screen; Unproven (unit test: vam-spec no first line, two, an own block as a value)
Status: pending (unit tests met; the scenario turns green in W7)

**FA-R317** WHEN VAM fills an HTML part THE SYSTEM SHALL do so on the node, and in `try_app` with the same code, from the checked data, and write every value as text, so that `<b>` in a name reads as `<b>`. There is no way to switch that off: no `safe`, no `autoescape`. Including, importing, extending, macros and calls are refused. These filters exist: `length`, `upper`, `lower`, `title`, `trim`, `replace`, `round`, `int`, `float`, `abs`, `min`, `max`, `sum`, `join`, `first`, `last`, `sort`, `reverse`, `default`, `slice`, `batch`, and VAM's `number`, `money`, `percent`, `date` and `ago`, written as in blocks.
Proves: text-from-the-data-can-not-become-html; Unproven (unit test: vam-spec each refused word, each filter)
Status: pending (unit tests met; the scenario turns green in W7)

**FA-R318** THE SYSTEM SHALL let holes stand only in text and in attribute values between quotes, and refuse them at publish in tag names, attribute names, values without quotes, comments, `data-vam-…`, `name`, `type`, `href`, `src` and `on…`. A `{% … %}` stands only in text between whole elements, or wholly inside one quoted value, so it can't split a tag or a quote. A hole in `style` may stand only as the value after a colon, and gives a plain number or nothing. In `class` it stands after a fixed start of at least two letters, such as `stage-{{ s.stage }}`, and gives only small letters, digits and `-`. No class may start with `vam-`, `at-` or `fx-`, but for VAM's ready effects.
Proves: text-from-the-data-can-not-become-html; Unproven (unit test: vam-spec each place; a value such as `x onclick=`, `1;color:red`, `"`; a tag that an `{% if %}` splits in two; `vam-b-confirm` from the data)
Status: pending (unit tests met; the scenario turns green in W7)

**FA-R319** WHEN an HTML part is filled THE SYSTEM SHALL send what comes out through the page check that every page of an agent goes through, with nothing allowed beyond it. It also refuses `<style>`, `<link>`, `<script>`, `<title>` outside an SVG, `<animate…>` and `<set>`, `popover` and `popovertarget`, `role` with `dialog` or `alertdialog`, `id`, `for` (a `<label>` holds its field instead), addresses in `<a>`, pictures, `pointer-events` and `font-…` as attributes, own colours in `style`, `fill`, `stroke`, `color`, `stop-color`, `flood-color` and `lighting-color` (house colours come with FA14), every `style` property outside a fixed list for size, space, grid and flex, and all `data-vam-…` but `data-vam-action` and `data-vam-message`, all judged on what the agent wrote and on what comes out. What the check refuses is a fault at publish, and later an empty place with a line in the log.
Proves: text-from-the-data-can-not-become-html; Unproven (unit test: vam-spec the list; an SVG; a form; a tag that isn't closed can't swallow what follows)
Status: pending (unit tests met; the scenario turns green in W7)

**FA-R320** WHEN an HTML part has a form or button with `data-vam-action` THE SYSTEM SHALL check at publish that it is an action, a tool button or a move of this app and that its field names fit, as for a `Form`. An action marked `:ask` gets the question "Are you sure?" from VAM, as a `Button` does, and an agent can't leave it out. The page script asks before it sends any press of an `:ask` action, however it was sent: a second submit button, an `<input>`, or Enter in a field. This holds for VAM's own `Form` too. Values are checked when it is pressed, as always.
Proves: a-button-in-html-still-asks-first; Unproven (unit test: vam-spec an unknown action, a missing field, `go_x`, a widget; browser test: Enter in a field and two submit buttons, in a `Form` and in an HTML part)
Status: pending (unit tests met; the scenario turns green in W7)

**FA-R321** WHEN HTML parts are filled THE SYSTEM SHALL keep these limits: 50,000 steps for one filling and 500,000 for a page, 64 KB for one filling and 256 KB for a page, loops inside each other at most 4 deep. Over one, that place stays empty with a line in the log, and the rest of the page is shown. In `try_app` and at publish it is a fault.
Proves: Unproven (unit test: vam-spec each limit, also a filter that makes one huge text; a list of 200 rows that each use a part; under 200 ms for a page at the limit)
Status: pending (unit tests met for the filler and the page; publish takes parts in W7)

**FA-R322** WHEN a hole names something that isn't there THE SYSTEM SHALL say so as a fault at publish, tried with the empty tables and with the sample rows. Null reads as nothing. Later, a missing field reads as nothing too, so one odd row doesn't take a screen down.
Proves: a-mistake-in-an-own-block-names-both-places; Unproven (unit test: vam-spec `s.stgae`, null, an empty list)
Status: pending (unit tests met for the filler; publish tries the rows in W7)

**FA-R323** WHEN a screen has HTML parts THE SYSTEM SHALL draw them without the light panel that other HTML gets in a dark app, because they have no colours of their own, and treat them in widgets and print like the pieces around them.
Proves: Unproven (browser test: light and dark; unit test: a widget)
Status: met

**FA-R324** WHEN an app uses the old `Html("""…""")` THE SYSTEM SHALL keep it as it is, static and without data.
Proves: Unproven (unit test: vam-spec golden pages)
Status: met

**FA-R325** WHEN VAM is built THE SYSTEM SHALL take only the parts of minijinja that FA-R316 and FA-R317 need, with the limit of steps switched on, and keep the licence check without a new exception. The core (`vam-app`) doesn't get it.
Proves: Unproven (unit test: `cargo deny check licenses`; the crate's features in Cargo.toml)
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| an-own-block-is-written-once-and-used-everywhere | FA-R310, FA-R311, FA-R315 |
| a-mistake-in-an-own-block-names-both-places | FA-R314, FA-R322 |
| an-html-part-draws-the-data-of-its-screen | FA-R316 |
| text-from-the-data-can-not-become-html | FA-R317, FA-R318, FA-R319 |
| a-button-in-html-still-asks-first | FA-R320 |

## Safety

- Data can come from a stranger, such as a mail that an agent stored. So it is always text (FA-R317), only in safe places (FA-R318), and the page check looks at the result (FA-R319).
- The template engine runs on the host with text that an agent wrote. It has no files and no functions, and its steps, depth and output are limited (FA-R321). A panic in it is caught and is an empty place.
- FA-R317 to FA-R321 are security-critical: their wave gets its own review.

## Delivery

- Starting point: the playground's `parts.rs` and `apps/harbour/parts` on `claude/project-thread-ofsxjd`. There uses are replaced in the text; here on the read program (`blocks/model.rs`), so faults keep their lines.
- The page script's question before an `:ask` press (FA-R320) comes in the first wave, unless it is mended on its own before.
- Changing the page script means its copy, digest and headers in Squrell App too, after FA15's change.
- Starts when FA10's reader is in the lane.
- Update `spec/page/blocks/screens.md`, `AGENTS.md` and `page_publish`'s text.

## Hand-offs

- **FA14**: own blocks and HTML parts become classes; house colours in HTML parts.
- **FA16**: the guide teaches both; `try_app` reports the faults of FA-R321.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R2 | B | coordinator 2026-12-30T19:47Z | | `parts/` is read (FA-R310) |
| 2026-12-30 | FA-R34, FA-R249 | B | coordinator 2026-12-30T19:47Z | | Faults and questions inside own blocks (FA-R314, FA-R315) |
| 2026-12-30 | FA-R320 | B | coordinator 2026-12-30 | FA13 | An action marked `:ask` is always asked first: a `Button`, a row button and a `Form` of an app made of files show the question also without `confirm`, in VAM's words. |
| 2026-12-30 | FA-R316, FA-R317, FA-R321 | B | coordinator 2026-12-30 | FA13 | A part also refuses tuples, maps, slices, `is` tests, names in a written list and `in` over anything but a written list. `+` and `*` take numbers only, and `~` is refused. |
| 2026-12-30 | FA-R319 | B | coordinator 2026-12-30 | FA13 | A part also refuses `<dialog>`, `href`, `url()` and the attributes `overflow`, `filter` and `mask`. |
| 2026-12-30 | FA-R319, FA-R320 | B | coordinator 2026-12-30 | FA13 | Each filling is clipped to its own box. A part refuses `method`, a `name` that starts with `vam-`, `data-vam-action` on anything but a form or a button, such a button inside a form, and markup that a browser would read another way. A button that asks can't stand in a `<p>` or directly in a table. |
| 2026-12-30 | FA-R319 | B | coordinator 2026-12-30 | FA13 | A part also refuses the ARIA attributes that point at other elements (`aria-owns`, `-controls`, `-describedby`, `-labelledby`, `-details`, `-errormessage`, `-flowto`, `-activedescendant`) and `aria-modal`. `data-vam-message` stands only in a form that sends. |
| 2026-12-30 | FA-R321 | B | coordinator 2026-12-30 | FA13 | A page also has at most 1,000 fillings, 512 KB of HTML to check, 8 MB of data given to parts, and 10,000 elements from parts. What VAM adds counts in the 256 KB. Once the fillings, data or bytes are used up, every later place stays empty. |
