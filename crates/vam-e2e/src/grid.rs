//! The switch grid of `vam-e2e run --bench --grid <names>` (harness hardening HH9, HH-R97): every
//! chosen trial runs once as the control (the `--profile` named, else `base`) and once per grid name
//! with that name's one switch change added to each chat's harness.
//!
//! The names and their changes are a fixed table. `base` 0.1.4 already has loop detection on and a
//! repair budget of 3, so those two variants turn the switch off; the others turn one on.

use serde_json::{json, Map, Value};

/// The row variant of a control trial.
pub const CONTROL: &str = "control";

/// One grid name: the dotted switch it changes and the value it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct GridSwitch {
    pub name: &'static str,
    pub path: &'static str,
    pub value: Value,
}

/// The grid table: `(name, dotted switch, value as JSON text)`.
const TABLE: [(&str, &str, &str); 6] = [
    ("loop-detect", "loop.detect", "false"),
    ("repair-budget", "calls.repairBudget", "0"),
    ("thinking-keep", "adapter.thinking", "\"keep\""),
    ("tool-search", "tools.deferred", "true"),
    ("capability-map", "context.capabilityMap", "true"),
    ("judge", "loop.verifyBeforeFinish", "true"),
];

/// Every grid name, in table order.
pub fn names() -> Vec<&'static str> {
    TABLE.iter().map(|t| t.0).collect()
}

fn lookup(name: &str) -> Option<GridSwitch> {
    TABLE
        .iter()
        .find(|t| t.0 == name)
        .map(|(n, p, v)| GridSwitch {
            name: n,
            path: p,
            value: serde_json::from_str(v).unwrap_or(Value::Null),
        })
}

/// `{"loop": {"detect": false}}` for `loop.detect` = `false`.
pub fn nested(path: &str, value: &Value) -> Value {
    let mut out = value.clone();
    for part in path.rsplit('.') {
        let mut m = Map::new();
        m.insert(part.to_string(), out);
        out = Value::Object(m);
    }
    out
}

/// Is the dotted `path` set in `harness` (a chat step's own harness object)?
pub fn sets(harness: &Value, path: &str) -> bool {
    let mut at = harness;
    for part in path.split('.') {
        match at.get(part) {
            Some(v) => at = v,
            None => return false,
        }
    }
    true
}

/// Writes `value` at the dotted `path` of `harness`, making objects on the way.
pub fn put(harness: &mut Value, path: &str, value: &Value) {
    let mut at = harness;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        if !at.is_object() {
            *at = json!({});
        }
        let Some(obj) = at.as_object_mut() else {
            return;
        };
        if i + 1 == parts.len() {
            obj.insert((*part).to_string(), value.clone());
            return;
        }
        at = obj.entry((*part).to_string()).or_insert_with(|| json!({}));
    }
}

/// Checks the `--grid` names against the table and the run's profile, before any trial: an
/// unknown name, a name given twice, or a name whose change the profile already has is refused.
pub fn parse(names_given: &[String], profile: Option<&str>) -> Result<Vec<GridSwitch>, String> {
    let profile = profile.unwrap_or("base");
    let mut out: Vec<GridSwitch> = Vec::new();
    for n in names_given {
        let Some(g) = lookup(n) else {
            return Err(format!(
                "unknown --grid name `{n}` (names: {})",
                names().join(", ")
            ));
        };
        if out.iter().any(|o| o.name == g.name) {
            return Err(format!("--grid names `{n}` twice"));
        }
        if !changes(profile, &g).map_err(|e| format!("--grid `{n}`: {e}"))? {
            return Err(format!(
                "--grid `{n}` changes nothing: profile `{profile}` already has {} = {}",
                g.path, g.value
            ));
        }
        out.push(g);
    }
    if out.is_empty() {
        return Err(format!(
            "--grid needs at least one name (names: {})",
            names().join(", ")
        ));
    }
    Ok(out)
}

/// Does `g` change anything on `profile`? An error names a value the node would refuse.
fn changes(profile: &str, g: &GridSwitch) -> Result<bool, String> {
    let mut asked = nested(g.path, &g.value);
    if let Some(o) = asked.as_object_mut() {
        o.insert("profile".into(), json!(profile));
    }
    let r = vam_spec::harness::Harness::resolve(&asked).map_err(|e| e.to_string())?;
    Ok(!r.overrides.is_empty())
}

/// The harness record a variant asked for (the profile plus its change), resolved the way the
/// node does, for rows with no receipt.
pub fn asked(profile: Option<&str>, g: &GridSwitch) -> Option<Value> {
    let mut asked = nested(g.path, &g.value);
    asked
        .as_object_mut()?
        .insert("profile".into(), json!(profile.unwrap_or("base")));
    let r = vam_spec::harness::Harness::resolve(&asked).ok()?;
    vam_spec::harness::Harness::record(&r).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_a_settable_change_against_base() {
        let all: Vec<String> = names().iter().map(|s| s.to_string()).collect();
        let parsed = parse(&all, None).unwrap();
        assert_eq!(parsed.len(), 6);
        for g in &parsed {
            let rec = asked(None, g).unwrap();
            assert_eq!(rec["profile"], "base");
            assert!(sets(&rec["overrides"], g.path), "{}: {rec}", g.name);
        }
    }

    #[test]
    fn grid_refuses_unknown_or_no_op_names_before_any_trial() {
        let e = parse(&["nope".into()], None).unwrap_err();
        assert!(
            e.contains("unknown --grid name `nope`") && e.contains("loop-detect"),
            "{e}"
        );
        let e = parse(&["judge".into(), "judge".into()], None).unwrap_err();
        assert!(e.contains("twice"), "{e}");
        assert!(parse(&[], None).unwrap_err().contains("at least one"));
        assert!(parse(&["loop-detect".into()], Some("open-small")).is_ok());
        // No table entry is a no-op on today's profiles; a change equal to the profile's value is.
        let same = GridSwitch {
            name: "x",
            path: "loop.detect",
            value: json!(true),
        };
        assert_eq!(changes("base", &same), Ok(false));
        assert_eq!(changes("base", &lookup("loop-detect").unwrap()), Ok(true));
        let bad = GridSwitch {
            name: "x",
            path: "adapter.thinking",
            value: json!("sometimes"),
        };
        assert!(changes("base", &bad).is_err());
    }

    #[test]
    fn nested_put_and_sets_agree() {
        let mut h = json!({"loop": {"jobMode": "long"}});
        assert!(!sets(&h, "loop.detect"));
        put(&mut h, "loop.detect", &json!(false));
        assert_eq!(h, json!({"loop": {"jobMode": "long", "detect": false}}));
        assert!(sets(&h, "loop.detect"));
        assert_eq!(
            nested("context.capabilityMap", &json!(true)),
            json!({"context": {"capabilityMap": true}})
        );
    }
}
