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
| `app.blocks` | The frame around every screen, with `Nav([...])` and `screen`. In a small app the whole page |
| `screens/person.blocks` | One screen. Its first line is its route: `route person(id: integer)` |
| `parts/*.blocks`, `parts/*.html` | Own blocks: `PersonCard(p) = Card(...)`, or HTML with holes |
| `queries.sql` or `queries/` | Questions, read only. `-- name: people :page 25`. A screen loads the ones it uses, as `data.people` |
| `actions.sql` or `actions/` | Buttons. `-- name: add_note (person: integer, what: text) "Note saved"` |
| `logic/*.js` | Buttons that SQL can't say, and data to work out for a screen: `// name: outlook () :read`, then `data.outlook`. `core/sdk.d.ts` lists all of `app` |
| `logic/lib.js` | Functions that all logic files share |
| `tables.sql` | Tables, and allowed steps: `-- moves: deal.stage Lead > Offer` |
| `design/app.css` | The look. It may `@import` other files of the folder |

Built in for moving: `Nav([a, b])`, `Go(label, screen, id: ...)`, `Back()`, `Pages(data.people)`.

In the design everything is a class: a name (`.table`), a column (`.last-talk`), an own block (`.personcard`), a `class:` (`.stage-won`) and a piece of VAM (`.Stat-value`). `rules.mjs` holds the house rules.

Charts show their values under the mouse, with CSS alone (`crates/vam-spec/src/blocks/svg.rs`). All pieces of `feat/app-look` work in an app, `Menu`, `Dialog` and `Filter` too.

Motion: `class: "fx-rise"`, `fx-draw` and `fx-lift` are ready. For your own, start a rule with `:opening`: it plays when a screen opens, not after a press. Use `--h-fast`, `--h-slow` and `--h-ease`.

## Good to know

- Save a file, here or in an editor, and the page draws again. "Reset data" starts again.
- To press as an agent: `curl -XPOST localhost:4810/api/press -H 'origin: http://localhost:4810' -H 'content-type: application/json' -d '{"app":"harbour","by":"agent","name":"add_note","values":{"person":1,"what":"Hello"}}'`
- After a change to `tables.sql`, press "Reset data". The core can't change a table that is there already.
- Known gap: an agent's press clears the text you are typing. AL3 plans to fix this in the app's own page script.
- Tests: `node --test`. This branch changes `vam-spec` for the names and `class:`, and its golden pages are not updated.
- `public/frame.js` is generated from the Squrell App and is not updated by itself.
