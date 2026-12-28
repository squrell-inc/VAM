//! Logic that SQL can't say, in JavaScript. The engine is part of the core: no files, no network, no
//! timers, 32 MB and one second. All it can do is what `app` gives it:
//! `app.all(sql, values)`, `app.one(sql, values)`, `app.run(sql, values)`, `app.stop(message)`, `app.go(screen, values)`,
//! `app.by` ("person", "agent" or "screen") and `app.today`.
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Function, Runtime};
use rusqlite::Connection;
use serde_json::{json, Map, Value};

use crate::store::{bind, rows, text};

const ROWS_MAX: usize = 10_000;

const APP: &str = r#"
const app = (() => {
  const ask = (sql, values) => { const r = JSON.parse(__sql(sql, JSON.stringify(values ?? {}))); if (r.error) throw new Error(r.error); return r; };
  const out = { go: null };
  return {
    out,
    by: __by,
    today: ask("select date('now') as d").rows[0].d,
    all: (sql, values) => ask(sql, values).rows,
    one: (sql, values) => ask(sql, values).rows[0] ?? null,
    run: (sql, values) => ask(sql, values).id,
    stop: (message) => { throw new Error(message); },
    go: (screen, values) => { out.go = { screen, values: values ?? {} }; },
  };
})();
"#;

fn sql(db: &Connection, src: &str, values: &str) -> Result<Value, String> {
    let values: Map<String, Value> = serde_json::from_str(values).map_err(|e| e.to_string())?;
    let mut st = db.prepare(src).map_err(text)?;
    if !["select", "with", "insert", "update", "delete"].contains(&src.split_whitespace().next().unwrap_or_default().to_lowercase().as_str()) {
        return Err("use select, with, insert, update or delete".into());
    }
    bind(&mut st, &values, "the SQL")?;
    Ok(json!({ "rows": rows(&mut st, ROWS_MAX)?, "id": db.last_insert_rowid() }))
}

pub fn run(db: &Rc<Connection>, name: &str, body: &str, values: &Map<String, Value>, by: &str) -> Result<Value, String> {
    let of = |e: String| format!("action {name}: {e}");
    let engine = Runtime::new().map_err(|e| of(e.to_string()))?;
    engine.set_memory_limit(32 << 20);
    engine.set_max_stack_size(512 << 10);
    let end = Instant::now() + Duration::from_secs(1);
    engine.set_interrupt_handler(Some(Box::new(move || Instant::now() > end)));
    let ctx = Context::full(&engine).map_err(|e| of(e.to_string()))?;
    ctx.with(|c| {
        let db = db.clone();
        let door = Function::new(c.clone(), move |src: String, values: String| {
            sql(&db, &src, &values).unwrap_or_else(|e| json!({ "error": e })).to_string()
        }).map_err(|e| of(e.to_string()))?;
        c.globals().set("__by", by).map_err(|e| of(e.to_string()))?;
        c.globals().set("__sql", door).map_err(|e| of(e.to_string()))?;
        let src = format!("{APP}\n{body}\nconst said = {name}({}); JSON.stringify({{ message: said ?? null, go: app.out.go }})", Value::Object(values.clone()));
        let out: String = c.eval(src).catch(&c).map_err(|e| match e {
            // What the logic itself says goes to the person as it is.
            rquickjs::CaughtError::Exception(x) => x.message().unwrap_or_else(|| of("failed".into())),
            e if Instant::now() > end => of(format!("took more than a second ({e})")),
            e => of(e.to_string()),
        })?;
        serde_json::from_str(&out).map_err(|e| of(e.to_string()))
    })
}
