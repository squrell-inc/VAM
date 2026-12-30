# Apps to start from (vam-pages)

Choose the one closest to what the person asked for. Then change the names, parts and data to fit. Keep
the shape: what matters is first, in two thirds of the width, and the rest is beside it.

| The person comes to | Start from |
|---|---|
| See how things are going | numbers |
| Look up and change records | records |
| Send something in | form |
| Work through a list | work list |

Each has three parts: `page.blocks`, the `actions` of `page.json`, and `data/snapshot.json`. The data is
made up: never keep it. The rest of `page.json` and the handler are in `old-apps.md`.

For an app made of files (`apps.md`), write the buttons shown as JSON as headers in `actions.sql`
(`askFirst` true is `:ask`). Each list becomes a `:many` question, read as `data.<question>` with
`item.<column>`; a `Select` needs the columns `value` and `label`. Single values become columns of a
`:one` question, read as `data.<question>.<column>`. `page.blocks` is `app.blocks`, type `string` is
`text`, a value that isn't required gets `= null`, and `data/snapshot.json` is `tables.sql` plus
`sample.sql`.

## numbers

```
root = Page("Shop sales", [numbers, main], updated: data.updated_at, actions: [
  Button("Close the month", "close_month", icon: "check", confirm: "Close this month and start the next one?"),
])
numbers = Grid([
  Stat("Revenue", money(data.revenue), delta: percent(data.revenue_change), trend: data.months, trendBy: "revenue"),
  Stat("Orders", number(data.orders), trend: data.months, trendBy: "orders"),
  Stat("Average order", money(data.average)),
  Stat("Returned", percent(data.returned)),
], cols: 4)
main = Grid([chart, side], cols: 3, gap: "large")
chart = Section("Revenue and target", [
  LineChart(data.months, "month", ["revenue", "target"], names: ["Revenue", "Target"]),
], span: 2)
side = Section("To check", [List(data.checks, check, empty: "All checked", limit: 6)])
check = Row([Text(item.title), Button("Done", "check_done", values: {id: item.id}, tone: "neutral")])
```
```json
{"close_month": {"description": "Closes the month and starts the next one", "askFirst": true, "input": {}},
  "check_done": {"description": "Takes a line off the list", "askFirst": false,
    "input": {"id": {"type": "integer", "required": true}}}}
```
```json
{"updated_at": "2026-12-08T09:00:00Z", "revenue": 18420, "revenue_change": 0.08, "orders": 312,
  "average": 59.04, "returned": 0.021,
  "months": [
    {"month": "Oct", "revenue": 15900, "target": 15500, "orders": 280},
    {"month": "Nov", "revenue": 17050, "target": 16000, "orders": 303},
    {"month": "Dec", "revenue": 18420, "target": 17000, "orders": 312}],
  "checks": [{"id": 1, "title": "Order 2041 is paid twice"}, {"id": 2, "title": "Blue mugs are almost sold out"}]}
```

## records

```
root = Page("Customers", [numbers, main], updated: data.updated_at)
numbers = Grid([
  Stat("Customers", data.total),
  Stat("Active", data.active),
  Stat("Renew this month", data.soon),
  Stat("Late", data.late),
], cols: 4)
main = Grid([table, new], cols: 3, gap: "large")
table = Table(data.customers, [
  Col("Customer", item.name),
  Col("Owner", Avatar(item.owner, label: item.owner)),
  Col("Renews", date(item.renews)),
  Col("State", Badge(item.state, tone: {Active: "success", Late: "danger", _: "muted"})),
], actions: [Button("Renew", "renew", values: {id: item.id}, tone: "neutral", when: item.state == "Late")],
  search: true, empty: "No customers yet", span: 2)
new = Section("New customer", [Form("add_customer", [
  Input("name", "Name", required: true),
  Select("owner", "Owner", data.owners, required: true),
  Date("renews", "Renews on", required: true),
], submit: "Add customer")])
```
```json
{"add_customer": {"description": "Adds a customer", "askFirst": false, "input": {
    "name": {"type": "string", "required": true},
    "owner": {"type": "string", "required": true},
    "renews": {"type": "date", "required": true}}},
  "renew": {"description": "Renews a customer for a year", "askFirst": false,
    "input": {"id": {"type": "integer", "required": true}}}}
```
```json
{"updated_at": "2026-12-08T09:00:00Z", "total": 2, "active": 1, "soon": 1, "late": 1, "owners": ["Asha Rao", "Ben Okoye"],
  "customers": [
    {"id": 1, "name": "Elm Bakery", "owner": "Asha Rao", "renews": "2027-03-01", "state": "Active"},
    {"id": 2, "name": "Harbour Books", "owner": "Ben Okoye", "renews": "2026-12-01", "state": "Late"}]}
```

