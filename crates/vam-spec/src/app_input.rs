//! The check of what a press sends, against the field map of the app's pinned `page.json`
//! (AP-R10, AP-R11). Shared by vamd and the agent's machine, so it needs no cargo feature.

use serde_json::{Map, Value};

/// The first field that breaks the manifest's input rules.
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

/// Converts a string to the field's number, integer or boolean type (AP-R10): `"17"` becomes
/// `17`. A string that does not parse stays as it is, so the check names the field.
fn convert(ty: &str, value: Value) -> Value {
    let Value::String(s) = &value else {
        return value;
    };
    match ty {
        "integer" => s.parse::<i64>().map(Value::from).unwrap_or(value),
        "number" => s
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .and_then(|n| {
                // `"2"` is `2`, not `2.0`, so a handler reading an integer gets one.
                if n.fract() == 0.0 && n.abs() < 9.0e15 {
                    Some(Value::from(n as i64))
                } else {
                    serde_json::Number::from_f64(n).map(Value::Number)
                }
            })
            .unwrap_or(value),
        "boolean" => match s.as_str() {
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
fn is_date(s: &str) -> bool {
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
/// found, in sorted field order, is named (AP-R11). A blank string for a number, integer,
/// boolean or date field is the same as leaving it out, which is what an empty form box sends.
pub fn check_input(
    defs: Option<&Value>,
    input: &Map<String, Value>,
) -> Result<Map<String, Value>, InputError> {
    let empty = Map::new();
    let defs = defs.and_then(Value::as_object).unwrap_or(&empty);
    for name in input.keys() {
        if !defs.contains_key(name) {
            return Err(bad(name, "this action has no such field"));
        }
    }
    let mut out = Map::new();
    for (name, def) in defs {
        let ty = def.get("type").and_then(Value::as_str).unwrap_or("string");
        let supplied = match input.get(name) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if ty != "string" && s.trim().is_empty() => None,
            Some(v) => Some(v.clone()),
        };
        let Some(raw) = supplied else {
            if def.get("required").and_then(Value::as_bool) == Some(true) {
                return Err(bad(name, "this field is required"));
            }
            continue;
        };
        let value = convert(ty, raw);
        match ty {
            "string" => {
                let Some(s) = value.as_str() else {
                    return Err(bad(name, "must be a string"));
                };
                if let Some(max) = def.get("maxLength").and_then(Value::as_u64) {
                    if s.chars().count() as u64 > max {
                        return Err(bad(name, format!("must be at most {max} characters")));
                    }
                }
            }
            "date" => {
                let ok = value.as_str().is_some_and(is_date);
                if !ok {
                    return Err(bad(name, "must be a date as YYYY-MM-DD"));
                }
            }
            "boolean" => {
                if !value.is_boolean() {
                    return Err(bad(name, "must be true or false"));
                }
            }
            "integer" | "number" => {
                let Value::Number(n) = &value else {
                    return Err(bad(
                        name,
                        if ty == "integer" {
                            "must be a whole number"
                        } else {
                            "must be a number"
                        },
                    ));
                };
                if ty == "integer" && n.as_i64().is_none() && n.as_u64().is_none() {
                    return Err(bad(name, "must be a whole number"));
                }
                let x = n.as_f64().unwrap_or(f64::NAN);
                if !x.is_finite() {
                    return Err(bad(name, "must be a number"));
                }
                if let Some(min) = def.get("min").and_then(Value::as_f64) {
                    if x < min {
                        return Err(bad(name, format!("must be at least {min}")));
                    }
                }
                if let Some(max) = def.get("max").and_then(Value::as_f64) {
                    if x > max {
                        return Err(bad(name, format!("must be at most {max}")));
                    }
                }
            }
            _ => return Err(bad(name, "the manifest gives this field an unknown type")),
        }
        if let Some(list) = def.get("enum").and_then(Value::as_array) {
            if !matches_enum(list, &value) {
                return Err(bad(name, "must be one of the values the action lists"));
            }
        }
        out.insert(name.clone(), value);
    }
    Ok(out)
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
}
