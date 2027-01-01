//! The check of what a press sends, against the field map of the app's pinned `page.json`
//! (AP-R10, AP-R11). Shared by vamd and the agent's machine, so it needs no cargo feature.

use serde_json::{Map, Value};

/// Most rows a `list` value takes when the manifest sets no `maxItems` (UA-R7).
pub const MAX_LIST_ROWS: usize = 200;

/// The first field that breaks the manifest's input rules. For a row of a `list`, `field` is the
/// list's name and `message` names the row and its value (UA-R10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputError {
    pub field: String,
    pub message: String,
}

fn bad(field: &str, message: impl Into<String>) -> InputError {
    InputError {
        field: field.to_string(),
        message: message.into(),
    }
}

/// Past this size a float no longer holds every whole number.
const MAX_WHOLE: f64 = 9.0e15;

/// A number with no fraction as a whole JSON number (`5.0` becomes `5`), otherwise as it is.
fn whole(n: f64) -> Option<Value> {
    (n.fract() == 0.0 && n.abs() < MAX_WHOLE).then(|| Value::from(n as i64))
}

/// Converts a value to the field's type: a string to its number, integer or boolean (`"17"`
/// becomes `17`, AP-R10), and a number with no fraction to a whole one (`5.0` becomes `5`,
/// UA-R11), so a handler reading an integer gets one. What does not convert stays as it is, so
/// the check names the field.
fn convert(ty: &str, value: Value) -> Value {
    match (&value, ty) {
        (Value::Number(n), "integer" | "number") if n.is_f64() => {
            n.as_f64().and_then(whole).unwrap_or(value)
        }
        (Value::String(s), "integer") => s.parse::<i64>().map(Value::from).unwrap_or(value),
        (Value::String(s), "number") => s
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .and_then(|n| whole(n).or_else(|| serde_json::Number::from_f64(n).map(Value::Number)))
            .unwrap_or(value),
        (Value::String(s), "boolean") => match s.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => value,
        },
        _ => value,
    }
}

fn matches_enum(list: &[Value], value: &Value) -> bool {
    list.iter().any(|e| match (e.as_f64(), value.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => e == value,
    })
}

/// A real calendar date written as `YYYY-MM-DD`.
pub(crate) fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    let shape = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    if !shape {
        return false;
    }
    let num = |from: usize, to: usize| {
        b[from..to]
            .iter()
            .fold(0u32, |n, c| n * 10 + u32::from(c - b'0'))
    };
    let (year, month, day) = (num(0, 4), num(5, 7), num(8, 10));
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Checks `input` against the action's field map from the pinned manifest (`defs` is
/// `actions.<name>.input`, absent meaning no fields) and returns the converted input the
/// handler gets. A field is missing, unknown, of the wrong type or out of range: the first one
/// found, unknown names first and then by name, is named (AP-R11). A blank string for a number,
/// integer, boolean or date field is the same as leaving it out, which is what an empty form box
/// sends.
pub fn check_input(
    defs: Option<&Value>,
    input: &Map<String, Value>,
) -> Result<Map<String, Value>, InputError> {
    check_fields(defs, input, check_value)
}

/// Checks one value against its type and definition: the value the handler gets, `None` for one
/// that was left out, or what is wrong with it.
type CheckOne = fn(&str, &Value, Option<&Value>) -> Result<Option<Value>, String>;

/// Checks one map of values, each with `check`.
fn check_fields(
    defs: Option<&Value>,
    input: &Map<String, Value>,
    check: CheckOne,
) -> Result<Map<String, Value>, InputError> {
    let empty = Map::new();
    let defs = defs.and_then(Value::as_object).unwrap_or(&empty);
    if let Some(name) = input.keys().filter(|n| !defs.contains_key(*n)).min() {
        return Err(bad(name, "this action has no such field"));
    }
    // By name, whatever order the build's JSON maps keep.
    let mut sorted: Vec<(&String, &Value)> = defs.iter().collect();
    sorted.sort_by_key(|(name, _)| *name);
    let mut out = Map::new();
    for (name, def) in sorted {
        let ty = def.get("type").and_then(Value::as_str).unwrap_or("string");
        let checked = check(ty, def, input.get(name)).map_err(|m| bad(name, m))?;
        if let Some(value) = checked {
            out.insert(name.clone(), value);
        }
    }
    Ok(out)
}

