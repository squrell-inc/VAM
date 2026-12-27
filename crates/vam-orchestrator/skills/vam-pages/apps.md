# Building an app (vam-pages)

An app is one folder, for example `apps/todo/`, with four parts:

- `page.blocks`: the page in Blocks (see `SKILLS.md` of this skill), with `Form` and `Button` for the actions.
- `page.json`: the manifest, with every action and its inputs.
- `handler.py`: a short Python 3 program (standard library only; `sqlite3` is there). It runs
  once per button press, in the app folder, with **no internet**. It reads one JSON object on
  stdin: `{"v": 1, "action": "add", "input": {...}, "callId": "...", "now": "<ISO time>",
  "by": {"kind": "person", "name": "Ana"}}` (`by`: who pressed; `kind` is `person` or `agent`). It
  prints one JSON object on stdout: `{"ok": true, "result": {"message": "Added"}, "state": {...}}`
  or `{"ok": false, "error": {"code": "...", "message": "..."}}`, and exits 0. `state` is the whole
  page data; it becomes the snapshot. Keep the data in a SQLite file in the data folder.
- `data/`: the data folder, kept between presses. `data/snapshot.json`, always in it, holds the data
  the page shows when it opens.

Steps:

1. Write the four parts as in the example below, with a starting `data/snapshot.json`.
2. Test on a copy with `try_app`: press every button with `data: "copy"`, and with `"empty"` too if
   the app may start with no data. Fix what failed or is in `notPressed`, and test again before you
   publish. No `try_app`? Copy the app folder to `/tmp` and test the handler there with `run`.
   Neither tool? Tell the person that the app is untested.
3. In your **next** step, call `page_publish` with `path: "apps/<name>/page.json"`, `kind: "app"`,
   `title` and `size`. Fix any `manifest_invalid` or `page_refused` reply and publish again (three tries
   at most). Read `warnings` in the answer and fix what is right.
4. Reply in one or two lines: the app is ready, they can press **Pin** to keep it, and which buttons
   you may press freely and which ask them first.

Only the owner can press its buttons, and you with `use_app`. When a button does it, never change
the app's data by running its handler or editing its files. Every action the page uses must be in
`page.json` `actions` or `effects`, with each field it sends listed in `input` or `values` with the
right type (`string`, `number`, `integer`, `boolean`, `date`).

Every entry in `actions` needs `askFirst`: may an agent press it without asking the person?

- `true` when the press deletes, sends, pays, approves, can't be undone or reaches other people, or
  when the page asks "Are you sure?" (`confirm`, or tone `danger`).
- `false` for the rest.

`description` says in one line what the button does.

`database` tells agents what the tables hold, so they can answer questions with SQL. Note what a
name doesn't say: units, meanings, the date form (`2026-12-24`). With several SQLite files, set `file`.

## Example: to-do app

`apps/todo/page.json`
```json
{
  "v": 1,
  "format": "blocks/1",
  "page": "page.blocks",
  "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
  "actions": {
    "add": { "description": "Adds one to-do", "askFirst": false,
      "input": { "title": { "type": "string", "required": true, "maxLength": 200 } } },
    "done": { "description": "Marks a to-do as done", "askFirst": false,
      "input": { "id": { "type": "integer", "required": true } } }
  },
  "snapshot": "data/snapshot.json",
  "dataFolder": "data",
  "database": { "tables": { "todos": { "note": "one row per to-do",
    "columns": { "done": "1 when done" } } } },
  "schema": { "type": "object", "properties": {
    "open_count": { "type": "integer" },
    "todos": { "type": "array", "items": { "type": "object", "properties": {
      "id": { "type": "integer" }, "title": { "type": "string" }, "status": { "type": "string" } } } }
  } }
}
```

Give `schema` all of the data: without it VAM guesses the fields from the data that is there, and a
missing field stops the page from opening.

