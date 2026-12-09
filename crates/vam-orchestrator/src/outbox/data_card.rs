//! The built-in data card (SR-R43 to SR-R46): the card of a read host tool that declares no skill
//! `show` card. vamd shapes the result into [`shape`]'s `data` (SR-R44, SR-R45) and draws it with
//! the one Blocks template `spec/page/blocks/builtin/data-card.blocks`; the model writes none of it.
//!
//! The template has fixed field names, because a Blocks column has one. So the shaped rows are
//! positional (`c0` to `c5`, in the order of `columns`), `col0` to `col5` hold the column names
//! and `ncols` picks the one table of that width. `{data.col0}` works as a `Col` label.

use std::sync::LazyLock;

use serde_json::{json, Map, Value};
use vam_spec::blocks::{self, CheckOptions, Checked, Kind, Theme};
use vam_spec::outbox::MAX_CARD_DATA_BYTES;

/// The `template` of the event, of the pin's `toolCard` and the answer of a refresh.
pub const TEMPLATE_ID: &str = "vam.data";
const TEMPLATE: &str = include_str!("../../../../spec/page/blocks/builtin/data-card.blocks");

pub const MAX_FIELDS: usize = 20;
pub const MAX_ROWS: usize = 50;
pub const MAX_COLUMNS: usize = 6;
pub const MAX_CELL_CHARS: usize = 200;
pub const MAX_TEXT_CHARS: usize = 2000;

/// The shape the template is checked against.
fn schema() -> Value {
    let text = json!({ "type": "string" });
    let int = json!({ "type": "integer" });
    let flag = json!({ "type": "boolean" });
    let mut props = Map::new();
    props.insert("title".into(), text.clone());
    props.insert("text".into(), text.clone());
    for k in ["total", "shown", "ncols", "nfields"] {
        props.insert(k.into(), int.clone());
    }
    for k in ["has_fields", "has_text", "is_cut"] {
        props.insert(k.into(), flag.clone());
    }
    props.insert("columns".into(), json!({ "type": "array", "items": text }));
    for i in 0..MAX_COLUMNS {
        props.insert(format!("col{i}"), text.clone());
    }
    props.insert(
        "fields".into(),
        json!({ "type": "array", "items": { "type": "object", "properties": {
            "label": text.clone(), "value": text.clone() } } }),
    );
    let cells: Map<String, Value> = (0..MAX_COLUMNS)
        .map(|i| (format!("c{i}"), text.clone()))
        .collect();
    props.insert(
        "rows".into(),
        json!({ "type": "array", "items": { "type": "object", "properties": cells } }),
    );
    json!({ "type": "object", "properties": props })
}

static CHECKED: LazyLock<Result<Checked, String>> = LazyLock::new(check);

/// The template checked against [`schema`]: what the unit test and the first card run.
pub fn check() -> Result<Checked, String> {
    let manifest = json!({ "format": blocks::FORMAT_ID, "schema": schema() });
    blocks::check(
        TEMPLATE,
        Some(&manifest),
        None,
        &CheckOptions::new(Kind::Card),
    )
    .map_err(|f| {
        f.issues
            .iter()
            .map(|i| i.message.clone())
            .collect::<Vec<_>>()
            .join("; ")
    })
}

struct NoFiles;
impl blocks::FileSource for NoFiles {
    fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, vam_page::ReadError> {
        Err(vam_page::ReadError::Missing)
    }
}

/// The page the template draws from shaped `data`, with the node theme (SR-R43). `None` when the
/// template or the data cannot be drawn (the card then carries no `page`).
pub fn render_page(data: &Value, theme: &Theme) -> Option<Value> {
    let checked = match CHECKED.as_ref() {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!("data card template is not valid: {why}");
            return None;
        }
    };
    match blocks::render(checked, data, theme, &NoFiles) {
        Ok(page) => serde_json::to_value(page).ok(),
        Err(issues) => {
            tracing::warn!("data card not drawn: {} issue(s)", issues.len());
            None
        }
    }
}

/// A shaped card: the `data`, and what was cut to fit the card limit, if anything.
#[derive(Debug, Clone, PartialEq)]
pub struct Shaped {
    pub data: Value,
    /// `{path, total, kept}` when rows were dropped to keep `data` within 16 KiB.
    pub trimmed: Option<Value>,
}

/// A JSON value whose objects keep the vendor's key order (SR-R44: "the first 6 keys", "up to 20
/// fields"). The workspace's `serde_json` sorts object keys, so the result is read once more,
/// for shaping only, through this order-keeping form.
#[derive(Debug, Clone)]
enum Ordered {
    Object(Vec<(String, Ordered)>),
    Array(Vec<Ordered>),
    Scalar(Value),
}

impl Ordered {
    fn parse(text: &str) -> Option<Ordered> {
        serde_json::from_str(text).ok()
    }

