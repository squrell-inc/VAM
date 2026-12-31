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
