# Screens

For an app made of files with a folder `screens/`. No other page has these.

## The files

`app.blocks` is the frame around the open screen. Its `Page` uses the name `screen` once, where the
open screen stands, and holds one menu.

A screen is `screens/<name>.blocks`. Its first line is the route, then blocks with `screen = …` in
place of `root = …`. Names in the frame and in each screen are apart.

```
route person(id: integer) "Person"
screen = Column([Back(), Heading(data.person.name)])
```

## Menu

`Nav([people, notes], icons: {people: "home"}, counts: {notes: data.totals.notes})` names 1 to 8
screens. It stands in the `Page` of `app.blocks`, or in a `Row` or `Column` there. Every value of a
screen in the menu has a default. With one screen no menu shows.

## Moves

A move goes to another screen and changes nothing. It has no `confirm` and no `tone`.

- `Go("Open", person, id: item.id)`: a button or link, where a `Button` may stand, row actions too.
  Also `icon` and `quiet`. Every other named argument is a value of the route.
- `Form("go_people", [Input("q", "Name")])`: a search or filter. Its fields and `values` are values
  of the route.
- `Pages(data.people)`: Back and Next for a question with `:page`. The screen's route takes
  `page: integer = 1`.
- `Back()`: shows only when there is a place to go back to.

## Where you are

`data.here.screen`, `data.here.menu` and `data.here.back`; in a screen also each value of its route,
such as `data.here.q`.

## Own blocks

`PersonCard(p, big) = Card(...)` makes a block with 0 to 8 parameters, used like a piece of VAM in
every file of the app, also in an app without `screens/`. It may stand in `app.blocks`, a screen or
`parts/<name>.blocks`, which holds only own blocks. Questions, reading logic and moves inside a
block count for the screen that uses it.

`parts/<name>.html` starts with `<!-- StageBar(stages, title) -->`. The rest is HTML with holes:
`{{ … }}`, `{% for %}`, `{% if %}`, `{% set x = … %}` and comments. VAM writes every value as text
and puts what comes out through the page check. A form or button with `data-vam-action` names an
action or move of the app, and an `:ask` action is asked first. Limits and refused HTML:
`spec/features/full-apps/13-own-blocks.md`.

## Design

`design/app.css` is the app's own CSS, for layout, shape and motion. `@import "cards.css";` at its
top brings in more files of `design/`, 64 KB together. `design/print.css` is the style for paper.
`look.json`, `{"colour": "teal"}`, picks the app's colour: blue, teal, green, amber, red, pink,
violet or grey. An admin may allow only some of them.

Class names: a statement (`.people_table`), a column (`.last-talk`), an own block (`.PersonCard`),
a piece and its parts (`.Table`, `.Stat-value`, listed in `names.json`), the open screen
(`.at-people`) and what `class: "hot stage-{item.stage}"` says (`.hot`, `.stage-lead`). Every rule
starts from such a class, `:opening` or, for own values, `:root`.

House names follow light, dark, high contrast and the company:

- Colours: `--h-main`, `--h-on-main`, `--h-deep`, `--h-soft`, `--h-ground`, `--h-paper`, `--h-ink`,
  `--h-quiet`, `--h-line`, `--h-good`, `--h-warn`, `--h-bad`.
- Letter sizes `--h-t1` to `--h-t6`, corners `--h-r1` to `--h-r3`, pace `--h-fast`, `--h-slow`,
  `--h-ease`.

Refused, each with what to write instead: other colours, own fonts and sizes, other corners,
pictures and `url()`, `!important`, filters, `position: fixed` or `sticky`, `absolute` on what can
be pressed, endless or long motion, long `content`, names with `vam-`, and properties that are not
on VAM's list. `animation` stands only under `:opening`, `:hover`, `:focus-visible` and `:active`.

Ready effects, also without `design/`: `class: "fx-rise"` or `fx-draw` when a screen opens,
`fx-lift` under the mouse. No other class starts with `fx-` or `at-` unless VAM gives it.