    fn get(&self, key: &str) -> Option<&Ordered> {
        match self {
            Ordered::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn is_object(&self) -> bool {
        matches!(self, Ordered::Object(_))
    }

    /// Compact JSON with the keys in their order.
    fn to_json(&self) -> String {
        match self {
            Ordered::Scalar(v) => v.to_string(),
            Ordered::Array(items) => {
                let inner: Vec<String> = items.iter().map(Ordered::to_json).collect();
                format!("[{}]", inner.join(","))
            }
            Ordered::Object(pairs) => {
                let inner: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), v.to_json()))
                    .collect();
                format!("{{{}}}", inner.join(","))
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(Value::Bool(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(json!(v)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(json!(v)))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(json!(v)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(Value::String(v.to_string())))
            }
            fn visit_string<E>(self, v: String) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(Value::String(v)))
            }
            fn visit_unit<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(Value::Null))
            }
            fn visit_none<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Scalar(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Ordered, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = a.next_element()? {
                    items.push(item);
                }
                Ok(Ordered::Array(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Ordered, A::Error> {
                let mut pairs: Vec<(String, Ordered)> = Vec::new();
                while let Some((k, v)) = a.next_entry::<String, Ordered>()? {
                    // A repeated key keeps its first place and its last value, as a map would.
                    match pairs.iter_mut().find(|(old, _)| *old == k) {
                        Some(slot) => slot.1 = v,
                        None => pairs.push((k, v)),
                    }
                }
                Ok(Ordered::Object(pairs))
            }
        }
        d.deserialize_any(V)
    }
}

/// One value as card text: a string as is, anything else as compact JSON; at most 200 characters.
fn cell(v: &Ordered) -> String {
    let text = match v {
        Ordered::Scalar(Value::String(s)) => s.clone(),
        other => other.to_json(),
    };
    clip(&text, MAX_CELL_CHARS)
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('\u{2026}');
    out
}

fn is_row_list(v: &Ordered) -> Option<&Vec<Ordered>> {
    match v {
        Ordered::Array(a) if !a.is_empty() && a.iter().all(Ordered::is_object) => Some(a),
        _ => None,
    }
}

/// The base of every card: all keys the template reads, with empty values.
fn base(title: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("title".into(), json!(title));
    m.insert("text".into(), json!(""));
    m.insert("fields".into(), json!([]));
    m.insert("columns".into(), json!([]));
    m.insert("rows".into(), json!([]));
    for (k, v) in [("total", 0), ("shown", 0), ("ncols", 0), ("nfields", 0)] {
        m.insert(k.into(), json!(v));
    }
    for k in ["has_fields", "has_text", "is_cut"] {
        m.insert(k.into(), json!(false));
    }
    for i in 0..MAX_COLUMNS {
        m.insert(format!("col{i}"), json!(""));
    }
    m
}

/// Shapes a tool result into the data card's `data` (SR-R44, SR-R45). `result` is the result text
/// without the host's fence. The caller has already refused a result over the source cap.
pub fn shape(title: &str, result: &str) -> Shaped {
    let value = Ordered::parse(result);
    let mut fields: Vec<Value> = Vec::new();
    let mut list: Option<&Vec<Ordered>> = None;
    if let Some(v) = &value {
        if let Some(rows) = is_row_list(v) {
            list = Some(rows);
        } else if let Ordered::Object(pairs) = v {
            for (k, v) in pairs {
                if fields.len() < MAX_FIELDS
                    && matches!(
                        v,
                        Ordered::Scalar(Value::String(_) | Value::Number(_) | Value::Bool(_))
                    )
                {
                    fields.push(json!({ "label": clip(k, MAX_CELL_CHARS), "value": cell(v) }));
                }
            }
            list = pairs.iter().find_map(|(_, v)| is_row_list(v));
        }
    }
    let mut m = base(title);
    if fields.is_empty() && list.is_none() {
        m.insert("text".into(), json!(clip(result, MAX_TEXT_CHARS)));
        m.insert("has_text".into(), json!(true));
        return Shaped {
            data: Value::Object(m),
            trimmed: None,
        };
    }
    m.insert("nfields".into(), json!(fields.len()));
    m.insert("has_fields".into(), json!(!fields.is_empty()));
    m.insert("fields".into(), Value::Array(fields));
    let mut rows: Vec<Value> = Vec::new();
    let mut total = 0;
    if let Some(list) = list {
        total = list.len();
        let columns: Vec<String> = match &list[0] {
            Ordered::Object(pairs) => pairs
                .iter()
                .take(MAX_COLUMNS)
                .map(|(k, _)| k.clone())
                .collect(),
            _ => Vec::new(),
        };
        for (i, name) in columns.iter().enumerate() {
            m.insert(format!("col{i}"), json!(clip(name, MAX_CELL_CHARS)));
        }
        m.insert("ncols".into(), json!(columns.len()));
        for row in list.iter().take(MAX_ROWS) {
            let mut cells = Map::new();
            for (i, name) in columns.iter().enumerate() {
                let text = row.get(name).map(cell).unwrap_or_default();
                cells.insert(format!("c{i}"), json!(text));
            }
            rows.push(Value::Object(cells));
        }
        m.insert("columns".into(), json!(columns));
    }
    m.insert("total".into(), json!(total));
    let build = |kept: usize| -> Value {
        let mut d = m.clone();
        d.insert("rows".into(), Value::Array(rows[..kept].to_vec()));
        d.insert("shown".into(), json!(kept));
        d.insert("is_cut".into(), json!(kept < total));
        Value::Object(d)
    };
    let size = |d: &Value| serde_json::to_vec(d).map_or(usize::MAX, |b| b.len());
    let full = build(rows.len());
    if size(&full) <= MAX_CARD_DATA_BYTES {
        return Shaped {
            data: full,
            trimmed: None,
        };
    }
    // The most rows that fit (0 when even the fields alone are near the limit).
    let (mut lo, mut hi) = (0usize, rows.len());
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if size(&build(mid)) <= MAX_CARD_DATA_BYTES {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Shaped {
        data: build(lo),
        trimmed: Some(json!({ "path": "/rows", "total": total, "kept": lo })),
    }
}

#[cfg(test)]
mod tests;
