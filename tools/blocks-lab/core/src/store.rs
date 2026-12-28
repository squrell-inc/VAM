//! The app's database. A question can only read. An action is one transaction: all of it or nothing.
use std::rc::Rc;

use regex::Regex;
use rusqlite::{types::ValueRef, Connection, Statement};
use serde_json::{json, Map, Value};

use crate::app::{typed, App, Gives, Query};
use crate::session::Place;

pub struct Store(Rc<Connection>);

pub fn text(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(_, Some(m)) => m,
        e => e.to_string(),
    }
}

/// Gives each `:name` in the SQL its value from the place or the button.
pub fn bind(st: &mut Statement, values: &Map<String, Value>, of: &str) -> Result<(), String> {
    for i in 1..=st.parameter_count() {
        let name = st.parameter_name(i).unwrap_or("?").trim_start_matches(':').to_string();
        let v = values.get(&name).ok_or_else(|| {
            format!("{of} asks for :{name}, but there is only: {}", values.keys().cloned().collect::<Vec<_>>().join(", "))
        })?;
        match v {
            Value::String(s) => st.raw_bind_parameter(i, s),
            Value::Number(n) if n.is_i64() => st.raw_bind_parameter(i, n.as_i64()),
            Value::Number(n) => st.raw_bind_parameter(i, n.as_f64()),
            _ => st.raw_bind_parameter(i, rusqlite::types::Null),
        }.map_err(text)?;
    }
    Ok(())
}

pub fn rows(st: &mut Statement, most: usize) -> Result<Vec<Value>, String> {
    let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
    let mut got = st.raw_query();
    let mut out = Vec::new();
    while let Some(r) = got.next().map_err(text)? {
        if out.len() == most { break; }
        out.push(Value::Object(names.iter().enumerate().map(|(i, n)| {
            (n.clone(), match r.get_ref(i) {
                Ok(ValueRef::Integer(v)) => json!(v),
                Ok(ValueRef::Real(v)) => json!(v),
                Ok(ValueRef::Text(v)) => json!(String::from_utf8_lossy(v)),
                _ => Value::Null,
            })
        }).collect()));
    }
    Ok(out)
}

impl Store {
    pub fn open(path: &str, app: &App) -> Result<Store, String> {
        let new = !std::path::Path::new(path).exists();
        let db = Connection::open(path).map_err(text)?;
        let src = std::fs::read_to_string(app.dir.join("tables.sql")).map_err(|e| format!("tables.sql: {e}"))?;
        db.execute_batch(&src).map_err(|e| format!("tables.sql: {}", text(e)))?;
        // `-- moves: deals.stage Lead > Offer, Offer > Won | Lost`: the database itself refuses any other.
        for c in Regex::new(r"(?m)^-- moves:\s*(\w+)\.(\w+)\s+(.+)$").unwrap().captures_iter(&src) {
            let (table, col) = (&c[1], &c[2]);
            let ok: Vec<String> = c[3].split(',').flat_map(|m| {
                let (from, to) = m.split_once('>').unwrap_or((m, ""));
                let from = from.trim().replace('\'', "''");
                to.split('|').map(move |t| format!("(old.{col}='{from}' and new.{col}='{}')", t.trim().replace('\'', "''"))).collect::<Vec<_>>()
            }).collect();
            db.execute_batch(&format!(
                "drop trigger if exists moves_{table}_{col}; create trigger moves_{table}_{col} before update of {col} on {table}
                 when old.{col} is not new.{col} and not ({}) begin select raise(abort, 'This step is not allowed from here'); end;",
                ok.join(" or "))).map_err(|e| format!("tables.sql, moves: {}", text(e)))?;
        }
        if new {
            if let Ok(seed) = std::fs::read_to_string(app.dir.join("sample.sql")) {
                db.execute_batch(&seed).map_err(|e| format!("sample.sql: {}", text(e)))?;
            }
        }
        Ok(Store(Rc::new(db)))
    }

