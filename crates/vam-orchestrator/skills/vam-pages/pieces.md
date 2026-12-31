# More pieces for apps and cards (vam-pages)

Use these with the pieces of `SKILLS.md`. The syntax and the rules are the same.

## Pieces

- `Nav([Screen(name, [children]; icon, count, actions), ...])`: a menu with 2 to 8 screens. Only in an
  app, and only as the one child of `Page`. The menu shows each `name`, and the screen has it as its
  heading. `Nav` and `Screen` take no `when` and no `span`. An app of files has `screens/` instead
  (`screens.md`).
- `Card([children]; title, subtitle, icon, actions)`: a box for one thing, such as a project or a
  person. Good as the template of a `List`. A `Card` in a `Card` or `Section` has no frame.
- `Banner(text; title, tone, icon)`: a strip for one message that matters now. `tone` is "info" unless
  you set it, and it brings its own icon. Hide it with `when:` when there is nothing to say.
- `Icon(name; tone, size)`: a small picture. Screen readers skip it, so put words beside it.
- `Avatar(name; label)`: a circle with the initials of a person. `label` is the text beside it.
- `Ask(label, text; name, tone)`: a button that opens a new chat beside the app with `text` typed in. The
  person reads it and sends it, so nothing starts by itself. Only in an app. Use it to start work on one
  thing: `Ask("Start", "start {item.id}", name: "{item.id}. {item.title}")`. `text` is one line of at most
  200 characters: put an id in it, not words that came from others. `name` names the chat, at most 100. Also
  fits in `actions` and in the `actions` of a `Table`.

`Icon` and `Avatar` may also be the value of a `Col`: `Col("Owner", Avatar(item.owner, label: item.owner))`.

## Pop-ups and filters

Only in an app; a card shows a `Filter` without its choices. Boxes never hold another box or a list that opens.

- `Dialog(title, [children]; label, icon)`: a button that opens a form or a text over the app. Use it for
  "new": `Dialog("New customer", [Form("add", [...])])`. It closes when the form is sent. `label` is the
  text of the button, or the title. Not in a row: to edit one row, use `detail` with a `Form`.
- `Table(rows, columns; detail)`, `List(data.list, template; detail)`:
  `detail: Detail(item.name, [KeyValue("Phone", item.phone), Form(...)])` makes each row open a panel with
  the rest of it. So show four or five columns, and put long text, links and rare buttons in the panel.
  `Detail(title, [children])` stands only there, reads `item`, and holds no `Table`, `List` or chart. The
  first column may not be a `Link`.
- `Menu([items]; label)`: a grey button, "More" without a `label`, with 1 to 8 of `Button`, `Link` and
  `Ask`. Use it for what people need rarely. Also in the `actions` of a `Table`.
- `Filter("status", [children]; options)`: round choices above the lists inside it, All first. They show the
  rows whose field has that value, in every `Table` and `List` inside with that field. For a field with 2 to
  8 values. Without `options` it takes the values of today's data. For names, use `search` instead.

## New options of the old pieces

- `Page(title, [children]; actions)`, `Section(title, [children]; actions)`: `actions: [...]` puts 1 to 3
  of `Button`, `Link`, `Ask`, `Dialog` and `Menu` beside the title, for example `actions: [Button("Remind", "remind")]`. Put the main
  button there. To open a form from it, use a `Dialog`. A `Card` with `actions` needs a `title`. A
  `Section` with `collapsed: true` takes no `actions`.
- `Stat(label, value; trend, trendBy)`: a small line under the number. `trend: data.weeks, trendBy: "sales"`
  names a list, oldest row first, and its number field. Use both or none. Not in a `List` row.
- `Button(label, "action"; quiet, icon)`: `quiet: true` draws no box. Use it for the least important button.
- `Tab(label, [children]; count)`: a number beside the name, also on a `Screen`. 0 shows nothing.
- `List(data.list, template; cols)`: 1 to 4 items side by side, for short cards.
- `Number(name, label; placeholder)`, `Select(name, label, options; placeholder)`: a hint in an empty field,
  as in `Input`.

## Tabs or a menu

| The app has | Use |
|---|---|
| 1 view | Neither |
| 2 to 4 views | `Tabs` |
| 5 to 8 views | `Nav` |

This is for a page with a `page.json`. An app of files puts each view in `screens/` (`screens.md`).

- Put the main number first: a widget on the dashboard shows only the first screen.
- Never start the first screen with a `Banner`: a small widget would show it in place of the number.
- Give each `Screen` an `icon`. With six screens or more, a phone shows the first four, and "More" has the others.
- Each `Screen` follows "Layout of an app" in `SKILLS.md`.

## Icons

Only these names. A name from the data that is not here shows no icon.

`home` `layout-dashboard` `inbox` `list` `list-todo` `calendar` `clock` `history` `folder` `search`
`settings` `user` `users` `building-2` `briefcase` `handshake` `wallet` `credit-card` `banknote`
`receipt` `chart-column` `chart-line` `chart-pie` `trending-up` `trending-down` `target` `file-text`
`clipboard-list` `clipboard-check` `book-open` `paperclip` `image` `package` `truck` `shopping-cart`
`store` `tag` `map-pin` `plane` `wrench` `mail` `phone` `message-square` `bell` `send` `globe` `link`
`info` `check` `circle-check` `circle-alert` `triangle-alert` `star` `flag` `lightbulb` `shield-check`
`lock` `plus` `pencil` `trash-2` `copy` `download` `upload` `refresh-cw`

## Example: app with a menu

`actions.sql` has `start_week ()`, `finish (id: integer)`
```
root = Page("Studio", [Nav([overview, tasks, projects, people, reports])], updated: data.updated_at)
overview = Screen("Overview", [numbers, late], icon: "home", actions: [Button("Start the week", "start_week", icon: "send")])
numbers = Grid([
  Stat("Open tasks", data.open),
  Stat("Hours", number(data.hours), trend: data.weeks, trendBy: "hours"),
], cols: 2)
late = Banner("{data.late} tasks are late.", tone: "warning", when: data.late > 0)
tasks = Screen("Tasks", [Table(data.tasks, [
  Col("Task", item.title),
  Col("Who", Avatar(item.who, label: item.who)),
], actions: [Button("Finish", "finish", values: {id: item.id}, quiet: true)], empty: "Nothing to do")], icon: "list-todo", count: data.open)
projects = Screen("Projects", [List(data.projects, Card([
  Progress(item.done, label: "Done"),
], title: item.name, icon: "briefcase"), cols: 2)], icon: "briefcase")
people = Screen("People", [List(data.people, Row([Avatar(item.name), Text(item.name)]))], icon: "users")
reports = Screen("Reports", [BarChart(data.weeks, "week", "hours")], icon: "chart-column")
```