## form

```
root = Page("Time off", [main], actions: [Link("Read the rules", "https://example.com/time-off")])
main = Grid([ask, side], cols: 3, gap: "large")
ask = Section("Your request", [Form("ask", [
  Select("kind", "What for", ["Holiday", "Family", "Other"], required: true),
  Date("from", "First day", required: true),
  Date("to", "Last day", required: true),
  Input("note", "Anything we should know", multiline: true),
], submit: "Send request")], span: 2)
side = Column([help, sent])
help = Section("Good to know", [
  Stat("Days left", data.days_left),
  Row([Icon("clock"), Text("You get an answer within two days.")]),
  Row([Icon("calendar"), Text("Ask two weeks before a long holiday.")]),
])
sent = Section("Your last requests", [List(data.requests, request, empty: "None yet", limit: 5)])
request = Row([Text("{date(item.from)} to {date(item.to)}"), Badge(item.state, tone: {Approved: "success", _: "warning"})])
```
```json
{"ask": {"description": "Sends a request for time off", "askFirst": true, "input": {
    "kind": {"type": "string", "required": true},
    "from": {"type": "date", "required": true},
    "to": {"type": "date", "required": true},
    "note": {"type": "string"}}}}
```
```json
{"days_left": 14, "requests": [
    {"from": "2026-12-22", "to": "2026-12-31", "state": "Waiting"},
    {"from": "2026-08-03", "to": "2026-08-14", "state": "Approved"}]}
```

## work list

```
root = Page("Orders", [work], updated: data.updated_at, actions: [
  Dialog("New order", [Form("add_order", [
    Input("what", "What", required: true),
    Select("customer", "Customer", data.customers, required: true),
    Input("note", "Note", multiline: true),
  ], submit: "Add order")], icon: "plus"),
])
work = Filter("state", [table])
table = Table(data.orders, [
  Col("Order", item.what),
  Col("Customer", item.customer),
  Col("Due", date(item.due)),
  Col("State", Badge(item.state, tone: {Late: "danger", Packed: "success", _: "muted"})),
], actions: [Button("Pack", "pack_order", values: {id: item.id}, tone: "neutral", when: item.state != "Packed")],
  detail: order, search: true, empty: "No orders yet")
order = Detail(item.what, [
  KeyValue("Customer", item.customer),
  KeyValue("Due", date(item.due)),
  Text(item.note),
  Form("save_note", [Input("note", "Note", value: item.note, multiline: true)], values: {id: item.id}, submit: "Save note"),
])
```
```json
{"add_order": {"description": "Adds an order", "askFirst": false, "input": {
    "what": {"type": "string", "required": true},
    "customer": {"type": "string", "required": true},
    "note": {"type": "string"}}},
  "pack_order": {"description": "Marks an order as packed", "askFirst": false,
    "input": {"id": {"type": "integer", "required": true}}},
  "save_note": {"description": "Changes the note of an order", "askFirst": false, "input": {
    "id": {"type": "integer", "required": true}, "note": {"type": "string"}}}}
```
```json
{"updated_at": "2026-12-08T09:00:00Z", "customers": ["Elm Bakery", "Harbour Books"], "orders": [
    {"id": 1, "what": "40 paper bags", "customer": "Elm Bakery", "due": "2026-12-05", "state": "Late", "note": "Blue ones"},
    {"id": 2, "what": "Gift cards", "customer": "Harbour Books", "due": "2026-12-15", "state": "Open", "note": "With the new logo"},
    {"id": 3, "what": "Book stands", "customer": "Harbour Books", "due": "2026-12-01", "state": "Packed", "note": "Six of them"}]}
```
