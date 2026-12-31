# Screens (vam-pages)

An app with more than one view has a folder `screens/`. Read `apps.md` first.

- `app.blocks` is the frame around the open screen. Its `Page` uses the name `screen` exactly once.
- `screens/<name>.blocks` is one screen: first the route, `route <name>(<values>) "Title"`, then
  blocks with `screen = ...` in place of `root = ...`. The title may be left out.
- Names of the frame aren't known in a screen, nor a screen's in the frame.
- Questions and actions may also stand in `queries/<name>.sql` and `actions/<name>.sql`.
- Route values are written like those of an action, with no list and no `null` default. A screen
  can't be `root`, `screen`, `data`, `item`, `here` or `back`; a value can't be `screen`, `menu`,
  `back`, `icon`, `quiet`, `when`, `span` or `class`. At most 40 screens.

## Menu and moves

- `Nav([names]; icons, counts)` stands once, in the frame's `Page` or a `Row` or `Column` there, with 1
  to 8 screens. A menu screen needs defaults: give each of its values one.
- `Go(label, screen; icon, quiet)`, such as `Go("Open", person, id: item.id)`, stands where a `Button`
  may. Every other named argument is a value of the route. A list whose rows lead to more has a `Go`
  in every row.
- A search is a `Form("go_people", [...])` whose field names are route values.
- `Back()` shows only when there is a place to go back to.
- A move changes nothing: it has no `confirm` and no `tone`. A screen that no menu, `Go` or form leads
  to is warned about.
- `data.here.screen`, `data.here.menu` and `data.here.back` say where you are; in a screen also each
  value of its route, such as `data.here.q`.

## Questions of a screen

- Only the questions that the open screen and the frame name run. `:q` in SQL is the route's value
  `q`; every screen that uses the question has it. The frame's questions use none.
- `-- name: people :page 25` gives one page of rows: the screen takes `page: integer = 1`, shows
  `Pages(data.people)` and has one such question at most. Write `order by`.
- A `:one` question with a route value that has no default finds the record: with no row, the person
  reads "This is no longer here." So something that may be missing is `:many`.

## Allowed steps

A line in `tables.sql` such as `-- moves: deal.stage Lead > Offer | Lost, Offer > Won` lets a press
change that column only by a listed step. A new row may start with any value. No `replace` on that
table.

## Test

`try_app` opens the screens that links reach: read `screens` in its answer, `ok`, `failed` or
`notReached` with the reason. A search is not tried: add a press with only
`at: {screen: "people", values: {q: "ada"}}`. `use_app` takes the same `at`.

## Example

`apps/club/app.blocks`
```
root = Page("Club", [menu, screen])
menu = Nav([people, notes], icons: {people: "home"}, counts: {notes: data.totals.notes})
```

`apps/club/screens/people.blocks`
```
route people(q: text = "", page: integer = 1) "People"
screen = Column([top, list, pages])
top = Row([search, add])
search = Form("go_people", [Input("q", "Name", value: data.here.q)], submit: "Search")
list = Table(data.people, [Col("Name", item.name)], actions: [Go("Open", person, id: item.id)], empty: "No one found")
pages = Pages(data.people)
add = Form("add_person", [Input("name", "New person", required: true)], submit: "Add")
```

`apps/club/screens/person.blocks`
```
route person(id: integer) "Person"
screen = Column([Back(), Heading(data.person.name), list, add])
list = Table(data.notes_of, [Col("Note", item.body)], empty: "No notes yet")
add = Form("add_note", [Input("body", "Note", required: true)], values: {contact: data.person.id})
```

`apps/club/screens/notes.blocks`
```
route notes() "Notes"
screen = Table(data.notes, [Col("Note", item.body)], actions: [Go("Who", person, id: item.person)], empty: "No notes yet")
```

`apps/club/queries.sql`
```
-- name: totals :one
select count(*) as notes from note;

-- name: people :page 25
select id, name from person where instr(lower(name), lower(:q)) > 0 order by name, id;

-- name: person :one
select id, name, stage from person where id = :id;

-- name: notes_of :many
select body from note where person = :id order by id;

-- name: notes :many
select body, person from note order by id;
```

`apps/club/actions.sql`
```
-- name: add_person (name: text) :free "{name} added"
insert into person (name) values (:name);

-- name: add_note (contact: integer, body: text) :free "Noted"
insert into note (person, body) values (:contact, :body);

-- name: set_stage (id: integer, stage: text) :ask "Now {stage}"
update person set stage = :stage where id = :id;
```

`apps/club/tables.sql`
```
-- moves: person.stage New > Member | Left, Member > Left
create table person (
  id integer primary key,
  name text not null,
  stage text not null default 'New'
);
create table note (
  id integer primary key,
  person integer not null,
  body text not null
);
```