    pub fn ask(&self, q: &Query, at: &Place, data: &mut Map<String, Value>) -> Result<(), String> {
        let of = format!("question {}", q.name);
        let mut st = self.0.prepare(&q.sql).map_err(|e| format!("{of}: {}", text(e)))?;
        if !st.readonly() {
            return Err(format!("{of} would change data. Put it in actions/"));
        }
        match q.gives {
            Gives::Many => {
                bind(&mut st, &at.params, &of)?;
                data.insert(q.name.clone(), json!(rows(&mut st, 200)?));
            }
            Gives::One => {
                bind(&mut st, &at.params, &of)?;
                let one = rows(&mut st, 1)?.pop().ok_or_else(|| format!("{} is not there any more", at.address()))?;
                data.insert(q.name.clone(), one);
            }
            Gives::Pages(size) => {
                let page = at.params.get("page").and_then(Value::as_i64).unwrap_or(1).max(1);
                let inner = q.sql.trim_end_matches(';');
                let mut count = self.0.prepare(&format!("select count(*) as n from ({inner})")).map_err(text)?;
                bind(&mut count, &at.params, &of)?;
                let total = rows(&mut count, 1)?[0]["n"].as_i64().unwrap_or(0);
                let last = ((total + size as i64 - 1) / size as i64).max(1);
                let page = page.min(last);
                let mut st = self.0.prepare(&format!("{inner} limit {size} offset {}", (page - 1) * size as i64)).map_err(text)?;
                bind(&mut st, &at.params, &of)?;
                data.insert(q.name.clone(), json!(rows(&mut st, size)?));
                data.insert(format!("{}_page", q.name), json!({ "page": page, "last": last, "total": total, "next": page + 1, "prev": page - 1 }));
            }
        }
        Ok(())
    }

    /// Data that logic works out for a screen. While it runs, the database takes no change.
    pub fn work_out(&self, app: &App, name: &str, at: &Place) -> Result<Value, String> {
        let a = &app.actions[name];
        let given = at.params.iter().filter(|(k, _)| a.params.iter().any(|p| &p.name == *k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        let values = typed(&a.params, &given, name)?;
        self.0.execute_batch("pragma query_only = on").map_err(text)?;
        let out = crate::logic::run(&self.0, name, &format!("{}\n{}", app.lib, a.body), &values, "screen");
        self.0.execute_batch("pragma query_only = off").map_err(text)?;
        Ok(out?["message"].clone())
    }

    /// Gives the message, and the place to open when the logic names one.
    pub fn act(&self, app: &App, name: &str, values: &Map<String, Value>, by: &str) -> Result<(String, Value), String> {
        let a = app.actions.get(name).filter(|a| !a.read).ok_or_else(|| format!("no action named {name}"))?;
        let values = typed(&a.params, values, name)?;
        self.0.execute_batch("begin immediate").map_err(text)?;
        let done = if a.js { crate::logic::run(&self.0, name, &format!("{}\n{}", app.lib, a.body), &values, by) } else { self.sql(name, &a.body, &values).map(|_| Value::Null) };
        self.0.execute_batch(if done.is_ok() { "commit" } else { "rollback" }).map_err(text)?;
        let done = done?;
        let message = done["message"].as_str().unwrap_or(&a.message).to_string();
        let message = values.iter().fold(message, |m, (k, v)| m.replace(&format!("{{{k}}}"), v.as_str().unwrap_or(&v.to_string())));
        Ok((message, done["go"].clone()))
    }

    fn sql(&self, name: &str, body: &str, values: &Map<String, Value>) -> Result<(), String> {
        for part in body.split(";\n").map(str::trim).filter(|s| !s.trim_matches(';').is_empty()) {
            let mut st = self.0.prepare(part).map_err(|e| format!("action {name}: {}", text(e)))?;
            bind(&mut st, values, &format!("action {name}"))?;
            st.raw_execute().map_err(text)?;
        }
        Ok(())
    }
}
