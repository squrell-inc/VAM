//! How a call reports its embedding requests to vamd (MEB-R16). One host convention, in one
//! place: the top-level output key [`USAGE_KEY`] holding one `{"input_tokens": n}` entry per
//! request the call sent. vamd removes the key before the model sees the output and prices it
//! from the model record, never from anything the broker says besides token counts.

use serde_json::{json, Value};

/// The output key vamd strips and records (owner item: spec open question 3).
pub const USAGE_KEY: &str = "usage";

/// Add the `usage` array to an answer object, one entry per request sent. A call that sent none
/// (`tokens` empty) gets no key at all.
pub fn attach(output: &mut Value, tokens: &[u64]) {
    if tokens.is_empty() {
        return;
    }
    if let Some(map) = output.as_object_mut() {
        let entries: Vec<Value> = tokens
            .iter()
            .map(|n| json!({ "input_tokens": n }))
            .collect();
        map.insert(USAGE_KEY.to_string(), Value::Array(entries));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_adds_no_key_and_a_list_adds_one_entry_each() {
        let mut out = json!({"result": "ok"});
        attach(&mut out, &[]);
        assert_eq!(out, json!({"result": "ok"}));
        attach(&mut out, &[7, 0]);
        assert_eq!(
            out["usage"],
            json!([{"input_tokens": 7}, {"input_tokens": 0}])
        );
    }
}
