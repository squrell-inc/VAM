# Blocks lab

A page on your own computer to try how apps look and work. It draws Blocks with VAM's own code, in the same locked frame as the Squrell App. **Everything here is a trial. VAM doesn't use it.**

Run `./start.sh`, then open http://localhost:4810. It needs Rust and Node 20.11 or newer (`python3` only for the two old apps).

| App | What it shows |
|---|---|
| `harbour` | A CRM with 5,000 people, on the Rust core: screens, own blocks, questions, actions, logic and several design files |
| `todo` | The same core with one page file |
| `crm`, `petty-cash` | The first trial: one page, one `design.css`, a Python handler |

## An app on the core

| File | Holds |
|---|---|
| `app.blocks` | The frame around every screen, with `Menu([...])` and `screen`. In a small app the whole page |
| `screens/person.blocks` | One screen. Its first line is its route: `route person(id: integer)` |
| `parts/*.blocks`, `parts/*.html` | Own blocks: `PersonCard(p) = Card(...)`, or HTML with holes |
| `queries.sql` or `queries/` | Questions, read only. `-- name: people :page 25`. A screen loads the ones it uses, as `data.people` |
| `actions.sql` or `actions/` | Buttons. `-- name: add_note (person: integer, what: text) "Note saved"` |
| `logic/*.js` | Buttons that SQL can't say. `app.all`, `one`, `run`, `stop`, `go` |
| `tables.sql` | Tables, and allowed steps: `-- moves: deal.stage Lead > Offer` |
| `design/app.css` | The look. It may `@import` other files of the folder |

Built in for moving: `Menu([a, b])`, `Go(label, screen, id: ...)`, `Back()`, `Pages(data.people)`.

In the design everything is a class: a name (`.table`), a column (`.last-talk`), an own block (`.personcard`), a `class:` (`.stage-won`) and a piece of VAM (`.Stat-value`). `rules.mjs` holds the house rules.

## Good to know

- Save a file, here or in an editor, and the page draws again. "Reset data" starts again.
- To press as an agent: `curl -XPOST localhost:4810/api/press -H 'origin: http://localhost:4810' -H 'content-type: application/json' -d '{"app":"harbour","by":"agent","name":"add_note","values":{"person":1,"what":"Hello"}}'`
- Known gap: an agent's press clears the text you are typing. AL3 plans to fix this in the app's own page script.
- Tests: `node --test`. This branch changes `vam-spec` for the names and `class:`, and its golden pages are not updated.
- `public/frame.js` is generated from the Squrell App and is not updated by itself.
