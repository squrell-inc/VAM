// The core, pressed the way the lab presses it. Build it first: `cd core && cargo build --release`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
const here = import.meta.dirname, CORE = process.env.LAB_CORE ?? path.join(here, "core/target/release/blocks-lab-core");
function open(from) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lab-")), app = path.join(dir, "app");
  fs.cpSync(path.join(here, "apps", from), app, { recursive: true });
  let session = {};
  const press = (name, values = {}, by) => {
    const input = JSON.stringify({ app, db: path.join(dir, "app.db"), session, event: name ? { type: "press", name, values, by } : { type: "open" } });
    const out = JSON.parse(spawnSync(CORE, { input, encoding: "utf8" }).stdout);
    if (out.session) session = out.session;
    return out;
  };
  return { app, press };
}
test("each menu entry keeps its own trail", () => {
  const { press } = open("harbour");
  press("go_deals"); press("go_deal", { id: 5 });
  assert.equal(press("go_people").at, "people?q=&page=1");
  assert.equal(press("go_deals").at, "deal?id=5");
  assert.equal(press("back").at, "deals?stage=Offer&page=1");
});
test("a search and a next page load only their rows, and Back leaves both at once", () => {
  const { press } = open("harbour");
  press("go_people"); press("go_people", { q: "Mira" });
  const two = press("go_people", { q: "Mira", page: "2" });
  assert.equal(two.data.people.length, 25);
  assert.equal(two.data.people_page.page, 2);
  assert.deepEqual(Object.keys(two.data).sort(), ["here", "people", "people_page"]);
  press("go_person", { id: 7 });
  assert.equal(press("back").at, "people?q=Mira&page=2");
});
test("the database refuses a step that is not allowed", () => {
  const { press } = open("harbour");
  assert.match(press("move_deal", { id: 1, to: "Won" }).error, /not allowed from here/);
});
test("logic is all or nothing, and has no way out", () => {
  const { app, press } = open("harbour");
  fs.writeFileSync(path.join(app, "logic/bad.js"), `// name: half ()
function half() { app.run("insert into person(name,company,since) values ('Half','x','x')"); app.run("update deal set stage='Won' where id=1"); }
// name: loop ()
function loop() { while (true) {} }
// name: reach ()
function reach() { return typeof require + typeof fetch + typeof process; }`);
  assert.match(press("half").error, /not allowed/);
  assert.equal(press("go_people", { q: "Half" }).data.people.length, 0);
  assert.match(press("loop").error, /second|interrupted/);
  assert.equal(press("reach").message, "undefinedundefinedundefined");
});
test("a wrong name says what is right", () => {
  const { app, press } = open("harbour");
  fs.appendFileSync(path.join(app, "design/people.css"), ".tabel { gap: 1px }");
  assert.match(press().error, /\.tabel\. Did you mean \.table\?/);
});
test("a question can't change data", () => {
  const { app, press } = open("todo");
  fs.appendFileSync(path.join(app, "queries.sql"), "\n-- name: count2 :one\ndelete from todo returning id as open\n");
  fs.writeFileSync(path.join(app, "app.blocks"), fs.readFileSync(path.join(app, "app.blocks"), "utf8").replace("data.count.open", "data.count2.open"));
  assert.match(press().error, /would change data/);
});
test("a small app is one page file", () => {
  const { press } = open("todo");
  assert.equal(press("add", { title: "New one" }).data.todos.length, 4);
});
test("a :read function works out data, can't change it, and is no button", () => {
  const { app, press } = open("harbour");
  assert.match(press("go_reports").data.outlook.text, /^About €[\d,]+ of €[\d,]+/);
  assert.equal(press("outlook").error !== undefined, true);
  fs.writeFileSync(path.join(app, "logic/reports.js"), `// name: outlook () :read
function outlook() { app.run("delete from talk"); }
// name: busy () :read
function busy() { return []; }`);
  assert.match(press("go_reports").error, /readonly|read-only/);
});
test("logic knows who pressed, and shares lib.js", () => {
  const { app, press } = open("harbour");
  fs.writeFileSync(path.join(app, "logic/who.js"), "// name: who ()\nfunction who() { return app.by + euro(1234); }");
  assert.equal(press("who", {}, "agent").message, "agent€1,234");
  assert.equal(press("who").message, "person€1,234");
});
