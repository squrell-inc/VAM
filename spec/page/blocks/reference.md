# Blocks (format blocks/1): how to write a card or app page

You write `page.blocks`. The host checks it and draws it with the org theme. You never write HTML, CSS or script (except inside `Html`). Values come from the page's data snapshot, not from you.

## Syntax
- One statement per line: `name = Component(args)`. Names: lower_snake_case. `root = Page(...)` is the entry. Order of statements does not matter; refer to another statement by its name.
- A statement may span lines inside `( [ {`. Commas between all arguments and items. `#` starts a comment.
- Arguments: the required ones first, by position, in the order shown below; then optional ones by name, `key: value`. You may also name required ones.
- Strings use double quotes. `"""..."""` for multi-line raw text (Html only).
- Lists `[a, b]`. Maps `{key: value}`. `true`, `false`, numbers.

## Data
- `data.a.b` reads the snapshot. `item.x` reads the current row, only inside a Table's columns and actions, a List's template, or a chart's fields (a chart field may instead be the field name as a string, like `"spend"`).
- Use only fields that exist in the data schema you were given. No indexing (`[0]`), no lists inside rows.
- Formats wrap a value: `money(v)`, `money(v, "USD")`, `number(v)`, `number(v, 1)`, `percent(v)` (v is always a fraction: 0.25 shows 25%, 1 shows 100%; if the data holds 0-100, show it with `number(v)` or `Progress`), `date(v)`, `datetime(v)`, `ago(v)`.
- In strings, including Page, Section and Heading titles: `"Due {date(item.due)}"`, `"{data.open} open"`, `Page("Trip to {data.city}", ...)`. Write `{{` for a literal brace.
- No arithmetic, no `? :`. Totals and counts must already be in the data.
- `when: condition` on any component hides it when false, also inside a List template and on a Badge, Text or Progress in a Table column (it reads `item.*` there): `when: item.status == "open"`, `when: data.late > 0 && !data.paused`. Operators (`== != < > <= >= && || !`) are allowed only in `when:`.
- Tone maps pick a tone by value: `Badge(item.status, tone: {paid: "success", late: "danger", _: "muted"})`.

## Style
Only tokens, no colours or CSS. tone: "neutral" "accent" "muted" "info" "success" "warning" "danger". size and gap: "small" "medium" "large". Button/Form tone: "accent" "neutral" "danger". Layout adapts to phones by itself.

## Components
Required args in order, then `; optional: name`. Every component except Tab and Col also takes `when:`, and `span:` (1-4) when directly inside a Grid.

Layout
- `Page(title, [children]; subtitle, updated)` root only; `updated: data.x` shows "Updated 5 min ago"
- `Section(title, [children]; subtitle, collapsed)` titled group
- `Row([children]; gap, align: "start"|"center"|"end"|"between")` side by side
- `Column([children]; gap)` stacked, no title
- `Grid([children]; cols: 1-4, gap)` equal columns
- `Tabs([Tab(label, [children]), ...])`

Content
- `Heading(text; level: 1-3)`
- `Text(text; tone, size)` plain text, no markdown
- `Stat(label, value; delta, good: "up"|"down", hint, tone)` big number; delta coloured by sign; `tone` is one plain tone string, never a tone map (to colour by value, use two Stats with `when:`)
- `Badge(text; tone)` tone may be a tone map
- `Progress(value; max (default 100), label, tone)` max is a number or `data.x`; tone is one plain tone
- `KeyValue(label, value)`
- `Image(src, alt; size)` src is a relative file in the app folder
- `Link(label, url)` url is "https://..." or "mailto:..."

Data
- `Table(data.list, [Col(label, value; align), ...]; actions: [Button...], empty, search, sort, limit)` a Col value is a value or one of Badge, Link, Progress, Text
- `List(data.list, template; empty, limit)` template is one component using item.*
- `BarChart(data.list, x, y; names, stacked, horizontal, height)` x and y are `item.field` or the field name as a string (`"month"`), same as Col; y may be a list of up to 6 series; names labels them
- `LineChart(data.list, x, y; names, area, height)`
- `PieChart(data.list, label, value; donut, height)` label and value take the same field forms