fn is_required(def: &Value) -> bool {
    def.get("required").and_then(Value::as_bool) == Some(true)
}

/// A value of an action's input: rows for a `list`, else a plain value.
fn check_value(ty: &str, def: &Value, given: Option<&Value>) -> Result<Option<Value>, String> {
    if ty == "list" {
        check_rows(def, given)
    } else {
        check_plain(ty, def, given)
    }
}

/// The rows of a `list` value, each checked like an action's plain values (UA-R9, UA-R10).
fn check_rows(def: &Value, given: Option<&Value>) -> Result<Option<Value>, String> {
    let rows = match given {
        None | Some(Value::Null) => None,
        Some(Value::Array(rows)) => Some(rows),
        Some(_) => return Err("must be a list of rows".into()),
    };
    if is_required(def) && rows.is_none_or(|r| r.is_empty()) {
        return Err("needs at least one row".into());
    }
    let Some(rows) = rows else {
        return Ok(None);
    };
    let max = def
        .get("maxItems")
        .and_then(Value::as_u64)
        .unwrap_or(MAX_LIST_ROWS as u64);
    if rows.len() as u64 > max {
        return Err(format!("at most {max} rows"));
    }
    let mut out = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let n = i + 1;
        let Some(row) = row.as_object() else {
            return Err(format!("row {n}: must be a map of values"));
        };
        let row = check_fields(def.get("fields"), row, check_plain)
            .map_err(|e| format!("row {n}, {}: {}", e.field, e.message))?;
        out.push(Value::Object(row));
    }
    Ok(Some(Value::Array(out)))
}

