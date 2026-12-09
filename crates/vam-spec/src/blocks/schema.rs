//! JSON Schema subset helpers (`type`, `properties`, `items`, `enum`) and nearest-name search.

use serde_json::{json, Map, Value};

/// The single non-null type of a schema node, if it has one.
pub fn stype(s: &Value) -> Option<String> {
    match s.get("type")? {
        Value::String(t) => Some(t.clone()),
        Value::Array(a) => {
            let v: Vec<&str> = a
                .iter()
                .filter_map(Value::as_str)
                .filter(|t| *t != "null")
                .collect();
            (v.len() == 1).then(|| v[0].to_string())
        }
        _ => None,
    }
}

pub fn num_type(t: Option<&str>) -> bool {
    matches!(t, Some("number") | Some("integer"))
}

/// The shape of a snapshot sample as a schema (what `page.json` `schema` would hold).
pub fn infer_schema(v: &Value) -> Value {
    match v {
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                json!({"type": "integer"})
            } else {
                json!({"type": "number"})
            }
        }
        Value::String(_) => json!({"type": "string"}),
        Value::Null => json!({}),
        Value::Array(a) => {
            if a.is_empty() {
                return json!({"type": "array"});
            }
            let mut merged = json!({});
            for el in a.iter().take(20) {
                let s = infer_schema(el);
                let empty = merged.as_object().is_none_or(Map::is_empty);
                if empty {
                    merged = s;
                } else if stype(&merged).as_deref() == Some("object")
                    && stype(&s).as_deref() == Some("object")
                {
                    if let (Some(Value::Object(mp)), Some(Value::Object(sp))) =
                        (merged.get_mut("properties"), s.get("properties"))
                    {
                        for (k, ps) in sp {
                            mp.entry(k.clone()).or_insert_with(|| ps.clone());
                        }
                    }
                } else {
                    let (x, y) = (stype(&merged), stype(&s));
                    let pair = [x.as_deref(), y.as_deref()];
                    if pair == [Some("integer"), Some("number")]
                        || pair == [Some("number"), Some("integer")]
                    {
                        merged = json!({"type": "number"});
                    }
                }
            }
            json!({"type": "array", "items": merged})
        }
        Value::Object(o) => {
            let props: Map<String, Value> = o
                .iter()
                .map(|(k, x)| (k.clone(), infer_schema(x)))
                .collect();
            json!({"type": "object", "properties": props})
        }
    }
}

/// Up to `n` of `options` closest to `word` (similarity at least 0.6), best first.
pub fn nearest<'a, I>(word: &str, options: I, n: usize) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let w: Vec<char> = word.chars().collect();
    let mut scored: Vec<(f64, String)> = options
        .into_iter()
        .filter_map(|o| {
            let a: Vec<char> = o.chars().collect();
            let total = a.len() + w.len();
            if total == 0 {
                return None;
            }
            let r = 2.0 * matching(&a, &w) as f64 / total as f64;
            (r >= 0.6).then(|| (r, o.to_string()))
        })
        .collect();
    scored.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| y.1.cmp(&x.1))
    });
    scored.into_iter().take(n).map(|(_, s)| s).collect()
}

/// Characters in the matching blocks of two strings (the `difflib.SequenceMatcher` measure).
fn matching(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (mut besti, mut bestj, mut bestk) = (0usize, 0usize, 0usize);
    let mut prev = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            if ca == cb {
                let k = prev[j] + 1;
                cur[j + 1] = k;
                if k > bestk {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestk = k;
                }
            }
        }
        prev = cur;
    }
    if bestk == 0 {
        return 0;
    }
    bestk + matching(&a[..besti], &b[..bestj]) + matching(&a[besti + bestk..], &b[bestj + bestk..])
}
