# Apps to start from (vam-pages)

Take the closest one and change it to fit. Keep the shape: what matters is first and wide.

| The person comes to | Start from |
|---|---|
| See how things are going | numbers |
| Look up and change records | records |
| Send something in | form |
| Work through a list | work list |

Each is a whole app of files (`apps.md`) for `apps/<name>/`. `sample.sql` is made up, for tests.

## numbers
`app.blocks`
```
root = Page("Shop sales", [numbers, main], actions: [
  Button("Close the month", "close_month", icon: "check", confirm: "Close this month?"),
])
numbers = Grid([
  Stat("Revenue", money(data.now.revenue), delta: percent(data.now.change), trend: data.months, trendBy: "revenue"),
  Stat("Orders", number(data.now.orders), trend: data.months, trendBy: "orders"),
  Stat("Average order", money(data.now.average)),
  Stat("Returned", percent(data.now.returned)),
], cols: 4)
main = Grid([chart, side], cols: 3, gap: "large")
chart = Section("Revenue and target", [
  LineChart(data.months, "month", ["revenue", "target"], names: ["Revenue", "Target"]),
], span: 2)
side = Section("To check", [List(data.checks, check, empty: "All checked", limit: 6)])
check = Row([Text(item.title), Button("Done", "check_done", values: {id: item.id}, tone: "neutral")])
```
`queries.sql`
```
-- name: now :one
select sum(revenue) as revenue, sum(orders) as orders, sum(revenue) / sum(orders) as average, sum(returned) as returned,
  sum(revenue) / (select revenue from month order by id desc limit 1 offset 1) - 1 as change
from month where id = (select max(id) from month);
-- name: months :many
select month, revenue, target, orders from month order by id;
-- name: checks :many
select id, title from to_check order by id;
```
`actions.sql`
```
-- name: close_month () :ask "Month closed"
-- Clears the checks
delete from to_check;
-- name: check_done (id: integer) :free "Done"
-- Takes off one check
delete from to_check where id = :id;
```
`tables.sql`
```
create table month (id integer primary key, month text not null, revenue real not null, target real not null, orders integer not null, returned real not null default 0);
create table to_check (id integer primary key, title text not null);
```
`sample.sql`
```
insert into month (month, revenue, target, orders, returned) values ('Oct', 15900, 15500, 280, 0.03), ('Nov', 17050, 16000, 303, 0.025), ('Dec', 18420, 17000, 312, 0.021);
insert into to_check (title) values ('Order 2041 is paid twice');
```

## records
`app.blocks`
```
root = Page("Customers", [numbers, main])
numbers = Grid([
  Stat("Customers", data.totals.total),
  Stat("Active", data.totals.active),
  Stat("Renew this month", data.totals.soon),
  Stat("Late", data.totals.late),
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
`queries.sql`
```
-- name: totals :one
select count(*) as total, count(*) filter (where state = 'Active') as active,
  count(*) filter (where state = 'Late') as late,
  count(*) filter (where renews < date('now', '+1 month')) as soon from customer;
-- name: customers :many
select id, name, owner, renews, state from customer order by renews, id;
-- name: owners :many
select distinct owner as value, owner as label from customer order by owner;
```
`actions.sql`
```
-- name: add_customer (name: text, owner: text, renews: date) :free "{name} added"
-- A new customer
insert into customer (name, owner, renews) values (:name, :owner, :renews);
-- name: renew (id: integer) :free "Renewed"
-- One year more
update customer set renews = date(renews, '+1 year'), state = 'Active' where id = :id;
```
`tables.sql`
```
create table customer (id integer primary key, name text not null, owner text not null, renews date not null, state text not null default 'Active');
```
`sample.sql`
```
insert into customer (name, owner, renews, state) values ('Elm Bakery', 'Asha Rao', '2027-03-01', 'Active'), ('Harbour Books', 'Ben Okoye', '2026-12-01', 'Late');
```

## form
`app.blocks`
```
root = Page("Time off", [main])
main = Grid([ask, side], cols: 3, gap: "large")
ask = Section("Your request", [Form("send_request", [
  Select("kind", "What for", ["Holiday", "Family", "Other"], required: true),
  Date("first_day", "First day", required: true),
  Date("last_day", "Last day", required: true),
  Input("note", "Anything we should know", multiline: true),
], submit: "Send request")], span: 2)
side = Column([help, sent])
help = Section("Good to know", [
  Stat("Days left", data.days.remaining),
  Row([Icon("clock"), Text("You get an answer within two days.")]),
])
sent = Section("Your last requests", [List(data.requests, request, empty: "None yet", limit: 5)])
request = Row([Text("{date(item.first_day)} to {date(item.last_day)}"), Badge(item.state, tone: {Approved: "success", _: "warning"})])
```
`queries.sql`
```
-- name: days :one
select cast(25 - total(julianday(last_day) - julianday(first_day) + 1) as integer) as remaining from request where state = 'Approved';
-- name: requests :many
select first_day, last_day, state from request order by first_day desc;
```
`actions.sql`
```
-- name: send_request (kind: text, first_day: date, last_day: date, note: text = "") :ask "Request sent"
-- Asks for time off
insert into request (kind, first_day, last_day, note) values (:kind, :first_day, :last_day, :note);
```
`tables.sql`
```
create table request (id integer primary key, kind text not null, first_day date not null, last_day date not null, note text not null, state text not null default 'Waiting', check (last_day >= first_day));
```
`sample.sql`
```
insert into request (kind, first_day, last_day, note, state) values ('Holiday', '2026-08-03', '2026-08-14', '', 'Approved');
```

## work list
`app.blocks`
```
root = Page("Orders", [work], actions: [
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
])
```
`queries.sql`
```
-- name: orders :many
select id, what, customer, due, state, note from orders order by state = 'Packed', due, id;
-- name: customers :many
select distinct customer as value, customer as label from orders order by customer;
```
`actions.sql`
```
-- name: add_order (what: text, customer: text, note: text = "") :free "Order added"
-- Due in a week
insert into orders (what, customer, note, due) values (:what, :customer, :note, date('now', '+7 days'));
-- name: pack_order (id: integer) :free "Packed"
-- Marks it packed
update orders set state = 'Packed' where id = :id;
```
`tables.sql`
```
create table orders (id integer primary key, what text not null, customer text not null, due date not null, state text not null default 'Open', note text not null default '');
```
`sample.sql`
```
insert into orders (what, customer, due, state, note) values ('40 paper bags', 'Elm Bakery', '2026-12-05', 'Late', 'Blue ones'), ('Book stands', 'Harbour Books', '2026-12-01', 'Packed', 'Six of them');
```
