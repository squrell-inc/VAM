# An app's own design (vam-pages)

For an app made of files that should look like itself: layout, shape and motion. The company's colours and
letters stay, and light, dark and high contrast work by themselves.

## The files

- `design/app.css` is the start. `@import "cards.css";` lines at its top bring in more files of `design/`.
  They warn when nothing brings them in.
- `design/print.css` is the style for paper, 32 KB at most. It also takes `pt`, `cm`, `mm`, `in` and `@page`
  (only `margin` and `size`). `@media print` in `app.css` is refused.
- All of `design/` is at most 64 KB.
- `look.json`, `{"colour": "teal"}`, names the app's colour: blue, teal, green, amber, red, pink, violet or
  grey. An admin may allow only some; another is then not used.

## Classes

Every rule starts at a class of the app, `:opening`, or `:root` (only your own `--names`).

| In the files | In CSS |
|---|---|
| A statement, `people_table = Table(...)` | `.people_table` |
| A column, `Col("Last talk", …)` | `.last-talk`, on its cells |
| An own block, `PersonCard` | `.PersonCard` |
| A piece of VAM, and its named parts | `.Table`, `.Stat-value` |
| The open screen | `.at-people` |
| `class: "hot stage-{item.stage}"` on a piece or use | `.hot`, `.stage-lead` |
| `class="…"` in an HTML part | as written |

Parts: `Page` head title sub; `Section` title body; `Tabs` list label panel; `Stat` label value delta hint
trend; `Progress` label meter; `KeyValue` label value; `Table` search actions; `List` item; `Form` actions;
`Nav` item name; `Screen` head title; `Card` head body; `Avatar` initials; `Banner` title text; `Filter` bar
choice; `Menu` list; `Dialog` box; `Pages` of.

A value in `class:` is made small, with `-` for all but letters and digits. With a value, write two letters
or more first (`stage-{…}`). Your own class can't start with a capital, `vam-`, `fx-` or `at-`.

Behind a class you may write tags, `:hover`, `:focus-visible`, `:active`, `:first-child` and its family,
`:has`, `:is`, `:not`, `::before`, `::after`, `[open]`, `[aria-current]`. No `*`, ids or other attributes.
`@media` (width, height, orientation, contrast, motion), `@container`, `@supports` and `@keyframes` work.
VAM's own "Are you sure?" box and messages can't be styled.

## House names

Write `var(--h-…)`:

- Colours: `main`, `on-main`, `deep`, `soft`, `ground`, `paper`, `ink`, `quiet`, `line`, `good`, `warn`,
  `bad`.
- Letter sizes `t1` (largest) to `t6`, corners `r1` (small), `r2` (large), `r3` (round), pace `fast`, `slow`,
  `ease`.

## Colour

Use only house colours, `transparent`, `currentColor`, and `color-mix()` or gradients of them. `white`,
`#fff` and `rgb()` are refused. To stay readable, put `ink`, `quiet` or `deep` letters on `ground`, `paper`
or `soft`, and `on-main` on `main`. Another pair gives a warning. HTML parts take house names in `style`,
`fill` and `stroke` too.

## Refused

A property that isn't on VAM's list is refused; the fault names a near one. Also:

| Refused | Instead |
|---|---|
| `font`, `font-family`; a `font-size` other than `--h-t1` to `--h-t6` | the house sizes |
| `border-radius` other than `--h-r1` to `--h-r3`, `0`, `50%` | the house corners |
| `url()`, pictures, `@font-face`, `@layer` | a piece of VAM, a gradient |
| `!important` | a closer selector |
| `filter`, `backdrop-filter`, blend modes, `mask`, `opacity` under 0.4 | a lighter colour |
| `position: fixed` or `sticky`; `absolute` on what can be pressed | `grid` or `flex` |
| `pointer-events`, `user-select`, a `cursor` but `pointer` or `default` | nothing |
| `content` outside `::before`/`::after`, or over 40 characters | words in blocks |
| `initial`, `revert` | the value, `inherit` or `unset` |
| Names with `--h-`, `--b-` or `--vam-` of your own | your own `--names` |

`absolute` stands only on `::before`, `::after` and a class of an HTML part's box with nothing to press.

## Motion

- `transition` stands anywhere. `animation` only under `:opening`, `:hover`, `:focus-visible` or `:active`.
  `:opening .hero { … }` plays when a screen opens, not after a press on the same screen.
- Motion ends: delay plus all repeats at most 2 s, 1 to 3 repeats, never `infinite` or `paused`. Write the
  short form. A motion that hides something ends at `opacity` 0.4 or more and doesn't run backwards.
- A company or a device that asks for less motion gets less or none, so nothing may depend on it.
- Ready, also without `design/`: `class: "fx-rise"` or `fx-draw` when a screen opens, `fx-lift` under the
  mouse.

## Testing

- The house rules of the CSS are checked only after the other files read well and the SQL and logic pass.
  Mend those faults first; CSS faults then show, by file and line.
- `try_app` leaves out CSS warnings (a hard pair, a file that nothing brings in). Read `warnings` of
  `page_publish`.
- Nothing shows you how it looks. Keep it small, and ask the person.

## Example, from the CRM of `crm.md`

