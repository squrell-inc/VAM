//! The filters of an HTML part (FA-R317): the engine's names, written here so that each one counts
//! what it reads and makes, takes no more than it needs and never nests a list in a list.

use std::cmp::Ordering;

use minijinja::value::ValueKind;
use minijinja::{Error, Value};

use super::super::format;
use super::data::list;
use super::{words, Context, TOO_LONG, TOO_LONG_FIX};

/// What the filters of one filling may read and make together.
const MAX_FILTERED: usize = 1024 * 1024;
/// What one item of a list counts for.
const ITEM: usize = 32;
/// The most columns of `slice`.
const MAX_SLICES: usize = 100;

fn charge(context: &Context, bytes: usize) -> Result<(), Error> {
    let over = match context.used.lock() {
        Ok(mut used) => {
            used.filtered = used.filtered.saturating_add(bytes);
            used.filtered > MAX_FILTERED
        }
        Err(_) => true,
    };
    if over {
        return Err(context.stop(
            "the filters of this part work through too much data",
            "Use a filter once with `{% set %}`, or give the part less data.",
        ));
    }
    Ok(())
}

fn wrong(context: &Context) -> Error {
    context.stop(
        "a filter is given a value it can't take",
        "Check what stands before and inside the filter.",
    )
}

/// A text that a filter makes, within its limit.
fn made(context: &Context, text: String) -> Result<Value, Error> {
    if text.len() > super::MAX_FILL_BYTES {
        return Err(context.stop(TOO_LONG, TOO_LONG_FIX));
    }
    charge(context, text.len())?;
    Ok(Value::from(text))
}

/// The words of a value that a filter reads.
fn read(context: &Context, value: &Value) -> Result<String, Error> {
    if let Some(text) = value.as_str() {
        charge(context, text.len())?;
    }
    words(value).ok_or_else(|| wrong(context))
}

/// The items of a list; nothing is an empty one.
fn items(context: &Context, value: &Value) -> Result<Vec<Value>, Error> {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => Ok(Vec::new()),
        ValueKind::Seq | ValueKind::Iterable => {
            let len = value.len().ok_or_else(|| wrong(context))?;
            charge(context, len.saturating_mul(ITEM))?;
            Ok(value.try_iter()?.collect())
        }
        _ => Err(wrong(context)),
    }
}

/// [`items`] that are single values: numbers, texts and nothing.
fn plain_items(context: &Context, value: &Value) -> Result<Vec<Value>, Error> {
    let items = items(context, value)?;
    for item in &items {
        match item.kind() {
            ValueKind::String => charge(context, item.as_str().map_or(0, str::len))?,
            ValueKind::Number | ValueKind::Bool | ValueKind::None => {}
            _ => return Err(wrong(context)),
        }
    }
    Ok(items)
}

/// Whether one of `items` is a list, which a filter must not put into another list.
fn holds_a_list(items: &[Value]) -> bool {
    items
        .iter()
        .any(|i| matches!(i.kind(), ValueKind::Seq | ValueKind::Iterable))
}

/// A number, or a text that reads as one; `None` for nothing.
fn number(context: &Context, value: &Value) -> Result<Option<f64>, Error> {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => Ok(None),
        ValueKind::Number => Ok(f64::try_from(value.clone()).ok()),
        _ => value
            .as_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| wrong(context)),
    }
}

fn count(context: &Context, value: Option<&Value>, default: usize) -> Result<usize, Error> {
    match value {
        None => Ok(default),
        Some(v) => usize::try_from(v.clone()).map_err(|_| wrong(context)),
    }
}

fn nothing() -> Value {
    Value::from(())
}

/// Nothing first, then numbers, then texts.
fn order(a: &Value, b: &Value) -> Ordering {
    let rank = |v: &Value| match v.kind() {
        ValueKind::Number | ValueKind::Bool => 1,
        ValueKind::String => 2,
        _ => 0,
    };
    rank(a).cmp(&rank(b)).then_with(|| match rank(a) {
        1 => {
            let n = |v: &Value| f64::try_from(v.clone()).unwrap_or(0.0);
            n(a).total_cmp(&n(b))
        }
        2 => a.as_str().cmp(&b.as_str()),
        _ => Ordering::Equal,
    })
}

fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = c.is_whitespace() || c == '-';
    }
    out
}

/// `text` with each `from` as `to`, stopped before it grows past the limit.
fn replace(context: &Context, text: &str, from: &str, to: &str) -> Result<Value, Error> {
    if from.is_empty() {
        return Err(wrong(context));
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        out.push_str(&rest[..at]);
        out.push_str(to);
        rest = &rest[at + from.len()..];
        if out.len() > super::MAX_FILL_BYTES {
            return Err(context.stop(TOO_LONG, TOO_LONG_FIX));
        }
    }
    out.push_str(rest);
    made(context, out)
}

/// The filter `name`, one of [`super::holes::FILTERS`].
pub(super) fn apply(
    context: &Context,
    name: &str,
    value: Value,
    args: &[Value],
) -> Result<Value, Error> {
    let most = match name {
        "replace" => 2,
        "round" | "join" | "default" | "slice" | "batch" | "number" | "money" | "percent" => {
            if name == "batch" {
                2
            } else {
                1
            }
        }
        _ => 0,
    };
    if args.len() > most {
        return Err(wrong(context));
    }
    let first = args.first();
    if context.strict {
        let lost = |v: &Value| v.is_undefined();
        if (name != "default" && lost(&value)) || args.iter().any(lost) {
            return Err(context.missing());
        }
    }
    let empty = matches!(value.kind(), ValueKind::Undefined | ValueKind::None);
    let l = context.locale;
    Ok(match name {
        "default" => {
            if !empty {
                value
            } else {
                let other = first.cloned().unwrap_or_else(|| Value::from(""));
                match other.kind() {
                    ValueKind::Seq | ValueKind::Iterable => {
                        plain_items(context, &other)?;
                    }
                    ValueKind::Map => return Err(wrong(context)),
                    _ => {}
                }
                other
            }
        }
        "length" => Value::from(match value.kind() {
            ValueKind::Undefined | ValueKind::None => 0,
            ValueKind::String => read(context, &value)?.chars().count(),
            _ => value.len().ok_or_else(|| wrong(context))?,
        }),
        "upper" => made(context, read(context, &value)?.to_uppercase())?,
        "lower" => made(context, read(context, &value)?.to_lowercase())?,
        "title" => made(context, title(&read(context, &value)?))?,
        "trim" => made(context, read(context, &value)?.trim().to_string())?,
        "replace" => {
            let text = read(context, &value)?;
            let [from, to] = args else {
                return Err(wrong(context));
            };
            replace(context, &text, &read(context, from)?, &read(context, to)?)?
        }
        "round" | "int" | "float" | "abs" => match number(context, &value)? {
            None => nothing(),
            Some(n) => match name {
                "int" => Value::from(n.trunc() as i64),
                "float" => Value::from(n),
                "abs" => Value::from(n.abs()),
                _ => {
                    let digits = count(context, first, 0)?.min(6);
                    let by = 10f64.powi(digits as i32);
                    let round = (n * by).round() / by;
                    Value::from(if round.is_finite() { round } else { n })
                }
            },
        },
        "min" | "max" => {
            let mut all = plain_items(context, &value)?;
            all.retain(|v| !v.is_none());
            let found = if name == "min" {
                all.into_iter().min_by(order)
            } else {
                all.into_iter().max_by(order)
            };
            found.unwrap_or_else(nothing)
        }
        "sum" => {
            let mut whole = Some(0i64);
            let mut sum = 0f64;
            for item in plain_items(context, &value)? {
                if item.is_none() {
                    continue;
                }
                if item.kind() != ValueKind::Number {
                    return Err(wrong(context));
                }
                let n = i64::try_from(item.clone()).ok();
                whole = whole.zip(n).and_then(|(a, b)| a.checked_add(b));
                sum += f64::try_from(item).unwrap_or(0.0);
            }
            whole.map_or_else(|| Value::from(sum), Value::from)
        }
        "join" => {
            let between = first.map_or(Ok(String::new()), |v| read(context, v))?;
            let mut out = String::new();
            for (at, item) in plain_items(context, &value)?.iter().enumerate() {
                if at > 0 {
                    out.push_str(&between);
                }
                out.push_str(&words(item).unwrap_or_default());
                if out.len() > super::MAX_FILL_BYTES {
                    return Err(context.stop(TOO_LONG, TOO_LONG_FIX));
                }
            }
            made(context, out)?
        }
        "first" | "last" => {
            let found = if value.kind() == ValueKind::String {
                let text = read(context, &value)?;
                let mut chars = text.chars();
                let c = if name == "first" {
                    chars.next()
                } else {
                    chars.next_back()
                };
                c.map(|c| Value::from(c.to_string()))
            } else {
                let mut all = items(context, &value)?;
                if name == "last" {
                    all.reverse();
                }
                all.into_iter().next()
            };
            found.unwrap_or_else(nothing)
        }
        "sort" => {
            let mut all = plain_items(context, &value)?;
            all.sort_by(order);
            list(all)
        }
        "reverse" => {
            if value.kind() == ValueKind::String {
                let text = read(context, &value)?;
                made(context, text.chars().rev().collect())?
            } else {
                let mut all = items(context, &value)?;
                all.reverse();
                list(all)
            }
        }
        "slice" | "batch" => {
            let all = items(context, &value)?;
            let n = count(context, first, 0)?;
            let fill = args.get(1);
            if n == 0 || holds_a_list(&all) || fill.is_some_and(|f| words(f).is_none()) {
                return Err(wrong(context));
            }
            let mut out: Vec<Value> = Vec::new();
            if name == "batch" {
                for chunk in all.chunks(n) {
                    let mut chunk = chunk.to_vec();
                    if let Some(fill) = fill.filter(|_| chunk.len() < n) {
                        let more = n - chunk.len();
                        charge(
                            context,
                            more.saturating_mul(ITEM + read(context, fill)?.len()),
                        )?;
                        chunk.resize(n, fill.clone());
                    }
                    charge(context, ITEM)?;
                    out.push(list(chunk));
                }
            } else {
                if n > MAX_SLICES {
                    return Err(wrong(context));
                }
                charge(context, n * ITEM)?;
                let (size, longer) = (all.len() / n, all.len() % n);
                let mut from = 0;
                for column in 0..n {
                    let to = from + size + usize::from(column < longer);
                    out.push(list(all[from..to].to_vec()));
                    from = to;
                }
            }
            list(out)
        }
        // VAM's five, written as in blocks. What is not there is nothing, not a dash.
        "number" | "percent" | "money" | "date" | "ago" => {
            if empty {
                return Ok(nothing());
            }
            if let Some(text) = value.as_str() {
                charge(context, text.len())?;
            }
            let data = match value.kind() {
                ValueKind::String => serde_json::Value::from(value.as_str().unwrap_or_default()),
                ValueKind::Number => match i64::try_from(value.clone()) {
                    Ok(n) => serde_json::Value::from(n),
                    Err(_) => serde_json::json!(f64::try_from(value.clone()).ok()),
                },
                _ => return Err(wrong(context)),
            };
            let digits = || count(context, first, 0).map(|d| first.map(|_| d.min(6)));
            let dash = || format::DASH.to_string();
            let text = match name {
                "date" => format::date(l, &data),
                "ago" => format::ago(l, &data, context.now),
                "number" => {
                    let digits = digits()?;
                    format::as_number(&data).map_or_else(dash, |f| format::number(l, f, digits))
                }
                "percent" => {
                    let digits = digits()?;
                    format::as_number(&data).map_or_else(dash, |f| format::percent(l, f, digits))
                }
                _ => {
                    let code = match first.map(Value::as_str) {
                        None => context.currency.clone(),
                        Some(Some(c)) if c.len() == 3 => c.to_ascii_uppercase(),
                        Some(_) => return Err(wrong(context)),
                    };
                    format::as_number(&data).map_or_else(dash, |f| format::money(l, f, &code))
                }
            };
            made(context, text)?
        }
        _ => return Err(wrong(context)),
    })
}
