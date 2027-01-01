# Logic in JavaScript (vam-pages)

Use it when SQL isn't enough: rules over several steps, many rows in one press, or data that a screen
works out. Files are `logic/<name>.js`; `logic/lib.js` holds helpers and has no entry. An entry is a
header line and, right under it (only `//` lines between), a function of the same name. The `//` line
under the header says what it does.

- Action: `// name: add_member (name: text) :free "{name} joined"`, mark `:free` or `:ask` as in
  SQL. It returns nothing (the header's message) or a text of at most 200 characters.
- Reading: `// name: summary () :read`. A screen shows it as `data.summary`. Its values come from the
  screen's route; no message, no defaults. It can't write. Return any JSON; a list keeps 200 entries.
- A name is used once over SQL and JavaScript. With action logic, `actions.sql` may be left out, and
  with reading logic, `queries.sql`.

## `app`

| | |
|---|---|
| `app.all(sql, values)` | All rows as objects |
| `app.one(sql, values)` | The first row, or null |
| `app.run(sql, values)` | One `insert`, `update`, `delete` or `replace`; the new row's id, or null |
| `app.stop(message)` | Ends the press, undoes everything and shows the message |
| `app.go(screen, values)` | The screen to show after the press. Actions only, in an app with screens |
| `app.by`, `app.today` | `"person"`, `"agent"` or `"screen"`; today like `2026-12-30`, in UTC |

- One SQL statement in each call, with values as `:name` from the object. No text joined into SQL.
- There is nothing else: no `import`, `async`, files, network or timers. Nothing is kept between two
  runs. A function has 1 second; all reading logic of one screen has 2.
- A publish runs reading logic on the empty tables and on `sample.sql`. Action logic is only
  compiled: a wrong table name shows first in `try_app`, so press every action there.

## Lists of rows

An action, in SQL or JavaScript, may take `lines: list(what: text, amount: number = 0)`: at most 200
rows. All of the press is saved, or none. Only an agent can send rows, so no `Form` or `Button` uses
an action that needs them. In SQL, `:lines` is JSON text:

```sql
insert into item (what) select value ->> 'what' from json_each(:lines);
```

In JavaScript it is a list of objects. `{lines}` in a message is the number of rows.

## Example

It adds to the club app of `screens.md`.

`apps/club/logic/club.js`
```
// name: add_member (name: text) :free "{name} joined"
// Adds a member and opens them
function add_member({ name }) {
  if (app.one('select 1 from person where name = :name', { name })) app.stop('Already here.');
  const id = app.run("insert into person (name, stage) values (:name, 'Member')", { name });
  app.go('person', { id });
}

// name: add_notes (contact: integer, lines: list(body: text)) :free "{lines} notes added"
// Adds many notes to one person
function add_notes({ contact, lines }) {
  for (const line of lines)
    app.run('insert into note (person, body) values (:contact, :body)', { contact, body: line.body });
}

// name: summary () :read
function summary() {
  return app.all('select stage, count(*) as people from person group by stage order by stage');
}
```
