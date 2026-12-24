# Building an app (vam-pages)

An app is one folder, for example `apps/todo/`, with four parts:

- `page.blocks`: the page in Blocks (the Blocks guide in `SKILLS.md` of this skill), with `Form` and `Button` for the actions.
- `page.json`: the manifest. It names the page, the handler, every action and its inputs, the
  data folder and the snapshot.
- `handler.py`: a short Python 3 program (standard library only; `sqlite3` is there). It runs
  once per button press, in the app folder, with **no internet**. It reads one JSON object on
  stdin: `{"v": 1, "action": "add", "input": {...}, "callId": "...", "now": "<ISO time>"}`. It
  prints one JSON object on stdout: `{"ok": true, "result": {"message": "Added"}, "state": {...}}`
  or `{"ok": false, "error": {"code": "...", "message": "..."}}`, and exits 0. `state` is the whole
  page data; it becomes the snapshot. Keep the data in a SQLite file in the data folder.
- `data/`: the data folder, kept between presses. `data/snapshot.json` holds the page data the
  page shows when it opens (the snapshot must be inside the data folder).

Steps:

1. Write `page.json`, `handler.py`, `page.blocks` and a starting `data/snapshot.json` (for example
   an empty list and zero counts), using the example below.
2. Test the handler with `run`, for example
   `cd apps/todo && echo '{"v":1,"action":"add","input":{"title":"Test"},"callId":"t1","now":"2026-01-01T00:00:00Z"}' | python3 handler.py`.
   Check that it prints `"ok": true` and the state you expect. Fix and run again until it does.
   Then remove the test data (`rm -f apps/todo/data/app.db`) and rewrite the starting snapshot.
3. In your **next** step, call `page_publish` with `path: "apps/<name>/page.json"`, `kind: "app"`
   and a `title`. Fix any `manifest_invalid` or `page_refused` reply and publish again (three tries
   at most).
4. Reply in one line: the app is ready to open and use, and they can press **Pin** to keep it.

Only the person who owns the app can press its buttons. Every action the page uses must be in
`page.json` `actions`, with each field it sends as an input of the right type (`string`, `number`,
`integer`, `boolean`, `date`).

## Example: to-do app

`apps/todo/page.json`
```json
{
  "v": 1,
  "format": "blocks/1",
  "page": "page.blocks",
  "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
  "actions": {
    "add": { "input": { "title": { "type": "string", "required": true, "maxLength": 200 } } },
    "done": { "input": { "id": { "type": "integer", "required": true } } }
  },
  "snapshot": "data/snapshot.json",
  "dataFolder": "data"
}
```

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
root = Page("To-do", [stats, add, list])
stats = Stat("Open", number(data.open_count))
add = Form("add", [Input("title", "New to-do", required: true, maxLength: 200)], submit: "Add")
list = Table(data.todos, [
  Col("To-do", item.title),
  Col("Status", Badge(item.status, tone: {open: "warning", done: "success"})),
], actions: [Button("Done", "done", values: {id: item.id}, when: item.status == "open")], empty: "Nothing to do")
```

`apps/todo/data/snapshot.json`: `{"todos": [], "open_count": 0}`

## Printing

The app's Print button leaves out buttons, tab bars and search boxes and prints the open tab. For
another paper layout, add `"printCss": "print.css"` to `page.json`, write the file in the app folder
(not in the data folder) and publish again. It is for the whole page, works only on paper, never
changes the screen, and is at most 32 KB. Do not wrap it in `@media print`.

`apps/todo/print.css` (A4 landscape, every tab printed, each on a new page)
```css
@page { size: A4 landscape; margin: 12mm; }
.vam-b-tabpanel { display: block; }
.vam-b-tabpanel + .vam-b-tabpanel { break-before: page; }
[data-block="Form"] { display: none; }
```

Pick parts with `[data-block="Table"]`, or any other block name, and with `.vam-b-tablist` (tab bar),
`.vam-b-tabpanel` (one tab's content), `.vam-b-search` and `.vam-b-actions` (a table's buttons).