/// One plain value: converted, then checked against its type and limits.
fn check_plain(ty: &str, def: &Value, given: Option<&Value>) -> Result<Option<Value>, String> {
    let supplied = match given {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if ty != "string" && s.trim().is_empty() => None,
        Some(v) => Some(v.clone()),
    };
    let Some(raw) = supplied else {
        if is_required(def) {
            return Err("this field is required".into());
        }
        return Ok(None);
    };
    let value = convert(ty, raw);
    match ty {
        "string" => {
            let Some(s) = value.as_str() else {
                return Err("must be a string".into());
            };
            if let Some(max) = def.get("maxLength").and_then(Value::as_u64) {
                if s.chars().count() as u64 > max {
                    return Err(format!("must be at most {max} characters"));
                }
            }
        }
        "date" => {
            if !value.as_str().is_some_and(is_date) {
                return Err("must be a date as YYYY-MM-DD".into());
            }
        }
        "boolean" => {
            if !value.is_boolean() {
                return Err("must be true or false".into());
            }
        }
        "integer" | "number" => {
            let Value::Number(n) = &value else {
                return Err(if ty == "integer" {
                    "must be a whole number".into()
                } else {
                    "must be a number".into()
                });
            };
            if ty == "integer" && n.as_i64().is_none() && n.as_u64().is_none() {
                return Err("must be a whole number".into());
            }
            let x = n.as_f64().unwrap_or(f64::NAN);
            if !x.is_finite() {
                return Err("must be a number".into());
            }
            if let Some(min) = def.get("min").and_then(Value::as_f64) {
                if x < min {
                    return Err(format!("must be at least {min}"));
                }
            }
            if let Some(max) = def.get("max").and_then(Value::as_f64) {
                if x > max {
                    return Err(format!("must be at most {max}"));
                }
            }
        }
        _ => return Err("the manifest gives this field an unknown type".into()),
    }
    if let Some(list) = def.get("enum").and_then(Value::as_array) {
        if !matches_enum(list, &value) {
            return Err("must be one of the values the action lists".into());
        }
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn defs() -> Value {
        json!({
            "by": { "type": "integer", "required": true, "min": 0, "max": 1000 },
            "price": { "type": "number", "min": 0 },
            "note": { "type": "string", "maxLength": 5 },
            "done": { "type": "boolean" },
            "on": { "type": "date" },
            "size": { "type": "string", "enum": ["s", "m"] },
        })
    }

    fn input(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn strings_are_converted_to_the_manifest_types_before_the_check() {
        let got = check_input(
            Some(&defs()),
            &input(json!({"by": "17", "price": "2.5", "done": "true", "on": "2026-12-08"})),
        )
        .unwrap();
        assert_eq!(got["by"], json!(17));
        assert_eq!(got["price"], json!(2.5));
        assert_eq!(got["done"], json!(true));
        assert_eq!(got["on"], json!("2026-12-08"));
        // A whole `number` string is a whole JSON number.
        let got = check_input(Some(&defs()), &input(json!({"by": 1, "price": "2"}))).unwrap();
        assert_eq!(got["price"].to_string(), "2");
    }

    #[test]
    fn each_broken_rule_names_its_field() {
        let cases = [
            (json!({"by": "x"}), "by"),
            (json!({}), "by"),
            (json!({"by": "1", "extra": "1"}), "extra"),
            (json!({"by": 1001}), "by"),
            (json!({"by": -1}), "by"),
            (json!({"by": 1.5}), "by"),
            (json!({"by": "1", "price": -2}), "price"),
            (json!({"by": "1", "note": "toolong"}), "note"),
            (json!({"by": "1", "note": 3}), "note"),
            (json!({"by": "1", "done": "yes"}), "done"),
            (json!({"by": "1", "on": "2026-13-40"}), "on"),
            (json!({"by": "1", "size": "xl"}), "size"),
        ];
        for (body, field) in cases {
            let err = check_input(Some(&defs()), &input(body.clone())).unwrap_err();
            assert_eq!(err.field, field, "{body}");
        }
    }

    #[test]
    fn a_blank_non_string_box_counts_as_left_out_and_null_is_absent() {
        let got = check_input(
            Some(&defs()),
            &input(json!({"by": "3", "price": "", "done": " ", "note": null})),
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        let err = check_input(Some(&defs()), &input(json!({"by": ""}))).unwrap_err();
        assert_eq!(err.field, "by");
        // A blank string is a value for a string field.
        assert!(check_input(Some(&defs()), &input(json!({"by": 1, "note": ""}))).is_ok());
    }

    #[test]
    fn an_action_without_input_takes_none() {
        assert!(check_input(None, &input(json!({}))).is_ok());
        let err = check_input(Some(&json!({})), &input(json!({"a": 1}))).unwrap_err();
        assert_eq!(err.field, "a");
    }

    #[test]
    fn a_date_is_a_real_day_written_with_ten_characters() {
        for ok in ["2026-12-24", "2024-02-29", "2000-02-29", "0001-01-01"] {
            assert!(is_date(ok), "{ok}");
        }
        for bad in [
            "2026-02-29",
            "1900-02-29",
            "2026-04-31",
            "2026-00-10",
            "2026-13-01",
            "2026-12-00",
            "2026-1-1",
            "2026/12/24",
            "+2026-1-01",
            " 2026-1-01",
            "24-12-2026",
            "",
        ] {
            assert!(!is_date(bad), "{bad:?}");
        }
    }

    /// UA-R11: `5.0` is `5` for both number types, up to the size where floats lose whole numbers.
    #[test]
    fn a_number_with_no_fraction_is_handed_on_whole() {
        let defs = json!({ "n": { "type": "integer" }, "x": { "type": "number" } });
        let get = |body: Value| check_input(Some(&defs), &input(body));
        let got = get(json!({ "n": 5.0, "x": 450.0 })).unwrap();
        assert_eq!(got["n"].to_string(), "5");
        assert_eq!(got["x"].to_string(), "450");
        let got = get(json!({ "n": -3.0, "x": 2.5 })).unwrap();
        assert_eq!(got["n"].to_string(), "-3");
        assert_eq!(got["x"], json!(2.5));
        // Whole numbers that were sent whole stay as they are, however large.
        let got = get(json!({ "n": 9_100_000_000_000_000_i64 })).unwrap();
        assert_eq!(got["n"], json!(9_100_000_000_000_000_i64));
        assert_eq!(
            get(json!({ "n": 5.5 })).unwrap_err().message,
            "must be a whole number"
        );
        assert_eq!(get(json!({ "n": 9.0e15 })).unwrap_err().field, "n");
        assert_eq!(get(json!({ "n": -9.0e15 })).unwrap_err().field, "n");
        assert_eq!(get(json!({ "x": 9.0e15 })).unwrap()["x"], json!(9.0e15));
        let max = 9.0e15 - 1.0;
        assert_eq!(
            get(json!({ "n": max })).unwrap()["n"],
            json!(8_999_999_999_999_999_i64)
        );
        // The limits see the converted value.
        let ranged = json!({ "n": { "type": "integer", "min": 1, "max": 5, "enum": [1, 5] } });
        assert!(check_input(Some(&ranged), &input(json!({ "n": 5.0 }))).is_ok());
        assert!(check_input(Some(&ranged), &input(json!({ "n": 6.0 }))).is_err());
    }

    fn list_defs(extra: Value) -> Value {
        let mut rows = json!({
            "type": "list",
            "fields": {
                "item": { "type": "string", "required": true, "maxLength": 5 },
                "amount": { "type": "number", "min": 0 },
                "count": { "type": "integer" }
            }
        });
        for (k, v) in input(extra) {
            rows[k] = v;
        }
        json!({ "rows": rows, "note": { "type": "string" } })
    }

    /// UA-R9.
    #[test]
    fn rows_are_converted_like_plain_values_and_keep_their_order() {
        let defs = list_defs(json!({}));
        let got = check_input(
            Some(&defs),
            &input(json!({ "rows": [
                { "item": "b", "amount": "2.5", "count": 5.0 },
                { "item": "a", "amount": 450.0, "count": "" },
                { "item": "c", "amount": null }
            ] })),
        )
        .unwrap();
        assert_eq!(
            got["rows"],
            json!([
                { "item": "b", "amount": 2.5, "count": 5 },
                { "item": "a", "amount": 450 },
                { "item": "c" }
            ])
        );
        assert_eq!(got["rows"][0]["count"].to_string(), "5");
    }

    /// UA-R9: sent empty gives `[]`, not sent gives nothing, and a required list needs a row.
    #[test]
    fn an_empty_or_missing_list_depends_on_required() {
        let defs = list_defs(json!({}));
        let got = check_input(Some(&defs), &input(json!({ "rows": [] }))).unwrap();
        assert_eq!(got["rows"], json!([]));
        for body in [json!({}), json!({ "rows": null })] {
            assert!(check_input(Some(&defs), &input(body)).unwrap().is_empty());
        }
        let defs = list_defs(json!({ "required": true }));
        for body in [json!({}), json!({ "rows": null }), json!({ "rows": [] })] {
            let err = check_input(Some(&defs), &input(body)).unwrap_err();
            assert_eq!(
                (err.field.as_str(), err.message.as_str()),
                ("rows", "needs at least one row")
            );
        }
    }

    /// UA-R10.
    #[test]
    fn a_bad_row_is_named_by_its_number_and_its_value() {
        let defs = list_defs(json!({ "maxItems": 3 }));
        let good = json!({ "item": "a", "amount": 1 });
        for (rows, message) in [
            (
                json!([good, good, { "item": "c", "amount": "lots" }]),
                "row 3, amount: must be a number",
            ),
            (
                json!([{ "item": "a", "amount": -1 }, { "item": 3 }]),
                "row 1, amount: must be at least 0",
            ),
            (
                json!([good, { "amount": 1 }]),
                "row 2, item: this field is required",
            ),
            (
                json!([{ "item": "toolong" }]),
                "row 1, item: must be at most 5 characters",
            ),
            (
                json!([{ "item": "a", "count": 1.5 }]),
                "row 1, count: must be a whole number",
            ),
            // Within a row: unknown names first, then by name.
            (
                json!([{ "zz": 1, "xx": 1, "amount": "no" }]),
                "row 1, xx: this action has no such field",
            ),
            (
                json!([{ "item": 3, "amount": "no" }]),
                "row 1, amount: must be a number",
            ),
            (json!([good, 7]), "row 2: must be a map of values"),
            (json!([good, null]), "row 2: must be a map of values"),
            (json!([good, good, good, good]), "at most 3 rows"),
            (json!({ "item": "a" }), "must be a list of rows"),
            (json!("a"), "must be a list of rows"),
        ] {
            let err = check_input(Some(&defs), &input(json!({ "rows": rows }))).unwrap_err();
            assert_eq!(err.field, "rows");
            assert_eq!(err.message, message);
        }
        // No maxItems means 200.
        let defs = list_defs(json!({}));
        let many = |n: usize| input(json!({ "rows": vec![good.clone(); n] }));
        assert!(check_input(Some(&defs), &many(200)).is_ok());
        assert_eq!(
            check_input(Some(&defs), &many(201)).unwrap_err().message,
            "at most 200 rows"
        );
    }
}
