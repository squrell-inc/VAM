//! Logic (full-apps FA-R282 to FA-R286, and what a press needs of FA-R287 and FA-R288): the
//! module by itself, on a database in memory.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Map, Value};
use vam_app::logic::{self, By, Ended, File, Logic};
use vam_app::{open, Run};

const TABLES: &str = "
create table person (
  id integer primary key,
  name text not null check (name <> ''),
  note text,
  big integer
);
create table log (id integer primary key, what text);
create trigger no_boss before insert on person when new.name = 'boss'
begin select raise(rollback, 'no boss here'); end;
create trigger no_half before insert on person when new.name = 'half'
begin select raise(fail, 'no half here'); end;
";

struct App {
    run: Arc<Run>,
    conn: Connection,
}

fn app() -> App {
    let run = Arc::new(Run::new(Duration::from_secs(20)));
    let conn = open::memory(&run.clock).unwrap();
    conn.execute_batch(TABLES).unwrap();
    App { run, conn }
}

const FILE: &str = "logic/people.js";

fn logic<'a>(lib: &'a str, text: &'a str) -> Logic<'a> {
    Logic {
        lib: (!lib.is_empty()).then_some(File {
            name: "logic/lib.js",
            text: lib,
        }),
        file: File { name: FILE, text },
        function: "f",
    }
}

fn map(values: Value) -> Map<String, Value> {
    values.as_object().cloned().unwrap()
}

impl App {
    /// A press: a transaction, which is saved only when the function returns.
    fn press_with(
        &mut self,
        lib: &str,
        text: &str,
        values: Value,
    ) -> Result<Option<String>, Ended> {
        self.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let logic = logic(lib, text);
        let done = logic::act(
            &mut self.conn,
            &self.run,
            &logic,
            &map(values),
            By::Agent,
            Default::default(),
            None,
        );
        if done.is_ok() {
            self.conn.execute_batch("COMMIT").unwrap();
        } else {
            open::roll_back(&self.conn);
        }
        assert!(self.conn.is_autocommit());
        done
    }

    /// A press of `function f(v) { body }`.
    fn press(&mut self, body: &str) -> Result<Option<String>, Ended> {
        self.press_with("", &format!("function f(v) {{ {body} }}"), json!({}))
    }

    fn said(&mut self, body: &str) -> String {
        self.press(body).unwrap().unwrap()
    }

    fn words(&mut self, body: &str) -> String {
        self.press(body).unwrap_err().words()
    }

    /// Reading logic `function f(v) { body }`.
    fn read(&mut self, body: &str) -> Result<Value, Ended> {
        let text = format!("function f(v) {{ {body} }}");
        logic::read(&mut self.conn, &self.run, &logic("", &text), &Map::new())
    }

    fn names(&self) -> Vec<String> {
        let mut statement = self.conn.prepare("select name from person").unwrap();
        let names = statement.query_map([], |row| row.get(0)).unwrap();
        names.map(Result::unwrap).collect()
    }
}

const ADD: &str = "app.run('insert into person(name) values (:n)', { n: 'Ada' });";

