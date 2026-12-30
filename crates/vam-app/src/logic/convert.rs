//! Between the values of JavaScript, of SQLite and of JSON (full-apps FA-R283).
//!
//! What is read from JavaScript may run code of the file: a getter, a proxy or `toJSON`. So all
//! of it is read before the connection is borrowed.

use rquickjs::{Ctx, Exception, Result, Type, Value};
use rusqlite::types::{Value as Bound, ValueRef};
use serde_json::{Map, Value as Json};
use vam_ask::lock::json_value;
use vam_spec::app_core::MAX_VALUE_BYTES;
use vam_spec::app_output::clip_chars;

use super::limits::{MAX_PARAMS, MAX_PARAM_BYTES};
use crate::values::MAX_NAME_CHARS;

/// The largest whole number that JavaScript keeps exactly, with all below it.
pub(super) const EXACT: u64 = 1 << 53;

/// Throws `words` as an `Error`.
pub(super) fn throw<T>(ctx: &Ctx<'_>, words: &str) -> Result<T> {
    Err(Exception::throw_message(ctx, words))
}

/// The values that stand beside the SQL of a call: none, or an object.
pub(super) fn params<'js>(
    ctx: &Ctx<'js>,
    given: Option<&Value<'js>>,
) -> Result<Vec<(String, Bound)>> {
    let Some(given) = given.filter(|v| !v.is_null() && !v.is_undefined()) else {
        return Ok(Vec::new());
    };
    let object = given
        .as_object()
        .filter(|_| given.type_of() == Type::Object);
    let Some(object) = object else {
        return throw(ctx, "the values of a call are an object, such as { id: 1 }");
    };
    let mut params = Vec::new();
    let mut total = 0_usize;
    for name in object.keys::<String>() {
        let name = name?;
        if params.len() == MAX_PARAMS {
            return throw(ctx, "a call takes at most 1000 values");
        }
        let value = bound(ctx, &name, object.get(name.as_str())?)?;
        let bytes = match &value {
            Bound::Text(text) => text.len(),
            _ => 0,
        };
        total = total.saturating_add(bytes);
        if bytes > MAX_VALUE_BYTES || total > MAX_PARAM_BYTES {
            let name = clip_chars(&name, MAX_NAME_CHARS);
            return throw(ctx, &format!("value `{name}`: is too large"));
        }
        params.push((name, value));
    }
    Ok(params)
}

/// What SQLite is given for one value.
fn bound<'js>(ctx: &Ctx<'js>, name: &str, value: Value<'js>) -> Result<Bound> {
    let not = |what: &str| {
        let name = clip_chars(name, MAX_NAME_CHARS);
        throw(ctx, &format!("value `{name}`: {what}"))
    };
    Ok(match value.type_of() {
        Type::Null => Bound::Null,
        Type::Bool => Bound::Integer(i64::from(value.as_bool().unwrap_or_default())),
        Type::Int => Bound::Integer(value.as_int().unwrap_or_default().into()),
        Type::Float => {
            let number = value.as_float().unwrap_or_default();
            if !number.is_finite() {
                return not("is not a finite number");
            }
            if number.fract() == 0.0 && number.abs() <= EXACT as f64 {
                Bound::Integer(number as i64)
            } else {
                Bound::Real(number)
            }
        }
        Type::String => match value.as_string() {
            Some(text) => Bound::Text(text.to_string_lossy()?),
            None => return not("is not a text"),
        },
        // A list or an object is stored as JSON text.
        Type::Object | Type::Array | Type::Exception | Type::Proxy => {
            match ctx.json_stringify(value)? {
                Some(text) => Bound::Text(text.to_string()?),
                None => return not("can't be written as JSON"),
            }
        }
        Type::Undefined => return not("is undefined; give null for no value"),
        Type::BigInt => return not("is a BigInt; give a large whole number as text"),
        _ => return not("is not a value that SQL takes"),
    })
}

/// A cell as JSON. A whole number that JavaScript would not keep exactly comes as text.
pub(super) fn cell(value: ValueRef<'_>) -> Json {
    match value {
        ValueRef::Integer(n) if n.unsigned_abs() > EXACT => Json::from(n.to_string()),
        other => json_value(other),
    }
}

/// The values of an entry as JSON text for the engine, large whole numbers as texts.
pub(super) fn arguments(values: &Map<String, Json>) -> serde_json::Result<String> {
    fn exact(value: &Json) -> Json {
        match value {
            Json::Number(n)
                if n.as_i64().is_some_and(|i| i.unsigned_abs() > EXACT)
                    || (n.as_i64().is_none() && n.is_u64()) =>
            {
                Json::from(n.to_string())
            }
            Json::Array(list) => list.iter().map(exact).collect(),
            Json::Object(map) => Json::Object(
                map.iter()
                    .map(|(key, value)| (key.clone(), exact(value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let object = values
        .iter()
        .map(|(name, value)| (name.clone(), exact(value)))
        .collect::<Map<_, _>>();
    serde_json::to_string(&object)
}