Actions
- `Form("action", [fields]; submit, values, confirm, tone)` sends each field by its name, plus values
- fields (only inside a Form): `Input(name, label; required, placeholder, value, multiline, maxLength)`, `Number(name, label; required, min, max, step, value)`, `Select(name, label, options; required, value)` options is a list of strings, or `data.x` whose rows are `{value, label}` objects (the row's `value` is sent, its `label` is shown), `Date(name, label; required, value, min, max)`, `Toggle(name, label; value)`
- `Button(label, "action"; values, confirm, tone)` sends only values, e.g. `values: {id: item.id}`; not inside a Form
- `Html("""<div class="x">...</div><style>.x{...}</style>""")` static HTML and CSS for what the list lacks; no script, no outside links, no data, no actions

## Actions and page.json
Every action name must be in page.json `actions`. Send exactly its inputs: each field `name` and each `values` key must be an input, and every required input must be sent. Types: Input sends string, Number number, Select string, Date date, Toggle boolean. Add `required: true` to fields whose input is required. `confirm: "Delete this?"` asks first.

## Errors and edits
The host replies with lines like `error page.blocks:14:22 /table/columns/2/value bad_path: item has no field 'amont'. Fix: did you mean item.amount?`. The path is statement/prop/index. Apply every fix and publish again. To change one piece, replace just that statement.

## Layout of an app
Choose a screen shape before you write.

| The app is mostly | Shape on a wide screen |
|---|---|
| A list to work through | The list in two thirds; waiting, later, closed and the add form in a side column of one third |
| Records in a table | Numbers in one row, then the table; the form in a side column, or in a collapsed Section when the table has more than 5 columns |
| Numbers and trends | 3 to 4 numbers in one row, then the main chart in two thirds beside a short list |

- Two thirds and one third: `Grid([Column([...], span: 2), Column([...], span: 1)], cols: 3, gap: "large")`. On a phone it becomes one column by itself.
- At most three groups under one another in a Page. What the person comes for is first and largest; a form never stands above it.
- A group that can be empty goes in the side column, or is hidden with `when:`.
- A list item: title and badges in one Row, one line of small muted text for the facts, the buttons in one Row. Only the main button is "accent", the others are "neutral".

## Example: card
```
root = Page("Sales this week", [kpis, top])
kpis = Grid([
  Stat("Revenue", money(data.revenue), delta: percent(data.revenue_change)),
  Stat("Orders", number(data.orders)),
], cols: 2)
top = Table(data.top_products, [
  Col("Product", item.name),
  Col("Sold", number(item.units)),
  Col("Stock", Badge(item.stock_state, tone: {low: "warning", out: "danger", _: "success"})),
], limit: 5)
```

## Example: chart
Rows `data.months` have `month` (text) and `spend`, `budget` (numbers).
```
root = Page("Spend", [trend])
trend = LineChart(data.months, "month", ["spend", "budget"], names: ["Spent", "Budget"], area: false)
```
`item.month` and `item.spend` work in place of the strings.

## Example: app
page.json actions: `add_expense {note: string required, amount: number required, category: string required}`, `approve {id: integer required}`
```
root = Page("Petty cash", [stats, main], updated: data.updated_at)
main = Grid([Column([table], span: 2), Column([new], span: 1)], cols: 3, gap: "large")
new = Section("New expense", [add])
stats = Row([Stat("Balance", money(data.balance)), Stat("Waiting", data.pending_count)])
add = Form("add_expense", [
  Input("note", "What for", required: true),
  Number("amount", "Amount", min: 0, step: 0.01, required: true),
  Select("category", "Category", data.categories, required: true),
], submit: "Add")
table = Table(data.expenses, [
  Col("Date", date(item.date)),
  Col("What for", item.note),
  Col("Amount", money(item.amount)),
  Col("Status", Badge(item.status, tone: {pending: "warning", approved: "success"})),
], actions: [Button("Approve", "approve", values: {id: item.id}, when: item.status == "pending")], empty: "No expenses yet")
```