#[test]
fn app_reads_writes_and_says_who_and_when() {
    let mut app = app();
    let said = app.said(
        "const id = app.run('insert into person(name) values (:n)', { n: \"O'Hara\" });
         const second = app.run('with x(n) as (select 2) insert into person(name) select n from x');
         const changed = app.run('update person set note = :n where id = :id', { n: 'x', id });
         const one = app.one('select name from person where id = :id', { id });
         const none = app.one('select 1 from person where id = 99');
         const all = app.all('select id from person order by id');
         const sql = app.one(\"select date('now') as d\").d;
         return JSON.stringify([id, second, changed, one.name, none, all, app.by,
                                app.today === sql]);",
    );
    assert_eq!(
        said,
        r#"[1,2,null,"O'Hara",null,[{"id":1},{"id":2}],"agent",true]"#
    );
    assert_eq!(app.names(), ["O'Hara", "2"]);
}

#[test]
fn a_statement_that_adds_no_row_gives_no_id() {
    let mut app = app();
    app.conn
        .execute_batch(
            "create table tag (name text primary key, n integer) without rowid;
             create table mark (id integer primary key, key text unique, n integer);
             create trigger marked after update on mark
             begin insert into log (what) values ('again'); end;",
        )
        .unwrap();
    let said = app.said(
        "const upsert = () => app.run(`insert into mark (key, n) values ('a', 1)
             on conflict (key) do update set n = n + 1`);
         const first = upsert();
         app.run(\"insert into person (name) values ('a')\");
         app.run(\"insert into person (name) values ('b')\");
         const again = upsert();
         const tag = app.run(\"insert into tag values ('x', 1)\");
         const after = app.one('select last_insert_rowid() as n').n;
         const named = app.run('insert into \"log\" (what) values (last_insert_rowid())');
         const what = app.one('select what from log where id = :id', { id: named }).what;
         return JSON.stringify([first, again, tag, after > 0, named, what]);",
    );
    assert_eq!(said, r#"[1,null,null,true,2,"2"]"#);
}

#[test]
fn values_go_into_sql_and_come_back() {
    let mut app = app();
    let said = app.said(
        "const big = app.one('select 9007199254740993 as n').n;
         app.run('insert into person(name, big) values (:n, :b)', { n: 'a', b: big });
         const back = app.one('select big, typeof(big) as t from person');
         const kinds = app.one('select :t as t, :f as f, :z as z, :l as l, :o as o, :r as r',
             { t: true, f: false, z: null, l: [1, 'a'], o: { k: 1 }, r: 1.5 });
         return JSON.stringify([big, back, kinds, typeof app.one('select 9007199254740992 as n').n]);",
    );
    // Compared as values: the order of the keys depends on serde_json's features.
    let parsed = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    assert_eq!(
        parsed(&said),
        parsed(concat!(
            r#"["9007199254740993",{"big":"9007199254740993","t":"integer"},"#,
            r#"{"f":0,"l":"[1,\"a\"]","o":"{\"k\":1}","r":1.5,"t":1,"z":null},"number"]"#
        ))
    );
    // The values of the press, large ones as text, and booleans as they are.
    let got = app.press_with(
        "",
        "function f(v) { return [typeof v.big, v.big, v.on, v.lines[0].n].join(' '); }",
        json!({"big": 9_007_199_254_740_993_i64, "on": true, "lines": [{"n": 2}]}),
    );
    assert_eq!(got.unwrap().unwrap(), "string 9007199254740993 true 2");
}

#[test]
fn a_call_with_wrong_sql_or_values_is_an_error_of_the_logic() {
    let mut app = app();
    for (body, words) in [
        ("app.all('select :a')", "there is no value for `:a`"),
        ("app.all('select 1', { a: 1 })", "the SQL has no `:a`"),
        (
            "app.all('select ?')",
            "a value in SQL is written as `:name`",
        ),
        (
            "app.all('select :a', { a: undefined })",
            "value `a`: is undefined; give null for no value",
        ),
        (
            "app.all('select :a', { a: NaN })",
            "value `a`: is not a finite number",
        ),
        (
            "app.all('select :a', { a: () => 1 })",
            "value `a`: is not a value that SQL takes",
        ),
        (
            "app.all('select :a', [1])",
            "the values of a call are an object, such as { id: 1 }",
        ),
        (
            "app.all('select :a', { a: 'x'.repeat(1000001) })",
            "value `a`: is too large",
        ),
        (
            "app.all('select 1; select 2')",
            "one call takes one statement",
        ),
        (
            "app.run('delete from log; delete from person')",
            "one call takes one statement",
        ),
        ("app.all(1)", "the SQL of a call is a text"),
        (
            "app.all('select 1 as a, 2 as a')",
            "two columns are named `a`",
        ),
        ("app.all('select * from gone')", "no such table: gone"),
        ("app.go('home')", "app.go is only for an app with screens"),
    ] {
        assert_eq!(
            app.words(body),
            format!("{FILE}, line 1: {words}"),
            "{body}"
        );
    }
    let big = "with recursive n(i) as (select 1 union all select i + 1 from n where i < ";
    let count = app.said(&format!(
        "return '' + app.all('{big}10000) select i from n').length"
    ));
    assert_eq!(count, "10000");
    let words = app.words(&format!("app.all('{big}10001) select i from n')"));
    assert!(
        words.ends_with("more than 10,000 rows; ask for fewer"),
        "{words}"
    );
}

#[test]
fn sql_of_logic_is_held_to_the_rules() {
    let mut app = app();
    let reads = [
        "pragma query_only = 0",
        "attach ':memory:' as x",
        "begin",
        "commit",
        "create temp table t(x)",
        "delete from person returning id",
        "with x as (select 1) insert into person(name) values ('z')",
        "with x as (select 1) delete from person",
        "select * from pragma_table_info('person')",
        "select load_extension('x')",
        "vacuum",
        "select 1; pragma query_only = 0",
    ];
    for sql in reads {
        for call in ["all", "one"] {
            let got = app.press(&format!("app.{call}(\"{sql}\")"));
            assert!(got.is_err(), "app.{call}({sql})");
        }
        assert!(
            app.read(&format!("return app.all(\"{sql}\")")).is_err(),
            "{sql}"
        );
    }
    for sql in [
        "pragma writable_schema = 1",
        "attach ':memory:' as x",
        "begin",
        "commit",
        "rollback",
        "release vam_logic",
        "savepoint a",
        "create temp table t(x)",
        "create table t(x)",
        "drop table log",
        "alter table log add column y",
        "vacuum",
        "select 1",
        "with x as (select 1) select * from x",
        "insert or rollback into person(name) values ('a')",
        "insert /* c */ OR Fail into person(name) values ('a')",
        "update or rollback person set name = 'a'",
        "with x as (select 1) insert or fail into person(name) values ('a')",
        "insert into sqlite_schema(name) values ('a')",
        "delete from log; drop table log",
    ] {
        let got = app.press(&format!("app.run(\"{sql}\")"));
        assert!(got.is_err(), "app.run({sql})");
    }
    assert!(app.names().is_empty());
    let got = app.read("return app.run(\"insert into person(name) values ('a')\")");
    assert_eq!(
        got.unwrap_err().words(),
        format!("{FILE}, line 1: reading logic only reads: it can't use app.run")
    );
    // Reading logic leaves the connection as it was.
    let only = "pragma query_only";
    let query_only = |app: &App| {
        app.conn
            .query_row(only, [], |row| row.get::<_, bool>(0))
            .unwrap()
    };
    assert!(!query_only(&app));
    app.conn.execute_batch("pragma query_only = on").unwrap();
    app.read("return 1").unwrap();
    assert!(query_only(&app));
}

#[test]
fn app_stop_ends_the_press_also_when_it_is_caught() {
    for body in [
        "app.stop('No room.');",
        "try { app.stop('No room.'); } catch (e) {} return 'ok';",
        "try { app.stop('No room.'); } catch (e) {} app.run(\"delete from person\");",
        "try { app.stop('No room.'); } catch (e) {} try { app.stop('other'); } catch (e) {}",
        "try { app.stop('No room.'); } finally { return 'ok'; }",
        // It can't write on, and a loop after it does not go on.
        "try { app.stop('No room.'); } catch (e) {}
         while (true) { try { app.run(\"delete from log\"); } catch (e) {} }",
    ] {
        let mut app = app();
        let started = Instant::now();
        let got = app.press(&format!("{ADD} {body}")).unwrap_err();
        assert!(
            matches!(&got, Ended::Stopped(m) if m == "No room."),
            "{body}: {got:?}"
        );
        assert!(app.names().is_empty(), "{body}");
        assert!(started.elapsed() < Duration::from_millis(900), "{body}");
    }
    let got = app().press("app.stop('x'.repeat(500))").unwrap_err();
    assert_eq!(got.words().chars().count(), 200);
}

#[test]
fn a_transaction_that_sql_ended_ends_the_press() {
    let boss = "app.run(\"insert into person(name) values ('boss')\");";
    for body in [
        boss.to_string(),
        // Caught, and then a write that would be saved by itself.
        format!("try {{ {boss} }} catch (e) {{}} {ADD} return 'ok';"),
        format!("try {{ {boss} }} catch (e) {{}} return 'ok';"),
    ] {
        let mut app = app();
        let got = app.press(&format!("{ADD} {body}")).unwrap_err();
        assert!(matches!(&got, Ended::Sql(_)), "{got:?}");
        assert_eq!(got.words(), "no boss here", "{body}");
        assert!(app.names().is_empty(), "{body}");
    }
}

#[test]
fn a_caught_error_undoes_all_of_its_one_run_and_the_rest_goes_on() {
    for name in ["half", ""] {
        let mut app = app();
        let said = app.said(&format!(
            "{ADD}
             try {{ app.run(\"insert into person(name) values ('one'), ('{name}'), ('two')\"); }}
             catch (e) {{ return e.message; }}"
        ));
        let want = if name.is_empty() {
            "CHECK constraint failed: name <> ''"
        } else {
            "no half here"
        };
        assert_eq!(said, want);
        assert_eq!(app.names(), ["Ada"]);
    }
}

#[test]
fn an_error_that_is_not_caught_undoes_all_and_names_its_place() {
    let mut app = app();
    // A rule of the tables is told as for an action in SQL.
    let got = app
        .press(&format!(
            "{ADD} app.run(\"insert into person(name) values ('')\")"
        ))
        .unwrap_err();
    assert!(matches!(&got, Ended::Sql(_)), "{got:?}");
    assert_eq!(got.words(), "CHECK constraint failed: name <> ''");
    // And so when it is thrown again, but not when another error is made of it.
    let again = "try { app.run(\"insert into person(name) values ('')\") } catch (e)";
    let got = app.press(&format!("{again} {{ throw e; }}")).unwrap_err();
    assert!(matches!(&got, Ended::Sql(_)), "{got:?}");
    let got = app.press(&format!("{again} {{ throw new Error('mine'); }}"));
    assert!(matches!(got.unwrap_err(), Ended::Failed { .. }));
    let text = "// a\nfunction f(v) {\n  const x = {};\n  x.none();\n}\n";
    let got = app.press_with("", text, json!({})).unwrap_err();
    assert_eq!(got.words(), format!("{FILE}, line 4: not a function"));
    let lib = "// helpers\nfunction help() {\n  app.run(\"insert into person(name) values ('a')\");\n  missing();\n}\n";
    let got = app
        .press_with(lib, "function f() {\n help(); }", json!({}))
        .unwrap_err();
    assert_eq!(got.words(), "logic/lib.js, line 4: missing is not defined");
    let got = app.press_with("", "\nfunction f() {\n  let = ;\n}", json!({}));
    let words = got.unwrap_err().words();
    assert!(words.starts_with(&format!("{FILE}, line 3: ")), "{words}");
    for (body, words) in [
        ("throw 'plain'", ": plain"),
        ("throw 7", ": it threw a value that is not an error"),
        (
            "throw { get message() { throw 1 } }",
            ": it threw a value that is not an error",
        ),
        (
            "return 7",
            ": it returns a int: action logic returns nothing or a text",
        ),
        (
            "return Promise.resolve('a')",
            ": it returns a promise: logic can't be `async`",
        ),
    ] {
        assert_eq!(app.words(body), format!("{FILE}{words}"), "{body}");
    }
    let got = app.press_with("", "function other() {}", json!({}));
    assert!(got
        .unwrap_err()
        .words()
        .ends_with("there is no function `f`"));
    // `async` writes before its first wait, and nothing of it is saved.
    let text = format!("async function f() {{ {ADD} await 1; }}");
    assert!(app.press_with("", &text, json!({})).is_err());
    assert!(app.names().is_empty());
    let long = app.words("throw new Error('y'.repeat(900))");
    assert!(long.len() < 250, "{long}");
}

#[test]
fn returns_of_an_action() {
    let mut app = app();
    for body in ["", "return;", "return null;"] {
        assert_eq!(app.press(body).unwrap(), None, "{body}");
    }
    assert_eq!(app.said("return 'ü'.repeat(300)"), "ü".repeat(200));
}

#[test]
fn each_run_has_an_engine_of_its_own() {
    let mut app = app();
    let lib = "let count = 0; const TWO = 1 + 1; function next() { return ++count; }";
    let text = "function helper() { return TWO; }
                function f() { next(); return '' + next() + helper(); }";
    for _ in 0..2 {
        assert_eq!(app.press_with(lib, text, json!({})).unwrap().unwrap(), "22");
    }
    for top in [
        "const rows = app.all('select 1');",
        "app.run('delete from log');",
        "app.stop('x');",
        "const who = app.by;",
        "const day = app.today;",
    ] {
        let got = app
            .press_with(top, "function f() {}", json!({}))
            .unwrap_err();
        assert_eq!(
            got.words(),
            "logic/lib.js, line 1: `app` can't be used outside a function",
            "{top}"
        );
        let got = app.press_with("", &format!("{top}\nfunction f() {{}}"), json!({}));
        assert!(got.is_err(), "{top}");
    }
    // Strict mode, and `app` stays what it is.
    for body in [
        "undeclared = 1",
        "app = 1",
        "app.all = 1",
        "app.today = 'x'",
        "delete globalThis.app",
        "Object.defineProperty(globalThis, 'app', { value: 1 })",
    ] {
        assert!(app.press(body).is_err(), "{body}");
    }
    assert_eq!(app.read("return typeof this").unwrap(), json!("undefined"));
}

#[test]
fn a_value_that_runs_code_can_not_use_app() {
    for value in [
        "{ get a() { app.run('delete from log'); return 1 } }",
        "{ a: { toJSON() { return app.all('select 1') } } }",
        "{ a: new Proxy({ b: 1 }, { ownKeys() { app.stop('x'); return ['b'] } }) }",
    ] {
        let got = app().words(&format!("app.all('select :a', {value})"));
        assert!(
            got.ends_with("`app` can't be used while a value is read"),
            "{value}: {got}"
        );
    }
    // Also what reading logic returns, and what is thrown.
    let got = app().read("return { toJSON() { return app.all('select 1') } }");
    assert!(got.is_err());
    let got = app().words("throw { get message() { app.run('delete from log'); return 'a' } }");
    assert!(
        got.ends_with("it threw a value that is not an error"),
        "{got}"
    );
}

#[test]
fn reading_logic_gives_any_value_of_json() {
    let mut app = app();
    let got = app.read("return { by: app.by, n: [NaN, 1/0, 1.5], u: undefined, f() {} }");
    assert_eq!(
        got.unwrap(),
        json!({"by": "screen", "n": [null, null, 1.5]})
    );
    assert_eq!(app.read("").unwrap(), Value::Null);
    for body in [
        "return () => 1",
        "return Promise.resolve(1)",
        "return Symbol()",
        "return 1n",
        "const a = {}; a.a = a; return a",
        "let a = 1; for (let i = 0; i < 200; i++) a = [a]; return a",
        "app.stop('no')",
    ] {
        assert!(app.read(body).is_err(), "{body}");
    }
    let got = app.read("return 'x'.repeat(3000000)").unwrap_err();
    assert!(matches!(got, Ended::Memory { .. }), "{got:?}");
    // Rows that are too large, also in one row of many texts.
    let wide: Vec<String> = (0..20)
        .map(|i| format!("printf('%.*c', 900000, 'a') as c{i}"))
        .collect();
    for body in [
        format!("return app.one(\"select {}\")", wide.join(", ")),
        "try { app.all(`with recursive n(i) as (select 1 union all select i+1 from n where i<20)
                 select printf('%.*c', 900000, 'a') as v from n`) } catch (e) {} return 1"
            .into(),
    ] {
        let got = app.read(&body).unwrap_err();
        assert!(matches!(got, Ended::Memory { .. }), "{got:?}");
    }
}

#[test]
fn there_is_the_language_and_app_and_nothing_else() {
    let mut app = app();
    for name in [
        "require",
        "setTimeout",
        "setInterval",
        "fetch",
        "process",
        "std",
        "os",
        "console",
        "performance",
        "XMLHttpRequest",
        "WebSocket",
        "Worker",
        "load",
        "read",
        "print",
        "scriptArgs",
        "WebAssembly",
        "SharedArrayBuffer",
        "Atomics",
        "gc",
        "module",
        "exports",
        "WeakRef",
        "FinalizationRegistry",
    ] {
        let got = app.read(&format!("return typeof globalThis['{name}']"));
        assert_eq!(got.unwrap(), json!("undefined"), "{name}");
    }
    let got = app.press_with(
        "",
        "import * as std from 'std';\nfunction f() {}",
        json!({}),
    );
    assert!(got.is_err());
    // A later `import()` has nothing to load from, and no job of it runs.
    for module in ["std", "os", "./lib.js", "/etc/passwd"] {
        let text =
            format!("function f() {{ import('{module}').then(() => app.stop('loaded')); {ADD} }}");
        app.press_with("", &text, json!({})).unwrap();
    }
}

/// Ends each of these within its time, and nothing of it is saved.
fn ends(body: &str) -> Ended {
    let mut app = app();
    let started = Instant::now();
    let got = app.press(&format!("{ADD} {body}")).unwrap_err();
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?} {body}");
    assert!(app.names().is_empty(), "{body}");
    // The next press works.
    assert_eq!(app.said("return 'ok'"), "ok");
    got
}

#[test]
fn what_takes_too_long_is_ended() {
    let endless = "with recursive n(i) as (select 1 union all select i + 1 from n)";
    for body in [
        "while (true) {}".to_string(),
        "while (true) { try { while (true) {} } catch (e) {} }".to_string(),
        "try { while (true) {} } catch (e) {} return 'ok';".to_string(),
        "try { while (true) {} } finally { return 'ok'; }".to_string(),
        "async function g() { while (true) {} } g(); return 'ok';".to_string(),
        "/^(a+)+$/.test('a'.repeat(40) + '!'); return 'ok';".to_string(),
        "try { /^(a+)+$/.test('a'.repeat(40) + '!') } catch (e) {} return 'ok';".to_string(),
        format!("app.all('{endless} select count(*) from n')"),
        format!("try {{ app.all('{endless} select count(*) from n') }} catch (e) {{}} return 'ok'"),
        format!(
            "try {{ app.run('{endless} insert into log(what) select i from n') }} catch (e) {{}}
                 app.run('delete from person'); return 'ok'"
        ),
        "while (true) { app.all('select 1'); }".to_string(),
    ] {
        let got = ends(&body);
        assert!(matches!(&got, Ended::TooSlow { .. }), "{body}: {got:?}");
        assert_eq!(
            got.words(),
            format!("{FILE}, function f: it took longer than it may")
        );
    }
    // Also at the top of a file.
    let got = app().press_with("while (true) {}", "function f() {}", json!({}));
    assert!(matches!(got.unwrap_err(), Ended::TooSlow { .. }));
}

#[test]
fn what_takes_too_much_memory_is_ended() {
    for body in [
        "const a = []; while (true) a.push('x'.repeat(100000));",
        "const a = []; while (true) { try { a.push(new Array(100000).fill(1)) } catch (e) {} }",
        "let a = [1]; try { while (true) a = a.concat(a); } catch (e) {} return 'ok';",
        "try { new ArrayBuffer(100000000) } catch (e) {} return 'ok';",
        "try { 'x'.repeat(100000000) } catch (e) {} return 'ok';",
        "const a = []; try { while (true) a.push({ a: {} }) } catch (e) {} app.run('delete from log')",
        "const m = new Map(); let i = 0; while (true) m.set(i++, i);",
    ] {
        let got = ends(body);
        assert!(matches!(&got, Ended::Memory { .. }), "{body}: {got:?}");
    }
}

#[test]
fn recursion_is_an_error_and_the_program_lives() {
    for body in [
        "function g() { g() } g()",
        "function g() { return g() } return g()",
        "const a = []; a.push(a); return a.join()",
        "let a = []; for (let i = 0; i < 100000; i++) a = [a]; return JSON.stringify(a)",
        "return JSON.parse('['.repeat(100000))",
        "return eval('('.repeat(100000))",
        "const o = { toString() { return '' + this } }; return '' + o",
        "const p = new Proxy({}, { get(t, k, r) { return r[k] } }); return p.a",
        "let p = {}; for (let i = 0; i < 100000; i++) p = new Proxy(p, {}); return p.a",
        "function g() { app.all('select :a', { get a() { g(); return 1 } }) } g()",
    ] {
        let got = ends(body);
        assert!(matches!(&got, Ended::Failed { .. }), "{body}: {got:?}");
    }
    // Caught again and again, the time ends it.
    ends("function g() { try { g() } catch (e) { g() } } g()");
    let deep = format!(
        "function f() {{ return {}1{} }}",
        "[".repeat(50_000),
        "]".repeat(50_000)
    );
    assert!(app().press_with("", &deep, json!({})).is_err());
}

/// A stack overflow can be caught (FA-R286); recursing again and again still ends by the time.
#[test]
fn a_caught_stack_overflow_in_a_loop_is_ended_by_the_time() {
    assert_eq!(
        app().said("function g() { g() } try { g() } catch (e) {} return 'caught'"),
        "caught"
    );
    let got = ends("function g() { g() } while (true) { try { g() } catch (e) {} }");
    assert!(matches!(got, Ended::TooSlow { .. }), "{got:?}");
}

/// The engine's stack limit holds well inside a thread of 1 MiB, half of what a test thread has:
/// deep recursion is an error there too, also through `app` and its SQL.
#[test]
fn deep_recursion_fits_a_small_thread() {
    let deep = || {
        for body in [
            "function g() { g() } g()",
            "return JSON.parse('['.repeat(100000))",
            "let a = []; for (let i = 0; i < 100000; i++) a = [a]; return JSON.stringify(a)",
            "return eval('('.repeat(100000))",
            "let p = {}; for (let i = 0; i < 100000; i++) p = new Proxy(p, {}); return p.a",
            "function g() { app.all('select :a', { get a() { g(); return 1 } }) } g()",
        ] {
            let got = ends(body);
            assert!(matches!(&got, Ended::Failed { .. }), "{body}: {got:?}");
        }
    };
    let thread = std::thread::Builder::new().stack_size(1024 * 1024);
    thread.spawn(deep).unwrap().join().unwrap();
}

#[test]
fn a_nearer_end_that_holds_already_stays() {
    let mut app = app();
    app.run.end_within(Duration::from_millis(100));
    let started = Instant::now();
    let got = app.read("while (true) {}").unwrap_err();
    assert!(started.elapsed() < Duration::from_millis(600), "{got:?}");
    assert!(app.run.clock.query_end().is_some());
    // Over already: nothing starts.
    assert!(matches!(app.read("return 1"), Err(Ended::TooSlow { .. })));
    app.run.end_with_the_request();
    app.read("return 1").unwrap();
    assert_eq!(app.run.clock.query_end(), None);
}

#[test]
fn the_watchdog_names_the_file_and_the_function() {
    let mut app = app();
    let run = app.run.clone();
    // One step for SQLite that takes long, so it does not look at the clock meanwhile.
    let slow = "select printf(''%.*c'', 900000, ''a'') like \
                ''%'' || printf(''%.*c'', 3000, ''a'') || ''b''";
    let slow = slow.replace("''", "\\'");
    let watched = std::thread::spawn(move || {
        while run.clock.late(Duration::from_millis(250)).is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut answer = None;
        run.time_is_over(|a| answer = Some(a.clone()));
        answer.unwrap()
    });
    let text = format!("function f() {{ app.one('{slow}') }}");
    let got = logic::read(&mut app.conn, &app.run, &logic("", &text), &Map::new());
    assert!(got.is_err());
    let error = watched.join().unwrap().error.unwrap();
    assert_eq!(error.code, "too_slow");
    assert_eq!(
        error.message,
        format!("{FILE}, function f: it took longer than it may")
    );
}

/// Near the stack limit an `app.run` that saved its row does not then fail (FA-R288).
#[test]
fn a_run_that_saves_does_not_fail_near_the_stack_limit() {
    // Frames of other sizes, so that the limit is met at another step of the call.
    for pad in 0..24 {
        let extra: String = (0..pad).map(|i| format!("let a{i} = {i}; ")).collect();
        let text = format!(
            "function f() {{
                let ok = 0;
                function g() {{
                    {extra}
                    try {{ app.run(\"insert into log(what) values ('x')\"); ok++ }}
                    catch (e) {{ throw e }}
                    g()
                }}
                try {{ g() }} catch (e) {{}}
                return String(ok)
            }}"
        );
        let mut app = app();
        let ok: i64 = app
            .press_with("", &text, json!({}))
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        let saved: i64 = app
            .conn
            .query_row("select count(*) from log", [], |row| row.get(0))
            .unwrap();
        assert_eq!(saved, ok, "{pad}");
    }
}

#[test]
fn what_reading_logic_returns_can_not_fill_the_memory_of_the_program() {
    let body = "let o = {'':{'':{'':{'':0}}}}; return { a: Array(90000).fill(o) }";
    let got = app().read(body);
    assert!(matches!(got, Err(Ended::Memory { .. })));
    // A long list at the top is cut before its size counts (FA-R290).
    let body =
        "return Array.from({ length: 5000 }, (_, i) => ['\"],[{', '\\\\', i, 'x'.repeat(200)])";
    let got = app().read(body).unwrap();
    let list = got.as_array().unwrap();
    assert_eq!(list.len(), 201);
    assert_eq!(list[200][2], 200);
}
