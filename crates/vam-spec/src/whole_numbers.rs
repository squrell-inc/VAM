//! Whole numbers as whole numbers (TU-R327, TU-R328).
//!
//! Tool arguments travel as a protobuf `Struct`, whose numbers are all floats, so `5` would leave VAM
//! as `5.0`. This is applied to a copy at the last step, when the arguments are written as JSON for
//! something outside. The arguments' digest, the effect key and a saved choice are worked out from
//! the unchanged numbers (TU-R329): never call this before them.

use serde_json::Value;

/// The largest size a number may have to be rewritten. Past it a float has already lost digits.
pub const MAX_WHOLE: f64 = 9_000_000_000_000_000.0;

/// Rewrites every float with no fraction, at any depth, as a whole number; `-0.0` becomes `0`.
pub fn restore(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n
                .as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() <= MAX_WHOLE)
            {
                *value = Value::from(f as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(restore),
        Value::Object(map) => map.values_mut().for_each(restore),
        _ => {}
    }
}

/// [`restore`] on an owned value.
pub fn restored(mut value: Value) -> Value {
    restore(&mut value);
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_whole_floats_of_a_safe_size_change() {
        let out = restored(json!({
            "five": 5.0, "half": 0.5, "minus": -3.0, "zero": -0.0,
            "edge": 9_000_000_000_000_000.0, "past": 9_000_000_000_000_002.0,
            "deep": [{ "page": 2.0 }, [7.0]], "text": "5.0", "whole": 12
        }));
        assert_eq!(
            out.to_string(),
            json!({
                "five": 5, "half": 0.5, "minus": -3, "zero": 0,
                "edge": 9_000_000_000_000_000_i64, "past": 9_000_000_000_000_002.0,
                "deep": [{ "page": 2 }, [7]], "text": "5.0", "whole": 12
            })
            .to_string()
        );
    }
}