`apps/todo/handler.py`
```python
import json, os, sqlite3, sys

req = json.load(sys.stdin)
action, inp = req.get("action"), req.get("input") or {}
os.makedirs("data", exist_ok=True)
db = sqlite3.connect("data/app.db")
db.execute("create table if not exists todos (id integer primary key, title text not null, done integer not null default 0)")
if action == "add":
    db.execute("insert into todos (title) values (?)", (inp["title"],))
elif action == "done":
    db.execute("update todos set done = 1 where id = ?", (inp["id"],))
else:
    print(json.dumps({"ok": False, "error": {"code": "unknown_action", "message": str(action)}}))
    sys.exit(0)
db.commit()
rows = [{"id": i, "title": t, "status": "done" if d else "open"}
        for i, t, d in db.execute("select id, title, done from todos order by id")]
state = {"todos": rows, "open_count": sum(r["status"] == "open" for r in rows)}
print(json.dumps({"ok": True, "result": {"message": "Saved"}, "state": state}))
```

`apps/todo/page.blocks`
```
root = Page("To-do", [stats, list, add])
stats = Stat("Open", number(data.open_count))
add = Form("add", [Input("title", "New to-do", required: true, maxLength: 200)], submit: "Add")
list = Table(data.todos, [
  Col("To-do", item.title),
  Col("Status", Badge(item.status, tone: {open: "warning", done: "success"})),
], actions: [Button("Done", "done", values: {id: item.id}, when: item.status == "open")], empty: "Nothing to do")
```

`apps/todo/data/snapshot.json`: `{"todos": [], "open_count": 0}`

## Many rows in one press (`list`)

```json
{ "add_many": { "description": "Adds many to-dos", "askFirst": false, "input": {
  "rows": { "type": "list", "required": true, "maxItems": 200, "fields": {
    "title": { "type": "string", "required": true, "maxLength": 200 } } } } } }
```

`handler.py` gets `inp["rows"]`, a list of objects. Save all rows or none: one commit at the end.
Only an agent can send rows, not a `Form` or `Button`.

## Buttons that call a connected tool (`effects`)

`effects` in `page.json`, beside `actions`, makes a button call a tool of a connection or broker:

```json
{ "effects": { "file_issue": {
  "label": "File a Linear issue",
  "tool": { "connection": "linear", "name": "save_issue" },
  "args": { "team": "ENG", "title": "{title}" },
  "values": { "title": { "type": "string", "required": true, "maxLength": 200 } }
} } }
```

In `page.blocks`: `Button("File issue", "file_issue", values: {title: item.title})`.

- An entry has `label` (1 to 80 characters), `tool` as `{connection, name}` or `{broker, name}`,
  `args`, and `values` (written like an action's `input`). A `"{title}"` slot in `args` is the
  whole string and names an entry in `values`.
- The name must not also be in `actions`. A `Button` or `Form` uses it like any action.
  `page.json` still needs a handler and at least one entry in `actions`.
- The owner confirms every press, and the tool's own approval may follow. `handler.py`
  is not called, so the app's data does not change.
- Exact names: `host_exec.adapter_id` of the tool in
  `/mnt/drive9/skills/mcp-<connection>/manifest.json` is `mcp:<connection>:<name>`; for a broker it
  is `hosted:<broker>:<name>` in `/mnt/drive9/skills/hosted-<broker>/manifest.json`. The name you
  call (`linear__save_issue`) is not always exact: capitals become small, and any
  character but a letter, a digit or `_` becomes `_`. If it is not there, make no button.

## Printing

The app's Print button leaves out buttons, tab bars and search boxes and prints the open tab. For
another paper layout, add `"printCss": "print.css"` to `page.json`, write the file in the app folder
(not in the data folder) and publish again. It is for the whole page, works only on paper, never
changes the screen, and is at most 32 KB. Leave out `@media print`.

`apps/todo/print.css` (A4 landscape, every tab printed, each on a new page)
```css
@page { size: A4 landscape; margin: 12mm; }
.vam-b-tabpanel { display: block; }
.vam-b-tabpanel + .vam-b-tabpanel { break-before: page; }
[data-block="Form"] { display: none; }
```

Pick parts with `[data-block="Table"]` (any block name), `.vam-b-tablist` (tab bar),
`.vam-b-tabpanel` (one tab's content), `.vam-b-search` and `.vam-b-actions` (a table's buttons).
